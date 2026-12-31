use super::*;
use crate::testutil::*;

#[test]
fn diagonal_angle_guides_mark_both_edges_even_in_reverse_direction() {
    let (mut doc, _) = doc_with_rect();
    let layer = doc.layers[0].id;
    let fixed = (Point::new(100.0, 130.0), Point::new(180.0, 170.0));
    let mut path = BezPath::new();
    path.move_to(fixed.0);
    path.line_to(fixed.1);
    let id = doc.alloc_id();
    doc.insert(Some(layer), 1, Node::path(id, craft_geom::PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default_art())).unwrap();
    let selection = Selection::default();
    let appearance = paint();
    let context = cx(&doc, &selection, &appearance);
    let targets = Targets::for_drawing(&doc, &[], None, None).styled(&context);
    let (a, b) = (Point::new(340.0, 275.0), Point::new(270.0, 240.0));
    let (_, markings) = targets.parallel_edge(&context, a, b).unwrap();
    assert!(matches!(markings[0], Overlay::Line { a: start, b: end, .. } if (start, end) == (a, b)));
    assert!(matches!(markings[1], Overlay::Line { a, b, color, .. } if (a, b) == fixed && color == context.smart_guide_color));
    assert!(targets.parallel_edge(&context, a, b + Vec2::new(0.0, 12.0)).is_none());

    let excluded = Targets::for_drawing(&doc, &[id], None, None);
    assert!(excluded.parallel_edge(&context, a, b).is_none(), "snap-only segments of the active path are excluded");
    let hidden = ToolContext { alignment_guides: false, ..context };
    assert!(targets.parallel_edge(&hidden, a, b).is_none());
}

#[test]
fn artboard_bleed_is_a_target() {
    let (mut d, _) = doc_with_rect();
    let t = Targets::collect(&d, &[], None);
    assert_eq!(t.snap_point(Point::new(512.0, 300.0), 4.0).0.x, 512.0, "no bleed, nothing near");
    d.setup.bleed = [10.0; 4];
    let t = Targets::collect(&d, &[], None);
    assert_eq!(t.snap_point(Point::new(512.0, 300.0), 4.0).0.x, 510.0);
}

/// #8531: when a document has more anchors than the targets gather, the object drawn last, in
/// front, still gives its anchors, edges and centre, for a ruler guide, a moved selection and a
/// drawn point, while the anchors stay capped.
#[test]
fn the_topmost_object_keeps_its_targets_past_the_anchor_budget() {
    let (d, rect) = doc_with_rect_over_many_anchors();
    let t = Targets::collect(&d, &[], None);
    let anchors: Vec<Point> = t.points.iter().filter(|(_, k)| *k == Kind::Anchor).map(|(p, _)| *p).collect();
    let in_doc: usize = d.layers[0]
        .children()
        .into_iter()
        .flatten()
        .map(|n| match &n.kind {
            NodeKind::Path { path, .. } => path.anchors().count(),
            _ => 0,
        })
        .sum();
    assert!(anchors.len() < in_doc, "the anchors stay capped");
    assert!(anchors.contains(&Point::new(400.0, 300.0)), "the rectangle's corner");
    assert_eq!(t.snap_guide(false, 301.0, 4.0).0, 300.0, "the bottom edge");
    assert_eq!(t.snap_guide(true, 398.0, 4.0).0, 400.0, "the right edge");
    let (p, ov) = t.snap_point(Point::new(302.0, 201.0), 4.0);
    assert_eq!(p, Point::new(300.0, 200.0));
    assert!(matches!(&ov[0], Overlay::Label { text, .. } if text == "center"), "{ov:?}");
    // A box moved next to it lines up with its top edge.
    let other = Targets::collect(&d, &[rect], None);
    let (s, pt) = (Selection::default(), paint());
    let moving = Targets::for_move(&cx(&d, &s, &pt), &[]);
    assert_eq!(moving.snap_rect(Rect::new(420.0, 102.0, 450.0, 130.0), 4.0).0.y, -2.0);
    assert_eq!(other.snap_rect(Rect::new(420.0, 102.0, 450.0, 130.0), 4.0).0.y, 0.0, "without the rectangle, nothing near");
    let drawn = Targets::for_drawing(&d, &[], None, None);
    assert_eq!(drawn.snap_point(Point::new(450.0, 298.0), 4.0).0.y, 300.0);
}

#[test]
fn snaps_to_anchor_and_alignment() {
    let (d, _) = doc_with_rect();
    let t = Targets::collect(&d, &[], None);
    let (p, ov) = t.snap_point(Point::new(102.0, 99.0), 4.0);
    assert_eq!(p, Point::new(100.0, 100.0));
    assert!(matches!(&ov[0], Overlay::Label { text, .. } if text == "anchor"));
    let (p, _) = t.snap_point(Point::new(301.0, 199.0), 4.0);
    assert_eq!(p.y, 200.0);
}

/// #4312: a Shift move slides the selection along its line onto a ruler guide, but not far to
/// meet one a nearly parallel line only reaches a long way off.
#[test]
fn a_slide_along_a_line_lands_the_bounds_on_a_ruler_guide_within_reach() {
    let t = Targets { rulers: vec![Ruler { vertical: true, pos: 300.0, span: None }], ..Targets::default() };
    let r = Rect::new(248.0, 10.0, 298.0, 40.0);
    let p = Point::new(270.0, 25.0);
    // Level: the right edge is 2 short of the guide, which is the way along the line.
    assert_eq!(t.snap_moved_along_to_rulers(p, r, Vec2::new(1.0, 0.0), 4.0).0, Vec2::new(2.0, 0.0));
    // On the diagonal it is 2.8 along.
    let (d, ov) = t.snap_moved_along_to_rulers(p, r, Vec2::new(1.0, 1.0), 4.0);
    assert!((d - Vec2::new(2.0, 2.0)).hypot() < 1e-9 && !ov.is_empty(), "{d:?}");
    // Nearly upright, it would take about 118 along the line to meet the guide.
    assert_eq!(t.snap_moved_along_to_rulers(p, r, Vec2::new(0.017, 1.0), 4.0).0, Vec2::ZERO);
    // A guide of an artboard needs the selection to run past it.
    let bounded = Targets { rulers: vec![Ruler { vertical: true, pos: 300.0, span: Some((100.0, 200.0)) }], ..Targets::default() };
    assert_eq!(bounded.snap_moved_along_to_rulers(p, r, Vec2::new(1.0, 0.0), 4.0).0, Vec2::ZERO);
}

#[test]
fn rect_snap_aligns_edges() {
    let (d, id) = doc_with_rect();
    let t = Targets::collect(&d, &[id], None);
    // Artboard is 0..500; a rect at x0=2 snaps to the artboard's left edge.
    let (dv, ov) = t.snap_rect(Rect::new(2.0, 50.0, 52.0, 90.0), 4.0);
    assert_eq!(dv.x, -2.0);
    assert!(!ov.is_empty());
}

#[test]
fn scale_snap_lands_the_moved_edges_on_targets() {
    use crate::bbox::scale_for_drag;
    let (d, _) = doc_with_rect();
    // The document's rect is 100..200: a box beside it is resized against it.
    let t = Targets::collect(&d, &[], None);
    let r = Rect::new(250.0, 100.0, 300.0, 150.0);
    let snap = |h: Handle, p: Point, shift: bool, alt: bool| {
        let (a, ov) = t.snap_scale(&OrientedBox::aligned(r), h, scale_for_drag(r, h, p, shift, alt), shift, alt, 4.0);
        (a.transform_rect_bbox(r), ov)
    };
    // The bottom edge lands on the neighbour's bottom: same height.
    let lines = |ov: &[Overlay]| ov.iter().filter(|o| matches!(o, Overlay::Line { .. })).count();
    let align = |ov: &[Overlay]| ov.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align"));
    let (nr, ov) = snap(Handle::Bottom, Point::new(275.0, 197.0), false, false);
    assert_eq!(nr, Rect::new(250.0, 100.0, 300.0, 200.0));
    assert_eq!(lines(&ov), 1);
    assert!(align(&ov), "{ov:?}");
    // A corner snaps each axis on its own: y to the neighbour, x stays free.
    let (nr, ov) = snap(Handle::BottomRight, Point::new(330.0, 202.0), false, false);
    assert_eq!(nr, Rect::new(250.0, 100.0, 330.0, 200.0));
    assert_eq!(lines(&ov), 1);
    // Proportional: the snapped axis carries the other one.
    let (nr, _) = snap(Handle::BottomRight, Point::new(347.0, 198.0), true, false);
    assert_eq!(nr, Rect::new(250.0, 100.0, 350.0, 200.0));
    // From the centre the dragged edge still lands on the target.
    let (nr, _) = snap(Handle::Bottom, Point::new(275.0, 198.0), false, true);
    assert_eq!(nr, Rect::new(250.0, 50.0, 300.0, 200.0));
    // Out of reach, and the fixed edge's own target: untouched.
    let (nr, ov) = snap(Handle::Bottom, Point::new(275.0, 180.0), false, false);
    assert_eq!(nr, Rect::new(250.0, 100.0, 300.0, 180.0));
    assert!(ov.is_empty());
    let (nr, ov) = snap(Handle::Bottom, Point::new(275.0, 102.0), false, false);
    assert_eq!(nr, Rect::new(250.0, 100.0, 300.0, 102.0));
    assert!(ov.is_empty());
}

/// A resize handle lands on another object's anchor point (#482), not only in line with its
/// edges and centre, and says so; a side handle stops where its way passes the anchor.
#[test]
fn scale_snap_lands_the_handle_on_anchors() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    // A triangle whose apex (320, 400) lines up with none of the edges or centres on x.
    let tri = craft_geom::PathData::single(SubPath::polyline(&[Point::new(300.0, 300.0), Point::new(380.0, 300.0), Point::new(320.0, 400.0)], true));
    d.insert(Some(l), 1, Node::path(id, tri, Appearance::default_art())).unwrap();
    let t = Targets::collect(&d, &[], None);
    let snap = |r: Rect, h: Handle, p: Point, shift: bool| {
        let (a, ov) = t.snap_scale(&OrientedBox::aligned(r), h, scale_for_drag(r, h, p, shift, false), shift, false, 4.0);
        (a.transform_rect_bbox(r), ov)
    };
    // The label, and the level line along the triangle's bottom, on which the apex lies.
    let anchor = |ov: &[Overlay]| {
        matches!(ov, [Overlay::Label { text, p, .. }, Overlay::Line { a, b, .. }]
            if text == "anchor" && *p == Point::new(320.0, 400.0) && (a.y, b.y) == (400.0, 400.0) && a.x < 320.0 && b.x == 380.0)
    };
    // A free corner takes the anchor's x and y.
    let (nr, ov) = snap(Rect::new(250.0, 350.0, 300.0, 390.0), Handle::BottomRight, Point::new(322.0, 398.0), false);
    assert_eq!(nr, Rect::new(250.0, 350.0, 320.0, 400.0));
    assert!(anchor(&ov), "{ov:?}");
    // The right side, at the apex's height: its x lands on the anchor.
    let (nr, ov) = snap(Rect::new(250.0, 380.0, 300.0, 420.0), Handle::Right, Point::new(318.0, 401.0), false);
    assert_eq!(nr, Rect::new(250.0, 380.0, 320.0, 420.0));
    assert!(anchor(&ov), "{ov:?}");
    // A proportional corner slides along its diagonal onto it.
    let (nr, ov) = snap(Rect::new(240.0, 320.0, 300.0, 380.0), Handle::BottomRight, Point::new(318.0, 398.0), true);
    assert_eq!(nr, Rect::new(240.0, 320.0, 320.0, 400.0));
    assert!(anchor(&ov), "{ov:?}");
    // The diagonal passes beside the apex, so the label shows without a line.
    let (nr, ov) = snap(Rect::new(240.0, 321.0, 300.0, 381.0), Handle::BottomRight, Point::new(318.0, 399.0), true);
    let corner = Handle::BottomRight.pos(nr);
    assert!(corner.distance(Point::new(319.5, 400.5)) < 1e-9, "{corner:?}");
    assert_eq!(labels(&ov), ["anchor"]);
    assert!(lines(&ov).is_empty(), "{ov:?}");
}

/// Smart Guides › Spacing Guides (#394): a moved selection lands as far from its neighbour as
/// two other objects of its row are apart, or halfway between its two neighbours, and the
/// equal gaps are marked; up and down the same in a column. Off, it stays where it is dragged.
#[test]
fn spacing_guides_space_a_moved_selection_evenly() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    // A and B 20 apart in a row at y 300–340, C and D 30 apart in a column at x 400–440.
    for r in [
        Rect::new(20.0, 300.0, 60.0, 340.0),
        Rect::new(80.0, 300.0, 120.0, 340.0),
        Rect::new(400.0, 20.0, 440.0, 50.0),
        Rect::new(400.0, 80.0, 440.0, 110.0),
    ] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Default::default())).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let lines = |ov: &[Overlay]| ov.iter().filter(|o| matches!(o, Overlay::Line { color, .. } if *color == MAGENTA)).count();
    let t = Targets::for_move(&cx(&d, &s, &p), &s.objects);
    // 21 after B: 20, as A and B, with both gaps marked (a line and two ticks each).
    let (dv, ov) = t.snap_rect(Rect::new(141.0, 305.0, 181.0, 345.0), 4.0);
    assert_eq!(dv, Vec2::new(-1.0, 0.0));
    assert_eq!(lines(&ov), 6, "{ov:?}");
    assert!(ov.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.x, b.x) == (120.0, 140.0) && a.y == b.y)), "{ov:?}");
    assert!(ov.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.x, b.x) == (60.0, 80.0) && a.y == b.y)), "{ov:?}");
    // Halfway between B and a box at 220–260: 50 either side.
    let mut wide = d.clone();
    let id = wide.alloc_id();
    wide.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(Rect::new(220.0, 300.0, 260.0, 340.0)), Default::default())).unwrap();
    let (dv, ov) = Targets::for_move(&cx(&wide, &s, &p), &s.objects).snap_rect(Rect::new(148.0, 305.0, 188.0, 345.0), 4.0);
    assert_eq!(dv, Vec2::new(2.0, 0.0));
    assert!(lines(&ov) >= 6, "{ov:?}");
    // A column: 28 under D, as C and D are 30 apart.
    let (dv, ov) = t.snap_rect(Rect::new(405.0, 138.0, 445.0, 168.0), 4.0);
    assert_eq!(dv, Vec2::new(0.0, 2.0));
    assert!(ov.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.y, b.y) == (110.0, 140.0) && a.x == b.x)), "{ov:?}");
    // Above C, 32 over it: 30.
    let (dv, _) = t.snap_rect(Rect::new(405.0, -42.0, 445.0, -12.0), 4.0);
    assert_eq!(dv, Vec2::new(0.0, 2.0));
    // Off: nowhere to go, and no marks.
    let off = ToolContext { spacing_guides: false, ..cx(&d, &s, &p) };
    let (dv, ov) = Targets::for_move(&off, &s.objects).snap_rect(Rect::new(141.0, 305.0, 181.0, 345.0), 4.0);
    assert_eq!((dv, lines(&ov)), (Vec2::ZERO, 0));
}

/// Smart Guides › Spacing Guides (#394): resizing by a side handle snaps the moving edge to the
/// same gap as the neighbours in its row, with the gaps marked.
#[test]
fn spacing_guides_resize_snaps_the_moving_edge_to_equal_gaps() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    for r in [Rect::new(20.0, 300.0, 60.0, 340.0), Rect::new(80.0, 300.0, 120.0, 340.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    }
    let r = Rect::new(141.0, 305.0, 181.0, 345.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    let s = Selection { objects: vec![id], ..Default::default() };
    let t = Targets::for_scale(&cx(&d, &s, &paint()));
    let (a, ov) = t.snap_scale(
        &OrientedBox::aligned(r),
        Handle::Left,
        scale_for_drag(r, Handle::Left, Point::new(139.0, 325.0), false, false),
        false,
        false,
        4.0,
    );
    assert_eq!(a.transform_rect_bbox(r).x0, 140.0, "20 pt from the second square");
    let magenta = |o: &Overlay| matches!(o, Overlay::Line { color, .. } if *color == MAGENTA);
    assert!(ov.iter().any(magenta), "{ov:?}");
}

/// A resize between two neighbors moves only the dragged edge, so equal gaps are solved for that
/// edge: the right edge dragged to 198 goes to 200, 50 pt from each neighbor.
#[test]
fn spacing_guides_resize_between_neighbors_solves_the_gap_for_the_moving_edge() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    for r in [Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(250.0, 70.0, 300.0, 230.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    }
    let r = Rect::new(100.0, 100.0, 200.0, 200.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    let s = Selection { objects: vec![id], ..Default::default() };
    let t = Targets::for_scale(&cx(&d, &s, &paint()));
    let (a, _) = t.snap_scale(
        &OrientedBox::aligned(r),
        Handle::Right,
        scale_for_drag(r, Handle::Right, Point::new(198.0, 150.0), false, false),
        false,
        false,
        4.0,
    );
    let out = a.transform_rect_bbox(r);
    assert!((out.x0 - 100.0).abs() < 1e-9 && (out.x1 - 200.0).abs() < 1e-9, "{out:?}");
}

/// The right handle dragged past the left side flips the box, and its moving edge is then the
/// left one: dragged to 99 it goes to 98, 50 pt from each neighbor.
#[test]
fn spacing_guides_resize_of_a_flipped_box_solves_the_gap_for_the_edge_that_moves() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    for r in [Rect::new(0.0, 70.0, 48.0, 230.0), Rect::new(150.0, 70.0, 200.0, 230.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    }
    let r = Rect::new(100.0, 100.0, 200.0, 200.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    let s = Selection { objects: vec![id], ..Default::default() };
    let t = Targets::for_scale(&cx(&d, &s, &paint()));
    let (a, _) = t.snap_scale(
        &OrientedBox::aligned(r),
        Handle::Right,
        scale_for_drag(r, Handle::Right, Point::new(99.0, 150.0), false, false),
        false,
        false,
        4.0,
    );
    let out = a.transform_rect_bbox(r);
    assert!((out.x0 - 98.0).abs() < 1e-9 && (out.x1 - 100.0).abs() < 1e-9, "{out:?}");
}

/// A spacing that would carry the dragged edge past the fixed one is passed over for the next
/// nearest: the right edge of a 1 pt box dragged to 56 goes to 59, 5 pt from each neighbor, not
/// back to 54.25, where the 9.75 pt gap beyond would repeat.
#[test]
fn spacing_guides_resize_skips_a_spacing_that_would_flip_the_box() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    for r in [Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(64.0, 70.0, 100.0, 230.0), Rect::new(109.75, 70.0, 150.0, 230.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    }
    let r = Rect::new(55.0, 100.0, 65.0, 200.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    let s = Selection { objects: vec![id], ..Default::default() };
    let t = Targets::for_scale(&cx(&d, &s, &paint()));
    let (a, _) = t.snap_scale(
        &OrientedBox::aligned(r),
        Handle::Right,
        scale_for_drag(r, Handle::Right, Point::new(56.0, 150.0), false, false),
        false,
        false,
        4.0,
    );
    let out = a.transform_rect_bbox(r);
    assert!((out.x0 - 55.0).abs() < 1e-9 && (out.x1 - 59.0).abs() < 1e-9, "{out:?}");
}

/// The targets for resizing a selected rectangle over `moved` among rectangles over `others`.
fn resize_targets(moved: Rect, others: &[Rect]) -> Targets {
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let ids: Vec<_> = others
        .iter()
        .chain([&moved])
        .map(|r| {
            let id = d.alloc_id();
            d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(*r), Appearance::default_art())).unwrap();
            id
        })
        .collect();
    let s = Selection { objects: ids[others.len()..].to_vec(), ..Default::default() };
    Targets::for_scale(&cx(&d, &s, &paint()))
}

/// A proportional drag of a side handle scales the box across too when a spacing moves the side.
#[test]
fn spacing_guides_keep_a_proportional_side_resize_uniform() {
    use crate::bbox::scale_for_drag;
    let r = Rect::new(100.0, 100.0, 200.0, 200.0);
    let t = resize_targets(r, &[Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(250.0, 70.0, 300.0, 230.0)]);
    let a = scale_for_drag(r, Handle::Right, Point::new(198.0, 150.0), true, false);
    let (a, _) = t.snap_scale(&OrientedBox::aligned(r), Handle::Right, a, true, false, 4.0);
    let out = a.transform_rect_bbox(r);
    assert!((out.x0 - 100.0).abs() < 1e-9 && (out.x1 - 200.0).abs() < 1e-9, "{out:?}");
    assert!((out.width() - out.height()).abs() < 1e-9, "one scale for both axes: {out:?}");
}

/// A proportional corner has one scale: once its x is spaced, or in line with a target, a spacing
/// along y does not pull it away again.
#[test]
fn spacing_guides_keep_the_first_axis_of_a_proportional_corner() {
    use crate::bbox::scale_for_drag;
    let r = Rect::new(100.0, 100.0, 200.0, 200.0);
    // Equal gaps along y would put the bottom at 197.
    let above_and_below = [Rect::new(70.0, 0.0, 230.0, 47.0), Rect::new(70.0, 250.0, 230.0, 300.0)];
    let spaced = [Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(250.0, 70.0, 300.0, 230.0)];
    let in_line = [Rect::new(200.0, 400.0, 240.0, 440.0), Rect::new(320.0, 400.0, 360.0, 440.0)];
    for beside in [spaced, in_line] {
        let t = resize_targets(r, &[above_and_below, beside].concat());
        let a = scale_for_drag(r, Handle::BottomRight, Point::new(198.0, 198.0), true, false);
        let (a, _) = t.snap_scale(&OrientedBox::aligned(r), Handle::BottomRight, a, true, false, 4.0);
        let out = a.transform_rect_bbox(r);
        assert!((out.x1 - 200.0).abs() < 1e-9 && (out.y1 - 200.0).abs() < 1e-9, "{beside:?}: {out:?}");
    }
}

/// The right handle of a box turned a quarter drags its bottom edge on the page: the gaps beside it
/// that it cannot change are no snap, and the gaps above and below it are.
#[test]
fn spacing_guides_resize_of_a_quarter_turned_box_spaces_the_edge_that_moves() {
    use crate::bbox::scale_for_drag;
    let on_page = Rect::new(100.0, 100.0, 200.0, 200.0);
    let bx = OrientedBox { angle: -90.0, rect: Rect::new(100.0, -200.0, 200.0, -100.0) };
    let drag = scale_for_drag(bx.rect, Handle::Right, Point::new(198.0, -150.0), false, false);
    let beside = [Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(252.0, 70.0, 302.0, 230.0)];
    let above_and_below = [Rect::new(70.0, 0.0, 230.0, 50.0), Rect::new(70.0, 250.0, 230.0, 300.0)];

    let (a, ov) = resize_targets(on_page, &beside).snap_scale(&bx, Handle::Right, drag, false, false, 4.0);
    assert_eq!((a, ov.len()), (drag, 0), "{ov:?}");

    let (a, ov) = resize_targets(on_page, &above_and_below).snap_scale(&bx, Handle::Right, drag, false, false, 4.0);
    let out = (bx.to_doc() * a).transform_rect_bbox(bx.rect);
    assert!((out.y0 - 100.0).abs() < 1e-9 && (out.y1 - 200.0).abs() < 1e-9, "{out:?}");
    assert!(!ov.is_empty());
}

/// With strokes that scale, the edges that line up are inside the box the handle drags and the far
/// one moves a little too. A gap repeated from two other objects lands exactly, also when it is
/// farther than equal gaps either side that the far edge would leave again, which are no snap.
#[test]
fn spacing_guides_resize_of_inner_edges_marks_only_gaps_that_hold() {
    use crate::bbox::scale_for_drag;
    let (inner, outer) = (Rect::new(100.0, 100.0, 200.0, 200.0), Rect::new(95.0, 95.0, 205.0, 205.0));
    let bx = OrientedBox::aligned(outer);
    let beside = [Rect::new(0.0, 70.0, 50.0, 230.0), Rect::new(250.0, 70.0, 300.0, 230.0)];
    // The right edge of `inner` dragged to `x`, among `beside` and the objects `beyond`.
    let snap = |x: f64, beyond: &[Rect]| {
        let handle = Point::new(95.0 + 110.0 * (x - 95.0) / 105.0, 150.0);
        let drag = scale_for_drag(outer, Handle::Right, handle, false, false);
        let t = resize_targets(inner, &[&beside[..], beyond].concat());
        let (a, ov) = t.snap_scale_edges(&bx, Some((inner, false)), Handle::Right, drag, false, false, 4.0);
        (a.transform_rect_bbox(inner).x1, ov)
    };

    let (x, ov) = snap(198.0, &[]);
    assert!((x - 198.0).abs() < 1e-9 && ov.is_empty(), "{x}: {ov:?}");
    for (from, beyond, to) in [(198.0, 350.0, 200.0), (200.9, 348.0, 202.0)] {
        let (x, ov) = snap(from, &[Rect::new(beyond, 70.0, 400.0, 230.0)]);
        assert!((x - to).abs() < 1e-9 && !ov.is_empty(), "as far from the next object as the one beyond it is: {x}, {ov:?}");
    }
}

/// Preferences › Smart Guides › Display Options (#394): the colour, and Alignment Guides and
/// Anchor/Path Labels off, change what shows and never where a point lands.
#[test]
fn display_options_colour_and_hide_the_guides_but_keep_the_snap() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let green = [0x00, 0xff, 0x00];
    let c = ToolContext { smart_guide_color: green, ..cx(&d, &s, &p) };
    let t = Targets::collect(&d, &[], None).styled(&c);
    let (q, ov) = t.snap_point(Point::new(102.0, 99.0), 4.0);
    assert_eq!(q, Point::new(100.0, 100.0));
    assert!(matches!(&ov[0], Overlay::Label { text, color, .. } if text == "anchor" && *color == green), "{ov:?}");
    let (q, ov) = t.snap_point(Point::new(301.0, 199.0), 4.0);
    assert_eq!(q.y, 200.0);
    assert!(ov.iter().all(|o| matches!(o, Overlay::Line { color, .. } | Overlay::Label { color, .. } if *color == green)), "{ov:?}");
    assert!(ov.iter().any(|o| matches!(o, Overlay::Line { .. })) && ov.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align")));
    // Alignment Guides off: the point still lines up and says so, without the line.
    let c = ToolContext { alignment_guides: false, ..cx(&d, &s, &p) };
    let t = Targets::collect(&d, &[], None).styled(&c);
    let (q, ov) = t.snap_point(Point::new(301.0, 199.0), 4.0);
    assert_eq!(q.y, 200.0);
    assert!(!ov.iter().any(|o| matches!(o, Overlay::Line { .. })), "{ov:?}");
    assert!(ov.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align")), "{ov:?}");
    let (dv, ov) = t.snap_rect(Rect::new(2.0, 50.0, 52.0, 90.0), 4.0);
    assert_eq!((dv.x, ov.len()), (-2.0, 0));
    // A handle already in line moves nowhere, yet is still "align".
    let (q, ov) = t.snap_point_with(Point::new(400.0, 200.0), &[], 4.0);
    assert_eq!(q, Point::new(400.0, 200.0));
    assert!(matches!(&ov[..], [Overlay::Label { text, .. }] if text == "align"), "{ov:?}");
    let (q, ov) = t.snap_point(Point::new(102.0, 99.0), 4.0);
    assert_eq!((q, labels(&ov), lines(&ov)), (Point::new(100.0, 100.0), vec!["anchor"], vec![]));
    // Anchor/Path Labels off: on the anchor, without saying so, in line with the sides.
    let c = ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) };
    let t = Targets::collect(&d, &[], None).styled(&c);
    let (q, ov) = t.snap_point(Point::new(102.0, 99.0), 4.0);
    assert_eq!((q, labels(&ov), lines(&ov).len()), (Point::new(100.0, 100.0), vec![], 2));
    let (q, ov) = t.snap_point(Point::new(301.0, 199.0), 4.0);
    assert_eq!(q.y, 200.0);
    assert!(ov.iter().all(|o| matches!(o, Overlay::Line { .. })) && !ov.is_empty(), "{ov:?}");
    assert_eq!(t.snap_guide(false, 199.0, 4.0), (200.0, vec![]));
}

/// Dragging an anchor of a path: its other anchors and the segments not touching it stay
/// targets, but neither it nor the path's bounds (which move) are.
#[test]
fn anchor_drag_targets_leave_out_what_moves() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    s.anchors.insert(id, [(0, 0)].into_iter().collect());
    let t = Targets::for_anchor_drag(&d, &s);
    let anchors: Vec<Point> = t.points.iter().filter(|(_, k)| *k == Kind::Anchor).map(|(p, _)| *p).collect();
    assert_eq!(anchors, [Point::new(100.0, 200.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)], "by x");
    assert_eq!(t.segments.len(), 2);
    assert!(!t.points.iter().any(|(p, k)| *k == Kind::Center && *p == Point::new(150.0, 150.0)), "the rect's centre moves");
    assert_eq!(t.snap_point(Point::new(101.0, 99.0), 4.0).0, Point::new(100.0, 100.0), "in line with its neighbours, not on itself");
}

/// Art in a turned blend key gives its targets where the blend draws it, and none where it is
/// stored: its anchors, edges, segments and bounds, and the box a moved object beside it in the
/// key spaces itself evenly with.
#[test]
fn art_in_a_turned_blend_key_is_a_target_where_it_is_drawn() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, plain) = doc_with_rect();
    let mut bar = |r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::default_art());
    let (left, right) = (bar(Rect::new(60.0, 90.0, 90.0, 110.0)), bar(Rect::new(110.0, 90.0, 140.0, 110.0)));
    let (left_id, right_id) = (left.id, right.id);
    let key = Node::group(d.alloc_id(), vec![Arc::new(left), Arc::new(right)]);
    let key_id = key.id;
    let m = add_turned_blend_key(&mut d, key);
    let blend = d.ancestry(key_id).unwrap()[1];
    // The right bar's lower right corner, and where the quarter turn draws it.
    let stored = Point::new(140.0, 110.0);
    let drawn = m * stored;
    assert!(drawn.distance(Point::new(90.0, 140.0)) < 1e-6, "{drawn:?}");
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    let gives = |t: &Targets, at: Point| {
        t.points.iter().any(|(p, _)| near(*p, at))
            || t.xs.iter().chain(&t.ys).any(|(_, p, _)| near(*p, at))
            || t.segments.iter().any(|(_, s)| near(s.start(), at) || near(s.end(), at))
    };
    let none = Selection::default();
    for (name, t) in [
        ("collect", Targets::collect(&d, &[], None)),
        ("drawing", Targets::for_drawing(&d, &[], None, None)),
        ("handle", Targets::for_handle(&d, plain)),
        ("anchor drag", Targets::for_anchor_drag(&d, &none)),
    ] {
        assert!(gives(&t, drawn), "{name}: the drawn corner");
        assert!(!gives(&t, stored), "{name}: the stored corner");
        let (q, _) = t.snap_point(drawn + Vec2::new(1.0, 1.5), 4.0);
        assert!(near(q, drawn), "{name}: {q:?}");
        assert!(t.points.iter().any(|(p, k)| *k == Kind::Center && near(*p, Point::new(100.0, 125.0))), "{name}: the drawn center");
    }
    let around = |p: Point| Rect::from_center_size(p, (8.0, 8.0));
    for root in [blend, key_id, right_id] {
        let t = Targets::near(&d, &[root], around(drawn), true, false, false);
        assert!(t.points.iter().any(|(p, _)| near(*p, drawn)), "{root:?}: the drawn corner");
        let sides: Vec<_> = t.segments.iter().flat_map(|(_, s)| [(s.start(), s.end()), (s.end(), s.start())]).collect();
        for to in [Point::new(110.0, 140.0), Point::new(90.0, 110.0)] {
            assert!(sides.iter().any(|(a, b)| near(*a, drawn) && near(*b, to)), "{root:?}: the drawn side to {to:?}");
        }
        assert!(!gives(&Targets::near(&d, &[root], around(stored), true, false, false), stored), "{root:?}");
    }
    let boxes = object_boxes(&d, &[left_id], false);
    let has = |r: Rect| boxes.iter().any(|b| near(b.origin(), r.origin()) && near(Point::new(b.x1, b.y1), Point::new(r.x1, r.y1)));
    assert!(has(Rect::new(90.0, 110.0, 110.0, 140.0)), "{boxes:?}");
    assert!(!has(Rect::new(110.0, 90.0, 140.0, 110.0)), "{boxes:?}");
}

/// A blend that holds none of the moved objects gives its spacing box with its keys where it draws
/// them, on its layer, in a group, and in a group whose guide object is left out.
#[test]
fn spacing_boxes_measure_a_turned_blend_key_where_it_is_drawn() {
    let (mut d, plain) = doc_with_rect();
    let key = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(60.0, 90.0, 140.0, 110.0)), Default::default());
    let key_id = key.id;
    add_turned_blend_key(&mut d, key);
    let blend = d.ancestry(key_id).unwrap()[1];
    // From the first key's left and top to the turned key's right and bottom. The key is stored out
    // to x 140 and down to y 110.
    let drawn = Rect::new(-210.0, -110.0, 110.0, 140.0);
    let check = |d: &Document, skip_guides: bool, at: &str| {
        let boxes = object_boxes(d, &[plain], skip_guides);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let same = |b: &Rect| near(b.x0, drawn.x0) && near(b.y0, drawn.y0) && near(b.x1, drawn.x1) && near(b.y1, drawn.y1);
        assert!(matches!(&boxes[..], [b] if same(b)), "{at}: {boxes:?}");
    };
    check(&d, false, "on the layer");
    let guide = add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)));
    let (guide, blend) = (d.remove(guide).unwrap(), d.remove(blend).unwrap());
    let (group, l) = (Node::group(d.alloc_id(), vec![guide, blend]), d.layers[0].id);
    d.insert(Some(l), 0, group).unwrap();
    check(&d, false, "in a group");
    check(&d, true, "in a group without its guide");
}

/// An edge in a clip group that is a turned blend key gives its angle where it is drawn, cut to the
/// mask as drawn.
#[test]
fn angle_guides_clip_edges_in_a_turned_blend_key_to_its_drawn_mask() {
    let mut d = Document::new(500.0, 500.0);
    let mask = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(80.0, 90.0, 120.0, 110.0)), Default::default());
    let mut edge = BezPath::new();
    edge.move_to((60.0, 95.0));
    edge.line_to((140.0, 105.0));
    let edge = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&edge), Default::default());
    let mut key = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(edge)]);
    if let NodeKind::Group { clip, .. } = &mut key.kind {
        *clip = true;
    }
    let m = add_turned_blend_key(&mut d, key);
    let (a, b) = (m * Point::new(80.0, 97.5), m * Point::new(120.0, 102.5));
    let (s, p) = (Selection::default(), paint());
    for t in [Targets::for_angle_guides(&cx(&d, &s, &p), &[]), Targets::for_drawing(&d, &[], None, None)] {
        let slanted: Vec<Line> =
            t.angle_segments.iter().map(|(l, _)| *l).filter(|l| (l.p1.x - l.p0.x).abs() > 1e-3 && (l.p1.y - l.p0.y).abs() > 1e-3).collect();
        assert!(matches!(slanted.as_slice(), [l] if l.p0.distance(a) < 1e-6 && l.p1.distance(b) < 1e-6), "{slanted:?}, want {a:?} {b:?}");
    }
}

/// A Shaper Group's original shapes, which are not shown, are no targets: not their
/// anchors, edges or segments, not their bounds as an object a moved face spaces itself evenly
/// with, and not the anchors a transform tool's reference point snaps to on the selected group.
/// Selected, or under the pointer in Construction mode, an original shape still gives its anchors.
#[test]
fn shaper_sources_are_no_targets() {
    let (d, g, sources, face) = doc_with_shaper_group();
    let b = d.node(sources).and_then(|n| n.children()).unwrap()[1].id;
    // The top right corner of the second source square, which no shown art has.
    let corner = Point::new(150.0, 300.0);
    let gives_corner = |t: &Targets| {
        t.points.iter().any(|(p, _)| *p == corner)
            || t.xs.iter().chain(&t.ys).any(|(_, p, _)| *p == corner)
            || t.segments.iter().any(|(_, s)| s.start() == corner || s.end() == corner)
    };
    assert!(!gives_corner(&Targets::collect(&d, &[], None)));
    assert!(!gives_corner(&Targets::for_drawing(&d, &[], None, None)));
    assert!(!gives_corner(&Targets::for_anchor_drag(&d, &Selection::default())));
    assert!(!gives_corner(&Targets::for_handle(&d, face)));
    assert!(!object_boxes(&d, &[face], false).contains(&Rect::new(0.0, 300.0, 150.0, 400.0)), "the source shapes' bounds");
    let near = Rect::new(146.0, 296.0, 154.0, 304.0);
    assert!(!gives_corner(&Targets::near(&d, &[g], near, true, false, false)));
    assert!(gives_corner(&Targets::near(&d, &[b], near, true, false, false)));
}

/// Art inside a hidden group or layer is no target, even while its own visibility is on: not
/// for drawing, the Knife's straight cut, a move or a transform tool's reference point on the
/// shown group around it.
#[test]
fn art_in_hidden_groups_and_layers_is_no_target() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), Appearance::default_art());
    let square_id = square.id;
    let mut inner = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    inner.visible = false;
    let outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    let g = outer.id;
    d.insert(Some(l), 1, outer).unwrap();
    let corner = Point::new(300.0, 300.0);
    let gives = |t: &Targets, at: Point| {
        t.points.iter().any(|(p, _)| *p == at)
            || t.xs.iter().chain(&t.ys).any(|(_, p, _)| *p == at)
            || t.segments.iter().any(|(_, s)| s.start() == at || s.end() == at)
    };
    assert!(!gives(&Targets::collect(&d, &[], None), corner));
    assert!(!gives(&Targets::for_drawing(&d, &[], None, None), corner));
    assert!(!gives(&Targets::for_drawing(&d, &[], None, None).anchors_and_paths(), corner));
    // From the shown group around it, and from the square itself, still selected.
    for root in [g, square_id] {
        assert!(!gives(&Targets::near(&d, &[root], Rect::new(296.0, 296.0, 304.0, 304.0), true, false, false), corner));
    }
    // The shown rectangle on the same layer still is one, until the layer is hidden.
    let shown = Point::new(100.0, 100.0);
    assert!(gives(&Targets::for_drawing(&d, &[], None, None).anchors_and_paths(), shown));
    d.node_mut(l).unwrap().visible = false;
    assert!(!gives(&Targets::collect(&d, &[], None), shown));
    assert!(!gives(&Targets::for_drawing(&d, &[], None, None).anchors_and_paths(), shown));
}

/// #2120: the dragged end of a straight segment at any angle lands on the segment's own
/// extension (Line Extension), past its other end or short of it, the guide drawn from that
/// end; with two anchors moving there is none to keep to.
#[test]
fn dragged_end_of_a_slanted_line_keeps_to_its_extension() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    // From (300, 400) up to (380, 340): along (4, -3), about 37° up.
    d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::line(Point::new(300.0, 400.0), Point::new(380.0, 340.0)), Appearance::default_art()))
        .unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.set([id]);
    s.anchors.insert(id, [(0, 1)].into_iter().collect());
    let t = Targets::for_anchor_drag(&d, &s).styled(&cx(&d, &s, &p));
    // 150 along it (2.5 off), and 50 along it (shorter).
    for (pointer, on) in [(Point::new(421.5, 312.0), Point::new(420.0, 310.0)), (Point::new(341.5, 372.0), Point::new(340.0, 370.0))] {
        let (q, ov) = t.snap_point(pointer, 4.0);
        assert!((q - on).hypot() < 1e-9, "{q:?}");
        assert_eq!(lines(&ov), vec![(Point::new(300.0, 400.0), q)]);
    }
    // Two anchors moving, the middle one staying put: no telling which one the pointer drags,
    // so neither keeps to the extension of its segment.
    let id = d.alloc_id();
    let bent =
        craft_geom::PathData::single(SubPath::polyline(&[Point::new(250.0, 450.0), Point::new(300.0, 400.0), Point::new(380.0, 340.0)], false));
    d.insert(Some(l), 1, Node::path(id, bent, Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    s.anchors.insert(id, [(0, 0), (0, 2)].into_iter().collect());
    let t = Targets::for_anchor_drag(&d, &s);
    assert_eq!(t.snap_point(Point::new(421.5, 312.0), 4.0), (Point::new(421.5, 312.0), vec![]));
}

/// A segment nearly level (0.3°) is still straightened by dragging its end into line with
/// the other one; along its own direction, farther from level, it keeps to its extension.
#[test]
fn a_nearly_level_segment_still_lines_up_with_its_other_end() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::line(Point::new(100.0, 300.0), Point::new(300.0, 301.0)), Appearance::default_art()))
        .unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.set([id]);
    s.anchors.insert(id, [(0, 1)].into_iter().collect());
    let t = Targets::for_anchor_drag(&d, &s).styled(&cx(&d, &s, &p));
    let (q, ov) = t.snap_point(Point::new(300.0, 300.0), 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(300.0, 300.0), vec!["align"]));
    let (q, ov) = t.snap_point(Point::new(400.0, 301.5), 4.0);
    assert!((q - Point::new(400.0, 301.5)).hypot() < 1e-9, "{q:?}");
    assert_eq!(lines(&ov), vec![(Point::new(100.0, 300.0), q)]);
}

fn labels(ov: &[Overlay]) -> Vec<&str> {
    ov.iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text.as_str()) } else { None }).collect()
}

fn lines(ov: &[Overlay]) -> Vec<(Point, Point)> {
    ov.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((*a, *b)) } else { None }).collect()
}

/// A point that lands on a center, the middle of a segment or a crossing shows its label and the two
/// alignment lines through it, across the art they belong to: a drawn point, also with Shift, a dragged
/// anchor and a transform tool's reference point.
#[test]
fn a_point_on_a_target_shows_the_alignment_lines_through_it() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let (x, y) = (|x, a, b| (Point::new(x, a), Point::new(x, b)), |y, a, b| (Point::new(a, y), Point::new(b, y)));
    for (what, t) in [
        ("a drawn point", Targets::for_drawing(&d, &[], None, None)),
        ("a dragged anchor", Targets::for_anchor_drag(&d, &s)),
        ("a reference point", Targets::for_reference_point(&c)),
    ] {
        let (q, ov) = t.snap_point(Point::new(151.0, 149.0), 4.0);
        assert_eq!((q, labels(&ov)), (Point::new(150.0, 150.0), vec!["center"]), "{what}");
        assert_eq!(lines(&ov), [x(150.0, 100.0, 200.0), y(150.0, 100.0, 200.0)], "{what}");
        let (q, ov) = t.snap_point(Point::new(151.0, 101.0), 4.0);
        assert_eq!((q, labels(&ov)), (Point::new(150.0, 100.0), vec!["midpoint"]), "{what}");
        assert_eq!(lines(&ov), [x(150.0, 100.0, 200.0), y(100.0, 100.0, 200.0)], "{what}");
    }
    let t = Targets::for_drawing(&d, &[], None, None);
    // Shift keeps the point to the diagonal that runs through the center.
    let shift = Leave::segment(&c, Point::new(50.0, 250.0), true);
    let (q, ov) = t.snap_from(Point::new(151.0, 149.0), Some(&shift), 4.0);
    assert!(q.distance(Point::new(150.0, 150.0)) < 1e-9, "{q:?}");
    assert_eq!((labels(&ov), lines(&ov).len()), (vec!["center"], 2), "{ov:?}");
    // The diagonal from (50, 200) meets the top side in its middle.
    let to_middle = Leave::segment(&c, Point::new(50.0, 200.0), true);
    let (q, ov) = t.snap_from(Point::new(151.0, 99.0), Some(&to_middle), 4.0);
    assert!(q.distance(Point::new(150.0, 100.0)) < 1e-9, "{q:?}");
    assert_eq!((labels(&ov), lines(&ov).len()), (vec!["midpoint"], 2), "{ov:?}");
    // On a level way 2 pt below the center, only the upright line goes through the point.
    let (q, ov) = t.snap_point_along(Point::new(147.0, 152.0), None, Vec2::new(1.0, 0.0), 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(150.0, 152.0), vec!["center"]));
    assert_eq!(lines(&ov), [x(150.0, 100.0, 200.0)]);
    // An upright path from y = 50 crosses the top side.
    let mut crossed = d.clone();
    let (l, id) = (crossed.layers[0].id, crossed.alloc_id());
    let path = craft_geom::shapes::line(Point::new(150.0, 50.0), Point::new(150.0, 130.0));
    crossed.insert(Some(l), 1, Node::path(id, path, Default::default())).unwrap();
    let t = Targets::for_drawing(&crossed, &[], None, None);
    let near = |a: (Point, Point), b: (Point, Point)| a.0.distance(b.0) < 1e-6 && a.1.distance(b.1) < 1e-6;
    for from in [None, Some(&to_middle)] {
        let (q, ov) = t.snap_from(Point::new(151.0, 99.0), from, 4.0);
        assert!(q.distance(Point::new(150.0, 100.0)) < 1e-9, "{q:?}");
        assert_eq!(labels(&ov), ["intersect"]);
        let ends = lines(&ov);
        assert!(matches!(ends[..], [a, b] if near(a, x(150.0, 50.0, 200.0)) && near(b, y(100.0, 100.0, 200.0))), "{ends:?}");
    }
}

/// The lines through the center of art that a clipping mask cuts run across the part that shows.
#[test]
fn the_lines_through_the_center_of_masked_art_stay_inside_the_mask() {
    let art = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(110.0, 120.0, 250.0, 180.0)), Default::default());
    let (d, _) = masked_doc(Rect::new(100.0, 100.0, 210.0, 220.0), art.kind);
    let (q, ov) = Targets::collect(&d, &[], None).snap_point(Point::new(181.0, 151.0), 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(180.0, 150.0), vec!["center"]));
    let ends = lines(&ov);
    let [upright, level] = ends[..] else { panic!("{ends:?}") };
    assert_eq!(upright, (Point::new(180.0, 120.0), Point::new(180.0, 180.0)));
    assert!((level.0.x - 110.0).abs() < 1e-6 && (level.1.x - 210.0).abs() < 1e-6, "{level:?}");
}

/// A drawn point (#506): on another object's anchors, in line with them too (not only with its
/// bounds), onto its paths; Shift slides it along its 45° step into line; near a construction
/// guide through the point it leaves from it lands on the guide, where a target's line crosses
/// it if one does nearby.
#[test]
fn drawn_points_land_on_anchors_paths_alignments_and_construction_guides() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let t = Targets::for_drawing(&d, &[], None, None).styled(&c);
    // The rect is 100..200: its corner, a point on its side, and in line with an anchor.
    let (q, ov) = t.snap_from(Point::new(202.0, 198.0), None, 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(200.0, 200.0), vec!["anchor"]));
    let (q, ov) = t.snap_from(Point::new(202.0, 160.0), None, 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(200.0, 160.0), vec!["path"]));
    let (q, ov) = t.snap_from(Point::new(330.0, 102.0), None, 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(330.0, 100.0), vec!["align"]));
    // Shift from (300, 300): the pointer at 2° keeps to 0°, then slides onto x = 200.
    let shift = Leave::segment(&c, Point::new(300.0, 300.0), true);
    let (q, ov) = t.snap_from(Point::new(203.0, 303.0), Some(&shift), 4.0);
    assert!((q - Point::new(200.0, 300.0)).hypot() < 1e-9, "{q:?}");
    assert_eq!(labels(&ov), ["align"]);
    assert_eq!(lines(&ov).len(), 1, "{ov:?}");
    // Nothing in reach: on its angle, as far as the pointer.
    let (q, ov) = t.snap_from(Point::new(300.0, 380.0), Some(&shift), 4.0);
    assert_eq!((q, ov.len()), (Point::new(300.0, 380.0), 0));
    // Construction guides through (300, 320): onto the 135° one…
    let from = Leave::segment(&c, Point::new(300.0, 320.0), false);
    let (q, ov) = t.snap_from(Point::new(352.0, 373.0), Some(&from), 4.0);
    assert!((q - Point::new(352.5, 372.5)).hypot() < 1e-9, "{q:?}");
    assert_eq!(lines(&ov), vec![(Point::new(300.0, 320.0), q)]);
    // …where x = 200 crosses it.
    let (q, ov) = t.snap_from(Point::new(203.0, 222.5), Some(&from), 4.0);
    assert!((q - Point::new(200.0, 220.0)).hypot() < 1e-9, "{q:?}");
    assert_eq!((lines(&ov).len(), labels(&ov)), (2, vec!["align"]));
    // Construction Guides off (or Smart Guides off): in line, not on a guide.
    let off = ToolContext { construction_angles: &[], ..cx(&d, &s, &p) };
    let (q, _) = t.snap_from(Point::new(352.0, 373.0), Some(&Leave::segment(&off, Point::new(300.0, 320.0), false)), 4.0);
    assert_eq!(q, Point::new(352.0, 373.0));
    // A box's corner keeps to a diagonal with Shift, the farther axis giving its size.
    let (q, _) = t.snap_from(Point::new(340.0, 310.0), Some(&Leave::diagonal(Point::new(300.0, 300.0), true)), 4.0);
    assert_eq!(q, Point::new(340.0, 340.0));
}

/// #1602: a drawn point lands where two paths cross, where a path crosses a ruler guide and
/// where two ruler guides cross, labelled "intersect"; an anchor nearby still wins.
#[test]
fn drawn_points_land_on_intersections() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    // A slanted line through the rect's top side (y = 100) at x = 150, and a circle across its
    // right side (x = 200).
    for path in [shapes::line(Point::new(145.0, 90.0), Point::new(165.0, 130.0)), shapes::ellipse(Rect::new(175.0, 130.0, 215.0, 170.0))] {
        let id = d.alloc_id();
        d.insert(Some(l), 1, Node::path(id, path, Appearance::default_art())).unwrap();
    }
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 400.0));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 300.0));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 150.0));
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { guides_pickable: true, ..cx(&d, &s, &p) };
    let t = Targets::for_drawing(&d, &[], None, None).styled(&c).with_rulers(&c);
    let (q, ov) = t.snap_from(Point::new(152.0, 101.5), None, 4.0);
    assert!((q - Point::new(150.0, 100.0)).hypot() < 1e-9, "{q:?}");
    assert_eq!(labels(&ov), ["intersect"]);
    // The circle (curves, centre (195, 150), radius 20) crosses the rect's right side.
    let (q, ov) = t.snap_from(Point::new(201.5, 131.5), None, 4.0);
    assert!((q - Point::new(200.0, 150.0 - 375f64.sqrt())).hypot() < 0.02, "{q:?}");
    assert_eq!(labels(&ov), ["intersect"]);
    // A ruler guide across a path, and two ruler guides.
    let (q, ov) = t.snap_from(Point::new(101.0, 151.0), None, 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(100.0, 150.0), vec!["intersect"]));
    let (q, ov) = t.snap_from(Point::new(402.0, 298.0), None, 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(400.0, 300.0), vec!["intersect"]));
    // An anchor in reach wins, and a path alone is still "path".
    assert_eq!(labels(&t.snap_from(Point::new(146.0, 91.0), None, 4.0).1), ["anchor"]);
    assert_eq!(labels(&t.snap_from(Point::new(170.0, 201.0), None, 4.0).1), ["path"]);
}

#[test]
fn perpendicular_snapping_rejects_a_curved_target() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(
        Some(layer),
        1,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::ellipse(Rect::new(450.0, 450.0, 550.0, 550.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let targets = Targets { tangent: false, perpendicular: true, ..Targets::for_drawing(&d, &[], None, None) };
    assert!(targets.touching(Point::new(400.0, 500.0), Point::new(450.0, 500.0), 4.0).is_none());
    assert!(targets.touching(Point::new(300.0, 160.0), Point::new(200.0, 160.0), 4.0).is_some());
}

/// A line drawn from an anchor lands square to a segment (the foot of its perpendicular) and
/// just grazing a curve, with a guide and a label; the options switch each off, and the
/// result is the same each time and survives non-finite input.
#[test]
fn drawn_lines_land_perpendicular_to_segments_and_tangent_to_curves() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 1, Node::path(id, shapes::ellipse(Rect::new(450.0, 450.0, 550.0, 550.0)), Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let snap = |c: &ToolContext, from: Point, to: Point| {
        let leave = Leave::segment(c, from, false);
        PointSnap::new(c, || Targets::for_drawing(&d, &[], None, None)).snap_from(c, to, Some(&leave))
    };
    // From (300, 160) the rect's right side (x = 200) is square at (200, 160).
    let (q, ov) = snap(&c, Point::new(300.0, 160.0), Point::new(202.0, 163.0));
    assert!((q - Point::new(200.0, 160.0)).hypot() < 1e-6, "{q:?}");
    assert_eq!(labels(&ov), ["perpendicular"]);
    assert_eq!(lines(&ov), vec![(Point::new(300.0, 160.0), q)]);
    assert!(ov.iter().any(|o| matches!(o, Overlay::Path { .. })), "the square corner mark: {ov:?}");
    assert_eq!(snap(&c, Point::new(300.0, 160.0), Point::new(202.0, 163.0)).0, q, "deterministic");
    // Off, the point only lands on the path, where the pointer is.
    let curved = Leave::segment(&c, Point::new(300.0, 160.0), false).without_contact();
    let (_, ov) = PointSnap::new(&c, || Targets::for_drawing(&d, &[], None, None)).snap_from(&c, Point::new(202.0, 163.0), Some(&curved));
    assert!(!labels(&ov).contains(&"perpendicular"));
    let off = ToolContext { snap_perpendicular: false, ..cx(&d, &s, &p) };
    let (q, ov) = snap(&off, Point::new(300.0, 160.0), Point::new(202.0, 163.0));
    assert_eq!((q, labels(&ov)), (Point::new(200.0, 163.0), vec!["path"]));
    // The circle (centre (500, 500), radius 50) seen from (400, 500): the tangent points are 60°
    // round from the way back, at (475, 456.7) and (475, 543.3).
    let (q, ov) = snap(&c, Point::new(400.0, 500.0), Point::new(477.0, 459.0));
    assert_eq!(labels(&ov), ["tangent"]);
    assert!((q - Point::new(475.0, 500.0 - 1875f64.sqrt())).hypot() < 0.1, "{q:?}");
    assert!(((q - Point::new(400.0, 500.0)).dot(q - Point::new(500.0, 500.0))).abs() < 20.0, "{q:?}");
    let none = ToolContext { snap_tangent: false, ..cx(&d, &s, &p) };
    assert!(!labels(&snap(&none, Point::new(400.0, 500.0), Point::new(477.0, 459.0)).1).contains(&"tangent"));
    // Out of reach, or with nothing finite to go on: left alone, no panic.
    assert_eq!(snap(&c, Point::new(300.0, 160.0), Point::new(250.0, 175.0)).0, Point::new(250.0, 175.0));
    let t = Targets::for_drawing(&d, &[], None, None);
    let t = Targets { tangent: true, perpendicular: true, ..t };
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(t.touching(Point::new(bad, 1.0), Point::new(200.0, 160.0), 4.0).is_none());
        assert!(t.touching(Point::new(300.0, 160.0), Point::new(bad, 1.0), 4.0).is_none());
        assert!(t.touching(Point::new(300.0, 160.0), Point::new(200.0, 160.0), bad).is_none());
    }
}

/// A touch point that falls exactly on one of the samples `touch_params` takes (t = k / 24) is
/// found, once: the foot of the perpendicular from above a segment's middle, and the tangent
/// point of a line drawn from a free point to a circle (#7846). A line to an oval lands tangent
/// between samples, as before.
#[test]
fn touch_points_exactly_on_a_sample_are_found() {
    use super::snap::touch_params;
    use craft_geom::kurbo::{CubicBez, Line, ParamCurve};
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Node};
    // (50, 40) above the segment (0, 0) to (100, 0): the foot is (50, 0), at t = 0.5 = 12 / 24.
    let flat = PathSeg::Line(Line::new((0.0, 0.0), (100.0, 0.0)));
    assert_eq!(touch_params(&flat, Point::new(50.0, 40.0), true), [0.5]);
    assert_eq!(touch_params(&flat, Point::new(30.0, 40.0), true).len(), 1, "between samples, as before");
    assert!(touch_params(&flat, Point::new(0.0, 40.0), true).is_empty(), "the ends stay out");
    assert!(touch_params(&flat, Point::new(100.0, 40.0), true).is_empty(), "the ends stay out");
    // From a point on the segment itself there is no line to be square.
    assert!(touch_params(&flat, Point::new(50.0, 0.0), true).is_empty());
    // A straight cubic seen from its own line runs along that line everywhere: no touch point.
    let straight = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (30.0, 0.0), (70.0, 0.0), (100.0, 0.0)));
    assert!(touch_params(&straight, Point::new(-50.0, 0.0), false).is_empty());
    // y = 400 (t - 0.5)^3 has its inflection at t = 0.5, and the tangent there (the x axis)
    // touches zero without a change of sign; seen from (-100, 0) it is still found.
    let wave = PathSeg::Cubic(CubicBez::new((0.0, -50.0), (100.0 / 3.0, 50.0), (200.0 / 3.0, -50.0), (100.0, 50.0)));
    assert_eq!(touch_params(&wave, Point::new(-100.0, 0.0), false), [0.5]);
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let circle = shapes::ellipse(Rect::new(450.0, 450.0, 550.0, 550.0));
    // The middle of the lower right quarter, and a point on the circle's tangent there.
    let quarter = PathSeg::Cubic(circle.subpaths[0].segment(2));
    let mid = quarter.eval(0.5);
    let from = mid + Vec2::new(-64.0, 64.0);
    assert!(((mid - Point::new(500.0, 500.0)).hypot() - 50.0).abs() < 0.1, "{mid:?}");
    assert_eq!(touch_params(&quarter, from, false), [0.5]);
    d.insert(Some(l), 1, Node::path(id, circle, Appearance::default_art())).unwrap();
    // An oval (centre (500, 300), 100 by 50) seen from (300, 300): the tangent points are at
    // x = 450, y = 300 -/+ 25 * sqrt(3), between samples.
    let oval = d.alloc_id();
    d.insert(Some(l), 2, Node::path(oval, shapes::ellipse(Rect::new(400.0, 250.0, 600.0, 350.0)), Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let leave = Leave::segment(&c, from, false);
    let (q, ov) = PointSnap::new(&c, || Targets::for_drawing(&d, &[], None, None)).snap_from(&c, mid + Vec2::new(1.5, 1.0), Some(&leave));
    assert_eq!(labels(&ov), ["tangent"]);
    assert!((q - mid).hypot() < 1e-9, "{q:?} {mid:?}");
    assert_eq!(lines(&ov), vec![(from, q)]);
    let start = Point::new(300.0, 300.0);
    let leave = Leave::segment(&c, start, false);
    let (q, ov) = PointSnap::new(&c, || Targets::for_drawing(&d, &[], None, None)).snap_from(&c, Point::new(452.0, 259.0), Some(&leave));
    assert_eq!(labels(&ov), ["tangent"]);
    assert!((q - Point::new(450.0, 300.0 - 25.0 * 3f64.sqrt())).hypot() < 0.2, "{q:?}");
}

/// A box dragged from a corner (Rectangle, Ellipse, ...) never snaps square to a segment, and
/// a busy spot does not hide the contact: every segment in reach is tried.
#[test]
fn contact_snaps_only_for_segments_and_in_busy_spots() {
    use craft_geom::kurbo::Line;
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let snap = |t: &Targets, leave: &Leave| t.snap_from(Point::new(202.0, 163.0), Some(leave), 4.0);
    let t = Targets { tangent: true, perpendicular: true, ..Targets::for_drawing(&d, &[], None, None) };
    let (_, ov) = snap(&t, &Leave::segment(&c, Point::new(300.0, 160.0), false));
    assert_eq!(labels(&ov), ["perpendicular"]);
    let (_, ov) = snap(&t, &Leave::diagonal(Point::new(300.0, 160.0), false));
    assert!(!labels(&ov).contains(&"perpendicular"), "{ov:?}");
    // 70 short segments near the pointer, none square to the leave point, then the rect's side.
    let mut busy = t;
    let mut segments: Vec<(Rect, PathSeg)> = (0..70)
        .map(|i| {
            let y = 160.0 + f64::from(i) * 0.01;
            (Rect::new(199.0, y, 205.0, y + 0.001), PathSeg::Line(Line::new((199.0, y), (205.0, y + 0.001))))
        })
        .collect();
    segments.extend(busy.segments.iter().cloned());
    busy.segments = segments;
    let (_, ov) = snap(&busy, &Leave::segment(&c, Point::new(300.0, 160.0), false));
    assert_eq!(labels(&ov), ["perpendicular"]);
}

/// The angle sets of Preferences › Smart Guides › Construction Guides.
#[test]
fn construction_angle_sets() {
    assert_eq!(construction_angles(DEFAULT_CONSTRUCTION_ANGLES), [0.0, 45.0, 90.0, 135.0]);
    assert_eq!(construction_angles("90° Angles"), [0.0, 90.0]);
    assert_eq!(construction_angles("30° Angles"), [30.0, 60.0, 120.0, 150.0]);
    assert_eq!(construction_angles("90° & 45° & 30° Angles").len(), 8);
    assert_eq!(construction_angles("nonsense"), construction_angles(DEFAULT_CONSTRUCTION_ANGLES));
}

/// The sorted targets find by bisection just what a scan of all of them finds, whatever
/// gathered them.
#[test]
fn bisection_finds_what_a_scan_finds() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    for i in 0..60 {
        let (x, y) = ((i * 37 % 450) as f64, (i * 53 % 430) as f64);
        let tri =
            craft_geom::PathData::single(SubPath::polyline(&[Point::new(x, y), Point::new(x + 13.0, y + 3.0), Point::new(x + 5.0, y + 17.0)], true));
        let n = d.alloc_id();
        d.insert(Some(l), 1, Node::path(n, tri, Appearance::default_art())).unwrap();
    }
    let mut s = Selection::default();
    s.set([id]);
    s.anchors.insert(id, [(0, 1)].into_iter().collect());
    for t in [Targets::collect(&d, &[], None), Targets::for_drawing(&d, &[id], None, None), Targets::for_anchor_drag(&d, &s)] {
        for q in (0..40).flat_map(|i| (0..40).map(move |j| Point::new(i as f64 * 12.7, j as f64 * 11.3))) {
            let scan = t.points.iter().copied().filter(|(a, _)| a.distance(q) <= 6.0).min_by(|a, b| a.0.distance(q).total_cmp(&b.0.distance(q)));
            assert_eq!(t.nearest_point(q, 6.0).map(|h| h.0.distance(q)), scan.map(|h| h.0.distance(q)), "{q:?}");
            for (lines, v) in [(&t.xs, q.x), (&t.ys, q.y)] {
                let mut near: Vec<f64> = lines_near(lines, v, 6.0).iter().map(|l| l.0).collect();
                let mut all: Vec<f64> = lines.iter().map(|l| l.0).filter(|w| (w - v).abs() <= 6.0).collect();
                near.sort_by(f64::total_cmp);
                all.sort_by(f64::total_cmp);
                assert_eq!(near, all);
            }
        }
    }
}

/// #812: with Smart Guides on, ruler guides pull a drawn point too (Snap to Point), horizontal
/// and vertical alike, also while it slides along a construction guide or Shift's angle.
#[test]
fn drawn_points_snap_to_ruler_guides_with_smart_guides_on() {
    let (mut d, _) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 313.0));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 331.0));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut snap = DrawSnap::default();
    assert_eq!(snap.press(&c, Point::new(260.0, 315.0), &[], None), Point::new(260.0, 313.0), "the horizontal guide");
    assert_eq!(snap.press(&c, Point::new(329.0, 260.0), &[], None), Point::new(331.0, 260.0), "the vertical guide");
    // On the 45° construction guide from (210, 210), where the horizontal guide crosses it.
    let from = Leave::segment(&c, Point::new(210.0, 210.0), false);
    let q = snap.press(&c, Point::new(312.0, 311.0), &[], Some(&from));
    assert!((q - Point::new(313.0, 313.0)).hypot() < 1e-9, "{q:?}");
    // Lock Guides leaves them pulling, and hiding the guides does not.
    let locked = ToolContext { guides_pickable: false, ..c };
    assert_eq!(snap.press(&locked, Point::new(260.0, 315.0), &[], None), Point::new(260.0, 313.0), "locked");
    assert_eq!(snap.press(&guides_hidden(&c), Point::new(260.0, 315.0), &[], None), Point::new(260.0, 315.0), "hidden");
    // Snap to Point off: Smart Guides alone don't use the ruler guides.
    let off = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
    assert_eq!(snap.press(&off, Point::new(260.0, 315.0), &[], None), Point::new(260.0, 315.0));
}

#[test]
fn shift_snap_at_an_angled_ruler_crossing_shows_the_winning_line() {
    let (mut d, _) = doc_with_rect();
    let crossing = Point::new(400.0, 300.0);
    for angle in [45.0, -45.0] {
        let mut guide = vectorcraft_doc::Guide { angle, ..vectorcraft_doc::Guide::new(false, 0.0) };
        guide.pos = guide.normal().dot(crossing.to_vec2());
        d.add_ruler_guide(&guide);
    }
    let (s, p) = (Selection::default(), paint());
    // Shift follows the -45 degree guide. The 45 degree guide starts the overlay at (350, 350).
    let start = Point::new(340.0, 240.0);
    let line_start = Point::new(350.0, 350.0);
    for (alignment_guides, anchor_path_labels) in [(true, false), (true, true), (false, true), (false, false)] {
        let c = ToolContext { alignment_guides, anchor_path_labels, ..cx(&d, &s, &p) };
        let t = Targets::for_drawing(&d, &[], None, None).styled(&c).with_rulers(&c);
        let shift = Leave::segment(&c, start, true);
        let (q, ov) = t.snap_from(Point::new(398.0, 298.0), Some(&shift), 4.0);
        assert!(q.distance(crossing) < 1e-9, "{q:?}");
        let expected_labels: &[&str] = if anchor_path_labels { &["intersect"] } else { &[] };
        assert_eq!(labels(&ov).as_slice(), expected_labels);
        let ends = lines(&ov);
        if alignment_guides {
            assert!(matches!(ends[..], [(a, b)] if a.distance(line_start) < 1e-9 && b.distance(q) < 1e-9), "{ends:?}");
        } else {
            assert!(ends.is_empty(), "{ends:?}");
        }
    }
}

#[test]
fn shift_snap_beside_a_ruler_guide_end_is_labeled_align() {
    let (mut d, _) = doc_with_rect();
    let board = &d.artboards[0];
    let y = board.rect.center().y;
    let x = board.rect.x1 + 0.5;
    let level = vectorcraft_doc::Guide { artboard: Some(board.id), ..vectorcraft_doc::Guide::new(false, y) };
    d.add_ruler_guide(&level);
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, x));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let t = Targets::default().styled(&c).with_rulers(&c);
    let shift = Leave::segment(&c, Point::new(x - 60.0, y), true);
    let (q, ov) = t.snap_from(Point::new(x - 2.0, y), Some(&shift), 4.0);
    assert_eq!(q, Point::new(x, y));
    assert_eq!(labels(&ov), ["align"]);
}

/// `doc_with_rect` (a rectangle at 100–200) with a second one whose edges lie between pixels.
fn doc_with_fractional_rect() -> vectorcraft_doc::Document {
    let (mut d, _) = doc_with_rect();
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let r = craft_geom::shapes::rectangle(Rect::new(300.4, 300.4, 340.4, 340.4));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art())).unwrap();
    d
}

/// With Snap to Pixel on, a drawn point goes to the nearest whole pixel, and Smart Guides show what
/// it lines up with there: nothing for art between pixels, and nothing with Smart Guides or their
/// display options off.
#[test]
fn a_point_on_a_whole_pixel_shows_the_guides_of_what_it_lines_up_with() {
    let d = doc_with_fractional_rect();
    let (s, p) = (Selection::default(), paint());
    let on = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let snap = |c: &ToolContext, x: f64, y: f64| PointSnap::new(c, || Targets::for_drawing(&d, &[], None, None)).snap(c, Point::new(x, y));
    let (q, ov) = snap(&on, 330.2, 100.3);
    assert_eq!((q, labels(&ov)), (Point::new(330.0, 100.0), vec!["align"]), "in line with the top edge");
    let guides = lines(&ov);
    assert!(!guides.is_empty(), "{ov:?}");
    for (a, b) in guides {
        assert_eq!((a.y, b.y), (100.0, 100.0), "{ov:?}");
    }
    let (q, ov) = snap(&on, 99.8, 200.3);
    assert_eq!((q, labels(&ov)), (Point::new(100.0, 200.0), vec!["anchor"]));
    let (q, ov) = snap(&on, 103.0, 197.0);
    assert_eq!((q, ov), (Point::new(103.0, 197.0), vec![]), "a target 3 pt away does not pull or show");
    let (q, ov) = snap(&on, 360.2, 300.3);
    assert_eq!((q, ov), (Point::new(360.0, 300.0), vec![]), "the edge at 300.4 is between pixels");
    // A line from (300, 160) that meets the right side square, with a corner mark of the usual size.
    let leave = Leave::segment(&on, Point::new(300.0, 160.0), false);
    let (q, ov) = PointSnap::new(&on, || Targets::for_drawing(&d, &[], None, None)).snap_from(&on, Point::new(200.2, 160.1), Some(&leave));
    assert_eq!((q, labels(&ov)), (Point::new(200.0, 160.0), vec!["perpendicular"]));
    let mark = ov.iter().find_map(|o| if let Overlay::Path { path, .. } = o { Some(path.bounding_box()) } else { None });
    assert!(mark.is_some_and(|b| b.width() > 1.0 && b.height() > 1.0), "{ov:?}");
    let off = ToolContext { smart_guides: false, ..on };
    assert_eq!(snap(&off, 330.2, 100.3), (Point::new(330.0, 100.0), vec![]));
    let hidden = ToolContext { alignment_guides: false, anchor_path_labels: false, ..on };
    assert_eq!(snap(&hidden, 330.2, 100.3), (Point::new(330.0, 100.0), vec![]));
}

/// With Snap to Pixel on, a resized side goes to a whole pixel, and Smart Guides show the edge it
/// lines up with there, but not one between pixels.
#[test]
fn a_side_on_a_whole_pixel_shows_the_guide_of_the_edge_it_lines_up_with() {
    use crate::bbox::scale_for_drag;
    let d = doc_with_fractional_rect();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let resize = |c: &ToolContext, r: Rect, x: f64| {
        let a = scale_for_drag(r, Handle::Right, Point::new(x, r.center().y), false, false);
        let snap = PointSnap::scaling(c, || Targets::collect(&d, &[], None));
        let (a, ov) = snap.snap_scale(c, &OrientedBox::aligned(r), Handle::Right, a, false, false);
        (a.transform_rect_bbox(r).x1, ov)
    };
    let (x, ov) = resize(&c, Rect::new(20.0, 210.0, 60.0, 230.0), 99.7);
    assert!((x - 100.0).abs() < 1e-9, "{x}");
    let guides = lines(&ov);
    assert!(!guides.is_empty(), "{ov:?}");
    for (a, b) in guides {
        assert!((a.x - 100.0).abs() < 1e-9 && (b.x - 100.0).abs() < 1e-9, "{ov:?}");
    }
    let (x, ov) = resize(&c, Rect::new(210.0, 210.0, 230.0, 230.0), 300.3);
    assert!((x - 300.0).abs() < 1e-9, "{x}");
    assert_eq!(ov, vec![], "the edge at 300.4 is between pixels");
    let off = ToolContext { smart_guides: false, ..c };
    let (x, ov) = resize(&off, Rect::new(20.0, 210.0, 60.0, 230.0), 99.7);
    assert!((x - 100.0).abs() < 1e-9, "{x}");
    assert_eq!(ov, vec![]);
}

/// A drawing tool's snapper reuses its targets while hovering and pressing over the same document
/// state, and gathers them again when it changes.
#[test]
fn draw_snap_gathers_once_per_document_state() {
    let (d, _) = doc_with_rect();
    let empty = vectorcraft_doc::Document::new(500.0, 500.0);
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(202.0, 198.0);
    let mut snap = DrawSnap::default();
    let c = ToolContext { revision: (1, 1), ..cx(&d, &s, &p) };
    assert_eq!(snap.hover(&c, at, &[], None), Point::new(200.0, 200.0));
    assert_eq!(labels(snap.guides()), ["anchor"]);
    // The same revision: the targets are the ones gathered (the document isn't read again), for
    // a hover and for the press after it.
    let c = ToolContext { revision: (1, 1), ..cx(&empty, &s, &p) };
    assert_eq!(snap.hover(&c, at, &[], None), Point::new(200.0, 200.0));
    assert_eq!(snap.press(&c, at, &[], None), Point::new(200.0, 200.0));
    // A new revision reads it, for a hover and for a press.
    let c = ToolContext { revision: (1, 2), ..cx(&empty, &s, &p) };
    assert_eq!(snap.hover(&c, at, &[], None), at);
    assert!(snap.guides().is_empty());
    let c = ToolContext { revision: (1, 3), ..cx(&d, &s, &p) };
    assert_eq!(snap.press(&c, at, &[], None), Point::new(200.0, 200.0));
    // The drag keeps what the press gathered, though the document now shows its preview.
    let c = ToolContext { revision: (1, 4), ..cx(&empty, &s, &p) };
    assert_eq!(snap.drag(&c, at, None), Point::new(200.0, 200.0));
    snap.clear();
    assert!(snap.guides().is_empty());
    // Snap to Grid wins over Smart Guides, Shift still keeping the angle.
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let from = Leave::segment(&c, Point::ZERO, true);
    let q = snap.press(&c, Point::new(31.0, 2.0), &[], Some(&from));
    assert!((q.y - 0.0).abs() < 1e-9, "{q:?}");
}

#[test]
fn grid_feedback_marks_reached_axes_and_the_alignment_switch_only_hides_the_marks() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&d, &s, &p) };
    let point = Point::new(39.0, 57.0);
    let (snapped, marks) = snap_draw(&c, point, &[]);
    assert_eq!(snapped, Point::new(40.0, 60.0));
    assert_eq!(marks.len(), 2);
    assert!(matches!(&marks[0], Overlay::GridSnapGuide { a, b, .. } if a.x == 40.0 && b.x == 40.0));
    assert!(matches!(&marks[1], Overlay::GridSnapGuide { a, b, .. } if a.y == 60.0 && b.y == 60.0));
    let one_axis = snap::grid_snap_guides(&c, [Point::new(40.0, 61.0)]);
    assert!(matches!(one_axis.as_slice(), [Overlay::GridSnapGuide { a, b, .. }] if a.x == 40.0 && b.x == 40.0));
    let off = ToolContext { alignment_guides: false, ..c };
    assert_eq!(snap_draw(&off, point, &[]), (snapped, vec![]));

    let near = ToolContext { force_snap_to_grid: false, ..c };
    let (snapped, marks) = snap_draw(&near, Point::new(39.0, 52.0), &[]);
    assert_eq!(snapped, Point::new(40.0, 52.0));
    assert!(matches!(marks.as_slice(), [Overlay::GridSnapGuide { a, b, .. }] if a.x == 40.0 && b.x == 40.0));
}

#[test]
fn a_long_grid_snapped_edge_marks_the_visible_area_near_the_drag() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&d, &s, &p) };
    let marks = grid_move_guides(&c, Rect::new(40.0, -5000.0, 241.0, 5001.0), Point::new(82.0, 403.0));
    assert!(
        marks.iter().any(|mark| { matches!(mark, Overlay::GridSnapGuide { a, b, .. } if a.x == 40.0 && b.x == 40.0 && a.y < 403.0 && b.y > 403.0) })
    );
}

#[test]
fn a_vertical_path_resize_marks_the_horizontal_gridline_only() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&doc, &selection, &paint) };
    let bounds = OrientedBox { rect: Rect::new(41.0, 0.0, 41.0, 15.0), angle: 0.0 };
    let scale = Affine::scale_non_uniform(1.0, 1.25);
    let (snapped, marks) = PointSnap::scaling(&c, Targets::default).snap_scale(&c, &bounds, Handle::Bottom, scale, false, false);
    assert!(((snapped * Handle::Bottom.pos(bounds.rect)).y - 20.0).abs() < 1e-8);
    assert!(matches!(marks.as_slice(), [Overlay::GridSnapGuide { a, b, .. }] if a.y == 20.0 && b.y == 20.0 && a.x < b.x));

    let near = ToolContext { force_snap_to_grid: false, ..c };
    let between = Affine::scale_non_uniform(1.0, 2.0);
    assert_eq!(
        PointSnap::scaling(&near, Targets::default).snap_scale(&near, &bounds, Handle::Bottom, between, false, false),
        (between, vec![]),
        "an edge outside the snap tolerance stays between gridlines without a mark"
    );
}

#[test]
fn a_proportional_resize_marks_both_moving_axes_at_a_grid_intersection() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&doc, &selection, &paint) };
    let snap = PointSnap::scaling(&c, Targets::default);
    for height in [20.0, 18.0] {
        let bounds = OrientedBox { rect: Rect::new(0.0, 0.0, 20.0, height), angle: 0.0 };
        let (scale, marks) = snap.snap_scale(&c, &bounds, Handle::BottomRight, Affine::scale(1.97), true, false);
        let corner = scale * Handle::BottomRight.pos(bounds.rect);
        assert!((corner.x - 40.0).abs() < 1e-8 && (corner.y - 2.0 * height).abs() < 1e-8, "{corner:?}");
        assert!(marks.iter().any(|m| matches!(m, Overlay::GridSnapGuide { a, b, .. } if a.x == 40.0 && b.x == 40.0)));
        assert_eq!(
            marks.iter().any(|m| matches!(m, Overlay::GridSnapGuide { a, b, .. } if a.y == 40.0 && b.y == 40.0)),
            height == 20.0,
            "only a corner that lands at the intersection marks both axes"
        );
    }
}

#[test]
fn the_grid_mark_prefers_the_visible_edge_when_both_edges_align() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (selection, paint) = (Selection::default(), paint());
    let screen = ScreenFrame {
        origin: Point::new(95.0, 200.0),
        right: Vec2::new(1.0, 0.0),
        down: Vec2::new(0.0, 1.0),
        size: (200.0, 250.0),
        bars: (0.0, 0.0),
    };
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, screen: Some(screen), ..cx(&doc, &selection, &paint) };
    let marks = grid_move_guides(&c, Rect::new(40.0, 201.0, 240.0, 401.0), Point::new(150.0, 350.0));
    assert!(matches!(marks.as_slice(), [Overlay::GridSnapGuide { a, b, .. }] if a.x == 240.0 && b.x == 240.0));
}

#[test]
fn proximity_grid_snapping_keeps_a_constant_screen_distance_as_the_view_zooms() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let normal = ToolContext { snap_to_grid: true, force_snap_to_grid: false, zoom: 1.0, ..cx(&d, &s, &p) };
    let point = Point::new(101.5, 109.0);
    let mut snap = DrawSnap::default();
    assert_eq!(snap.hover(&normal, point, &[], None), Point::new(100.0, 109.0), "only the near axis is pulled");
    let zoomed = ToolContext { zoom: 2.0, ..normal };
    assert_eq!(snap.hover(&zoomed, point, &[], None), point, "the same point is outside the on-screen tolerance after zooming in");
}

#[test]
fn changing_grid_force_invalidates_a_stationary_hover() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let forced = ToolContext { snap_to_grid: true, force_snap_to_grid: true, ..cx(&d, &s, &p) };
    let near = ToolContext { snap_to_grid: true, force_snap_to_grid: false, ..cx(&d, &s, &p) };
    let pointer = Point::new(108.0, 108.0);
    let mut snap = DrawSnap::default();
    assert_eq!(snap.hover(&forced, pointer, &[], None), Point::new(100.0, 100.0));
    assert!(!snap.is_current(&near, &[]), "the cached hover must be refreshed without pointer movement");
    assert!(super::SnapSettings::of(&forced) != super::SnapSettings::of(&near));
    assert_eq!(snap.hover(&near, pointer, &[], None), pointer);
}

#[test]
fn nearby_snap_targets_can_take_precedence_over_grid() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 30.0, subdivisions: 1 };
    let (selection, paint) = (Selection::default(), paint());
    let grid = ToolContext { snap_to_grid: true, smart_guides: false, ..cx(&doc, &selection, &paint) };
    let preferred = ToolContext { prefer_snap_targets_over_grid: true, ..grid };
    let guides = ToolContext { smart_guides: true, ..preferred };
    let near_anchor = Point::new(201.0, 199.0);
    let at_anchor = Point::new(200.0, 200.0);
    let mut snap = DrawSnap::default();
    assert_eq!(snap.hover(&grid, near_anchor, &[], None), Point::new(210.0, 210.0));
    assert!(!snap.is_current(&preferred, &[]), "the preference invalidates cached targets");
    assert_eq!(snap.hover(&preferred, near_anchor, &[], None), at_anchor);
    assert_eq!(snap.hover(&guides, near_anchor, &[], None), at_anchor);
    assert_eq!(snap.hover(&preferred, Point::new(222.0, 222.0), &[], None), Point::new(210.0, 210.0));
}

/// A document holding point type `text` at (100, 300), 60 pt, turned `angle` radians about
/// where it starts, and the type.
fn glyph_doc(text: &str, angle: f64) -> (vectorcraft_doc::Document, vectorcraft_doc::TextObject) {
    glyph_doc_with(text, angle, vectorcraft_doc::CharStyle { size: 60.0, ..Default::default() })
}

/// [`glyph_doc`] with the type in `style`.
fn glyph_doc_with(text: &str, angle: f64, style: vectorcraft_doc::CharStyle) -> (vectorcraft_doc::Document, vectorcraft_doc::TextObject) {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let at = Point::new(100.0, 300.0);
    let mut t = vectorcraft_doc::TextObject::point(at, text, style);
    t.xf = Affine::rotate_about(angle, at) * t.xf;
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t.clone())))).unwrap();
    (d, t)
}

/// Snap to Glyph: a Pen click near an anchor point of a glyph's outline lands on it, and not with
/// Snap to Glyph off.
#[test]
fn pen_click_near_a_glyph_anchor_lands_on_it() {
    use crate::{Action, PointerEvent, PointerKind, Tool};
    let (d, t) = glyph_doc("H", 0.0);
    let lay = layout_text(FontDb::global(), &t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    // An anchor inside the glyph's bounds (a corner where the crossbar meets a stem), which no
    // glyph bounds line passes through.
    let bb = g.outline.bounding_box();
    let inside = |p: Point| p.x > bb.x0 + 1.0 && p.x < bb.x1 - 1.0 && p.y > bb.y0 + 1.0 && p.y < bb.y1 - 1.0;
    let anchor = t.xf * g.outline.segments().map(|s| s.start()).find(|p| inside(*p)).expect("an anchor inside the glyph");
    let (s, p) = (Selection::default(), paint());
    let click = anchor + Vec2::new(1.5, -1.0);
    let first_anchor = |glyphs: bool, anchors: bool| {
        let c = ToolContext { snap_to_glyph: glyphs, glyph_snap: GlyphSnap { anchors, ..GlyphSnap::default() }, ..cx(&d, &s, &p) };
        let mut pen = crate::pen::PenTool::default();
        let acts = pen.pointer(&c, &PointerEvent::new(PointerKind::Down, click.x, click.y));
        let Some(Action::Preview(_, v)) = acts.get(1) else { panic!("{acts:?}") };
        Point::new(v["anchors"][0]["x"].as_f64().unwrap(), v["anchors"][0]["y"].as_f64().unwrap())
    };
    assert!(first_anchor(true, true).distance(anchor) < 1e-9, "{:?} vs {anchor:?}", first_anchor(true, true));
    assert!(first_anchor(false, true).distance(anchor) > 1e-3);
    // Object Highlighting names the type the anchor belongs to.
    let c = ToolContext { snap_to_glyph: true, ..cx(&d, &s, &p) };
    let mut snap = DrawSnap::default();
    snap.hover(&c, click, &[], None);
    assert_eq!(snap.hover_object(&c, click).map(|h| h.id), Some(d.layers[0].children().unwrap()[0].id));
    // The Character panel's Snap to Glyph › Anchor Point off: no glyph anchors (#4232).
    assert!(first_anchor(true, false).distance(anchor) > 1e-3);
    // Snap to Glyph works with Smart Guides on: Snap to Point alone does not land on glyph anchors.
    let c = ToolContext { snap_to_glyph: true, smart_guides: false, snap_to_point: true, ..cx(&d, &s, &p) };
    let mut pen = crate::pen::PenTool::default();
    let acts = pen.pointer(&c, &PointerEvent::new(PointerKind::Down, click.x, click.y));
    let Some(Action::Preview(_, v)) = acts.get(1) else { panic!("{acts:?}") };
    let q = Point::new(v["anchors"][0]["x"].as_f64().unwrap(), v["anchors"][0]["y"].as_f64().unwrap());
    assert!(q.distance(anchor) > 1e-3, "{q:?} landed on the glyph anchor with Smart Guides off");
}

/// Snap to Glyph: the Parametric Shape tool's center (a drag and a double-click) and the point
/// dragged out from it, and the Slice tool's corners, land on a glyph's anchor point as a Pen
/// click does, with the guides shown while hovering, and not with Snap to Glyph off.
#[test]
fn parametric_shape_and_slice_points_land_on_a_glyph_anchor() {
    use crate::addons::parametric_shape::ParametricShapeTool;
    use crate::slice::SliceTool;
    use crate::{Action, PointerEvent, PointerKind, Tool};
    let (d, t) = glyph_doc("H", 0.0);
    let lay = layout_text(FontDb::global(), &t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    // An anchor inside the glyph's bounds, which no glyph bounds line passes through.
    let bb = g.outline.bounding_box();
    let inside = |p: Point| p.x > bb.x0 + 1.0 && p.x < bb.x1 - 1.0 && p.y > bb.y0 + 1.0 && p.y < bb.y1 - 1.0;
    let anchor = t.xf * g.outline.segments().map(|s| s.start()).find(|p| inside(*p)).expect("an anchor inside the glyph");
    let (s, p) = (Selection::default(), paint());
    let click = anchor + Vec2::new(1.5, -1.0);
    let ev = |kind, q: Point| PointerEvent::new(kind, q.x, q.y);
    let center = |v: &serde_json::Value| Point::new(v["center"][0].as_f64().unwrap(), v["center"][1].as_f64().unwrap());
    // A press away from the type, for drags that end at the click.
    let away = anchor + Vec2::new(-83.3, -61.7);
    for glyphs in [true, false] {
        let c = ToolContext { snap_to_glyph: glyphs, ..cx(&d, &s, &p) };
        let lands = |q: Point| q.distance(anchor) < 1e-9;
        // A Parametric Shape drawn out from the click.
        let mut tool = ParametricShapeTool::default();
        tool.pointer(&c, &ev(PointerKind::Down, click));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, click + Vec2::new(80.0, 60.0)));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(lands(center(v)), glyphs, "drag, Snap to Glyph {glyphs}: {:?} vs {anchor:?}", center(v));
        // A Parametric Shape dragged out to the click is sized and turned as one dragged out to
        // the anchor itself.
        let drawn_to = |q: Point| {
            let mut tool = ParametricShapeTool::default();
            tool.pointer(&c, &ev(PointerKind::Down, away));
            tool.pointer(&c, &ev(PointerKind::Drag, q))
        };
        assert_eq!(drawn_to(click) == drawn_to(anchor), glyphs, "dragged point, Snap to Glyph {glyphs}");
        // A click 3 px from the anchor draws nothing, though its center snaps onto the anchor.
        let near = anchor + Vec2::new(2.5, -1.5);
        let mut tool = ParametricShapeTool::default();
        tool.pointer(&c, &ev(PointerKind::Down, near));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, near));
        let Some(Action::Preview(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(lands(center(v)), glyphs, "click, Snap to Glyph {glyphs}: {:?} vs {anchor:?}", center(v));
        assert_eq!(tool.pointer(&c, &ev(PointerKind::Up, near)), vec![Action::Cancel], "click, Snap to Glyph {glyphs}");
        // One placed with a double-click.
        let mut tool = ParametricShapeTool::default();
        let acts = tool.pointer(&c, &ev(PointerKind::DoubleClick, click));
        let Some(Action::Exec(_, v)) = acts.first() else { panic!("{acts:?}") };
        assert_eq!(lands(center(v)), glyphs, "double-click, Snap to Glyph {glyphs}: {:?} vs {anchor:?}", center(v));
        // The pointer hovering at the click shows the guides of the anchor it would land on.
        let mut tool = ParametricShapeTool::default();
        tool.pointer(&c, &ev(PointerKind::Move, click));
        assert_eq!(!tool.overlays(&c).is_empty(), glyphs, "hover, Snap to Glyph {glyphs}");
        // A slice dragged from the click down and to the right starts at its top-left corner.
        let mut tool = SliceTool::default();
        tool.pointer(&c, &ev(PointerKind::Move, click));
        assert_eq!(!tool.overlays(&c).is_empty(), glyphs, "slice hover, Snap to Glyph {glyphs}");
        tool.pointer(&c, &ev(PointerKind::Down, click));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, click + Vec2::new(80.0, 60.0)));
        let Some(Action::Preview(_, v)) = acts.get(1) else { panic!("{acts:?}") };
        let corner = Point::new(v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap());
        assert_eq!(lands(corner), glyphs, "slice, Snap to Glyph {glyphs}: {corner:?} vs {anchor:?}");
        // One dragged from up and to the left ends at its bottom-right corner.
        let mut tool = SliceTool::default();
        tool.pointer(&c, &ev(PointerKind::Down, away));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, click));
        let Some(Action::Preview(_, v)) = acts.get(1) else { panic!("{acts:?}") };
        let f = |k: &str| v[k].as_f64().unwrap();
        let end = Point::new(f("x") + f("width"), f("y") + f("height"));
        assert_eq!(end.distance(anchor) < 1e-6, glyphs, "slice end, Snap to Glyph {glyphs}: {end:?} vs {anchor:?}");
    }
}

/// Snap to Glyph: a single line of type has an x-height guide; a paragraph shows glyph bounds only.
#[test]
fn drawn_points_line_up_with_the_x_height_of_a_single_line() {
    let (d, t) = glyph_doc("H", 0.0);
    let lay = layout_text(FontDb::global(), &t);
    let g = &lay.glyphs[0];
    let face = FontDb::global().face_by_id(g.font_id).unwrap();
    let x_height = (t.xf * g.xf * Point::new(0.0, -face.x_height())).y;
    let p = Point::new(400.0, x_height + 2.0);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!((q.y - x_height).abs() < 1e-9, "{q:?}, x-height {x_height}");
    let (q, _) = Targets::for_drawing(&d, &[], None, None).snap_point(p, 4.0);
    assert_eq!(q.y, p.y);
    let (d, _) = glyph_doc("H\nH", 0.0);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert_eq!(q.y, p.y, "a paragraph has no x-height guide");
    // Baseline Shift raises the x-height with the glyphs.
    let (d, _) = glyph_doc_with("H", 0.0, vectorcraft_doc::CharStyle { size: 60.0, baseline_shift: 10.0, ..Default::default() });
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(Point::new(400.0, x_height - 10.0 + 2.0), 4.0);
    assert!((q.y - (x_height - 10.0)).abs() < 1e-9, "{q:?}, shifted x-height {}", x_height - 10.0);
    // Character Rotation turns the glyph, not its baseline shift.
    let style = vectorcraft_doc::CharStyle { size: 60.0, baseline_shift: 10.0, rotation: 30.0, ..Default::default() };
    let (d, _) = glyph_doc_with("H", 0.0, style);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(Point::new(400.0, x_height - 10.0 + 2.0), 4.0);
    assert!((q.y - (x_height - 10.0)).abs() < 1e-9, "{q:?}, shifted x-height {}", x_height - 10.0);
    // Glyph Scaling widens a rotated glyph without raising its x-height.
    let mut t =
        vectorcraft_doc::TextObject::point(Point::ZERO, "HH HH", vectorcraft_doc::CharStyle { size: 60.0, rotation: 90.0, ..Default::default() });
    let frame = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 100.0, 450.0, 400.0), 0.1);
    t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::PathData::from_bezpath(&frame) };
    t.xf = Affine::IDENTITY;
    t.para.justify = vectorcraft_doc::Justify::JustifyAll;
    t.para.justification.glyph_scaling = [100.0, 100.0, 200.0];
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t.clone())))).unwrap();
    let lay = layout_text(FontDb::global(), &t);
    assert_eq!(lay.lines.len(), 1);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    t.para.justify = vectorcraft_doc::Justify::Left;
    let unscaled = layout_text(FontDb::global(), &t);
    assert!(g.outline.bounding_box().width() > unscaled.glyphs[0].outline.bounding_box().width() * 1.2);
    let expected = (t.xf * g.origin).y - (300.0 - x_height);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(Point::new(30.0, expected + 2.0), 4.0);
    assert!((q.y - expected).abs() < 1e-9, "{q:?}, x-height {expected}");
}

/// Snap to Glyph: the x-height guide of type skewed along a slanted path runs through the glyph's
/// x-height.
#[test]
fn the_x_height_guide_of_skewed_path_type_runs_through_the_glyphs_x_height() {
    let mut path = kurbo::BezPath::new();
    path.move_to((100.0, 400.0));
    path.line_to((300.0, 54.0));
    let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "H", vectorcraft_doc::CharStyle { size: 60.0, ..Default::default() });
    t.kind = vectorcraft_doc::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&path), start: 0.0, end: None };
    t.xf = Affine::IDENTITY;
    t.path_effect = vectorcraft_doc::PathEffect::Skew;
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t.clone())))).unwrap();
    let lay = layout_text(FontDb::global(), &t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    let face = FontDb::global().face_by_id(g.font_id).unwrap();
    let top = t.xf * g.xf * Point::new(0.0, -face.x_height());
    let ahead = Vec2::new(g.angle.cos(), g.angle.sin());
    let normal = Vec2::new(ahead.y, -ahead.x);
    // Beside the guide's line, past the glyph's end along it.
    let p = top + ahead * 80.0 + normal * 1.5;
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!((q - top).cross(ahead).abs() < 1e-6, "{q:?} is off the x-height line through {top:?}");
}

/// Snap to Glyph › Proximity Guides: the edges of each character's advance width are guides.
#[test]
fn drawn_points_line_up_with_the_edge_of_a_characters_width() {
    let (d, t) = glyph_doc("HH", 0.0);
    let lay = layout_text(FontDb::global(), &t);
    let edge = (t.xf * lay.glyphs[1].origin).x;
    let p = Point::new(edge + 0.3, 450.0);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!((q.x - edge).abs() < 1e-9, "{q:?}, edge {edge}");
    let (q, _) = Targets::for_drawing(&d, &[], None, None).snap_point(p, 4.0);
    assert_eq!(q.x, p.x);
    // Character Rotation turns the glyphs, not their widths along the baseline.
    let (d, t) = glyph_doc_with("HH", 0.0, vectorcraft_doc::CharStyle { size: 60.0, rotation: 30.0, ..Default::default() });
    let lay = layout_text(FontDb::global(), &t);
    let edge = (t.xf * lay.glyphs[1].origin).x;
    let p = Point::new(edge + 0.3, 450.0);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!((q.x - edge).abs() < 1e-9, "{q:?}, edge {edge}");
}

/// Snap to Glyph › Angular Guides: in a rotated glyph a straight upright stroke is a guide at its
/// angle, which a drawn point lands on beyond the glyph.
#[test]
fn a_rotated_glyph_has_angular_guides_along_its_strokes() {
    let angle = 20f64.to_radians();
    let (d, t) = glyph_doc("H", angle);
    let lay = layout_text(FontDb::global(), &t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    let stem = g
        .outline
        .segments()
        .find_map(|s| match s {
            PathSeg::Line(l) if (l.p1.x - l.p0.x).abs() < 1e-6 && (l.p1.y - l.p0.y).abs() > 10.0 => Some(l),
            _ => None,
        })
        .expect("an upright stroke");
    let (a, b) = (t.xf * stem.p0, t.xf * stem.p1);
    let dir = (b - a) / (b - a).hypot();
    // Past the far end of the stroke, a little beside its line.
    let far = if (a - t.xf * Point::new(0.0, 0.0)).hypot() > (b - t.xf * Point::new(0.0, 0.0)).hypot() { a } else { b };
    let out = if far == a { -dir } else { dir };
    let p = far + out * 30.0 + Vec2::new(-dir.y, dir.x) * 1.5;
    let on_line = |q: Point| (q - a).cross(dir).abs();
    let (q, ov) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!(on_line(q) < 1e-9, "{q:?} is {} off the stroke's line", on_line(q));
    assert!(!lines(&ov).is_empty());
    let (q, _) = Targets::for_drawing(&d, &[], None, None).snap_point(p, 4.0);
    assert!(on_line(q) > 1e-3, "no angular guide with Snap to Glyph off");
}

/// The Character panel's Snap to Glyph options (#4232): each one off takes away its own guides and
/// leaves the others.
#[test]
fn each_snap_to_glyph_option_takes_away_only_its_own_guides() {
    // The glyph guides: lines across the page (ys), down it (xs), at an angle, and anchor points.
    let count = |d: &vectorcraft_doc::Document, o: GlyphSnap| {
        let t = Targets::for_drawing(d, &[], None, Some(o));
        let glyph = |v: &[(f64, Point, Kind)]| v.iter().filter(|e| e.2 == Kind::Glyph).count();
        [glyph(&t.ys), glyph(&t.xs), t.angled.len(), t.points.iter().filter(|e| e.1 == Kind::Anchor).count()]
    };
    let all = GlyphSnap::default();
    let (d, t) = glyph_doc("H", 0.0);
    let on = count(&d, all);
    let lay = layout_text(FontDb::global(), &t);
    let g = &lay.glyphs[0];
    let anchors = g.outline.segments().count();
    assert!(anchors > 0);
    // One line, one glyph: a baseline, an x-height, two width edges, four corners and its anchors.
    for (off, less) in [
        (GlyphSnap { baseline: false, ..all }, [1, 0, 0, 0]),
        (GlyphSnap { x_height: false, ..all }, [1, 0, 0, 0]),
        (GlyphSnap { bounds: false, ..all }, [2, 2, 0, 0]),
        (GlyphSnap { proximity: false, ..all }, [0, 2, 0, 0]),
        (GlyphSnap { anchors: false, ..all }, [0, 0, 0, anchors]),
        (GlyphSnap { angular: false, ..all }, [0, 0, 0, 0]),
    ] {
        let got = count(&d, off);
        assert_eq!(std::array::from_fn::<usize, 4, _>(|i| on[i] - got[i]), less, "{off:?}: {got:?} of {on:?}");
    }
    // A point near the x-height lands on it only with x-height on.
    let face = FontDb::global().face_by_id(g.font_id).unwrap();
    let x_height = (t.xf * g.xf * Point::new(0.0, -face.x_height())).y;
    let p = Point::new(400.0, x_height + 2.0);
    assert!((Targets::for_drawing(&d, &[], None, Some(all)).snap_point(p, 4.0).0.y - x_height).abs() < 1e-9);
    assert_eq!(Targets::for_drawing(&d, &[], None, Some(GlyphSnap { x_height: false, ..all })).snap_point(p, 4.0).0.y, p.y);
    // Rotated type: its baseline, x-height, width edges, glyph bounds and strokes run at an angle,
    // all Angular Guides (the corners of its glyph bounds stay points to land on).
    let (d, _) = glyph_doc("H", 20f64.to_radians());
    let (on, off) = (count(&d, all), count(&d, GlyphSnap { angular: false, ..all }));
    assert!(on[2] > 0, "{on:?}");
    assert_eq!(off, [on[0], on[1], 0, on[3]]);
}

/// Snap to Glyph: the baseline of type turned slightly runs at its angle, and a point near it
/// lands on it even close to where it starts, far nearer the horizontal through that point.
#[test]
fn a_slightly_rotated_baseline_pulls_points_near_its_start() {
    let (d, t) = glyph_doc("H", 2f64.to_radians());
    let lay = layout_text(FontDb::global(), &t);
    let m = t.xf * lay.line_xf;
    let start = m * Point::new(lay.lines[0].x0, lay.lines[0].baseline);
    let dir = (m * Point::new(1.0, 0.0)) - (m * Point::ZERO);
    let dir = dir / dir.hypot();
    let p = start - dir * 10.0 + Vec2::new(-dir.y, dir.x) * 1.0;
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
    assert!((q - start).cross(dir).abs() < 1e-9, "{q:?} is off the baseline");
}

/// Snap to Glyph: a segment Shift keeps level slides along to where it crosses the baseline of
/// rotated type.
#[test]
fn a_shift_constrained_point_slides_onto_a_rotated_baseline() {
    let (d, t) = glyph_doc("H", 20f64.to_radians());
    let lay = layout_text(FontDb::global(), &t);
    let m = t.xf * lay.line_xf;
    let start = m * Point::new(lay.lines[0].x0, lay.lines[0].baseline);
    let dir = (m * Point::new(1.0, 0.0)) - (m * Point::ZERO);
    let dir = dir / dir.hypot();
    let crossing = start - dir * 40.0;
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let from = Leave::segment(&c, crossing - Vec2::new(60.0, 0.0), true);
    let (q, _) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_from(crossing + Vec2::new(1.5, 0.3), Some(&from), 4.0);
    assert!(q.distance(crossing) < 1e-9, "{q:?} vs {crossing:?}");
}

/// The corners of a glyph's bounds, from its outline in its own frame placed as the glyph is.
fn glyph_corners(t: &vectorcraft_doc::TextObject) -> [Point; 4] {
    let lay = layout_text(FontDb::global(), t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    let r = (g.xf.inverse() * g.outline.clone()).bounding_box();
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].map(|p| t.xf * g.xf * p)
}

/// Snap to Glyph › Glyph Bounds (#5112): each corner of a glyph's bounds is a point a drawn point
/// lands on, also where its outline curves (the right of `B`, where no anchor is), and the corners
/// turn with rotated type. Glyph Bounds off, they are gone.
#[test]
fn a_drawn_point_lands_on_a_corner_of_a_glyphs_bounds() {
    let style = vectorcraft_doc::CharStyle { size: 200.0, ..Default::default() };
    for angle in [0.0, 30f64.to_radians()] {
        let (d, t) = glyph_doc_with("B", angle, style.clone());
        let corners = glyph_corners(&t);
        for (i, c) in corners.into_iter().enumerate() {
            let p = c + Vec2::new(2.0, -1.5);
            let (q, ov) = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default())).snap_point(p, 4.0);
            assert!(q.distance(c) < 1e-9, "angle {angle}: {q:?} vs corner {c:?}");
            // The left corners of `B` are anchors of its stem too; the right ones, on its curved
            // side, come from its bounds alone.
            if i == 0 || i == 3 {
                continue;
            }
            assert!(ov.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "glyph")), "{ov:?}");
            let off = GlyphSnap { bounds: false, ..GlyphSnap::default() };
            let (q, _) = Targets::for_drawing(&d, &[], None, Some(off)).snap_point(p, 4.0);
            assert!(q.distance(c) > 1e-3, "Glyph Bounds off: {q:?} still on {c:?}");
        }
        // The right edge of the rotated glyph runs at its angle: a point beside it, far from the
        // corners, lands on it.
        let (tr, br) = (corners[1], corners[2]);
        let dir = (br - tr) / (br - tr).hypot();
        let p = tr.midpoint(br) + Vec2::new(-dir.y, dir.x) * 1.5;
        let (q, _) =
            Targets::for_drawing(&d, &[], None, Some(GlyphSnap { anchors: false, proximity: false, ..GlyphSnap::default() })).snap_point(p, 4.0);
        assert!((q - tr).cross(dir).abs() < 1e-6, "angle {angle}: {q:?} is off the right edge");
    }
}

/// Snap to Glyph: both ends of a gradient vector drawn on the art with the Gradient tool, a click
/// that applies one, and its dragged start and end handles, land on a glyph's anchor point as a
/// Pen click does, with the guides shown while hovering, and not with Snap to Glyph off. A drawn
/// end also lands on a slanted path's segment, which no bounds line passes along, and on a
/// construction guide through its start, and with Shift on an anchor along its 45° step. With nothing
/// selected, hovering off the art shows no guides. A press that snaps still starts a drag only
/// after the pointer moves 3 px from where it was pressed.
#[test]
fn gradient_vector_ends_land_on_a_glyph_anchor() {
    use crate::xform::GradientTool;
    use crate::{Action, PointerEvent, PointerKind, Tool};
    use craft_geom::shapes;
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, Paint};
    use vectorcraft_doc::Appearance;
    let (mut d, t) = glyph_doc("H", 0.0);
    let lay = layout_text(FontDb::global(), &t);
    let g = lay.glyphs.iter().find(|g| !g.outline.elements().is_empty()).expect("a glyph with an outline");
    // An anchor inside the glyph's bounds, which no glyph bounds line passes through.
    let bb = g.outline.bounding_box();
    let inside = |p: Point| p.x > bb.x0 + 1.0 && p.x < bb.x1 - 1.0 && p.y > bb.y0 + 1.0 && p.y < bb.y1 - 1.0;
    let anchor = t.xf * g.outline.segments().map(|s| s.start()).find(|p| inside(*p)).expect("an anchor inside the glyph");
    let type_id = d.children(Some(d.layers[0].id)).unwrap()[0].id;
    // A rectangle away from the type, with a gradient from (300, 100) to (400, 100).
    let (l, rect) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::path(rect, shapes::rectangle(Rect::new(300.0, 50.0, 400.0, 150.0)), Appearance::default_art())).unwrap();
    let mut gp = GradientPaint::new(Gradient::default());
    gp.geom = Some(GradientGeom { start: Point::new(300.0, 100.0), end: Point::new(400.0, 100.0), aspect: 1.0, focal: None });
    d.node_mut(rect).unwrap().appearance.set_fill(Paint::Gradient(Box::new(gp)));
    // A slanted line, its middle far from its bounds' edges.
    let (a0, a1) = (Point::new(200.0, 420.0), Point::new(280.0, 480.0));
    let line = d.alloc_id();
    d.insert(Some(l), 0, Node::path(line, shapes::line(a0, a1), Appearance::default_art())).unwrap();
    let mut on_type = Selection::default();
    on_type.add(type_id);
    let mut on_rect = Selection::default();
    on_rect.add(rect);
    let p = paint();
    let click = anchor + Vec2::new(1.5, -1.0);
    let away = anchor + Vec2::new(-83.3, -61.7);
    let ev = |kind, q: Point| PointerEvent::new(kind, q.x, q.y);
    let preview = |acts: &[Action]| {
        acts.iter().find_map(|a| if let Action::Preview(_, v) = a { Some(v.clone()) } else { None }).unwrap_or_else(|| panic!("{acts:?}"))
    };
    let at = |v: &serde_json::Value| Point::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
    for glyphs in [true, false] {
        let c = ToolContext { snap_to_glyph: glyphs, ..cx(&d, &on_type, &p) };
        let lands = |q: Point| q.distance(anchor) < 1e-9;
        // The pointer hovering at the click shows the guides of the anchor a vector would start on.
        let mut tool = GradientTool::default();
        tool.pointer(&c, &ev(PointerKind::Move, click));
        assert_eq!(!tool.overlays(&c).is_empty(), glyphs, "hover, Snap to Glyph {glyphs}");
        // A vector drawn from the click starts on the anchor.
        tool.pointer(&c, &ev(PointerKind::Down, click));
        let v = preview(&tool.pointer(&c, &ev(PointerKind::Drag, click + Vec2::new(80.0, 60.0))));
        assert_eq!(lands(at(&v["start"])), glyphs, "start, Snap to Glyph {glyphs}: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, click + Vec2::new(80.0, 60.0)));
        // One drawn to beside the slanted line, a quarter of the way along (15 pt or more from its
        // bounds' edges, centre and anchors), ends on the line.
        let dir = (a1 - a0) / (a1 - a0).hypot();
        let quarter = a0 + (a1 - a0) * 0.25;
        tool.pointer(&c, &ev(PointerKind::Down, away));
        let v = preview(&tool.pointer(&c, &ev(PointerKind::Drag, quarter + Vec2::new(-dir.y, dir.x) * 2.0)));
        assert!((at(&v["end"]) - a0).cross(dir).abs() < 1e-6, "end on the line: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, quarter));
        // One drawn to the click ends on it.
        tool.pointer(&c, &ev(PointerKind::Down, away));
        let v = preview(&tool.pointer(&c, &ev(PointerKind::Drag, click)));
        assert_eq!(lands(at(&v["end"])), glyphs, "end, Snap to Glyph {glyphs}: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, click));
        // A click at the click applies a gradient that starts on the anchor.
        tool.pointer(&c, &ev(PointerKind::Down, click));
        let acts = tool.pointer(&c, &ev(PointerKind::Up, click));
        let v = acts.iter().find_map(|a| if let Action::Exec(_, v) = a { Some(v.clone()) } else { None }).unwrap_or_else(|| panic!("{acts:?}"));
        assert_eq!(lands(at(&v["start"])), glyphs, "click, Snap to Glyph {glyphs}: {v}");
        // One drawn to 2 px below the horizontal through its start, far from any target, ends on
        // that construction guide, as a Line Segment's end does.
        tool.pointer(&c, &ev(PointerKind::Down, away));
        let v = preview(&tool.pointer(&c, &ev(PointerKind::Drag, away + Vec2::new(150.0, 2.0))));
        assert!((at(&v["end"]).y - away.y).abs() < 1e-9, "end on the construction guide: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, away + Vec2::new(150.0, 2.0)));
        // With Shift, one drawn at 45° toward the line's first anchor slides along that step onto it.
        let shift = |kind, q: Point| PointerEvent { mods: crate::Mods { shift: true, ..Default::default() }, ..ev(kind, q) };
        tool.pointer(&c, &shift(PointerKind::Down, a0 + Vec2::new(60.0, -60.0)));
        let v = preview(&tool.pointer(&c, &shift(PointerKind::Drag, a0 + Vec2::new(-1.5, 0.5))));
        assert!(at(&v["end"]).distance(a0) < 1e-9, "Shift end on the anchor: {v}");
        tool.pointer(&c, &shift(PointerKind::Up, a0));
        // A press 3 px from the anchor, then a move of 2 px away from it: no drag yet.
        let near = anchor + Vec2::new(2.5, -1.5);
        tool.pointer(&c, &ev(PointerKind::Down, near));
        let acts = tool.pointer(&c, &ev(PointerKind::Drag, near + Vec2::new(1.5, -1.0)));
        assert!(acts.is_empty(), "drag start, Snap to Glyph {glyphs}: {acts:?}");
        tool.pointer(&c, &ev(PointerKind::Up, near + Vec2::new(1.5, -1.0)));
        // The end handle of the rectangle's gradient Alt-dragged to the click lands on the anchor.
        let c = ToolContext { snap_to_glyph: glyphs, ..cx(&d, &on_rect, &p) };
        let mut tool = GradientTool::default();
        // Hovering over the handle (on the rectangle's edge) shows no guides.
        tool.pointer(&c, &ev(PointerKind::Move, Point::new(400.0, 100.0)));
        assert!(!tool.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })), "hover over the handle");
        let alt = |kind, q: Point| PointerEvent { mods: crate::Mods { alt: true, ..Default::default() }, ..ev(kind, q) };
        tool.pointer(&c, &alt(PointerKind::Down, Point::new(400.0, 100.0)));
        let v = preview(&tool.pointer(&c, &alt(PointerKind::Drag, click)));
        assert_eq!(lands(at(&v["end"])), glyphs, "end handle, Snap to Glyph {glyphs}: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, click));
        // The start handle dragged to the click lands on the anchor.
        tool.pointer(&c, &ev(PointerKind::Down, Point::new(300.0, 100.0)));
        let v = preview(&tool.pointer(&c, &ev(PointerKind::Drag, click)));
        assert_eq!(lands(at(&v["start"])), glyphs, "start handle, Snap to Glyph {glyphs}: {v}");
        tool.pointer(&c, &ev(PointerKind::Up, click));
        // With nothing selected, hovering beside the rectangle (off the art and its 1 pt stroke,
        // where a press draws nothing, but within the snapping tolerance of its edge) shows no
        // guides.
        let none = Selection::default();
        let c = ToolContext { snap_to_glyph: glyphs, ..cx(&d, &none, &p) };
        let mut tool = GradientTool::default();
        tool.pointer(&c, &ev(PointerKind::Move, Point::new(296.2, 75.0)));
        assert!(tool.overlays(&c).is_empty(), "hover off the art: {:?}", tool.overlays(&c));
    }
}

/// With Smart Guides off, View → Snap to Point still pulls a drawn point onto an anchor, but
/// draws no Smart Guides: no "anchor" label, no lines.
#[test]
fn snap_to_point_without_smart_guides_shows_no_guides() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    // Within Snap to Point's 2 px of the anchor at (200, 200).
    let at = Point::new(201.0, 199.0);
    let off = ToolContext { smart_guides: false, snap_to_point: true, ..cx(&d, &s, &p) };
    let mut snap = DrawSnap::default();
    assert_eq!(snap.hover(&off, at, &[], None), Point::new(200.0, 200.0));
    assert!(snap.guides().is_empty(), "{:?}", snap.guides());
    assert_eq!(snap.press(&off, at, &[], None), Point::new(200.0, 200.0));
    assert!(snap.guides().is_empty(), "{:?}", snap.guides());
    // A dragged selection's grabbed point too.
    let (q, ov) = Targets::snap_to_point(&off, &[]).unwrap().snap_point(at, 4.0);
    assert_eq!((q, ov.len()), (Point::new(200.0, 200.0), 0), "{ov:?}");
    // Smart Guides on: the same point says "anchor".
    let mut snap = DrawSnap::default();
    assert_eq!(snap.hover(&cx(&d, &s, &p), at, &[], None), Point::new(200.0, 200.0));
    assert_eq!(labels(snap.guides()), ["anchor"]);
}

#[test]
fn proportional_side_resize_marks_its_aligned_endpoints() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&doc, &selection, &paint) };
    for (handle, width, height) in [
        (Handle::Left, 100.0, 100.0),
        (Handle::Right, 100.0, 100.0),
        (Handle::Top, 100.0, 100.0),
        (Handle::Bottom, 100.0, 100.0),
        (Handle::Left, 100.0, 80.0),
    ] {
        let bounds = OrientedBox { rect: Rect::new(0.0, 0.0, width, height), angle: 0.0 };
        let origin = handle.opposite().pos(bounds.rect);
        let drag = origin + (handle.pos(bounds.rect) - origin) * 0.79;
        let requested = crate::bbox::scale_for_drag(bounds.rect, handle, drag, true, false);
        let (scale, marks) = PointSnap::scaling(&c, Targets::default).snap_scale(&c, &bounds, handle, requested, true, false);
        assert!((scale.as_coeffs()[0] - 0.8).abs() < 1e-8, "{handle:?}, {bounds:?}: {scale:?}");
        assert_eq!(marks.len(), if height == 100.0 { 2 } else { 1 }, "{handle:?}: {marks:?}");
    }
    let near = ToolContext { force_snap_to_grid: false, ..c };
    let bounds = OrientedBox { rect: Rect::new(0.0, 0.0, 100.0, 100.0), angle: 0.0 };
    let requested = crate::bbox::scale_for_drag(bounds.rect, Handle::Left, Point::new(25.0, 50.0), true, false);
    let (_, marks) = PointSnap::scaling(&near, Targets::default).snap_scale(&near, &bounds, Handle::Left, requested, true, false);
    assert!(marks.is_empty(), "outside proximity tolerance: {marks:?}");
}

#[test]
fn proportional_resize_marks_an_intersection_even_when_the_scale_returns_to_one() {
    let (mut doc, _) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, alignment_guides: true, ..cx(&doc, &selection, &paint) };
    for (width, height, expected) in [(200.0, 200.0, 2), (200.0, 191.0, 1), (200.0, 0.0, 1), (0.0, 200.0, 1)] {
        let bounds = OrientedBox { rect: Rect::new(0.0, 0.0, width, height), angle: 0.0 };
        let (scale, marks) = PointSnap::scaling(&c, Targets::default).snap_scale(&c, &bounds, Handle::BottomRight, Affine::scale(0.98), true, false);
        assert!((scale.as_coeffs()[0] - 1.0).abs() < 1e-8);
        assert_eq!(marks.len(), expected, "{bounds:?}: {marks:?}");
    }
}

fn angle_guide_path(doc: &mut Document, path: &BezPath, guide: bool) -> NodeId {
    let id = doc.alloc_id();
    let mut node = Node::path(id, craft_geom::PathData::from_bezpath(path), vectorcraft_doc::Appearance::default_art());
    if let NodeKind::Path { guide: flag, .. } = &mut node.kind {
        *flag = guide;
    }
    doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
    id
}

#[test]
fn angle_guides_include_the_stationary_original_only_while_copying() {
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((200.0, 200.0));
    path.line_to((280.0, 280.0));
    path.line_to((360.0, 200.0));
    let id = angle_guide_path(&mut doc, &path, false);
    let mut selection = Selection::default();
    selection.objects.push(id);
    let paint = paint();
    let context = cx(&doc, &selection, &paint);
    let mut edges = RotationEdges::begin(&context).unwrap();
    let turn = Affine::rotate_about(std::f64::consts::FRAC_PI_2, Point::new(280.0, 240.0));
    assert!(edges.overlays(&context, turn, false).is_none());
    assert!(edges.overlays(&context, turn, true).is_some());
    assert!(edges.overlays(&context, turn, false).is_none(), "releasing Alt excludes the original again");
    let disabled = ToolContext { alignment_guides: false, ..context };
    assert!(edges.overlays(&disabled, turn, true).is_none());
    assert!(RotationEdges::begin(&disabled).is_none());
}

/// While a key that its blend turns is rotated, the angle guides match its edge as drawn: an edge
/// stored at (80, 90)–(120, 110) is drawn at a right angle to that.
#[test]
fn rotation_angle_guides_match_the_drawn_edge_of_a_turned_blend_key() {
    let line = |a: (f64, f64), b: (f64, f64)| {
        let mut path = BezPath::new();
        path.move_to(a);
        path.line_to(b);
        path
    };
    for (fixed, matches) in [(line((320.0, 300.0), (300.0, 340.0)), true), (line((300.0, 300.0), (340.0, 320.0)), false)] {
        let mut doc = Document::new(500.0, 500.0);
        angle_guide_path(&mut doc, &fixed, false);
        let key = doc.alloc_id();
        let edge = craft_geom::PathData::from_bezpath(&line((80.0, 90.0), (120.0, 110.0)));
        add_turned_blend_key(&mut doc, Node::path(key, edge, vectorcraft_doc::Appearance::default_art()));
        let mut selection = Selection::default();
        selection.objects.push(key);
        let paint = paint();
        let context = cx(&doc, &selection, &paint);
        let mut edges = RotationEdges::begin(&context).unwrap();
        assert_eq!(edges.overlays(&context, Affine::IDENTITY, false).is_some(), matches, "{fixed:?}");
    }
}

#[test]
fn rotation_angle_guides_match_edges_revealed_by_zooming_out() {
    let (mut doc, _) = doc_with_rect();
    let mut moving = BezPath::new();
    moving.move_to((100.0, 100.0));
    moving.line_to((180.0, 140.0));
    let fixed_a = Point::new(650.0, 180.0);
    let fixed_b = Point::new(750.0, 230.0);
    let mut fixed = BezPath::new();
    fixed.move_to(fixed_a);
    fixed.line_to(fixed_b);
    let moving_id = angle_guide_path(&mut doc, &moving, false);
    angle_guide_path(&mut doc, &fixed, false);
    let mut outside = BezPath::new();
    outside.move_to((2000.0, 2000.0));
    for index in 1..=targets::BUDGET {
        outside.line_to((2000.0 + index as f64, 2000.0 + (index % 2) as f64));
    }
    let layer = doc.layers[0].id;
    let top = doc.layers[0].children().unwrap().len();
    let outside_id = doc.alloc_id();
    let outside = Node::path(outside_id, craft_geom::PathData::from_bezpath(&outside), vectorcraft_doc::Appearance::default_art());
    doc.insert(Some(layer), top, outside).unwrap();
    let mut selection = Selection::default();
    selection.objects.push(moving_id);
    let paint = paint();
    let screen = ScreenFrame { origin: Point::ORIGIN, right: Vec2::new(1.0, 0.0), down: Vec2::new(0.0, 1.0), size: (500.0, 500.0), bars: (0.0, 0.0) };
    let start = ToolContext { screen: Some(screen), ..cx(&doc, &selection, &paint) };
    let mut edges = RotationEdges::begin(&start).unwrap();
    assert!(edges.overlays(&start, Affine::IDENTITY, false).is_none());
    let zoomed = ScreenFrame { right: screen.right * 2.0, down: screen.down * 2.0, ..screen };
    let mut shown = doc.clone();
    angle_guide_path(&mut shown, &moving, false);
    let end = ToolContext { doc: &shown, interaction_doc: Some(&doc), screen: Some(zoomed), zoom: start.zoom / 2.0, ..start };
    let lines = edges.overlays(&end, Affine::IDENTITY, false).unwrap();
    assert!(matches!(lines[1], Overlay::Line { a, b, .. } if a == fixed_a && b == fixed_b));
}

#[test]
fn angle_guides_find_straight_segments_after_curves() {
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((200.0, 200.0));
    for i in 0..64 {
        let x = 200.0 + i as f64;
        path.curve_to((x, 190.0), (x, 210.0), (x + 1.0, 200.0));
    }
    let id = angle_guide_path(&mut doc, &path, false);
    let mut selection = Selection::default();
    selection.objects.push(id);
    let paint = paint();
    assert!(RotationEdges::begin(&cx(&doc, &selection, &paint)).is_none(), "curves alone have no straight edges");
    path.line_to((344.0, 240.0));
    let node = doc.node_mut(id).unwrap();
    if let NodeKind::Path { path: data, .. } = &mut node.kind {
        *data = craft_geom::PathData::from_bezpath(&path);
    }
    let context = cx(&doc, &selection, &paint);
    let mut edges = RotationEdges::begin(&context).unwrap();
    assert!(edges.overlays(&context, Affine::IDENTITY, true).is_some());
    assert!(edges.overlays(&context, Affine::IDENTITY, false).is_none());
}

#[test]
fn angle_guides_hide_guide_paths_without_hiding_artwork() {
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((100.0, 100.0));
    path.line_to((180.0, 140.0));
    angle_guide_path(&mut doc, &path, true);
    let selection = Selection::default();
    let paint = paint();
    let context = cx(&doc, &selection, &paint);
    let targets = Targets::for_drawing(&doc, &[], None, None).styled(&context);
    let (a, b) = (Point::new(200.0, 200.0), Point::new(280.0, 240.0));
    assert!(targets.parallel_edge(&context, a, b).is_some());
    let locked = ToolContext { guides_pickable: false, ..context };
    assert!(targets.parallel_edge(&locked, a, b).is_some(), "visible locked guides still match");
    let hidden = ToolContext { guides_pickable: false, guides_visible: false, ..context };
    assert!(targets.parallel_edge(&hidden, a, b).is_none(), "a cached visible guide must disappear when hidden");
    assert!(targets.parallel_edge(&context, a, b).is_some());
    angle_guide_path(&mut doc, &path, false);
    let hidden = ToolContext { guides_pickable: false, guides_visible: false, ..cx(&doc, &selection, &paint) };
    for targets in [Targets::for_drawing(&doc, &[], None, None), Targets::for_angle_guides(&hidden, &[])] {
        assert!(targets.parallel_edge(&hidden, a, b).is_some(), "ordinary artwork still matches");
    }
}

/// A triangle whose anchors, edges and center line up with nothing else in [`doc_with_rect`].
fn guide_triangle() -> craft_geom::PathData {
    craft_geom::PathData::single(SubPath::polyline(&[Point::new(310.0, 320.0), Point::new(410.0, 380.0), Point::new(330.0, 440.0)], true))
}

/// A hovering or drawn point snaps to a guide object, locked or not, until the guides are hidden,
/// before the press or during the drag, and again once they are shown.
#[test]
fn a_drawn_point_leaves_hidden_guide_objects_alone() {
    let (mut d, _) = doc_with_rect();
    add_guide_object(&mut d, guide_triangle());
    let (s, p) = (Selection::default(), paint());
    let shown = cx(&d, &s, &p);
    let locked = ToolContext { guides_pickable: false, ..shown };
    let hidden = guides_hidden(&shown);
    let corner = Point::new(310.0, 320.0);
    let near = corner + Vec2::new(1.5, 1.0);
    // Beside the first edge, clear of the lines through the anchors and the center.
    let beside = corner.lerp(Point::new(410.0, 380.0), 0.3) + Vec2::new(-1.0, 1.7);
    let mut snap = DrawSnap::default();
    // One `DrawSnap` for all: locked and hidden guides differ only by whether they are drawn.
    for (c, pulls) in [(&hidden, false), (&locked, true), (&shown, true), (&hidden, false), (&locked, true)] {
        assert_eq!(snap.hover(c, near, &[], None), if pulls { corner } else { near });
        assert_eq!(snap.hover(c, beside, &[], None) != beside, pulls, "the edge");
    }
    // A tool that keeps a hover's snapped point looks again once locked guides are hidden.
    assert!(!snap.is_current(&hidden, &[]));
    assert!(super::SnapSettings::of(&locked) != super::SnapSettings::of(&hidden));
    snap.press(&shown, Point::new(40.0, 40.0), &[], None);
    for (c, pulls) in [(&hidden, false), (&shown, true)] {
        assert_eq!(snap.drag(c, near, None), if pulls { corner } else { near });
        assert_eq!(snap.lands_on_target(c, near, None), pulls);
        assert_eq!(snap.point_within_reach(c, near).is_some(), pulls);
        assert_eq!(snap.snapped_to_point(c, near, corner), pulls);
    }
    // The art still pulls.
    assert_eq!(snap.drag(&hidden, Point::new(201.0, 199.0), None), Point::new(200.0, 200.0));
    // The Knife's straight cut gathers targets of its own.
    assert_eq!(snap.press_on_paths(&shown, near), corner);
    assert_eq!(snap.press_on_paths(&hidden, near), near);
}

/// An ellipse's circle touches a guide object until the guides are hidden (Snap to Tangent).
#[test]
fn a_drawn_circle_touches_no_hidden_guide_object() {
    let (mut d, _) = doc_with_rect();
    add_guide_object(&mut d, craft_geom::shapes::line(Point::new(330.0, 300.0), Point::new(450.0, 420.0)));
    let (s, p) = (Selection::default(), paint());
    let shown = cx(&d, &s, &p);
    let hidden = guides_hidden(&shown);
    // The line is 60√2 / 2 from (330, 360), which its middle third faces.
    let center = Point::new(330.0, 360.0);
    let r = 60.0 / 2.0_f64.sqrt();
    let mut snap = DrawSnap::default();
    snap.press(&shown, center, &[], None);
    let to = center + Vec2::new(r + 2.0, 0.0);
    let touched = snap.circle_radius(&shown, center, to, to, r + 2.0).unwrap();
    assert!((touched - r).abs() < 1e-6, "{touched}");
    assert_eq!(snap.circle_radius(&hidden, center, to, to, r + 2.0), None);
}

/// Dragged anchors, direction handles and bounding-box handles gather their targets when the drag
/// begins: the guide objects among them stop pulling when the guides are hidden during it.
#[test]
fn a_drag_leaves_guide_objects_hidden_during_it_alone() {
    let (mut d, rect) = doc_with_rect();
    add_guide_object(&mut d, guide_triangle());
    let mut s = Selection::default();
    s.set([rect]);
    let p = paint();
    let shown = cx(&d, &s, &p);
    let hidden = guides_hidden(&shown);
    let corner = Point::new(310.0, 320.0);
    let near = corner + Vec2::new(1.5, 1.0);
    let mut anchor = s.clone();
    anchor.anchors.insert(rect, [(0, 0)].into_iter().collect());
    for gather in [&|| Targets::for_anchor_drag(&d, &anchor) as Targets, &|| Targets::for_handle(&d, rect)] as [&dyn Fn() -> Targets; 2] {
        let snap = PointSnap::moving(&shown, gather);
        assert_eq!(snap.snap(&shown, near).0, corner);
        assert_eq!(snap.snap(&hidden, near).0, near);
        let snap = PointSnap::moving(&hidden, gather);
        assert_eq!(snap.snap(&hidden, near).0, near);
        assert_eq!(snap.snap(&shown, near).0, corner, "shown during the drag");
    }
    // The right side, 2 pt from the guide object's left edge.
    let bx = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 200.0));
    let right = |c: &ToolContext, snap: &PointSnap| {
        let a = Affine::translate((100.0, 0.0)) * Affine::scale_non_uniform(2.12, 1.0) * Affine::translate((-100.0, 0.0));
        snap.snap_scale(c, &bx, Handle::Right, a, false, false).0.transform_rect_bbox(bx.rect).x1
    };
    let snap = PointSnap::scaling_selection(&shown);
    assert!((right(&shown, &snap) - 310.0).abs() < 1e-9);
    assert!((right(&hidden, &snap) - 312.0).abs() < 1e-9);
}

/// A corner whose width or height is at the marked size keeps it there while the other side lines
/// up with the art, in whichever corner, and from the center.
#[test]
fn a_marked_size_on_one_axis_leaves_the_other_to_the_smart_guides() {
    use crate::bbox::scale_for_drag;
    // The guide triangle's left edge is at x = 310, and its top at y = 320.
    let (mut d, rect) = doc_with_rect();
    add_guide_object(&mut d, guide_triangle());
    let mut s = Selection::default();
    s.set([rect]);
    let p = paint();
    let shown = cx(&d, &s, &p);
    let bx = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 200.0));
    let resize = |size: [f64; 2], handle: Handle, to: Point, from_center: bool| {
        let c = ToolContext { snap_size_reference: Some(size), ..shown };
        let a = scale_for_drag(bx.rect, handle, to, false, from_center);
        PointSnap::scaling_selection(&c).snap_scale(&c, &bx, handle, a, false, from_center).0.transform_rect_bbox(bx.rect)
    };
    let near = |got: Rect, want: Rect| {
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{got:?}, not {want:?}");
    };
    // The width is marked, and the bottom goes to y = 320.
    near(resize([160.0, 40.0], Handle::BottomRight, Point::new(261.0, 318.5), false), Rect::new(100.0, 100.0, 260.0, 320.0));
    near(resize([160.0, 40.0], Handle::BottomLeft, Point::new(41.0, 318.5), false), Rect::new(40.0, 100.0, 200.0, 320.0));
    // The height is marked, and the right side goes to x = 310.
    near(resize([40.0, 130.0], Handle::BottomRight, Point::new(308.5, 231.0), false), Rect::new(100.0, 100.0, 310.0, 230.0));
    // From the center, the top mirrors the bottom.
    near(resize([160.0, 40.0], Handle::BottomRight, Point::new(231.0, 318.5), true), Rect::new(70.0, -20.0, 230.0, 320.0));
    // With no art near, the other side stays at the pointer.
    near(resize([160.0, 40.0], Handle::BottomRight, Point::new(261.0, 283.0), false), Rect::new(100.0, 100.0, 260.0, 283.0));
}

/// A side dragged in proportion resizes both dimensions, so it lands on a marked width as on a
/// marked height.
#[test]
fn a_proportional_side_drag_reaches_the_marked_size_of_either_dimension() {
    use crate::bbox::scale_for_drag;
    let (d, rect) = doc_with_rect();
    let mut s = Selection::default();
    s.set([rect]);
    let p = paint();
    let shown = cx(&d, &s, &p);
    let bx = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 200.0));
    // The size of a horizontal line, and of a vertical one.
    for size in [[160.0, 0.0], [0.0, 160.0]] {
        let c = ToolContext { snap_size_reference: Some(size), ..shown };
        let a = scale_for_drag(bx.rect, Handle::Bottom, Point::new(150.0, 261.5), true, false);
        let got = PointSnap::scaling_selection(&c).snap_scale(&c, &bx, Handle::Bottom, a, true, false).0.transform_rect_bbox(bx.rect);
        assert!((got.width() - 160.0).abs() < 1e-6 && (got.height() - 160.0).abs() < 1e-6, "{size:?}: {got:?}");
    }
    // A flat box's bottom handle has nowhere to scale it to, however far the marked size is.
    let flat = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 100.0));
    let c = ToolContext { snap_size_reference: Some([400.0, 0.0]), smart_guides: false, ..shown };
    let a = scale_for_drag(flat.rect, Handle::Bottom, Point::new(150.0, 130.0), true, false);
    let got = PointSnap::scaling_selection(&c).snap_scale(&c, &flat, Handle::Bottom, a, true, false).0.transform_rect_bbox(flat.rect);
    assert!((got.width() - 100.0).abs() < 1e-6, "{got:?}");
}

/// A drag past the opposite edge lands on the marked size, but not with Use Preview Bounds on,
/// where the strokes of the flipped art leave the box off it.
#[test]
fn a_flipped_visual_box_takes_no_marked_size() {
    use crate::bbox::scale_for_drag;
    let (d, rect) = doc_with_rect();
    let mut s = Selection::default();
    s.set([rect]);
    let p = paint();
    let bx = OrientedBox::aligned(Rect::new(200.0, 100.0, 300.0, 200.0));
    for (preview_bounds, width) in [(false, 160.0), (true, 161.0)] {
        let c = ToolContext { preview_bounds, snap_size_reference: Some([160.0, 0.0]), smart_guides: false, ..cx(&d, &s, &p) };
        let a = scale_for_drag(bx.rect, Handle::Right, Point::new(39.0, 150.0), false, false);
        let got = PointSnap::scaling_selection(&c).snap_scale(&c, &bx, Handle::Right, a, false, false).0.transform_rect_bbox(bx.rect);
        assert!((got.width() - width).abs() < 1e-6 && (got.x1 - 200.0).abs() < 1e-6, "preview {preview_bounds}: {got:?}");
    }
}

/// With Use Preview Bounds and Scale Strokes & Effects on, the margins of the visual box grow by
/// the mean scale of the path, so the path's own edge lands on the art when a side, a corner, or
/// the side a marked size leaves free snaps.
#[test]
fn a_stroke_that_scales_leaves_the_paths_edge_on_the_art() {
    use crate::bbox::scale_for_drag;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    // A 100 pt square with a 20 pt stroke, drawn from 90 to 210. At each size wanted, the stroke is
    // 1.5 times as wide, which puts the path 15 pt inside the visual box.
    for (art, marked, handle, to, want) in [
        // The path gets 0.9 of its width and 2.5 times its height, and its bottom goes to y = 355.
        (Rect::new(700.0, 355.0, 800.0, 455.0), None, Handle::Bottom, Point::new(150.0, 369.0), Rect::new(90.0, 90.0, 210.0, 370.0)),
        // It gets 2.25 times its height, and its bottom right corner goes to (205, 330).
        (Rect::new(205.0, 330.0, 305.0, 430.0), None, Handle::BottomRight, Point::new(221.0, 344.0), Rect::new(90.0, 90.0, 220.0, 345.0)),
        // The same size from a marked width, with only y = 330 in reach.
        (
            Rect::new(700.0, 330.0, 800.0, 430.0),
            Some([130.0, 0.0]),
            Handle::BottomRight,
            Point::new(221.0, 344.0),
            Rect::new(90.0, 90.0, 220.0, 345.0),
        ),
    ] {
        let mut d = vectorcraft_doc::Document::new(1000.0, 1000.0);
        let l = d.layers[0].id;
        let mut add = |r: Rect| {
            let id = d.alloc_id();
            let wide = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0);
            d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), wide)).unwrap();
            id
        };
        let square = add(Rect::new(100.0, 100.0, 200.0, 200.0));
        add(art);
        let s = Selection { objects: vec![square], ..Default::default() };
        let p = paint();
        let shown = ToolContext { preview_bounds: true, scale_strokes: true, snap_size_reference: marked, ..cx(&d, &s, &p) };
        let bx = OrientedBox::aligned(Rect::new(90.0, 90.0, 210.0, 210.0));
        let a = scale_for_drag(bx.rect, handle, to, false, false);
        // The same with Snap to Grid on and the snap targets going first.
        for grid in [false, true] {
            let c = ToolContext { snap_to_grid: grid, prefer_snap_targets_over_grid: grid, ..shown };
            let got = PointSnap::scaling_selection(&c).snap_scale(&c, &bx, handle, a, false, false).0.transform_rect_bbox(bx.rect);
            let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{handle:?}, marked {marked:?}, grid {grid}: {got:?}, not {want:?}");
        }
    }
}

/// With Snap to Grid on, a resize lands on a marked size in reach only when snap targets go before
/// the grid, also with Smart Guides and Snap to Point off, and on the grid when none is in reach.
#[test]
fn a_marked_size_goes_before_the_grid_when_snap_targets_do() {
    use crate::bbox::scale_for_drag;
    // The guide triangle's left edge is at x = 310, and its top at y = 320.
    let (mut d, rect) = doc_with_rect();
    add_guide_object(&mut d, guide_triangle());
    d.grid = vectorcraft_doc::GridPrefs { spacing: 30.0, subdivisions: 1 };
    let mut s = Selection::default();
    s.set([rect]);
    let p = paint();
    let grid = ToolContext { snap_to_grid: true, snap_size_reference: Some([160.0, 0.0]), ..cx(&d, &s, &p) };
    let preferred = ToolContext { prefer_snap_targets_over_grid: true, ..grid };
    let alone = ToolContext { smart_guides: false, snap_to_point: false, ..preferred };
    let bx = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 200.0));
    let side = |x: f64| (Handle::Right, Point::new(x, 150.0));
    let corner = |y: f64| (Handle::BottomRight, Point::new(261.0, y));
    for (name, c, (handle, to), want) in [
        ("grid", &grid, side(261.0), Point::new(270.0, 200.0)),
        ("marked", &preferred, side(261.0), Point::new(260.0, 200.0)),
        ("marked, no targets", &alone, side(261.0), Point::new(260.0, 200.0)),
        ("out of reach", &preferred, side(236.0), Point::new(240.0, 200.0)),
        // The side a marked width leaves free goes to the art, or stays at the pointer.
        ("marked and art", &preferred, corner(318.5), Point::new(260.0, 320.0)),
        ("marked, no art", &preferred, corner(283.0), Point::new(260.0, 283.0)),
    ] {
        let a = scale_for_drag(bx.rect, handle, to, false, false);
        let got = PointSnap::scaling_selection(c).snap_scale(c, &bx, handle, a, false, false).0.transform_rect_bbox(bx.rect);
        assert!((got.x1 - want.x).abs() < 1e-6 && (got.y1 - want.y).abs() < 1e-6, "{name}: {got:?}, not {want:?}");
    }
}

/// Ruler guides and guide objects locked during a drag keep pulling; hiding the guides stops both.
#[test]
fn a_drag_follows_guides_locked_then_hidden() {
    let (mut d, _) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 455.0));
    add_guide_object(&mut d, guide_triangle());
    let (s, p) = (Selection::default(), paint());
    let shown = cx(&d, &s, &p);
    let locked = ToolContext { guides_pickable: false, ..shown };
    let hidden = guides_hidden(&shown);
    let snap = PointSnap::new(&shown, || Targets::for_drawing(&d, &[], None, None));
    for (c, ruler, object) in [(&shown, 455.0, 310.0), (&locked, 455.0, 310.0), (&hidden, 456.5, 311.5), (&shown, 455.0, 310.0)] {
        assert_eq!(snap.snap(c, Point::new(456.5, 60.0)).0.x, ruler);
        assert_eq!(snap.snap(c, Point::new(311.5, 321.0)).0.x, object);
    }
}

/// Forgetting the guide objects leaves exactly the targets of the same art without them and their
/// order, also where guide objects lie on the art, in front of it and behind it, and the spacing
/// boxes of groups measured without them.
#[test]
fn forgotten_guide_objects_leave_the_art_as_it_was() {
    let (mut d, rect) = doc_with_rect();
    let l = d.layers[0].id;
    // Anchors at the rectangle's sides, behind it: alike in x, so only the order tells them apart.
    let behind = d.alloc_id();
    let diamond = [Point::new(100.0, 150.0), Point::new(150.0, 100.0), Point::new(200.0, 150.0)];
    let diamond = craft_geom::PathData::single(SubPath::polyline(&diamond, true));
    d.insert(Some(l), 0, Node::path(behind, diamond, vectorcraft_doc::Appearance::default_art())).unwrap();
    let group = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::group(group, vec![])).unwrap();
    let member = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(300.0, 100.0, 340.0, 140.0));
    d.insert(Some(group), 0, Node::path(member, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let without = d.clone();
    let on_the_rect = add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)));
    for (parent, at) in [(group, usize::MAX), (l, 0)] {
        let mut copy = d.node(on_the_rect).unwrap().clone();
        copy.id = d.alloc_id();
        d.insert(Some(parent), at, copy).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let mut anchor = Selection::default();
    anchor.anchors.insert(rect, [(0, 0)].into_iter().collect());
    let gather = |d: &Document| {
        let c = cx(d, &s, &p);
        [
            Targets::for_drawing(d, &[], None, None),
            Targets::for_anchor_drag(d, &anchor),
            Targets::for_move(&c, &[]),
            Targets::for_drawing_spacing(&c),
            Targets::for_measure(d, None, None),
        ]
    };
    let (shown, expected) = (cx(&d, &s, &p), gather(&without));
    for (mut t, expected) in gather(&d).into_iter().zip(expected) {
        let gathered = (t.points.len(), t.boxes.clone());
        t.forget_hidden_guides(&ToolContext { guides_pickable: false, ..shown });
        assert_eq!((t.points.len(), t.boxes.clone()), gathered, "locked guides stay");
        t.forget_hidden_guides(&guides_hidden(&shown));
        assert_ne!((t.points.len(), t.boxes.clone()), gathered);
        assert_eq!(t.points, expected.points);
        assert_eq!((t.xs, t.ys), (expected.xs, expected.ys));
        assert_eq!(t.segments, expected.segments);
        assert_eq!(t.sides, expected.sides);
        assert_eq!(t.boxes, expected.boxes);
    }
    let hidden = guides_hidden(&shown);
    let t = ShownTargets::new(Targets::for_move(&hidden, &[]));
    assert_eq!(t.of(&hidden).boxes, Targets::for_move(&cx(&without, &s, &p), &[]).boxes, "hidden from the start");
    assert_eq!(t.of(&shown).boxes, Targets::for_move(&shown, &[]).boxes, "shown again");
}

/// A guide object that does not show itself still counts in its group's bounds, until the guides are
/// hidden.
#[test]
fn spacing_boxes_lose_an_invisible_guide_in_a_group() {
    let (mut d, rect) = doc_with_rect();
    let (l, group) = (d.layers[0].id, d.alloc_id());
    let guide = add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(300.0, 100.0, 340.0, 140.0)));
    d.node_mut(guide).unwrap().visible = false;
    let members = [rect, guide].map(|id| d.remove(id).unwrap());
    d.insert(Some(l), 0, Node::group(group, members.into())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let shown = cx(&d, &s, &p);
    let mut t = Targets::for_move(&shown, &[]);
    assert_eq!(t.boxes, [Rect::new(100.0, 100.0, 340.0, 200.0)]);
    t.forget_hidden_guides(&guides_hidden(&shown));
    assert_eq!(t.boxes, [Rect::new(100.0, 100.0, 200.0, 200.0)]);
}

/// While the guides are hidden, a blend, envelope or repeat that holds a guide object, on a layer or
/// in a group, is measured by the art it still draws: a blend's steps toward a guide key count, and
/// the key does not.
#[test]
fn spacing_boxes_lose_the_guides_in_live_objects() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    let blend = |content| NodeKind::Blend { children: content, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() }) };
    let envelope = |content| NodeKind::Envelope {
        content,
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let repeat = |content| NodeKind::Repeat(RepeatSpec::grid(content, 20.0, 20.0));
    type Live<'a> = &'a dyn Fn(Vec<Arc<Node>>) -> NodeKind;
    // The rectangle (100, 100)–(200, 200) and a guide 300 pt to its right: the blend's two steps
    // are at 100 and 200 pt, and the repeat's three columns are 420 pt apart.
    let cases: [(&str, Live, Rect, Rect); 3] = [
        ("blend", &blend, Rect::new(100.0, 100.0, 500.0, 200.0), Rect::new(100.0, 100.0, 400.0, 200.0)),
        ("envelope", &envelope, Rect::new(100.0, 100.0, 500.0, 200.0), Rect::new(100.0, 100.0, 200.0, 200.0)),
        ("repeat", &repeat, Rect::new(100.0, 100.0, 1340.0, 440.0), Rect::new(100.0, 100.0, 1040.0, 440.0)),
    ];
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6);
    for (name, live, with_guide, art) in cases {
        for grouped in [false, true] {
            let (mut d, rect) = doc_with_rect();
            let guide = add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(400.0, 100.0, 500.0, 200.0)));
            let content = [rect, guide].map(|id| d.remove(id).unwrap()).to_vec();
            let (l, mut node) = (d.layers[0].id, Node::new(d.alloc_id(), live(content)));
            if grouped {
                node = Node::group(d.alloc_id(), vec![Arc::new(node)]);
            }
            let id = node.id;
            d.insert(Some(l), 0, node).unwrap();
            let (s, p) = (Selection::default(), paint());
            let shown = cx(&d, &s, &p);
            let mut t = Targets::for_move(&shown, &[]);
            assert!(matches!(t.boxes[..], [b] if near(b, with_guide)), "{name}, grouped {grouped}: {:?}", t.boxes);
            t.forget_hidden_guides(&guides_hidden(&shown));
            assert!(matches!(t.boxes[..], [b] if near(b, art)), "{name}, grouped {grouped}, hidden: {:?}", t.boxes);
            // An enclosing marquee round that art takes the object.
            let marquee = |c: &ToolContext| crate::select::inside(c, art.inflate(1.0, 1.0), vec![id]);
            assert_eq!(marquee(&shown), [], "{name}, grouped {grouped}: the guide counts");
            assert_eq!(marquee(&guides_hidden(&shown)), [id], "{name}, grouped {grouped}: the guide does not count");
        }
    }
}

/// A repeat of more copies than are drawn out to measure them keeps its box with the guide in it,
/// and a group round it still loses the guide that is a member of its own.
#[test]
fn spacing_boxes_draw_out_no_huge_repeat() {
    let (mut d, rect) = doc_with_rect();
    let guide = Rect::new(400.0, 100.0, 500.0, 200.0);
    let inner = add_guide_object(&mut d, craft_geom::shapes::rectangle(guide));
    let outer = add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)));
    let mut spec = vectorcraft_doc::RepeatSpec::grid([rect, inner].map(|id| d.remove(id).unwrap()).to_vec(), 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (200, 200);
    }
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    let own = repeat.geometric_bounds().unwrap();
    let group = Node::group(d.alloc_id(), vec![d.remove(outer).unwrap(), Arc::new(repeat)]);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    assert!(own.width() > 200.0 * 399.0);
    assert_eq!(object_boxes(&d, &[], true), [own]);
    assert_eq!(object_boxes(&d, &[], false), [own.union(Rect::new(0.0, 0.0, 10.0, 10.0))]);
}

/// Hidden guide objects with more anchors than the targets gather, in front of the art, take none
/// of the art's targets.
#[test]
fn hidden_guide_objects_use_up_none_of_the_arts_targets() {
    let (mut d, _) = doc_with_rect();
    let many: Vec<Point> = (0..=targets::BUDGET).map(|k| Point::new(300.0 + k as f64 * 1e-3, 320.0 + (k % 7) as f64)).collect();
    add_guide_object(&mut d, craft_geom::PathData::single(SubPath::polyline(&many, false)));
    add_guide_object(&mut d, guide_triangle());
    let (s, p) = (Selection::default(), paint());
    let hidden = guides_hidden(&cx(&d, &s, &p));
    assert_eq!(DrawSnap::default().hover(&hidden, Point::new(101.5, 99.0), &[], None), Point::new(100.0, 100.0));
}

#[test]
fn angle_guides_choose_visible_edges_and_keep_crossing_edges() {
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((-20.0, 200.0));
    path.line_to((-10.0, 205.0));
    path.line_to((100.0, 100.0));
    path.line_to((200.0, 150.0));
    angle_guide_path(&mut doc, &path, false);
    let selection = Selection::default();
    let paint = paint();
    let context = ToolContext {
        screen: Some(ScreenFrame {
            origin: Point::ORIGIN,
            right: Vec2::new(1.0, 0.0),
            down: Vec2::new(0.0, 1.0),
            size: (500.0, 500.0),
            bars: (0.0, 0.0),
        }),
        ..cx(&doc, &selection, &paint)
    };
    let targets = Targets::for_angle_guides(&context, &[]);
    let (_, lines) = targets.parallel_edge(&context, Point::new(10.0, 210.0), Point::new(30.0, 220.0)).unwrap();
    assert!(matches!(lines[1], Overlay::Line { a, b, .. } if a == Point::new(100.0, 100.0) && b == Point::new(200.0, 150.0)));
    let rect = Rect::new(0.0, 0.0, 500.0, 500.0);
    assert!(targets::line_visible(Line::new((-10.0, 100.0), (510.0, 360.0)), rect));
    assert!(targets::line_visible(Line::new((0.0, -10.0), (0.0, 510.0)), rect));
    assert!(!targets::line_visible(Line::new((-100.0, 90.0), (90.0, -100.0)), rect), "overlapping bounds need not mean an intersecting edge");
    assert!(!targets::line_visible(Line::new((-10.0, 100.0), (-10.0, 200.0)), rect));
    let moved_view = ToolContext { screen: context.screen.map(|screen| ScreenFrame { origin: Point::new(600.0, 600.0), ..screen }), ..context };
    assert!(targets.parallel_edge(&moved_view, Point::new(10.0, 210.0), Point::new(30.0, 220.0)).is_none());
    let screen = context.screen;
    let mut crossing = BezPath::new();
    crossing.move_to((-10.0, 95.0));
    crossing.line_to((510.0, 355.0));
    angle_guide_path(&mut doc, &crossing, false);
    let context = ToolContext { screen, ..cx(&doc, &selection, &paint) };
    let targets = Targets::for_angle_guides(&context, &[]);
    let (_, lines) = targets.parallel_edge(&context, Point::new(230.0, 215.0), Point::new(270.0, 235.0)).unwrap();
    assert!(matches!(lines[1], Overlay::Line { a, b, .. } if a == Point::new(-10.0, 95.0) && b == Point::new(510.0, 355.0)));
}

#[test]
fn angle_guides_clip_hidden_and_crossing_edges_to_ancestor_masks() {
    let (mut doc, _) = doc_with_rect();
    let layer = doc.layers[0].id;
    let mut visible = BezPath::new();
    visible.move_to((100.0, 300.0));
    visible.line_to((180.0, 340.0));
    let visible_id = angle_guide_path(&mut doc, &visible, false);
    let mask = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Default::default());
    let mask_id = mask.id;
    let mut path = BezPath::new();
    path.move_to((300.0, 300.0));
    path.line_to((380.0, 340.0));
    let child_id = doc.alloc_id();
    let child = Node::path(child_id, craft_geom::PathData::from_bezpath(&path), Default::default());
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(child)]);
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = true;
    }
    doc.insert(Some(layer), 0, group).unwrap();
    let selection = Selection::default();
    let paint = paint();
    let (a, b) = (Point::new(320.0, 280.0), Point::new(360.0, 300.0));
    let context = cx(&doc, &selection, &paint);
    for targets in [Targets::for_angle_guides(&context, &[]), Targets::for_drawing(&doc, &[], None, None)] {
        let (_, lines) = targets.parallel_edge(&context, a, b).unwrap();
        assert!(matches!(lines[1], Overlay::Line { a, b, .. } if a == Point::new(100.0, 300.0) && b == Point::new(180.0, 340.0)), "{lines:?}");
    }
    let mut crossing = BezPath::new();
    crossing.move_to((50.0, 100.0));
    crossing.line_to((250.0, 200.0));
    if let NodeKind::Path { path, .. } = &mut doc.node_mut(child_id).unwrap().kind {
        *path = craft_geom::PathData::from_bezpath(&crossing);
    }
    let context = cx(&doc, &selection, &paint);
    let targets = Targets::for_angle_guides(&context, &[]);
    let (_, lines) = targets.parallel_edge(&context, Point::new(140.0, 140.0), Point::new(160.0, 150.0)).unwrap();
    assert!(
        matches!(lines[1], Overlay::Line { a, b, .. } if a.distance(Point::new(100.0, 125.0)) < 1e-6 && b.distance(Point::new(200.0, 175.0)) < 1e-6),
        "{lines:?}"
    );
    assert!(targets.parallel_edge(&context, a, a).is_none(), "a zero-length tested edge has no angle");
    if let NodeKind::Path { path, .. } = &mut doc.node_mut(mask_id).unwrap().kind {
        *path = Default::default();
    }
    let context = cx(&doc, &selection, &paint);
    let targets = Targets::for_angle_guides(&context, &[visible_id]);
    assert!(targets.parallel_edge(&context, a, b).is_none(), "an empty mask hides every child edge");
}

fn effect_mask_angle_fixture() -> Document {
    let (mut doc, _, art) = doc_with_moved_clip_region();
    let mut edge = BezPath::new();
    edge.move_to((350.0, 425.0));
    edge.line_to((650.0, 475.0));
    if let NodeKind::Path { path, .. } = &mut doc.node_mut(art).unwrap().kind {
        *path = craft_geom::PathData::from_bezpath(&edge);
    }
    doc
}

/// In Preview the mask's effect region (500 to 600) clips the edge. Outline view draws the whole edge,
/// past the mask.
fn assert_effect_mask_angle(lines: [Overlay; 2], outline: bool) {
    let (left, right) = if outline { (350.0, 650.0) } else { (500.0, 600.0) };
    assert!(
        matches!(lines[1], Overlay::Line { a, b, .. }
        if (a.x - left).abs() < 1e-6 && (b.x - right).abs() < 1e-6),
        "outline={outline}: {lines:?}"
    );
}

/// Smart Guides mark an edge that a letter clips only where the letter covers it. Outline view marks all
/// of it, into the hole.
#[test]
fn angle_guides_follow_the_letters_of_a_mask() {
    vectorcraft_doc::hit::set_type_region(vectorcraft_effects::clip_outline);
    let down = Vec2::new(0.0, 20.0);
    let (doc, _, _, [hole, ink]) = doc_masked_by_a_letter(|hole, ink| craft_geom::shapes::line(hole, ink + down));
    let (selection, paint) = (Selection::default(), paint());
    for outline in [false, true] {
        let context = ToolContext { outline, ..cx(&doc, &selection, &paint) };
        let tested = Point::new(200.0, 400.0);
        let (_, lines) =
            Targets::for_angle_guides(&context, &[]).parallel_edge(&context, tested, tested + (ink + down - hole)).expect("the edge shows");
        let Overlay::Line { a, b, .. } = lines[1] else { panic!("{lines:?}") };
        assert_eq!(a.x.max(b.x) > hole.x - 1.0, outline, "outline={outline}: {lines:?}");
    }
}

#[test]
fn angle_guides_effect_masks_follow_outline_mode() {
    let doc = effect_mask_angle_fixture();
    let selection = Selection::default();
    let paint = paint();
    for outline in [false, true] {
        let context = ToolContext { outline, ..cx(&doc, &selection, &paint) };
        let (_, lines) =
            Targets::for_angle_guides(&context, &[]).parallel_edge(&context, Point::new(420.0, 300.0), Point::new(480.0, 310.0)).unwrap();
        assert_effect_mask_angle(lines, outline);
    }
}

#[test]
fn drawing_angle_guides_refresh_effect_masks_when_outline_changes() {
    let doc = effect_mask_angle_fixture();
    let selection = Selection::default();
    let paint = paint();
    let mut snap = DrawSnap::default();
    let (a, b) = (Point::new(420.0, 300.0), Point::new(480.0, 310.0));
    for outline in [false, true, false] {
        let context = ToolContext { outline, ..cx(&doc, &selection, &paint) };
        assert!(!snap.is_current(&context, &[]), "a mode change invalidates cached drawing targets");
        snap.hover(&context, a, &[], None);
        assert_effect_mask_angle(snap.parallel_edge(&context, a, b).unwrap(), outline);
    }
}

#[test]
fn angle_guides_refresh_effect_masks_when_stroke_trimming_changes() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let (mut doc, a, b) = doc_with_stroke_lobe_clip();
    let offset = Vec2::new(-100.0, 0.0);
    let mut path = BezPath::new();
    path.move_to(a + offset);
    path.line_to(b + offset);
    let id = angle_guide_path(&mut doc, &path, false);
    let selection = Selection { objects: vec![id], ..Default::default() };
    let paint = paint();
    let cx = cx(&doc, &selection, &paint);
    let mut snap = DrawSnap::default();
    let mut rotation = RotationEdges::begin(&cx).unwrap();
    with_trim_inner_lobes(false, || {
        snap.hover(&cx, a, &[id], None);
        assert!(snap.parallel_edge(&cx, a, b).is_some());
        assert!(rotation.overlays(&cx, Affine::IDENTITY, false).is_some());
    });
    with_trim_inner_lobes(true, || {
        snap.hover(&cx, a, &[id], None);
        assert!(snap.parallel_edge(&cx, a, b).is_none());
        assert!(rotation.overlays(&cx, Affine::IDENTITY, false).is_none());
    });
}

/// The targets gathered for a hover and for a rotation stay while nothing changes, and are gathered again
/// after a change of the fonts, plug-ins or placed files, which can change the art and what clips it.
#[test]
fn targets_are_gathered_again_after_a_change_outside_the_document() {
    let _held = hold_outside_inputs();
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((300.0, 300.0));
    path.line_to((380.0, 340.0));
    let id = angle_guide_path(&mut doc, &path, false);
    let selection = Selection { objects: vec![id], ..Default::default() };
    let paint = paint();
    let cx = cx(&doc, &selection, &paint);
    HELD_OUTSIDE_INPUTS.set(Some((1, 0)));
    let (mut snap, mut rotation) = (DrawSnap::default(), RotationEdges::begin(&cx).unwrap());
    snap.hover(&cx, Point::new(101.0, 101.0), &[], None);
    let mut copy_guides = || rotation.overlays(&cx, Affine::IDENTITY, true).is_some();
    assert_eq!([snap.is_current(&cx, &[]), copy_guides()], [true, true]);
    rotation.copy_targets = Some(Targets::default());
    let mut copy_guides = || rotation.overlays(&cx, Affine::IDENTITY, true).is_some();
    assert_eq!([snap.is_current(&cx, &[]), copy_guides()], [true, false], "the targets kept");
    let settings = super::SnapSettings::of(&cx);
    HELD_OUTSIDE_INPUTS.set(Some((2, 0)));
    assert_eq!([snap.is_current(&cx, &[]), copy_guides()], [false, true]);
    assert!(settings != super::SnapSettings::of(&cx), "a point snapped before does not stand for a click now");
}

#[test]
fn angle_guides_effect_masks_follow_isolation_scope() {
    let mut doc = effect_mask_angle_fixture();
    let layer = doc.layers[0].id;
    if let NodeKind::Layer { preview, .. } = &mut doc.node_mut(layer).unwrap().kind {
        *preview = false;
    }
    let selection = Selection::default();
    let paint = paint();
    let (a, b) = (Point::new(420.0, 300.0), Point::new(480.0, 310.0));
    let group = doc.layers[0].children().unwrap().iter().find(|n| n.clips()).unwrap().id;
    for isolation in [None, Some(group), Some(layer)] {
        for outline in [false, true] {
            let context = ToolContext { isolation, outline, ..cx(&doc, &selection, &paint) };
            let (_, lines) = Targets::for_angle_guides(&context, &[]).parallel_edge(&context, a, b).unwrap();
            assert_effect_mask_angle(lines, outline || isolation.is_none());
        }
    }
}

#[test]
fn path_snapping_keeps_segments_without_collecting_angle_guides() {
    let (mut doc, _) = doc_with_rect();
    let mut path = BezPath::new();
    path.move_to((300.0, 300.0));
    path.line_to((500.0, 400.0));
    angle_guide_path(&mut doc, &path, false);
    let selection = Selection::default();
    let paint = paint();
    let context = cx(&doc, &selection, &paint);
    let moved = Targets::for_move_by_anchor(&context, &[]);
    let dragged = Targets::for_anchor_drag(&doc, &selection);
    for targets in [moved, dragged] {
        assert!(targets.angle_segments.is_empty());
        let held = Point::new(440.0, 371.0);
        let (snapped, _) = targets.snap_onto_path(held, Rect::from_points(held, held), 4.0, None).unwrap();
        assert!(snapped.distance(Point::new(440.4, 370.2)) < 1e-6, "{snapped:?}");
    }
}

#[test]
fn drawing_angle_guides_refresh_effect_masks_when_isolation_changes() {
    let mut doc = effect_mask_angle_fixture();
    let layer = doc.layers[0].id;
    if let NodeKind::Layer { preview, .. } = &mut doc.node_mut(layer).unwrap().kind {
        *preview = false;
    }
    let selection = Selection::default();
    let paint = paint();
    let mut snap = DrawSnap::default();
    let mut settings = None;
    let (a, b) = (Point::new(420.0, 300.0), Point::new(480.0, 310.0));
    for isolation in [None, Some(layer), None] {
        let context = ToolContext { isolation, ..cx(&doc, &selection, &paint) };
        let current = super::SnapSettings::of(&context);
        assert!(settings.as_ref().is_none_or(|previous| *previous != current), "isolation changes invalidate cached hover settings");
        settings = Some(current);
        assert!(!snap.is_current(&context, &[]), "isolation changes invalidate cached drawing targets");
        snap.hover(&context, a, &[], None);
        assert_effect_mask_angle(snap.parallel_edge(&context, a, b).unwrap(), isolation.is_none());
    }
}

/// `d` with `path` on top of its first layer, and the path's id.
fn with_path(mut d: Document, path: craft_geom::PathData) -> (Document, NodeId) {
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), usize::MAX, Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    (d, id)
}

/// A line from `a` to `b` and on to (480, 470), so the middle of its first segment is not the center
/// of its bounds.
fn bent_line(a: Point, b: Point) -> craft_geom::PathData {
    craft_geom::PathData::single(SubPath::polyline(&[a, b, Point::new(480.0, 470.0)], false))
}

/// A drawn point lands on the middle of a path segment ("midpoint"): halfway between the ends of a
/// straight one, and halfway along the length of a curve, which is not halfway through its
/// parameter. Elsewhere along the segment it lands on the path.
#[test]
fn drawn_points_land_halfway_along_a_segment() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(460.0, 330.0));
    let curve = craft_geom::kurbo::CubicBez::new((250.0, 60.0), (260.0, 20.0), (280.0, 20.0), (450.0, 60.0));
    let mut path = BezPath::new();
    path.move_to(curve.p0);
    path.curve_to(curve.p1, curve.p2, curve.p3);
    let (d, _) = with_path(Document::new(500.0, 500.0), bent_line(a, b));
    let (d, _) = with_path(d, craft_geom::PathData::from_bezpath(&path));
    let (s, p) = (Selection::default(), paint());
    let t = Targets::for_drawing(&d, &[], None, None).styled(&cx(&d, &s, &p));
    let (q, ov) = t.snap_point(Point::new(381.5, 366.0), 4.0);
    assert_eq!((q, labels(&ov)), (Point::new(380.0, 365.0), vec!["midpoint"]));
    let (_, ov) = t.snap_point(a.lerp(b, 0.7) + Vec2::new(0.0, 1.0), 4.0);
    assert_eq!(labels(&ov), ["path"]);

    // Halfway along the curve, by adding up short chords.
    let points: Vec<Point> = (0..=20_000).map(|i| curve.eval(f64::from(i) / 20_000.0)).collect();
    let length: f64 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut walked = 0.0;
    let half = points
        .windows(2)
        .find_map(|w| {
            walked += w[0].distance(w[1]);
            (walked >= length / 2.0).then_some(w[1])
        })
        .unwrap();
    let (q, ov) = t.snap_point(half + Vec2::new(0.5, 1.5), 4.0);
    assert!(q.distance(half) < 0.05, "{q:?} vs {half:?}");
    assert_eq!(labels(&ov), ["midpoint"]);
    let (_, ov) = t.snap_point(curve.eval(0.5) + Vec2::new(0.0, 1.0), 4.0);
    assert_eq!(labels(&ov), ["path"], "halfway through the parameter");
}

/// An anchor, a crossing and the foot of a perpendicular in reach win over a midpoint nearer the
/// pointer, and the midpoint of a path farther away does not pull the point off the path it is on.
#[test]
fn a_midpoint_gives_way_to_the_other_points_on_paths() {
    let line = |a: (f64, f64), b: (f64, f64)| craft_geom::shapes::line(a.into(), b.into());
    let (s, p) = (Selection::default(), paint());
    let snap = |d: &Document, at: (f64, f64), from: Option<Point>| {
        let c = cx(d, &s, &p);
        let leave = from.map(|f| Leave::segment(&c, f, false));
        let (q, ov) = PointSnap::new(&c, || Targets::for_drawing(d, &[], None, None)).snap_from(&c, at.into(), leave.as_ref());
        (q, labels(&ov).join(" "))
    };
    // The rectangle's right side has its middle at (200, 150).
    let (rect, _) = doc_with_rect();
    assert_eq!(snap(&rect, (201.0, 150.5), None), (Point::new(200.0, 150.0), "midpoint".into()));
    let (anchor, _) = with_path(rect.clone(), line((203.0, 149.0), (260.0, 120.0)));
    assert_eq!(snap(&anchor, (201.0, 150.0), None), (Point::new(203.0, 149.0), "anchor".into()));
    let (crossing, _) = with_path(rect.clone(), line((180.0, 152.0), (260.0, 152.0)));
    assert_eq!(snap(&crossing, (201.0, 150.5), None), (Point::new(200.0, 152.0), "intersect".into()));
    let (q, label) = snap(&rect, (201.0, 150.5), Some(Point::new(300.0, 153.0)));
    assert!(q.distance(Point::new(200.0, 153.0)) < 1e-6, "{q:?}");
    assert_eq!(label, "perpendicular");
    let (beside, _) = with_path(rect, line((202.0, 90.0), (202.0, 170.0)));
    assert_eq!(snap(&beside, (201.6, 150.5), None), (Point::new(202.0, 150.5), "path".into()));
}

/// An image, a placed file, area type and a symbol instance, each 100 by 60 from its own origin
/// and placed by `xf`, in a document of its own.
fn boxed_objects(xf: Affine) -> Vec<(&'static str, Document)> {
    let frame = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
    let image = vectorcraft_doc::ImageObject { key: "k".into(), width: 100, height: 60, xf, link: None, placement: Default::default(), pixels: None };
    let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "A", vectorcraft_doc::CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame: frame.clone() };
    text.xf = xf;
    let instance = NodeKind::SymbolInstance { symbol: "Card".into(), xf };
    let mut objects: Vec<_> = [("image", NodeKind::Image(Box::new(image))), ("type", NodeKind::Text(Box::new(text))), ("symbol", instance)]
        .into_iter()
        .map(|(name, kind)| {
            let mut d = Document::new(500.0, 500.0);
            let art = Node::path(NodeId(0), frame.clone(), vectorcraft_doc::Appearance::default_art());
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(art) });
            let (l, id) = (d.layers[0].id, d.alloc_id());
            d.insert(Some(l), 0, Node::new(id, kind)).unwrap();
            (name, d)
        })
        .collect();
    let mut placed = Document::new(500.0, 500.0);
    let id = add_linked_page(&mut placed, Rect::new(0.0, 0.0, 100.0, 60.0), "card.pdf");
    placed.node_mut(id).unwrap().transform(xf, false);
    objects.push(("placed file", placed));
    objects
}

/// [`boxed_objects`] turned 30° about their top left corners at (300, 300), and the corners of
/// their boxes, in order.
fn turned_objects() -> (Vec<(&'static str, Document)>, [Point; 4]) {
    let xf = Affine::translate((300.0, 300.0)) * Affine::rotate(30f64.to_radians());
    let (along, down) = (Vec2::new(3f64.sqrt() / 2.0, 0.5), Vec2::new(-0.5, 3f64.sqrt() / 2.0));
    let at = Point::new(300.0, 300.0);
    (boxed_objects(xf), [at, at + along * 100.0, at + along * 100.0 + down * 60.0, at + down * 60.0])
}

/// The corners of a turned image, placed file, text object and symbol instance are points a drawn
/// point lands on ("corner") and lines up with. It lands on the middles of their sides too
/// ("midpoint"). The rest of a side does not pull. A box turned a quarter has its corners on the lines of its
/// bounds, so it gives none of its own.
#[test]
fn drawn_points_land_on_the_corners_and_side_middles_of_turned_objects() {
    let (s, p) = (Selection::default(), paint());
    let (objects, [_, b, c, _]) = turned_objects();
    for (name, d) in &objects {
        let t = Targets::for_drawing(d, &[], None, None).styled(&cx(d, &s, &p));
        let (q, ov) = t.snap_point(c + Vec2::new(1.5, 2.0), 4.0);
        assert!(q.distance(c) < 1e-9, "{name}: {q:?} vs {c:?}");
        assert_eq!(labels(&ov), ["corner"], "{name}");
        let middle = b.midpoint(c);
        let (q, ov) = t.snap_point(middle + Vec2::new(1.5, -1.0), 4.0);
        assert!(q.distance(middle) < 1e-9, "{name}: {q:?} vs {middle:?}");
        assert_eq!(labels(&ov), ["midpoint"], "{name}");
        let quarter = b.lerp(c, 0.25) + Vec2::new(1.0, 0.0);
        assert_eq!(t.snap_point(quarter, 4.0).0, quarter, "{name}: elsewhere on the side");
        // Far to the right, in line with the corner.
        let (q, _) = t.snap_point(Point::new(450.0, b.y - 2.0), 4.0);
        assert!((q.y - b.y).abs() < 1e-9, "{name}: {q:?} is not in line with {b:?}");
    }
    let quarter_turn = Affine::translate((300.0, 300.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2);
    for (name, d) in &boxed_objects(quarter_turn) {
        let t = Targets::for_drawing(d, &[], None, None).styled(&cx(d, &s, &p));
        assert_eq!(labels(&t.snap_point(Point::new(301.0, 401.0), 4.0).1), ["align"], "{name}");
    }
}

/// The corners of turned objects are capped on their own, so a path behind many of them still pulls
/// a drawn point and still gives its parallel edge guide.
#[test]
fn many_turned_objects_leave_the_paths_behind_them_as_targets() {
    let (objects, _) = turned_objects();
    let (_, mut d) = objects.into_iter().find(|(name, _)| *name == "image").unwrap();
    let kind = d.layers[0].children().unwrap()[0].kind.clone();
    let children: Vec<Arc<Node>> = (0..targets::BUDGET / 4).map(|_| Arc::new(Node::new(d.alloc_id(), kind.clone()))).collect();
    let (l, group) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), usize::MAX, Node::new(group, NodeKind::Group { children, clip: false })).unwrap();
    let (a, b) = (Point::new(100.0, 400.0), Point::new(200.0, 340.0));
    let mut line = BezPath::new();
    line.move_to(a);
    line.line_to(b);
    angle_guide_path(&mut d, &line, false);
    let (s, p) = (Selection::default(), paint());
    let context = cx(&d, &s, &p);
    let t = Targets::for_drawing(&d, &[], None, None);
    assert_eq!(t.points.iter().filter(|(_, k)| *k == Kind::Corner).count(), targets::BUDGET, "the corners stay capped");
    assert_eq!(labels(&t.snap_point(a.lerp(b, 0.7) + Vec2::new(0.0, 1.0), 4.0).1), ["path"]);
    let up = Vec2::new(0.0, -200.0);
    assert!(Targets::for_angle_guides(&context, &[]).parallel_edge(&context, a + up, b + up).is_some());
}

/// A path in front that uses up the anchors the targets gather leaves the corners and side middles
/// of the turned objects behind it as targets, but not their upright bounds.
#[test]
fn a_path_with_the_last_anchors_leaves_the_turned_objects_behind_it_as_targets() {
    let mut far = BezPath::new();
    far.move_to((2000.0, 2000.0));
    for k in 1..targets::BUDGET {
        far.line_to((2000.0 + k as f64, 2000.0 + (k % 2) as f64));
    }
    let far = craft_geom::PathData::from_bezpath(&far);
    let (s, p) = (Selection::default(), paint());
    let (objects, [_, b, c, _]) = turned_objects();
    for (name, mut d) in objects {
        let (l, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(l), usize::MAX, Node::path(id, far.clone(), vectorcraft_doc::Appearance::default_art())).unwrap();
        let gathered = [
            ("drawing", Targets::for_drawing(&d, &[], None, None)),
            ("measuring", Targets::for_measure(&d, None, None)),
            ("reference point", Targets::for_reference_point(&cx(&d, &s, &p))),
        ];
        for (what, t) in gathered {
            assert_eq!(t.points.iter().filter(|(_, k)| *k == Kind::Anchor).count(), targets::BUDGET, "{name}, {what}");
            for (want, label) in [(c, "corner"), (b.midpoint(c), "midpoint")] {
                let (q, ov) = t.snap_point(want + Vec2::new(1.5, 1.0), 4.0);
                assert!(q.distance(want) < 1e-9, "{name}, {what}: {q:?} vs {want:?}");
                assert_eq!(labels(&ov), [label], "{name}, {what}");
            }
            assert!(t.xs.iter().all(|(x, _, k)| *k != Kind::Edge || *x >= 2000.0), "{name}, {what}: the bounds stay capped");
        }
    }
    // The corners of one that is not turned stay too, for moved art alone, and its bounds do not.
    for (name, mut d) in boxed_objects(Affine::translate((300.0, 300.0))) {
        let (l, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(l), usize::MAX, Node::path(id, far.clone(), vectorcraft_doc::Appearance::default_art())).unwrap();
        let t = Targets::for_move_by_anchor(&cx(&d, &s, &p), &[]);
        assert_eq!(t.upright_corners.len(), 4, "{name}");
        assert!(!t.xs.iter().any(|(x, ..)| (300.0..=400.0).contains(x)), "{name}: the bounds stay capped");
    }
}

/// A curve that runs along a straight line and doubles back on it has its middle halfway along the
/// way it runs, not halfway between its ends.
#[test]
fn drawn_points_land_halfway_along_a_curve_that_doubles_back() {
    let mut path = BezPath::new();
    path.move_to((300.0, 400.0));
    path.curve_to((450.0, 400.0), (300.0, 400.0), (400.0, 400.0));
    path.line_to((450.0, 470.0));
    let (d, _) = with_path(Document::new(500.0, 500.0), craft_geom::PathData::from_bezpath(&path));
    let t = Targets::for_drawing(&d, &[], None, None);
    // x(t) = 300 + 450t(1-t)² + 100t³ runs to 371.24, back to 362.65 and on to 400: 117.18 long.
    let (q, ov) = t.snap_point(Point::new(360.0, 401.0), 4.0);
    assert!((q.x - 358.59).abs() < 0.05 && (q.y - 400.0).abs() < 1e-6, "{q:?}");
    assert_eq!(labels(&ov), ["midpoint"]);
    assert_eq!(labels(&t.snap_point(Point::new(345.0, 401.0), 4.0).1), ["path"]);
}

/// The box corners of a turned symbol instance of round art, which lie outside the bounds of the
/// art, pull a drawn point and the reference point.
#[test]
fn box_corners_outside_the_bounds_of_round_art_are_targets() {
    let mut d = Document::new(500.0, 500.0);
    let round = craft_geom::shapes::ellipse(Rect::new(-50.0, -50.0, 50.0, 50.0));
    let art = Node::path(NodeId(0), round, vectorcraft_doc::Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Disc".into(), art: Arc::new(art) });
    let xf = Affine::translate((300.0, 300.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Disc".into(), xf })).unwrap();
    let corner = Point::new(300.0 + 50.0 * 2f64.sqrt(), 300.0);
    let (at, view) = (corner + Vec2::new(1.0, 1.0), Rect::new(360.0, 280.0, 400.0, 320.0));
    let (q, _) = Targets::for_drawing(&d, &[], Some(view), None).snap_point(at, 4.0);
    assert!(q.distance(corner) < 1e-9, "a drawn point with the art out of view: {q:?}");
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let (q, ov) = snap_reference_point(&cx(&d, &s, &p), at);
    assert!(q.distance(corner) < 1e-9, "{q:?}");
    assert_eq!(labels(&ov), ["corner"]);
}

/// The corners of turned type in perspective are those of its own box, drawn through the
/// perspective.
#[test]
fn drawn_points_land_on_the_corners_of_turned_type_in_perspective() {
    let (objects, [_, _, c, _]) = turned_objects();
    let (_, mut d) = objects.into_iter().find(|(name, _)| *name == "type").unwrap();
    let id = d.layers[0].children().unwrap()[0].id;
    let mut perspective = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
    perspective.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0005, 0.0, 1.0]);
    d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(perspective));
    let drawn = Point::new(c.x / (1.0 + 0.0005 * c.x), c.y / (1.0 + 0.0005 * c.x));
    let (q, ov) = Targets::for_drawing(&d, &[], None, None).snap_point(drawn + Vec2::new(1.0, 1.0), 4.0);
    assert!(q.distance(drawn) < 1e-9, "{q:?} vs {drawn:?}");
    assert_eq!(labels(&ov), ["corner"]);
}

/// A hover or press names the snapped object, including the path being drawn. At a crossing it
/// names the nearer path. A side midpoint names its box. A drag or alignment alone names nothing.
/// Changing snap settings clears the hover's object.
#[test]
fn a_drawn_point_names_the_object_it_landed_on() {
    let (d, rect) = doc_with_rect();
    let (d, line) = with_path(d, craft_geom::shapes::line(Point::new(150.0, 50.0), Point::new(150.0, 250.0)));
    // A line through the artboard's center, (250, 250), which lies on neither its end nor its middle.
    let (d, through) = with_path(d, craft_geom::shapes::line(Point::new(250.0, 230.0), Point::new(250.0, 330.0)));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let named = |snap: &DrawSnap, at: Point| snap.hover_object(&c, at).map(|h| h.id);
    let mut snap = DrawSnap::default();
    for (at, want) in [
        (Point::new(170.0, 101.0), Some(rect)),
        (Point::new(151.0, 220.0), Some(line)),
        (Point::new(151.0, 102.0), Some(line)),
        (Point::new(152.0, 101.0), Some(rect)),
        (Point::new(251.0, 310.0), Some(through)),
        (Point::new(251.0, 251.0), None),
        (Point::new(300.0, 101.0), None),
        (Point::new(350.0, 370.0), None),
    ] {
        snap.hover(&c, at, &[], None);
        assert_eq!(named(&snap, at), want, "hover at {at:?}");
        snap.press(&c, at, &[], None);
        assert_eq!(named(&snap, at), want, "press at {at:?}");
        snap.drag(&c, at, None);
        assert_eq!(named(&snap, at), None, "drag at {at:?}");
    }
    let on_line = Point::new(151.0, 220.0);
    snap.hover(&c, on_line, &[line], None);
    assert_eq!(named(&snap, on_line), Some(line), "a segment of the path being drawn");
    assert_eq!(named(&snap, Point::new(f64::NAN, on_line.y)), None);
    assert_eq!(named(&snap, Point::new(on_line.x, f64::NAN)), None);
    let pixels = ToolContext { snap_to_pixel: true, ..c };
    assert!(snap.hover_object(&pixels, on_line).is_none(), "Snap to Pixel turned on");
    let disabled = ToolContext { smart_guides: false, snap_to_point: false, ..c };
    assert!(snap.hover_object(&disabled, on_line).is_none(), "Smart Guides and Snap to Point turned off");
    snap.clear();
    assert_eq!(named(&snap, on_line), None, "cleared");

    let (objects, [a, b, ..]) = turned_objects();
    let middle = a.midpoint(b);
    assert!(!objects.is_empty());
    for (what, d) in &objects {
        let id = d.layers[0].children().unwrap()[0].id;
        let (c, mut snap) = (cx(d, &s, &p), DrawSnap::default());
        snap.hover(&c, middle, &[], None);
        assert_eq!(snap.hover_object(&c, middle).map(|h| h.id), Some(id), "{what}");
    }
}

/// Where a path's anchor lies on the artboard's center, the center gives the snap, so the point names no
/// object, also when Shift slides it there. Snap to Point alone snaps to the anchor and names its path.
#[test]
fn a_point_on_the_artboards_center_names_no_path_that_ends_there() {
    let center = Point::new(250.0, 250.0);
    let (d, path) = with_path(Document::new(500.0, 500.0), craft_geom::shapes::line(center, Point::new(330.0, 290.0)));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let anchors = ToolContext { smart_guides: false, ..c };
    let level = Leave::segment(&c, Point::new(40.0, 250.0), true);
    for (c, at, from, want) in [
        (&c, Point::new(251.0, 251.0), None, None),
        (&c, Point::new(248.0, 251.0), Some(&level), None),
        (&anchors, Point::new(251.0, 251.0), None, Some(path)),
    ] {
        let mut snap = DrawSnap::default();
        let q = snap.hover(c, at, &[], from);
        assert!(q.distance(center) < 1e-9, "{q:?}");
        assert_eq!(snap.hover_object(c, at).map(|h| h.id), want, "at {at:?}");
    }
}

/// The landed point counts only while the pointer, the document and the snap settings are those of the
/// hover, also where it landed on no object.
#[test]
fn a_landed_point_counts_only_for_the_hover_that_gave_it() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let (at, center) = (Point::new(251.0, 251.0), Point::new(250.0, 250.0));
    let mut snap = DrawSnap::default();
    assert_eq!(snap.landed(&c, at), None);
    snap.hover(&c, at, &[], None);
    assert_eq!((snap.landed(&c, at), snap.hover_object(&c, at)), (Some(center), None));
    assert_eq!(snap.landed(&c, Point::new(253.0, 251.0)), None, "the pointer moved");
    assert_eq!(snap.landed(&ToolContext { revision: (0, 1), ..c }, at), None, "the document changed");
    assert_eq!(snap.landed(&ToolContext { snap_to_pixel: true, ..c }, at), None, "a snap setting changed");
    snap.drag(&c, at, None);
    assert_eq!(snap.landed(&c, at), None, "a drag");
    snap.press(&c, at, &[], None);
    assert_eq!(snap.landed(&c, at), Some(center), "a press");
    snap.clear();
    assert_eq!(snap.landed(&c, at), None, "cleared");
}

/// Current targets that hold all the art near a point rule out an anchor or a segment there. Others rule
/// out none.
#[test]
fn only_current_and_complete_targets_rule_out_an_anchor() {
    let (d, rect) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let (near, away) = (Point::new(203.0, 97.0), Point::new(320.0, 330.0));
    let mut snap = DrawSnap::default();
    assert!(snap.may_have_anchor_near(&c, away, 5.0), "no targets yet");
    snap.hover(&c, away, &[], None);
    let side = Point::new(203.0, 130.0);
    assert_eq!([near, side, away].map(|q| snap.may_have_anchor_near(&c, q, 5.0)), [true, false, false]);
    assert_eq!([near, side, away].map(|q| snap.may_have_segment_near(&c, q, 5.0, |_| true)), [true, true, false]);
    assert!(!snap.may_have_segment_near(&c, side, 5.0, |id| id != rect), "a path that does not count");
    let anchors = ToolContext { smart_guides: false, ..c };
    let mut to_point = DrawSnap::default();
    to_point.hover(&anchors, away, &[], None);
    assert!(!to_point.may_have_anchor_near(&anchors, away, 5.0));
    assert!(to_point.may_have_segment_near(&anchors, away, 5.0, |_| true), "Snap to Point gathers no segments");
    let (many, _) = doc_with_rect_over_many_anchors();
    let crowded = ToolContext { doc: &many, ..c };
    let mut cut = DrawSnap::default();
    cut.hover(&crowded, Point::new(20.0, 480.0), &[], None);
    assert!(cut.may_have_anchor_near(&crowded, Point::new(20.0, 480.0), 5.0), "more anchors than the targets hold");
    // Art just outside the window gives no targets.
    let window = ToolContext { screen: turned_view(0.0), ..c };
    snap.hover(&window, away, &[], None);
    let edge = Point::new(2.0, 330.0);
    assert_eq!([edge, away].map(|q| snap.may_have_anchor_near(&window, q, 5.0)), [true, false], "by the window's edge");
    snap.hover(&c, away, &[], None);
    assert!(snap.may_have_anchor_near(&ToolContext { revision: (0, 1), ..c }, away, 5.0), "another revision");
    let scoped = ToolContext { snap_scope: SnapScope { artboard: None, isolated: Some(rect) }, ..c };
    snap.hover(&scoped, away, &[], None);
    assert!(snap.may_have_anchor_near(&scoped, away, 5.0), "a limited scope");
}

#[test]
fn hiding_a_guide_preserves_the_visible_paths_snap_owners() {
    let shared = Point::new(300.0, 100.0);
    let (mut d, path) = with_path(Document::new(500.0, 500.0), craft_geom::shapes::line(shared, Point::new(300.0, 260.0)));
    let guide = add_guide_object(&mut d, craft_geom::shapes::line(Point::new(180.0, 100.0), shared));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut targets = Targets::for_drawing(&d, &[], None, None).styled(&c);
    let on_guide = Point::new(210.0, 101.0);
    let near_shared = Point::new(301.0, 101.0);
    let hit = |t: &Targets, at| t.drawing_hit(at, None, c.snap_tol(), c.snaps_to_stroke_edges());
    assert_eq!(hit(&targets, on_guide).3, Some(guide));
    assert_eq!(hit(&targets, near_shared).3, Some(guide));

    targets.forget_hidden_guides(&guides_hidden(&c));
    let (q, guides, _, owner) = hit(&targets, Point::new(301.0, 140.0));
    assert!(q.distance(Point::new(300.0, 140.0)) < 1e-9, "{q:?}");
    assert_eq!((labels(&guides), owner), (vec!["path"], Some(path)));
    let (q, guides, _, owner) = hit(&targets, near_shared);
    assert_eq!((q, labels(&guides), owner), (shared, vec!["anchor"], Some(path)));
    assert_eq!(hit(&targets, on_guide).3, None);
}

#[test]
fn a_perpendicular_snap_names_the_path_it_touches() {
    let (d, path) = with_path(Document::new(500.0, 500.0), craft_geom::shapes::line(Point::new(200.0, 100.0), Point::new(200.0, 220.0)));
    let (d, nearer) = with_path(d, craft_geom::shapes::line(Point::new(194.0, 100.0), Point::new(209.0, 220.0)));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let leave = Leave::segment(&c, Point::new(300.0, 175.0), false);
    let at = Point::new(203.0, 177.0);
    let mut snap = DrawSnap::default();
    snap.hover(&c, at, &[], None);
    assert_eq!(snap.hover_object(&c, at).map(|h| h.id), Some(nearer));
    let q = snap.hover(&c, at, &[], Some(&leave));
    assert!(q.distance(Point::new(200.0, 175.0)) < 1e-9, "{q:?}");
    assert_eq!(labels(snap.guides()), ["perpendicular"]);
    assert_eq!(snap.hover_object(&c, at).map(|h| h.id), Some(path));
}

/// A point that Shift keeps on its angle names the object whose anchor it slides onto, and none where
/// it only lines up with one.
#[test]
fn a_shift_constrained_point_names_the_object_it_slides_onto() {
    let (d, rect) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    for (from, at, landed, want) in [
        (Point::new(40.0, 100.0), Point::new(98.0, 101.0), Point::new(100.0, 100.0), Some(rect)),
        (Point::new(40.0, 60.0), Point::new(98.0, 61.0), Point::new(100.0, 60.0), None),
    ] {
        let mut snap = DrawSnap::default();
        let q = snap.hover(&c, at, &[], Some(&Leave::segment(&c, from, true)));
        assert!(q.distance(landed) < 1e-9, "{q:?}");
        assert_eq!(snap.hover_object(&c, at).map(|h| h.id), want, "from {from:?}");
    }
}

#[test]
fn a_side_midpoint_names_the_turned_image() {
    let (objects, [a, b, ..]) = turned_objects();
    let (_, d) = objects.into_iter().find(|(name, _)| *name == "image").unwrap();
    let image = d.layers[0].children().unwrap()[0].id;
    let middle = a.midpoint(b);
    let across = (b - a).normalize().turn_90();
    let (d, _) = with_path(d, craft_geom::shapes::line(middle - across * 20.0, middle + across * 60.0));
    let (s, paint) = (Selection::default(), paint());
    let c = cx(&d, &s, &paint);
    let mut snap = DrawSnap::default();
    let p = middle + across;
    assert!(snap.hover(&c, p, &[], None).distance(middle) < 1e-9);
    assert_eq!(labels(snap.guides()), ["midpoint"]);
    assert_eq!(snap.hover_object(&c, p).map(|h| h.id), Some(image));
}

/// A side of no length has no middle.
#[test]
fn a_segment_without_a_length_has_no_midpoint() {
    let (at, p) = (Point::new(300.0, 300.0), Point::new(301.0, 301.0));
    for (end, lands) in [(at, p), (Point::new(302.0, 300.0), Point::new(301.0, 300.0))] {
        let mut t = Targets::default();
        t.sides.push((Rect::from_points(at, end), PathSeg::Line(Line::new(at, end))));
        assert_eq!(t.snap_point(p, 4.0).0, lands, "to {end:?}");
    }
}

/// The corners of turned point type are those of its own box.
#[test]
fn drawn_points_land_on_the_corners_of_turned_point_type() {
    let (d, t) = glyph_doc("Hello", 30f64.to_radians());
    let r = t.local_bounds();
    let corner = t.xf * Point::new(r.x1, r.y1);
    let (q, ov) = Targets::for_drawing(&d, &[], None, None).snap_point(corner + Vec2::new(1.0, -1.5), 4.0);
    assert!(q.distance(corner) < 1e-9, "{q:?} vs {corner:?}");
    assert_eq!(labels(&ov), ["corner"]);
}

/// A symbol instance lines up by the bounds of its art, for a drawn point and between the objects a
/// moved selection spaces itself evenly with.
#[test]
fn a_symbol_instance_is_a_target_where_its_art_is_drawn() {
    let objects = boxed_objects(Affine::translate((300.0, 300.0)));
    let (_, d) = objects.iter().find(|(name, _)| *name == "symbol").unwrap();
    let t = Targets::for_drawing(d, &[], None, None);
    assert_eq!(t.snap_point(Point::new(402.0, 450.0), 4.0).0, Point::new(400.0, 450.0), "the right edge");
    assert_eq!(t.snap_point(Point::new(351.0, 331.0), 4.0).0, Point::new(350.0, 330.0), "the center");
    assert_eq!(object_boxes(d, &[], false), [Rect::new(300.0, 300.0, 400.0, 360.0)]);
}

/// The end of a measurement and a dragged direction handle land on the middle of a segment, but not
/// elsewhere on a path. The segments of the path whose handle is dragged give no middles.
#[test]
fn measurements_and_handles_land_on_midpoints_but_not_along_paths() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(460.0, 330.0));
    let (d, rect) = doc_with_rect();
    let (d, line) = with_path(d, bent_line(a, b));
    let (middle, beside) = (Point::new(381.5, 366.0), a.lerp(b, 0.7) + Vec2::new(0.0, 1.0));
    for (name, t) in [("measurement", Targets::for_measure(&d, None, None)), ("handle", Targets::for_handle(&d, rect))] {
        let (q, ov) = t.snap_point(middle, 4.0);
        assert_eq!((q, labels(&ov)), (Point::new(380.0, 365.0), vec!["midpoint"]), "{name}");
        assert_eq!(t.snap_point(beside, 4.0).0, beside, "{name}");
    }
    assert_eq!(Targets::for_handle(&d, line).snap_point(middle, 4.0).0, middle, "its own segment");
}

/// With Smart Guides off, Snap to Point lands on anchors and on no box corner or midpoint, and the
/// Knife's straight cut lands on midpoints of paths and on nothing of a turned image.
#[test]
fn snap_to_point_and_the_knife_leave_turned_boxes_alone() {
    let (objects, [_, b, c, _]) = turned_objects();
    let (_, d) = objects.into_iter().find(|(name, _)| *name == "image").unwrap();
    let (d, _) = with_path(d, craft_geom::shapes::line(Point::new(100.0, 400.0), Point::new(200.0, 340.0)));
    let (s, p) = (Selection::default(), paint());
    let smart = cx(&d, &s, &p);
    let points = ToolContext { smart_guides: false, ..smart };
    let mut snap = DrawSnap::default();
    let (corner, side) = (c + Vec2::new(1.0, 1.0), b.midpoint(c) + Vec2::new(1.0, 0.0));
    for at in [corner, side] {
        assert_ne!(snap.press(&smart, at, &[], None), at, "CONTROL: Smart Guides snap {at:?}");
        assert_eq!(snap.press(&points, at, &[], None), at);
        assert_eq!(snap.press_on_paths(&smart, at), at);
    }
    let middle = Point::new(151.0, 370.5);
    assert_eq!(snap.press(&points, middle, &[], None), middle);
    assert_eq!(snap.press_on_paths(&smart, middle), Point::new(150.0, 370.0));
}

/// A transform tool's reference point lands on the corners of an image, turned or not, and with
/// Smart Guides on the middles of its sides.
#[test]
fn the_reference_point_lands_on_the_corners_and_side_middles_of_an_image() {
    let (turned, [_, b, c, _]) = turned_objects();
    let upright = boxed_objects(Affine::translate((300.0, 300.0)));
    let (s, p) = (Selection::default(), paint());
    let boxes = [(turned, b, c), (upright, Point::new(400.0, 300.0), Point::new(400.0, 360.0))];
    for (objects, b, c) in boxes {
        let (_, d) = objects.into_iter().find(|(name, _)| *name == "image").unwrap();
        let smart = cx(&d, &s, &p);
        let points = ToolContext { smart_guides: false, ..smart };
        let middle = b.midpoint(c);
        // Towards the image's center, so the pointer is over the image.
        let center = Point::new(300.0, 300.0).midpoint(c);
        let inward = |from: Point| from + (center - from).normalize() * 1.5;
        for (what, context, on) in [("smart", &smart, true), ("points", &points, false)] {
            let (q, _) = snap_reference_point(context, inward(c));
            assert!(q.distance(c) < 1e-9, "{what}: {q:?} vs {c:?}");
            let (q, ov) = snap_reference_point(context, inward(middle));
            assert_eq!(q.distance(middle) < 1e-9, on, "{what}: {q:?} vs {middle:?}");
            assert_eq!(labels(&ov), if on { vec!["midpoint"] } else { vec![] }, "{what}");
        }
    }
}

/// `art` as the only art of a 500 × 500 pt document, in a clip group with the clipping path `mask`: the
/// document and the id of the art.
fn masked_doc(mask: Rect, art: NodeKind) -> (Document, NodeId) {
    masked_by(craft_geom::shapes::rectangle(mask), art)
}

/// [`masked_doc`] with any path as the clipping path.
pub(super) fn masked_by(mask: craft_geom::PathData, art: NodeKind) -> (Document, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let mask = Node::path(d.alloc_id(), mask, Default::default());
    let art = Node::new(d.alloc_id(), art);
    let id = art.id;
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    (d, id)
}

/// The hidden end, middle and stretch of a line that runs out of its clipping mask pull nothing: a drawn
/// point, the end of a measurement, a dragged handle, a dragged anchor, a moved edge or the point near
/// art. The end that shows pulls, and in Outline view, which shows the art whole, so does the hidden one.
#[test]
fn what_a_clipping_mask_hides_of_a_path_is_no_target() {
    let (from, to) = (Point::new(130.0, 150.0), Point::new(300.0, 184.0));
    let line = Node::path(NodeId(0), craft_geom::shapes::line(from, to), Default::default());
    let (d, id) = masked_doc(Rect::new(100.0, 100.0, 210.0, 220.0), line.kind);
    let near = |p: Point| p + Vec2::new(1.0, 1.0);
    for outline in [false, true] {
        let art = SnapArt { masks: HitOptions { outline, ..Default::default() }, ..SnapArt::from(&d) };
        let page = Rect::new(0.0, 0.0, 500.0, 500.0);
        let targets = [
            ("moved edges", Targets::collect(art, &[], None)),
            ("a drawn point", Targets::for_drawing(art, &[], None, None)),
            ("a measurement", Targets::for_measure(art, None, None)),
            ("a handle", Targets::for_handle(art, NodeId(u64::MAX))),
            ("a dragged anchor", Targets::for_anchor_drag(art, &Selection::default())),
            ("near art", Targets::near(art, &[id], page, true, false, false)),
        ];
        for (what, t) in &targets {
            let landed = |p: Point| t.snap_point(near(p), 4.0).0;
            assert!(landed(from).distance(from) < 1e-9, "{what}, outline {outline}: the end that shows");
            let hidden = if outline { to } else { near(to) };
            assert!(landed(to).distance(hidden) < 1e-9, "{what}, outline {outline}: the other end, {:?}", landed(to));
        }
        // In line with the hidden end, far below it.
        let below = Point::new(to.x + 1.0, 330.0);
        assert_eq!(targets[0].1.snap_point(below, 4.0).0.x, if outline { to.x } else { below.x }, "outline {outline}");
    }
}

/// A path that a clipping mask cuts pulls where it shows alone, up to the mask, and the middle of the
/// piece that shows is no midpoint: the middle of the whole segment is, when it shows.
#[test]
fn a_cut_segment_keeps_the_middle_of_the_whole() {
    let (from, to) = (Point::new(130.0, 150.0), Point::new(300.0, 184.0));
    // A second segment, hidden, puts the center of the path away from the middle of the first.
    let bent = || craft_geom::PathData::single(SubPath::polyline(&[from, to, Point::new(300.0, 400.0)], false));
    let line = || Node::path(NodeId(0), bent(), Default::default()).kind;
    // Off the line at `t` along it by 1 pt, across it.
    let across = (to - from).normalize();
    let beside = |t: f64| from.lerp(to, t) + Vec2::new(-across.y, across.x);
    // The mask cuts the line at x = 210, before its middle at x = 215, and at x = 270, after it.
    for (right, middle_shows) in [(210.0, false), (270.0, true)] {
        let (d, _) = masked_doc(Rect::new(100.0, 100.0, right, 220.0), line());
        let shown = (right - from.x) / (to.x - from.x);
        for (what, t) in
            [("drawing", Targets::for_drawing(&d, &[], None, None)), ("anchor drag", Targets::for_anchor_drag(&d, &Selection::default()))]
        {
            let landed = |at: f64| t.snap_point(beside(at), 2.0);
            let (q, ov) = landed(0.5 * shown);
            assert!(q.distance(from.lerp(to, 0.5 * shown)) < 1e-6, "{what}, {right}: on the line, {q:?}");
            assert!(!labels(&ov).contains(&"midpoint"), "{what}, {right}: the middle of the piece");
            let (q, ov) = landed(0.5);
            assert_eq!(labels(&ov).contains(&"midpoint"), middle_shows, "{what}, {right}: {q:?}");
            let past = 0.5 * (1.0 + shown);
            assert_eq!(landed(past).0, beside(past), "{what}, {right}: past the mask");
        }
    }
}

/// Where the piece a mask leaves of one segment is just like the whole segment of another path, the
/// middle of that whole one still pulls, whichever path is in front. Once that path is a guide object that
/// is hidden, only the piece is left, and its middle pulls nothing.
#[test]
fn a_cut_segment_leaves_the_middle_of_one_like_its_piece() {
    // The mask cuts the first line at x = 132, where the first line of the other path ends. The second
    // lines put the centers of the paths elsewhere.
    let bent = |points: [(f64, f64); 3]| craft_geom::PathData::single(SubPath::polyline(&points.map(Point::from), false));
    let cut = bent([(100.0, 150.0), (228.0, 150.0), (228.0, 400.0)]);
    let piece = PathSeg::Line(Line::new((100.0, 150.0), (132.0, 150.0)));
    let (near, middle) = (Point::new(117.0, 151.0), Point::new(116.0, 150.0));
    for in_front in [false, true] {
        for is_guide in [false, true] {
            let (mut d, _) = masked_doc(Rect::new(90.0, 100.0, 132.0, 220.0), Node::path(NodeId(0), cut.clone(), Default::default()).kind);
            let mut whole = Node::path(d.alloc_id(), bent([(100.0, 150.0), (132.0, 150.0), (170.0, 300.0)]), Default::default());
            if let NodeKind::Path { guide, .. } = &mut whole.kind {
                *guide = is_guide;
            }
            d.insert(Some(d.layers[0].id), usize::from(in_front), whole).unwrap();
            let mut t = Targets::for_drawing(&d, &[], None, None);
            let alike = |t: &Targets| t.segments.iter().filter(|(_, s)| *s == piece).count();
            assert_eq!(alike(&t), 2, "in front {in_front}, guide {is_guide}: the piece and the whole segment");
            let (q, ov) = t.snap_point(near, 2.0);
            assert_eq!((q, labels(&ov).contains(&"midpoint")), (middle, true), "in front {in_front}, guide {is_guide}");
            if is_guide {
                let (s, p) = (Selection::default(), paint());
                t.forget_hidden_guides(&ToolContext { guides_visible: false, ..cx(&d, &s, &p) });
                assert_eq!(alike(&t), 1, "in front {in_front}: the guide object is hidden");
                assert_eq!(t.snap_point(near, 2.0).0, Point::new(near.x, middle.y), "in front {in_front}: on the piece");
            }
        }
    }
}

/// A path of 1,100 level lines 0.4 pt apart from y = 20 down, joined at their ends, under a clipping mask
/// of 20 upright strips 5 pt wide from x = 100, one every 10 pt, which cut it into 22,000 pieces: the
/// document and the ids of the clip group and the path.
pub(super) fn cut_by_strips() -> (Document, [NodeId; 2]) {
    let mut strips = craft_geom::PathData::default();
    for i in 0..20 {
        let x = 100.0 + 10.0 * f64::from(i);
        strips.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 5.0, 500.0)).subpaths);
    }
    let line = |i: u32| {
        let y = 20.0 + 0.4 * f64::from(i);
        let ends = [Point::new(90.0, y), Point::new(310.0, y)];
        if i.is_multiple_of(2) { ends } else { [ends[1], ends[0]] }
    };
    let lines = craft_geom::PathData::single(SubPath::polyline(&(0..1100).flat_map(line).collect::<Vec<_>>(), false));
    let (d, id) = masked_by(strips, Node::path(NodeId(0), lines, Default::default()).kind);
    let group = d.ancestry(id).unwrap()[1];
    (d, [group, id])
}

/// Only so many of the pieces that a mask cuts segments into are gathered, but the edges of the path still
/// follow all that shows, and a path behind it keeps its segments. Round a point only the pieces near it
/// are gathered.
#[test]
fn the_pieces_a_mask_cuts_stay_within_the_budget() {
    let (mut d, [_, id]) = cut_by_strips();
    let t = Targets::for_drawing(&d, &[], None, None);
    // The pieces, and the four sides of each of the 20 strips of the mask.
    let most = targets::BUDGET + 80;
    assert_eq!((t.cut.len(), t.segments.len(), t.angle_segments.len()), (targets::BUDGET, most, most), "drawing");
    let below = Point::new(311.0, 480.0);
    assert_eq!(t.snap_point(below, 4.0).0, below, "the right edge at x = 310 is hidden, also once the budget is used up");
    assert_eq!(Targets::for_anchor_drag(&d, &Selection::default()).segments.len(), most, "anchor drag");
    // Inside the first strip, on the line at y = 60.
    let near = Targets::near(&d, &[id], Rect::new(101.0, 59.9, 104.0, 60.1), true, false, false);
    assert_eq!(near.segments.len(), 1, "one piece of one line");

    let behind = craft_geom::shapes::line(Point::new(400.0, 100.0), Point::new(460.0, 220.0));
    let behind = Node::path(d.alloc_id(), behind, Default::default());
    d.insert(Some(d.layers[0].id), 0, behind).unwrap();
    let t = Targets::for_drawing(&d, &[], None, None);
    let whole = PathSeg::Line(Line::new((400.0, 100.0), (460.0, 220.0)));
    assert_eq!((t.segments.len(), t.segments.last().map(|s| s.1)), (most + 1, Some(whole)), "the line behind");
}

/// The corners, sides and edges of an image outside its clipping mask are no targets; those inside are.
#[test]
fn what_a_clipping_mask_hides_of_an_image_is_no_target() {
    let image = |xf: Affine| {
        let image =
            vectorcraft_doc::ImageObject { key: "k".into(), width: 120, height: 90, xf, link: None, placement: Default::default(), pixels: None };
        NodeKind::Image(Box::new(image))
    };
    let mask = Rect::new(90.0, 100.0, 200.0, 220.0);
    let upright = Affine::translate((150.0, 150.0));
    let (d, _) = masked_doc(mask, image(upright));
    let t = Targets::for_anchor_drag(&d, &Selection::default());
    assert_eq!(t.upright_corners, [Point::new(150.0, 150.0)]);
    let edges = Targets::collect(&d, &[], None);
    let aligned = |x: f64| edges.snap_point(Point::new(x + 1.0, 330.0), 4.0).0.x;
    assert_eq!((aligned(150.0), aligned(270.0)), (150.0, 271.0), "the left edge shows, the right one does not");

    let turn = Affine::rotate_about(20f64.to_radians(), Point::new(150.0, 150.0)) * upright;
    let (d, _) = masked_doc(mask, image(turn));
    let t = Targets::for_drawing(&d, &[], None, None);
    let (kept, lost) = (turn * Point::ZERO, turn * Point::new(120.0, 0.0));
    let landed = |p: Point| t.snap_point(p + Vec2::new(1.0, 1.0), 4.0).0;
    assert!(landed(kept).distance(kept) < 1e-9);
    assert_eq!(landed(lost), lost + Vec2::new(1.0, 1.0), "the hidden corner");

    // That corner is the rightmost point. A mask that reaches past it to the right, but not down to it,
    // hides the right edge.
    let (d, _) = masked_doc(Rect::new(90.0, 100.0, 270.0, 180.0), image(turn));
    let right = Point::new(lost.x + 1.0, 400.0);
    assert_eq!(Targets::collect(&d, &[], None).snap_point(right, 4.0).0.x, right.x);
}

/// A clipping mask that is dragged itself, whole or by its anchors, hides nothing of the art under it: it
/// can land where that art ends.
#[test]
fn a_dragged_clipping_mask_lands_by_the_art_it_hides() {
    let (d, id) = masked_doc(
        Rect::new(100.0, 100.0, 200.0, 200.0),
        Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 300.0, 260.0)), Default::default()).kind,
    );
    let group = d.ancestry(id).unwrap()[1];
    let mask = d.node(group).unwrap().children().unwrap()[0].id;
    let anchor = Selection { anchors: [(mask, [(0, 0)].into())].into(), ..Default::default() };
    let corner = Point::new(300.0, 260.0);
    let near = corner + Vec2::new(1.0, 1.0);
    for (what, t, lands) in [
        ("the mask", Targets::collect(&d, &[mask], None), true),
        ("an anchor of the mask", Targets::for_anchor_drag(&d, &anchor), true),
        ("other art", Targets::collect(&d, &[], None), false),
    ] {
        assert_eq!(t.snap_point(near, 4.0).0, if lands { corner } else { near }, "{what}");
    }
}

/// A masked path with more anchors than are gathered still pulls by its edges.
#[test]
fn a_masked_path_past_the_budget_keeps_its_edges() {
    let zigzag = (0..targets::BUDGET + 10).map(|i| Point::new(110.0 + 0.005 * i as f64, if i % 2 == 0 { 150.0 } else { 160.0 }));
    let path = craft_geom::PathData::single(SubPath::polyline(&zigzag.collect::<Vec<_>>(), false));
    let right = path.bounds().unwrap().x1;
    let (d, _) = masked_doc(Rect::new(100.0, 100.0, 400.0, 300.0), Node::path(NodeId(0), path, Default::default()).kind);
    let below = Point::new(right + 1.0, 350.0);
    assert_eq!(Targets::collect(&d, &[], None).snap_point(below, 4.0).0.x, right);
}

/// Snap to Glyph: the anchors and edges of a glyph that a clipping mask hides give no guides.
#[test]
fn a_glyph_that_a_clipping_mask_hides_gives_no_guides() {
    let (_, t) = glyph_doc("H", 0.0);
    let [a, _, c, _] = glyph_corners(&t);
    let glyph = Rect::from_points(a, c);
    let count = |mask: Rect| {
        let (d, _) = masked_doc(mask, NodeKind::Text(Box::new(t.clone())));
        let t = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default()));
        let inked = |p: &Point| glyph.inflate(1e-6, 1e-6).contains(*p);
        let anchors = t.points.iter().filter(|(p, k)| *k == Kind::Anchor && inked(p)).count();
        (anchors, t.points.iter().filter(|(_, k)| *k == Kind::Glyph).count())
    };
    let around = glyph.inflate(200.0, 200.0);
    let (anchors, corners) = count(around);
    assert!(anchors > 0 && corners == 4, "{anchors} {corners}");
    // The left half of the H shows.
    let left = count(Rect::new(around.x0, around.y0, glyph.center().x, around.y1));
    assert!(0 < left.0 && left.0 < anchors && left.1 == 2, "{left:?} of {anchors}");
    assert_eq!(count(Rect::new(0.0, 0.0, 20.0, 20.0)), (0, 0));

    // A mask inside the glyph's box, round a corner where the bar meets a stem.
    let anchors = |mask: Rect| {
        let (d, _) = masked_doc(mask, NodeKind::Text(Box::new(t.clone())));
        let t = Targets::for_drawing(&d, &[], None, Some(GlyphSnap::default()));
        t.points.iter().filter(|(_, k)| *k == Kind::Anchor).map(|(p, _)| *p).collect::<Vec<_>>()
    };
    let inner = anchors(around).into_iter().find(|p| glyph.inflate(-2.0, -2.0).contains(*p)).expect("an anchor inside the box");
    let shown = anchors(Rect::from_center_size(inner, (2.0, 2.0)));
    assert!(shown.iter().any(|p| p.distance(inner) < 1e-9), "{inner:?} in {shown:?}");
}

/// In a layer shown in outline, the isolated path keeps its clipping mask, and the art beside it is not
/// clipped, whichever comes first.
#[test]
fn an_isolated_path_keeps_its_mask_in_a_layer_shown_in_outline() {
    let line = |y: f64| craft_geom::shapes::line(Point::new(130.0, y), Point::new(300.0, y + 34.0));
    let (mut d, first) = masked_doc(Rect::new(100.0, 100.0, 210.0, 220.0), Node::path(NodeId(0), line(110.0), Default::default()).kind);
    let group = d.ancestry(first).unwrap()[1];
    let last = Node::path(d.alloc_id(), line(170.0), Default::default());
    let second = last.id;
    d.insert(Some(group), 2, last).unwrap();
    let NodeKind::Layer { preview, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
    *preview = false;
    for isolated in [first, second] {
        let art = SnapArt { masks: HitOptions { scope: Some(isolated), ..Default::default() }, ..SnapArt::from(&d) };
        let page = Rect::new(0.0, 0.0, 500.0, 500.0);
        for t in [Targets::for_drawing(art, &[], None, None), Targets::near(art, &[group], page, true, false, false)] {
            for (id, end) in [(first, Point::new(300.0, 144.0)), (second, Point::new(300.0, 204.0))] {
                let pulls = t.snap_point(end + Vec2::new(1.0, 1.0), 4.0).0.distance(end) < 1e-9;
                assert_eq!(pulls, id != isolated, "{id:?} with {isolated:?} isolated");
            }
        }
    }
}

/// Snap Only to the Active Artboard leaves out the midpoints, and the corners and side midpoints of
/// turned objects, on another artboard, for a drawn point, the end of a measurement, a dragged
/// direction handle and a clicked reference point. A symbol instance is on the artboards its art
/// touches.
#[test]
fn midpoints_and_turned_corners_keep_to_the_active_artboard() {
    let (objects, [_, b, c, _]) = turned_objects();
    let (line_from, line_to) = (Point::new(100.0, 400.0), Point::new(200.0, 340.0));
    let at = |p: Point| p + Vec2::new(1.0, 1.0);
    for (name, d) in objects {
        let (mut d, _) = with_path(d, bent_line(line_from, line_to));
        let object = d.layers[0].children().unwrap()[0].id;
        let mut second = d.artboards[0].clone();
        second.rect = Rect::new(1000.0, 0.0, 1500.0, 500.0);
        d.artboards.push(second);
        let moving = d.alloc_id();
        let handle = Node::path(moving, craft_geom::shapes::line(Point::new(1100.0, 100.0), Point::new(1200.0, 150.0)), Default::default());
        d.insert(Some(d.layers[0].id), 0, handle).unwrap();
        for (artboard, lands) in [(None, true), (Some(0), true), (Some(1), false)] {
            let scope = SnapScope { artboard, isolated: None };
            let art = SnapArt { scope, ..SnapArt::from(&d) };
            let targets = [
                ("drawing", Targets::for_drawing(art, &[], None, None)),
                ("measurement", Targets::for_measure(art, None, None)),
                ("handle", Targets::for_handle(art, moving)),
            ];
            for want in [c, b.midpoint(c), line_from.midpoint(line_to)] {
                for (what, t) in &targets {
                    let q = t.snap_point(at(want), 4.0).0;
                    assert_eq!(q.distance(want) < 1e-9, lands, "{name}, {what}, {artboard:?}: {q:?} vs {want:?}");
                }
            }
            let (mut s, p) = (Selection::default(), paint());
            s.add(object);
            for want in [c, b.midpoint(c)] {
                let q = snap_reference_point(&ToolContext { snap_scope: scope, ..cx(&d, &s, &p) }, at(want)).0;
                assert_eq!(q.distance(want) < 1e-9, lands, "{name}, reference point, {artboard:?}: {q:?} vs {want:?}");
            }
        }
    }
    // The instance's origin is off the second artboard, by more than the 20 pt square, and its art
    // reaches onto that artboard.
    let (_, mut d) = boxed_objects(Affine::translate((300.0, 300.0))).into_iter().find(|(name, _)| *name == "symbol").unwrap();
    let mut second = d.artboards[0].clone();
    second.rect = Rect::new(390.0, 0.0, 800.0, 500.0);
    d.artboards.push(second);
    let art = SnapArt { scope: SnapScope { artboard: Some(1), isolated: None }, ..SnapArt::from(&d) };
    assert_eq!(object_boxes(art, &[], false), [Rect::new(300.0, 300.0, 400.0, 360.0)]);
    assert_eq!(Targets::for_drawing(art, &[], None, None).snap_point(Point::new(351.0, 331.0), 4.0).0, Point::new(350.0, 330.0));
}

/// Snap Only to the Active Artboard leaves out the parallel edge guide of a slanted edge on
/// another artboard, for a drawn line and a rotation alike, and keeps it once that artboard is
/// the active one.
#[test]
fn parallel_edge_guides_keep_to_the_active_artboard() {
    let (mut doc, _) = doc_with_rect();
    let mut second = doc.artboards[0].clone();
    second.rect = Rect::new(1000.0, 0.0, 1500.0, 500.0);
    doc.artboards.push(second);
    let mut edge = BezPath::new();
    edge.move_to((1100.0, 100.0));
    edge.line_to((1180.0, 140.0));
    angle_guide_path(&mut doc, &edge, false);
    let selection = Selection::default();
    let paint = paint();
    let (a, b) = (Point::new(300.0, 300.0), Point::new(380.0, 340.0));
    let scoped = |artboard: Option<usize>| ToolContext { snap_scope: SnapScope { artboard, isolated: None }, ..cx(&doc, &selection, &paint) };
    let shown = |context: &ToolContext| {
        let mut snap = DrawSnap::default();
        snap.hover(context, a, &[], None);
        (Targets::for_angle_guides(context, &[]).parallel_edge(context, a, b).is_some(), snap.parallel_edge(context, a, b).is_some())
    };
    assert_eq!(shown(&scoped(None)), (true, true), "off: the other artboard's edge gives the guide");
    assert_eq!(shown(&scoped(Some(0))), (false, false), "on: it doesn't");
    assert_eq!(shown(&scoped(Some(1))), (true, true), "on, with that artboard active");
}

/// A reference point set by a click snaps to a corner on another artboard only while Snap Only to
/// the Active Artboard is off, and to a corner outside the isolated group only while Snap Only
/// Inside the Isolated Group is off.
#[test]
fn a_clicked_reference_point_keeps_to_the_snapping_scope() {
    let (mut doc, rect) = doc_with_rect();
    let mut second = doc.artboards[0].clone();
    second.rect = Rect::new(1000.0, 0.0, 1500.0, 500.0);
    doc.artboards.push(second);
    let mut edge = BezPath::new();
    edge.move_to((1100.0, 100.0));
    edge.line_to((1200.0, 100.0));
    edge.line_to((1200.0, 200.0));
    let other = angle_guide_path(&mut doc, &edge, false);
    let selection = Selection::default();
    let paint = paint();
    let pick = |scope: SnapScope, p: Point| snap_pick(&ToolContext { snap_scope: scope, ..cx(&doc, &selection, &paint) }, p).0;
    let near_other = Point::new(1102.0, 102.0);
    assert_eq!(pick(SnapScope::default(), near_other), Point::new(1100.0, 100.0), "off: onto the other artboard's corner");
    assert_eq!(pick(SnapScope { artboard: Some(0), isolated: None }, near_other), near_other, "on: left where clicked");
    assert_eq!(pick(SnapScope { artboard: Some(1), isolated: None }, near_other), Point::new(1100.0, 100.0), "on, with that artboard active");
    let near_rect = Point::new(102.0, 102.0);
    assert_eq!(
        pick(SnapScope { artboard: None, isolated: Some(other) }, near_rect),
        near_rect,
        "isolated elsewhere: the rectangle's corner is left out"
    );
    assert_eq!(pick(SnapScope { artboard: None, isolated: Some(rect) }, near_rect), Point::new(100.0, 100.0), "isolated in it: kept");
}

/// With Smart Guides off, View → Snap to Point keeps to the active artboard too: a dragged or
/// drawn point near an anchor on another artboard snaps to it only while Snap Only to the Active
/// Artboard is off.
#[test]
fn snap_to_point_keeps_to_the_active_artboard() {
    let (mut d, _) = doc_with_rect();
    let mut second = d.artboards[0].clone();
    second.rect = Rect::new(1000.0, 0.0, 1500.0, 500.0);
    d.artboards.push(second);
    let mut edge = BezPath::new();
    edge.move_to((1100.0, 100.0));
    edge.line_to((1200.0, 200.0));
    angle_guide_path(&mut d, &edge, false);
    let (s, p) = (Selection::default(), paint());
    // Within Snap to Point's 2 px of the anchor at (1200, 200).
    let at = Point::new(1201.0, 199.0);
    let snapped = |artboard: Option<usize>| {
        let off = ToolContext { smart_guides: false, snap_to_point: true, snap_scope: SnapScope { artboard, isolated: None }, ..cx(&d, &s, &p) };
        let dragged = Targets::snap_to_point(&off, &[]).unwrap().snap_point(at, 4.0).0;
        let drawn = DrawSnap::default().hover(&off, at, &[], None);
        (dragged, drawn)
    };
    let anchor = Point::new(1200.0, 200.0);
    assert_eq!(snapped(None), (anchor, anchor), "off: onto the other artboard's anchor");
    assert_eq!(snapped(Some(0)), (at, at), "on: left where it is");
    assert_eq!(snapped(Some(1)), (anchor, anchor), "on, with that artboard active");
}

/// With Snap Only Inside the Isolated Group on, a selection holding the isolated node moves it
/// along, so the node gives that move no targets and no spacing box; a selection beside it still
/// snaps to it.
#[test]
fn an_isolated_node_inside_the_moved_selection_gives_it_no_targets() {
    use std::sync::Arc;
    let mut doc = Document::new(500.0, 500.0);
    let (rect, group) = (doc.alloc_id(), doc.alloc_id());
    let r = Node::path(rect, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), vectorcraft_doc::Appearance::default_art());
    let g = Node::new(group, NodeKind::Group { children: vec![Arc::new(r)], clip: false });
    doc.insert(Some(doc.layers[0].id), 0, g).unwrap();
    let art = SnapArt { scope: SnapScope { artboard: None, isolated: Some(rect) }, ..SnapArt::from(&doc) };
    let near = Point::new(101.0, 101.0);
    let corner = Point::new(100.0, 100.0);
    assert_eq!(Targets::collect(art, &[group], None).snap_point(near, 4.0).0, near, "the moved group carries the isolated rectangle");
    assert!(object_boxes(art, &[group], false).is_empty());
    assert_eq!(Targets::collect(art, &[], None).snap_point(near, 4.0).0, corner, "moved beside it, its corner is a target");
    assert!(!object_boxes(art, &[], false).is_empty());
}

/// With Snap Only Inside the Isolated Group on, an isolated blend key gives targets where the blend
/// draws it, and the blend that holds it gives none.
#[test]
fn an_isolated_blend_key_gives_targets_where_it_is_drawn() {
    let (mut d, _) = doc_with_rect();
    let key = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(60.0, 90.0, 140.0, 110.0)), Default::default());
    let id = key.id;
    let m = add_turned_blend_key(&mut d, key);
    let drawn = m.transform_rect_bbox(Rect::new(60.0, 90.0, 140.0, 110.0));
    let art = SnapArt { scope: SnapScope { artboard: None, isolated: Some(id) }, ..SnapArt::from(&d) };
    let same = |b: &Rect| (b.origin() - drawn.origin()).hypot() < 1e-6 && (b.size() - drawn.size()).to_vec2().hypot() < 1e-6;
    let boxes = object_boxes(art, &[], false);
    assert!(matches!(&boxes[..], [b] if same(b)), "{boxes:?}");
    let t = Targets::collect(art, &[], None);
    let inside = drawn.inflate(1e-6, 1e-6);
    assert!(!t.points.is_empty() && t.points.iter().all(|(p, _)| inside.contains(*p)), "only the key's own points, as drawn");
}

#[test]
fn drawn_points_snap_to_rendered_stroke_edges_only_when_enabled() {
    use vectorcraft_doc::StrokeAlign;

    let (mut doc, path) = doc_with_rect();
    let (selection, paint) = (Selection::default(), paint());
    for (align, edges) in [(StrokeAlign::Center, [95.0, 105.0]), (StrokeAlign::Inside, [110.0, 100.0]), (StrokeAlign::Outside, [90.0, 100.0])] {
        let stroke = doc.node_mut(path).unwrap().appearance.stroke_mut().unwrap();
        stroke.width = 10.0;
        stroke.align = align;
        let mut snap = DrawSnap::default();
        let p = Point::new(edges[0] + 0.4, 137.0);
        let off = cx(&doc, &selection, &paint);
        assert_eq!(snap.hover(&off, p, &[], None), p);
        let on = ToolContext { snap_to_stroke_edges: true, ..cx(&doc, &selection, &paint) };
        for edge in edges {
            let q = snap.press(&on, Point::new(edge + 0.4, p.y), &[], None);
            assert!(q.distance(Point::new(edge, p.y)) < 1e-6, "{align:?}: {q:?}");
            assert_eq!(labels(snap.guides()), [if edge == 100.0 { "path" } else { "stroke edge" }]);
        }
        assert_eq!(snap.drag(&off, p, None), p);
    }

    let line = doc.alloc_id();
    let layer = doc.layers[0].id;
    let path = craft_geom::PathData::single(SubPath::polyline(&[Point::new(270.0, 250.0), Point::new(370.0, 250.0)], false));
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    let stroke = appearance.stroke_mut().unwrap();
    stroke.width = 10.0;
    stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 3.0, 3.0)] });
    doc.insert(Some(layer), 1, Node::path(line, path, appearance)).unwrap();

    let on = ToolContext { snap_to_stroke_edges: true, ..cx(&doc, &selection, &paint) };
    let mut snap = DrawSnap::default();
    let p = Point::new(320.0, 260.0);
    let q = snap.hover(&on, p + Vec2::new(0.0, 0.5), &[], None);
    assert!(q.distance(p) < 0.05, "{q:?}");
    assert_eq!(labels(snap.guides()), ["stroke edge"]);
    assert_eq!(doc.node(line).unwrap().appearance.stroke_width(), 10.0);
}

#[test]
fn a_drawn_point_prefers_the_nearer_path_to_a_painted_edge() {
    let (mut doc, path) = doc_with_rect();
    doc.node_mut(path).unwrap().appearance.stroke_mut().unwrap().width = 8.0;
    let (selection, paint) = (Selection::default(), paint());
    let cx = ToolContext { snap_to_stroke_edges: true, ..cx(&doc, &selection, &paint) };
    let mut snap = DrawSnap::default();
    let p = Point::new(100.1, 137.0);
    assert!(snap.press(&cx, p, &[], None).distance(Point::new(100.0, 137.0)) < 1e-6);
    assert_eq!(labels(snap.guides()), ["path"]);

    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let line = craft_geom::shapes::line(Point::new(87.0, 137.0), Point::new(129.0, 137.0));
    doc.insert(Some(layer), 1, Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let cx = ToolContext { snap_to_stroke_edges: true, ..crate::testutil::cx(&doc, &selection, &paint) };
    let mut snap = DrawSnap::default();
    assert!(snap.press(&cx, Point::new(96.5, 137.0), &[], None).distance(Point::new(100.0, 137.0)) < 1e-6);
    assert_eq!(labels(snap.guides()), ["intersect"]);
}

#[test]
fn painted_edge_of_the_back_ellipse_still_snaps() {
    let mut doc = Document::new(600.0, 400.0);
    let layer = doc.layers[0].id;
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    appearance.stroke_mut().unwrap().width = 10.0;
    for i in 0..17 {
        let id = doc.alloc_id();
        // All sixteen front ellipses are close enough for the old miter allowance
        // to put them ahead of the one under the pointer.
        let x = if i == 0 { 100.0 } else { 150.0 + i as f64 };
        let path = craft_geom::shapes::ellipse(Rect::new(x, 119.0, x + 30.0, 155.0));
        doc.insert(Some(layer), i, Node::path(id, path, appearance.clone())).unwrap();
    }
    let (selection, paint) = (Selection::default(), paint());
    let cx = ToolContext { snap_to_stroke_edges: true, ..cx(&doc, &selection, &paint) };
    let mut snap = DrawSnap::default();
    let p = Point::new(95.4, 137.0);
    assert!(snap.press(&cx, p, &[], None).distance(Point::new(95.0, 137.0)) < 0.06);
    assert_eq!(labels(snap.guides()), ["stroke edge"]);
}
