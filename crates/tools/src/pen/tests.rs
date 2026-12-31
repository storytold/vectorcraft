use super::*;
use crate::testutil::*;
use vectorcraft_doc::Selection;

/// What a press on the first anchor, at `first`, of subpath 0 of `id` does: the path closes with
/// the anchor a corner with its incoming handle retracted.
fn close_press(id: NodeId, first: Point) -> Vec<Action> {
    let params = json!({"id": id.0, "subpath": 0, "in": [first.x, first.y], "independent": true});
    vec![Action::Begin("Close Path".into()), Action::Preview("path.close".into(), params)]
}

#[test]
fn press_inside_drag_threshold_places_a_corner() {
    let (d, s) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default());
    let paint = paint();
    let cx = ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &s, &paint) };
    let mut pen = PenTool::default();
    pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 101.0, 101.0)).is_empty());
    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, 101.0, 101.0)), vec![Action::Commit]);
    pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 204.0, 200.0)).len(), 1);
}

#[test]
fn snapped_last_endpoint_converts_active_path_after_raw_miss() {
    let first = Point::new(100.0, 300.0);
    let last = Point::new(200.0, 400.0);
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[first, Point::new(200.0, 300.0), last], false));
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let paint = paint();
    let cx = ToolContext {
        zoom: 1.0,
        selection_tolerance: 8.0,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: false,
        snap_to_grid: true,
        ..cx(&d, &s, &paint)
    };
    let sp = &d.node(id).unwrap().path_data().unwrap().subpaths[0];
    assert!(!sp.closed);
    assert_eq!(sp.anchors.iter().map(|a| a.p).collect::<Vec<_>>(), vec![first, Point::new(200.0, 300.0), last]);
    let mut pen = PenTool::default();
    assert!(click(&mut pen, &cx, last.x, last.y, Mods::default()).is_empty());
    assert_eq!(pen.active(&cx).map(|(id, _, first, last, _)| (id, first, last)), Some((id, first, last)));
    assert!(!pen.busy());

    let raw = Point::new(237.0, 403.0);
    let tol = cx.tol(5.0).max(cx.point_tol());
    assert!(raw.distance(first) > tol && raw.distance(last) > tol);
    let from = Leave::segment(&cx, last, false);
    assert_eq!(DrawSnap::default().press(&cx, raw, &[id], Some(&from)), last);
    assert!(open_end_at(&cx, raw, tol, Some((id, 0))).is_none());
    assert!(open_end_at(&cx, last, tol, Some((id, 0))).is_none());

    assert_eq!(
        pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y)),
        vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 2, last.x, last.y)]
    );
    assert_eq!(pen.handle, Some((id, 0, 2, last)));
    assert!(pen.drag.is_none() && pen.busy());
    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, raw.x, raw.y)), vec![Action::Commit]);
    assert!(pen.handle.is_none() && !pen.busy());
    assert_eq!(pen.active(&cx).map(|(id, _, first, last, _)| (id, first, last)), Some((id, first, last)));
}

#[test]
fn raw_other_endpoint_wins_before_snapped_active_last_endpoint() {
    let first = Point::new(100.0, 300.0);
    let last = Point::new(200.0, 400.0);
    let raw = Point::new(237.0, 403.0);
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[first, Point::new(200.0, 300.0), last], false));
    let other = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[raw, Point::new(337.0, 403.0)], false));
    d.insert(Some(d.layers[0].id), 2, vectorcraft_doc::Node::path(other, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let paint = paint();
    let cx = ToolContext {
        zoom: 1.0,
        selection_tolerance: 8.0,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: false,
        snap_to_grid: true,
        ..cx(&d, &s, &paint)
    };
    let mut pen = PenTool::default();
    assert!(click(&mut pen, &cx, last.x, last.y, Mods::default()).is_empty());
    assert_eq!(pen.active(&cx).map(|(id, _, first, last, _)| (id, first, last)), Some((id, first, last)));
    assert!(!pen.busy());
    let tol = cx.tol(5.0).max(cx.point_tol());
    assert!(raw.distance(first) > tol && raw.distance(last) > tol);
    assert_eq!(open_end_at(&cx, raw, tol, Some((id, 0))), Some((other, 0, true)));
    let from = Leave::segment(&cx, last, false);
    assert_eq!(DrawSnap::default().press(&cx, raw, &[id], Some(&from)), last);

    assert_eq!(
        pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y)),
        vec![Action::Exec("path.join".into(), json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0], "drawing": true}))]
    );
    assert!(!pen.busy() && pen.active(&cx).is_none());
    assert!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, raw.x, raw.y)).is_empty());
}

#[test]
fn snapped_first_endpoint_closes_active_path_after_raw_miss() {
    let first = Point::new(100.0, 300.0);
    let last = Point::new(200.0, 400.0);
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[first, Point::new(200.0, 300.0), last], false));
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let paint = paint();
    let cx = ToolContext {
        zoom: 1.0,
        selection_tolerance: 8.0,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: false,
        snap_to_grid: true,
        ..cx(&d, &s, &paint)
    };
    let sp = &d.node(id).unwrap().path_data().unwrap().subpaths[0];
    assert!(!sp.closed);
    assert_eq!(sp.anchors.iter().map(|a| a.p).collect::<Vec<_>>(), vec![first, Point::new(200.0, 300.0), last]);
    let mut pen = PenTool::default();
    assert!(click(&mut pen, &cx, last.x, last.y, Mods::default()).is_empty());
    assert_eq!(pen.active(&cx).map(|(id, _, first, last, _)| (id, first, last)), Some((id, first, last)));
    assert!(!pen.busy());

    let raw = Point::new(63.0, 303.0);
    let tol = cx.tol(5.0).max(cx.point_tol());
    assert!(raw.distance(first) > tol && raw.distance(last) > tol);
    let from = Leave::segment(&cx, last, false);
    assert_eq!(DrawSnap::default().press(&cx, raw, &[id], Some(&from)), first);
    assert!(open_end_at(&cx, raw, tol, Some((id, 0))).is_none());
    assert!(open_end_at(&cx, first, tol, Some((id, 0))).is_none());

    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y)), close_press(id, first));
    let place = pen.drag.unwrap();
    assert!(place.closing);
    assert_eq!((place.path, place.at), (Some(id), first));
    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, raw.x, raw.y)), vec![Action::Commit]);
    assert!(!pen.busy() && pen.active(&cx).is_none());
}

#[test]
fn raw_other_endpoint_wins_before_snapped_active_first_endpoint() {
    let first = Point::new(100.0, 300.0);
    let last = Point::new(200.0, 400.0);
    let raw = Point::new(63.0, 303.0);
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[first, Point::new(200.0, 300.0), last], false));
    let other = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[raw, Point::new(63.0, 403.0)], false));
    d.insert(Some(d.layers[0].id), 2, vectorcraft_doc::Node::path(other, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let paint = paint();
    let cx = ToolContext {
        zoom: 1.0,
        selection_tolerance: 8.0,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: false,
        snap_to_grid: true,
        ..cx(&d, &s, &paint)
    };
    let mut pen = PenTool::default();
    assert!(click(&mut pen, &cx, last.x, last.y, Mods::default()).is_empty());
    assert_eq!(pen.active(&cx).map(|(id, _, first, last, _)| (id, first, last)), Some((id, first, last)));
    assert!(!pen.busy());
    let tol = cx.tol(5.0).max(cx.point_tol());
    assert!(raw.distance(first) > tol && raw.distance(last) > tol);
    assert_eq!(open_end_at(&cx, raw, tol, Some((id, 0))), Some((other, 0, true)));
    let from = Leave::segment(&cx, last, false);
    assert_eq!(DrawSnap::default().press(&cx, raw, &[id], Some(&from)), first);

    assert_eq!(
        pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y)),
        vec![Action::Exec("path.join".into(), json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0], "drawing": true}))]
    );
    assert!(!pen.busy() && pen.active(&cx).is_none());
    assert!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, raw.x, raw.y)).is_empty());
}

/// The end of a compound path's other member is found while one member is drawn on, whether that
/// member or the whole compound path is selected.
#[test]
fn an_end_of_another_member_of_the_compound_path_is_found() {
    let (mut d, _) = doc_with_rect();
    let (drawn, other, whole) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let end = Point::new(300.0, 400.0);
    let member = |id: NodeId, a: Point, b: Point| {
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art()))
    };
    let children = vec![member(drawn, Point::new(10.0, 300.0), Point::new(60.0, 340.0)), member(other, end, Point::new(380.0, 340.0))];
    let compound = vectorcraft_doc::Node::new(whole, NodeKind::Compound { children, rule: Default::default() });
    d.insert(Some(d.layers[0].id), 1, compound).unwrap();
    let p = paint();
    for selected in [drawn, whole] {
        let mut s = Selection::default();
        s.set([selected]);
        let c = cx(&d, &s, &p);
        assert_eq!(open_end_at(&c, end, c.point_tol(), Some((drawn, 0))), Some((other, 0, true)), "{selected:?}");
    }
    let mut s = Selection::default();
    s.set([drawn]);
    let alone = ToolContext { isolation: Some(drawn), ..cx(&d, &s, &p) };
    assert_eq!(open_end_at(&alone, end, alone.point_tol(), Some((drawn, 0))), None, "the other member is outside the isolated one");

    // An end of a path outside the compound path that is nearer comes first.
    let near = end + Vec2::new(0.0, 2.0);
    let outside = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[near, near + Vec2::new(0.0, 80.0)], false));
    d.insert(Some(d.layers[0].id), 2, vectorcraft_doc::Node::path(outside, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let c = cx(&d, &s, &p);
    assert_eq!(open_end_at(&c, near, c.point_tol(), Some((drawn, 0))), Some((outside, 0, true)));
    assert_eq!(open_end_at(&c, end, c.point_tol(), Some((drawn, 0))), Some((other, 0, true)));
}

/// Where the ends of two unselected paths are within reach, a join takes the nearer one, whichever
/// path is on top and with a line crossing above them. An end that a fill above it covers is not
/// joined, also where the press is on the edge of that fill. With no path being drawn, the Pen goes
/// on from the path on top.
#[test]
fn a_join_takes_the_nearest_end_of_the_objects_under_the_press() {
    let (at, p) = (Point::new(300.0, 400.0), Point::new(300.0, 402.0));
    let line = |points: &[Point]| craft_geom::PathData::single(craft_geom::SubPath::polyline(points, false));
    let rect = |x0, y0, x1, y1| craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, y0, x1, y1));
    // The first end of `far` is 2 pt from the press, the one of `near` 1 pt.
    let far = line(&[at, Point::new(380.0, 400.0)]);
    let near = line(&[Point::new(300.0, 403.0), Point::new(300.0, 480.0)]);
    let crossing = line(&[Point::new(250.0, 352.0), Point::new(350.0, 452.0)]);
    // An open path from the end of `far` whose fill covers the end of `near`.
    let filled = line(&[at, Point::new(250.0, 480.0), Point::new(350.0, 480.0)]);

    // Its last end is where `far` starts, and its first end where `near` does.
    let hook = line(&[Point::new(300.0, 403.0), Point::new(300.0, 480.0), Point::new(250.0, 480.0), Point::new(250.0, 400.0), at]);

    // Which path of `stack` (bottom to top) has the end found at `p`: its index, subpath and end.
    let look = |stack: &[&craft_geom::PathData], joining: bool, path_only: bool| {
        let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
        let mut ids = vec![];
        for path in stack {
            let (node, index) = (d.alloc_id(), d.layers[0].children().unwrap().len());
            let art = vectorcraft_doc::Appearance::default_art();
            d.insert(Some(d.layers[0].id), index, vectorcraft_doc::Node::path(node, (*path).clone(), art)).unwrap();
            ids.push(node);
        }
        let paint = paint();
        let c = ToolContext { path_only, ..cx(&d, &s, &paint) };
        let (end, si, first) = open_end_at(&c, p, c.point_tol(), joining.then_some((id, 0)))?;
        Some((ids.iter().position(|i| *i == end).unwrap(), si, first))
    };
    let found = |stack: &[&craft_geom::PathData], joining: bool| look(stack, joining, false);
    assert_eq!(found(&[&near, &far], true), Some((0, 0, true)), "the nearer end is below");
    assert_eq!(found(&[&far, &near], true), Some((1, 0, true)), "the nearer end is on top");
    assert_eq!(found(&[&near, &far, &crossing], true), Some((0, 0, true)), "a line crosses above");
    assert_eq!(found(&[&near, &far, &rect(250.0, 350.0, 350.0, 450.0)], true), None, "a fill covers both");
    assert_eq!(found(&[&near, &far, &rect(298.0, 350.0, 390.0, 450.0)], true), None, "a fill whose edge is near the press covers both");
    assert_eq!(found(&[&near, &far, &rect(250.0, 350.0, 350.0, 402.5)], true), Some((0, 0, true)), "a fill covers the farther end only");
    assert_eq!(found(&[&near, &filled], true), Some((1, 0, true)), "the fill of the path on top covers the nearer end");
    assert_eq!(found(&[&filled, &near], true), Some((1, 0, true)), "the nearer end is above that fill");
    let below_first_end = rect(200.0, 402.4, 400.0, 450.0);
    assert_eq!(found(&[&hook, &below_first_end], true), Some((0, 0, false)), "a fill covers the nearer end of one path");
    let sheet = rect(200.0, 300.0, 400.0, 500.0);
    assert_eq!(look(&[&near, &sheet, &far], true, true), Some((2, 0, true)), "a fill covers with Object Selection by Path Only on too");
    assert_eq!(found(&[&near, &far], false), Some((1, 0, true)), "going on takes the path on top");
}

/// Of two ends at one point in an Intertwine group, a join takes the one drawn on top there: the last
/// member, or an earlier one where a tier raises it at that point. A tier under the pointer alone does
/// not count.
#[test]
fn a_join_takes_the_end_an_intertwine_tier_raises() {
    let (end, p) = (Point::new(300.0, 400.0), Point::new(302.0, 400.0));
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    // The first member's tier covers `x`: nothing, only the end, or only the pointer.
    for (x, raised) in [(None, false), (Some((290.0, 301.0)), true), (Some((301.0, 310.0)), false)] {
        let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
        let (first, last, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let node = |id, to| vectorcraft_doc::Node::path(id, line(end, to), vectorcraft_doc::Appearance::default_art());
        let mut lower = node(first, Point::new(380.0, 400.0));
        if let Some((x0, x1)) = x {
            let area = craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 390.0, x1, 410.0));
            lower.extras_mut().intertwine = Some(Box::new(area));
        }
        let members = vec![std::sync::Arc::new(lower), std::sync::Arc::new(node(last, Point::new(300.0, 480.0)))];
        d.insert(Some(d.layers[0].id), 2, Node::new(group, NodeKind::Intertwine { children: members })).unwrap();
        let paint = paint();
        let c = cx(&d, &s, &paint);
        let want = if raised { first } else { last };
        assert_eq!(open_end_at(&c, p, c.point_tol(), Some((id, 0))), Some((want, 0, true)), "a tier over {x:?}");
    }
}

/// The tier of an Intertwine group that is a key of a blend turns with the key: of two selected
/// members that end at one point, a join takes the one the tier raises where the canvas draws them.
#[test]
fn a_join_takes_the_end_a_turned_intertwine_tier_raises() {
    let (mut d, id, mut s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
    let (first, last, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let end = Point::new(130.0, 100.0);
    let node = |id, points: &[Point]| {
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(points, false));
        vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())
    };
    let mut lower = node(first, &[end, Point::new(70.0, 100.0)]);
    lower.extras_mut().intertwine = Some(Box::new(craft_geom::shapes::rectangle(craft_geom::Rect::new(120.0, 90.0, 140.0, 110.0))));
    let upper = node(last, &[end, Point::new(100.0, 80.0), Point::new(70.0, 100.0), Point::new(100.0, 120.0)]);
    let members = vec![std::sync::Arc::new(lower), std::sync::Arc::new(upper)];
    let m = add_turned_blend_key(&mut d, Node::new(group, NodeKind::Intertwine { children: members }));
    s.set([id, first, last]);
    let paint = paint();
    let c = cx(&d, &s, &paint);
    assert_eq!(open_end_at(&c, m * end, c.point_tol(), Some((id, 0))), Some((first, 0, true)));
}

/// In an Intertwine group that is a turned key of a blend, an opaque member on top covers the end of
/// one below, unless a tier raises that one there. The tier is where the group is stored.
#[test]
fn a_turned_intertwine_tier_uncovers_an_end() {
    for raised in [false, true] {
        let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
        let (line, cover, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let end = Point::new(120.0, 100.0);
        let node = |id, path| vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
        let mut lower = node(line, craft_geom::PathData::single(craft_geom::SubPath::polyline(&[end, Point::new(80.0, 100.0)], false)));
        if raised {
            lower.extras_mut().intertwine = Some(Box::new(craft_geom::shapes::rectangle(craft_geom::Rect::new(110.0, 90.0, 130.0, 110.0))));
        }
        let upper = node(cover, craft_geom::shapes::rectangle(craft_geom::Rect::new(70.0, 80.0, 130.0, 120.0)));
        let members = vec![std::sync::Arc::new(lower), std::sync::Arc::new(upper)];
        let m = add_turned_blend_key(&mut d, Node::new(group, NodeKind::Intertwine { children: members }));
        let paint = paint();
        let c = cx(&d, &s, &paint);
        assert_eq!(open_end_at(&c, m * end, c.point_tol(), Some((id, 0))), raised.then_some((line, 0, true)), "raised: {raised}");
    }
}

/// Alt over a selected clip group converts an anchor or a segment only where the clipping mask shows
/// it, so the cursor does not offer the corner and the edge that the mask hides.
#[test]
fn alt_converts_nothing_a_clipping_mask_hides() {
    let (d, g, _, _) = doc_with_masked_square();
    let mut s = Selection::default();
    s.add(g);
    let p = paint();
    let c = cx(&d, &s, &p);
    let outline = ToolContext { outline: true, ..c };
    let alt = Mods { alt: true, ..Mods::default() };
    // The hidden corner and edge of the art, then those of the clipping path.
    for (x, y, cursor) in
        [(350.0, 350.0, Cursor::Pen), (350.0, 450.0, Cursor::Pen), (400.0, 400.0, Cursor::AnchorPoint), (400.0, 450.0, Cursor::ReshapeSegment)]
    {
        assert_eq!(alt_converts(&c, Point::new(x, y), alt), cursor != Cursor::Pen, "at ({x}, {y})");
        assert_eq!(PenTool::default().cursor(&c, Point::new(x, y), alt), cursor, "at ({x}, {y})");
        assert!(alt_converts(&outline, Point::new(x, y), alt), "Outline view, at ({x}, {y})");
    }
}

/// The Pen continues or joins an open end inside a selected clip group only where the clipping mask
/// shows it, and takes a shown end past a nearer hidden one. Outline view, and selecting the path
/// itself, show every end.
#[test]
fn a_hidden_end_in_a_selected_clip_group_is_passed_over() {
    let (mut d, g, _, art) = doc_with_masked_square();
    let line = |points: &[Point]| craft_geom::SubPath::polyline(points, false);
    let (hidden, shown) = (Point::new(350.0, 450.0), Point::new(450.0, 450.0));
    // The second subpath starts just outside the mask's left edge and ends just inside it.
    let mut path = craft_geom::PathData::single(line(&[hidden, shown]));
    path.subpaths.push(line(&[Point::new(398.0, 420.0), Point::new(440.0, 470.0), Point::new(401.0, 420.0)]));
    *d.node_mut(art).unwrap() = Node::path(art, path, vectorcraft_doc::Appearance::default_art());
    let drawn = d.alloc_id();
    let own = craft_geom::PathData::single(line(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)]));
    d.insert(Some(d.layers[0].id), 2, Node::path(drawn, own, vectorcraft_doc::Appearance::default_art())).unwrap();
    let beside = Point::new(399.0, 420.0);
    let paint = paint();
    for (selected, outline, whole) in [(g, false, false), (g, true, true), (art, false, true)] {
        let mut s = Selection::default();
        s.set([selected, drawn]);
        let c = ToolContext { outline, ..cx(&d, &s, &paint) };
        for joining in [None, Some((drawn, 0))] {
            let found = |p| open_end_at(&c, p, c.point_tol(), joining);
            let name = format!("{selected:?}, outline: {outline}, joining: {joining:?}");
            assert_eq!(found(hidden), whole.then_some((art, 0, true)), "the hidden end, {name}");
            assert_eq!(found(shown), Some((art, 0, false)), "the shown end, {name}");
            assert_eq!(found(beside), Some((art, 1, whole)), "the nearest end that shows, {name}");
        }
    }

    let mut s = Selection::default();
    s.set([g]);
    let c = cx(&d, &s, &paint);
    assert_eq!(PenTool::default().cursor(&c, hidden, Mods::default()), Cursor::Pen);
    let press = PenTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, hidden.x, hidden.y));
    assert!(matches!(&press[..], [Action::Begin(_), Action::Preview(cmd, _)] if cmd == "path.create"), "a new path begins: {press:?}");
    assert_eq!(PenTool::default().cursor(&c, shown, Mods::default()), Cursor::PenContinue);
}

/// A click on the shown part of an unselected path, beside an end that a clipping mask cuts off,
/// does not continue the path from that end, whether it stands alone or in a compound path.
#[test]
fn a_click_beside_a_hidden_end_of_an_unselected_path_does_not_continue_it() {
    let end = Point::new(300.0, 400.0);
    let (s, paint) = (Selection::default(), paint());
    for (left, compound, shows) in [(290.0, false, true), (301.0, false, false), (290.0, true, true), (301.0, true, false)] {
        let (mut d, _) = doc_with_rect();
        let (id, whole) = (d.alloc_id(), d.alloc_id());
        let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[end, Point::new(380.0, 400.0)], false));
        let mut art = Node::path(id, line, vectorcraft_doc::Appearance::default_art());
        if compound {
            art = Node::new(whole, NodeKind::Compound { children: vec![std::sync::Arc::new(art)], rule: Default::default() });
            art.appearance = vectorcraft_doc::Appearance::default_art().into();
        }
        add_masked_layer(&mut d, craft_geom::Rect::new(left, 350.0, 395.0, 450.0), art);
        let c = cx(&d, &s, &paint);
        let found = |c: &ToolContext| open_end_at(c, end + Vec2::new(2.0, 0.0), c.point_tol(), None);
        let name = format!("a mask from x = {left}, compound: {compound}");
        assert_eq!(found(&c), shows.then_some((id, 0, true)), "{name}");
        assert_eq!(found(&ToolContext { outline: true, ..c }), Some((id, 0, true)), "Outline view, {name}");
    }
}

/// The clipping path of a group is not joined, selected or not: the join would remove it.
#[test]
fn a_join_leaves_a_clipping_path() {
    let end = Point::new(300.0, 400.0);
    for clipping in [false, true] {
        let (mut d, id, mut s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
        let (path, group) = (d.alloc_id(), d.alloc_id());
        let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[end, Point::new(380.0, 400.0)], false));
        let mut line = vectorcraft_doc::Node::path(path, line, vectorcraft_doc::Appearance::default_art());
        line.set_clipping_path(clipping);
        let children = vec![std::sync::Arc::new(line)];
        d.insert(Some(d.layers[0].id), 2, Node::new(group, NodeKind::Group { children, clip: clipping })).unwrap();
        s.set([id, path]);
        let paint = paint();
        let c = cx(&d, &s, &paint);
        assert_eq!(open_end_at(&c, end, c.point_tol(), Some((id, 0))), (!clipping).then_some((path, 0, true)), "clipping: {clipping}");
    }
}

/// Ends that differ by a rounding error in their distance are equally near, so the selected path's
/// comes first.
#[test]
fn a_join_ignores_a_rounding_error_between_two_ends() {
    let (mut d, id, mut s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
    let layer = d.layers[0].id;
    let mut add = |x: f64, y: f64| {
        let id = d.alloc_id();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(x, 400.0), Point::new(300.0, y)], false));
        d.insert(Some(layer), usize::MAX, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let selected = add(300.0, 320.0);
    add(300.0 + 1e-10, 480.0);
    s.set([id, selected]);
    let paint = paint();
    let c = cx(&d, &s, &paint);
    assert_eq!(open_end_at(&c, Point::new(302.0, 400.0), c.point_tol(), Some((id, 0))), Some((selected, 0, true)));
}

/// A join leaves an end that other art hides: a placed page, which a click hits by its box, the fill
/// of a shape under its own wide stroke, or a clipping mask that cuts the end off. Outline view
/// shows the end through the page.
#[test]
fn a_join_leaves_a_hidden_end() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::SubPath::polyline(&[a, b], false);
    let node = |id, sp| vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art());
    let (blank, id, s) = drawing(line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)));
    let layer = blank.layers[0].id;
    let mut plain = blank.clone();
    let other = plain.alloc_id();
    plain.insert(Some(layer), 2, node(other, line(end, Point::new(380.0, 400.0)))).unwrap();
    let paint = paint();
    let found = |d: &vectorcraft_doc::Document, outline: bool| {
        let c = ToolContext { outline, ..cx(d, &s, &paint) };
        open_end_at(&c, end + Vec2::new(2.0, 0.0), c.point_tol(), Some((id, 0)))
    };
    let shown = Some((other, 0, true));
    assert_eq!(found(&plain, false), shown, "nothing hides the end");

    let mut page = plain.clone();
    add_linked_page(&mut page, craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0), "page.pdf");
    assert_eq!(found(&page, false), None, "a page covers the end");
    assert_eq!(found(&page, true), shown, "outline view");

    let mut stroked = plain.clone();
    let shape = stroked.alloc_id();
    let mut art = vectorcraft_doc::Appearance::default_art();
    art.stroke_mut().unwrap().width = 20.0;
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(295.0, 350.0, 395.0, 450.0));
    stroked.insert(Some(layer), 3, vectorcraft_doc::Node::path(shape, rect, art)).unwrap();
    assert_eq!(found(&stroked, false), None, "a fill under its own stroke covers the end");

    for (left, want) in [(290.0, shown), (301.0, None)] {
        let mut masked = blank.clone();
        assert_eq!(masked.alloc_id(), other);
        add_masked_layer(&mut masked, craft_geom::Rect::new(left, 350.0, 395.0, 450.0), node(other, line(end, Point::new(380.0, 400.0))));
        assert_eq!(found(&masked, false), want, "a mask from x = {left}");
    }
}

/// Art above an end covers it when it is locked too, itself or by its layer, and a line crossing above
/// that art does not uncover the end. Hidden art and art of no opacity cover nothing.
#[test]
fn a_join_leaves_an_end_under_locked_art() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    let node = |id, path| vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
    let (other, sheet, crossing) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(d.layers[0].id), 2, node(other, line(end, Point::new(380.0, 400.0)))).unwrap();
    let above = d.add_layer(Some("Above"));
    d.insert(Some(above), 0, node(sheet, craft_geom::shapes::rectangle(craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0)))).unwrap();
    d.insert(Some(above), 1, node(crossing, line(Point::new(250.0, 351.0), Point::new(350.0, 451.0)))).unwrap();
    let paint = paint();
    let found = |d: &vectorcraft_doc::Document| {
        let c = cx(d, &s, &paint);
        open_end_at(&c, end, c.point_tol(), Some((id, 0)))
    };
    assert_eq!(found(&d), None, "the sheet covers the end");
    for locked in [sheet, above] {
        let mut d = d.clone();
        d.node_mut(locked).unwrap().locked = true;
        assert_eq!(found(&d), None, "locked: {locked:?}");
    }
    let mut hidden = d.clone();
    hidden.node_mut(sheet).unwrap().visible = false;
    assert_eq!(found(&hidden), Some((other, 0, true)), "hidden art");
    let mut clear = d.clone();
    clear.node_mut(sheet).unwrap().opacity = 0.0;
    assert_eq!(found(&clear), Some((other, 0, true)), "art of no opacity");
}

/// Whether a join finds the end of an open path that art on a layer above lies over: `cover` puts that
/// art, on the square (250, 350)–(350, 450), into the document on the empty layer it is given.
fn joins_an_end_under(cover: impl FnOnce(&mut vectorcraft_doc::Document, NodeId, craft_geom::Rect)) -> bool {
    joins_an_end_in_view(false, cover)
}

/// [`joins_an_end_under`] with template layers hidden by the view or not.
fn joins_an_end_in_view(hide_templates: bool, cover: impl FnOnce(&mut vectorcraft_doc::Document, NodeId, craft_geom::Rect)) -> bool {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::SubPath::polyline(&[a, b], false);
    let (mut d, id, s) = drawing(line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)));
    let other = d.alloc_id();
    let path = craft_geom::PathData::single(line(end, Point::new(380.0, 400.0)));
    d.insert(Some(d.layers[0].id), 2, vectorcraft_doc::Node::path(other, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let above = d.add_layer(Some("Above"));
    cover(&mut d, above, craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0));
    let paint = paint();
    let c = ToolContext { hide_templates, ..cx(&d, &s, &paint) };
    let found = open_end_at(&c, end, c.point_tol(), Some((id, 0)));
    assert!(found.is_none() || found == Some((other, 0, true)), "{found:?}");
    found.is_some()
}

/// A square of `r` with a fill.
fn sheet(d: &mut vectorcraft_doc::Document, r: craft_geom::Rect) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art())
}

/// An image over `r`.
fn photo(d: &mut vectorcraft_doc::Document, r: craft_geom::Rect) -> vectorcraft_doc::Node {
    let xf = craft_geom::Affine::translate((r.x0, r.y0));
    d.images.insert("k".into(), vectorcraft_doc::ImageBlob::new("image/png", vec![1]));
    let im = vectorcraft_doc::ImageObject { key: "k".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
    vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
}

/// The end of a path under a locked photo is joined where the photo is half-transparent. An opaque photo
/// covers the end, also when its layer dims its images, which draws white over them.
#[test]
fn a_join_takes_an_end_under_a_faded_locked_image() {
    let joins = |opacity, dim| {
        joins_an_end_under(|d, layer, r| {
            let image = vectorcraft_doc::Node { locked: true, opacity, ..photo(d, r) };
            d.insert(Some(layer), 0, image).unwrap();
            if let NodeKind::Layer { dim_images, .. } = &mut d.node_mut(layer).unwrap().kind {
                *dim_images = dim;
            }
        })
    };
    assert!(!joins(1.0, None), "an opaque image");
    assert!(joins(0.5, None), "a half-transparent image");
    assert!(!joins(1.0, Some(50)), "a dimmed image");
}

/// An image whose pixels are missing covers no end, nor does a filled shape with an opacity mask, which
/// shows the end where the mask is dark.
#[test]
fn a_join_takes_an_end_under_a_missing_image_or_masked_art() {
    let missing = joins_an_end_under(|d, layer, r| {
        let image = photo(d, r);
        d.images.clear();
        d.insert(Some(layer), 0, image).unwrap();
    });
    assert!(missing, "an image without pixels");
    let masked = |disabled| {
        joins_an_end_under(|d, layer, r| {
            let (mut art, dark) = (sheet(d, r), sheet(d, r));
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { disabled, ..vectorcraft_doc::OpacityMask::new(dark, true) }));
            d.insert(Some(layer), 0, art).unwrap();
        })
    };
    assert!(masked(false), "an opacity mask");
    assert!(!masked(true), "a disabled opacity mask");
}

/// The art of a template layer covers an end while the view shows template layers, also with the layer's
/// Preview off, which draws another layer in outline. With them hidden, the end of a path under it is
/// joined.
#[test]
fn a_join_leaves_an_end_under_a_shown_template_layer() {
    let joins = |on, shown, hide_templates| {
        joins_an_end_in_view(hide_templates, |d, layer, r| {
            let art = photo(d, r);
            d.insert(Some(layer), 0, art).unwrap();
            let n = d.node_mut(layer).unwrap();
            n.locked = true;
            if let NodeKind::Layer { template, preview, .. } = &mut n.kind {
                (*template, *preview) = (on, shown);
            }
        })
    };
    assert!(!joins(true, true, false), "a template layer");
    assert!(!joins(true, false, false), "a template layer with Preview off");
    assert!(joins(true, true, true), "a hidden template layer");
    assert!(!joins(false, true, true), "a locked layer that is not a template");
    assert!(joins(false, false, false), "a layer in outline");
}

/// In a knockout group, a half-transparent shape erases what is below it in that group, so it covers an
/// end there. The end of a path below the group shows through it and is joined.
#[test]
fn a_join_leaves_an_end_that_a_knockout_group_erases() {
    use vectorcraft_doc::Knockout;
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::SubPath::polyline(&[a, b], false);
    let node = |id, sp| vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art());
    let (mut d, id, s) = drawing(line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)));
    let layer = d.layers[0].id;
    let (low, held, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let art = vectorcraft_doc::Node { opacity: 0.5, ..sheet(&mut d, craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0)) };
    let children = vec![std::sync::Arc::new(node(held, line(end, Point::new(300.0, 480.0)))), std::sync::Arc::new(art)];
    d.insert(Some(layer), 2, vectorcraft_doc::Node::group(group, children)).unwrap();
    let paint = paint();
    let found = |d: &vectorcraft_doc::Document| {
        let c = cx(d, &s, &paint);
        open_end_at(&c, end, c.point_tol(), Some((id, 0)))
    };
    assert_eq!(found(&d), Some((held, 0, true)), "a group that does not knock out");
    d.node_mut(group).unwrap().knockout = Knockout::On;
    assert_eq!(found(&d), None, "the shape erases the end in its knockout group");
    d.insert(Some(layer), 2, node(low, line(end, Point::new(380.0, 400.0)))).unwrap();
    assert_eq!(found(&d), Some((low, 0, true)), "the end below the group shows through it");
}

/// The end of a path shows through a filled shape in a half-transparent group, on a half-transparent
/// layer, or blended with what is below it, and is joined.
#[test]
fn a_join_takes_an_end_seen_through_a_holder() {
    let joins = |group_opacity, layer_opacity, blend| {
        joins_an_end_under(|d, layer, r| {
            let art = sheet(d, r);
            let group = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(art)]);
            d.insert(Some(layer), 0, vectorcraft_doc::Node { opacity: group_opacity, blend, ..group }).unwrap();
            d.node_mut(layer).unwrap().opacity = layer_opacity;
        })
    };
    use vectorcraft_color::BlendMode::{Multiply, Normal};
    assert!(!joins(1.0, 1.0, Normal), "an opaque group");
    assert!(joins(0.5, 1.0, Normal), "a half-transparent group");
    assert!(joins(1.0, 0.5, Normal), "a half-transparent layer");
    assert!(joins(1.0, 1.0, Multiply), "a group that multiplies");
}

/// An opaque fill covers an end when it is locked too. A half-transparent fill row shows the end.
#[test]
fn a_join_leaves_an_end_under_an_opaque_locked_fill() {
    let joins = |opacity| {
        joins_an_end_under(|d, layer, r| {
            let mut art = sheet(d, r);
            art.locked = true;
            art.appearance.fill_mut().unwrap().opacity = opacity;
            d.insert(Some(layer), 0, art).unwrap();
        })
    };
    assert!(!joins(1.0));
    assert!(joins(0.5), "a half-transparent fill");
}

/// Two ends at one point, one inside a half-transparent group under a fill of that group and one below
/// the group: the fill hides the first, which fades with it, and the second shows through both.
#[test]
fn a_join_takes_an_end_below_a_faded_group_not_one_in_it() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::SubPath::polyline(&[a, b], false);
    let node = |id, sp| vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art());
    let (mut d, id, s) = drawing(line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)));
    let layer = d.layers[0].id;
    let (low, held, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let art = sheet(&mut d, craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0));
    let children = vec![std::sync::Arc::new(node(held, line(end, Point::new(300.0, 480.0)))), std::sync::Arc::new(art)];
    d.insert(Some(layer), 2, vectorcraft_doc::Node { opacity: 0.5, ..vectorcraft_doc::Node::group(group, children) }).unwrap();
    let paint = paint();
    let found = |d: &vectorcraft_doc::Document| {
        let c = cx(d, &s, &paint);
        open_end_at(&c, end, c.point_tol(), Some((id, 0)))
    };
    assert_eq!(found(&d), None, "the fill in the group hides the end in it");
    d.insert(Some(layer), 2, node(low, line(end, Point::new(380.0, 400.0)))).unwrap();
    assert_eq!(found(&d), Some((low, 0, true)), "the end below the group shows through it");
}

/// However many objects lie over an end, a join finds it under lines that cross it, and leaves it
/// where the art just above it covers it.
#[test]
fn a_join_looks_through_every_object_above_an_end() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    let node = |id, path| vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
    for covered in [false, true] {
        let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
        let layer = d.layers[0].id;
        let other = d.alloc_id();
        d.insert(Some(layer), 2, node(other, line(end, Point::new(380.0, 400.0)))).unwrap();
        if covered {
            let sheet = d.alloc_id();
            d.insert(Some(layer), 3, node(sheet, craft_geom::shapes::rectangle(craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0)))).unwrap();
        }
        for _ in 0..300 {
            let crossing = d.alloc_id();
            d.insert(Some(layer), usize::MAX, node(crossing, line(Point::new(250.0, 351.0), Point::new(350.0, 451.0)))).unwrap();
        }
        let paint = paint();
        let c = cx(&d, &s, &paint);
        let want = if covered { None } else { Some((other, 0, true)) };
        assert_eq!(open_end_at(&c, end, c.point_tol(), Some((id, 0))), want, "covered: {covered}");
    }
}

/// While one member of a compound path is drawn on, an end of another member that other art covers is
/// passed over, for a visible end a little farther away.
#[test]
fn a_join_leaves_a_covered_end_of_the_compound_path() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    let node = |id, path| vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
    let (drawn, member, whole, sheet, outside) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let children = vec![
        std::sync::Arc::new(node(drawn, line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)))),
        std::sync::Arc::new(node(member, line(end, Point::new(380.0, 340.0)))),
    ];
    d.insert(Some(layer), 1, vectorcraft_doc::Node::new(whole, NodeKind::Compound { children, rule: Default::default() })).unwrap();
    let mut s = Selection::default();
    s.set([drawn]);
    let paint = paint();
    let found = |d: &vectorcraft_doc::Document| {
        let c = cx(d, &s, &paint);
        open_end_at(&c, end, c.point_tol(), Some((drawn, 0)))
    };
    assert_eq!(found(&d), Some((member, 0, true)), "nothing covers the member's end");
    d.insert(Some(layer), 2, node(sheet, craft_geom::shapes::rectangle(craft_geom::Rect::new(250.0, 350.0, 301.0, 450.0)))).unwrap();
    assert_eq!(found(&d), None, "the sheet covers it");
    d.insert(Some(layer), 3, node(outside, line(end + Vec2::new(2.0, 0.0), Point::new(302.0, 480.0)))).unwrap();
    assert_eq!(found(&d), Some((outside, 0, true)), "a visible end is taken instead");
}

/// In isolation mode the art outside the isolated group, which clicks pass through, covers no end, and
/// its own ends are not joined. An end on the edge of a clipping mask still shows, and is joined.
#[test]
fn a_join_heeds_isolation_and_the_edge_of_a_mask() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    let node = |id, path| vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let (drawn, other, group, sheet) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let children = vec![
        std::sync::Arc::new(node(drawn, line(Point::new(10.0, 300.0), Point::new(60.0, 340.0)))),
        std::sync::Arc::new(node(other, line(end, Point::new(380.0, 340.0)))),
    ];
    d.insert(Some(layer), 1, vectorcraft_doc::Node::group(group, children)).unwrap();
    d.insert(Some(layer), 2, node(sheet, craft_geom::shapes::rectangle(craft_geom::Rect::new(250.0, 350.0, 350.0, 450.0)))).unwrap();
    let mut s = Selection::default();
    s.set([drawn]);
    let paint = paint();
    let found = |isolation| {
        let c = ToolContext { isolation, ..cx(&d, &s, &paint) };
        open_end_at(&c, end, c.point_tol(), Some((drawn, 0)))
    };
    assert_eq!(found(None), None, "the sheet covers the end");
    assert_eq!(found(Some(group)), Some((other, 0, true)), "the sheet is outside the isolated group");
    assert_eq!(found(Some(drawn)), None, "the other path is outside the isolated one");

    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
    let other = d.alloc_id();
    add_masked_layer(&mut d, craft_geom::Rect::new(300.0, 350.0, 395.0, 450.0), node(other, line(end, Point::new(380.0, 400.0))));
    let c = cx(&d, &s, &paint);
    let inside = end + Vec2::new(1.0, 0.0);
    assert_eq!(open_end_at(&c, inside, c.point_tol(), Some((id, 0))), Some((other, 0, true)), "the end is on the mask's edge");
}

/// A press too far from an open path to pick it, but within the snapping tolerance of its end, lands
/// on the end: with nothing drawn yet the Pen goes on from it, and a path being drawn joins the
/// other there. With Smart Guides and Snap to Point off, the press places an anchor where it is.
#[test]
fn a_press_smart_guides_land_on_another_paths_end_continues_or_joins_it() {
    let end = Point::new(300.0, 400.0);
    let line = |a: Point, b: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    let (mut d, id, drawn) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 340.0)], false));
    let other = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        2,
        vectorcraft_doc::Node::path(other, line(end, Point::new(380.0, 340.0)), vectorcraft_doc::Appearance::default_art()),
    )
    .unwrap();
    // 1 pt along the path from its end and 3.75 pt to the side of it.
    let raw = end + Vec2::new(0.8, -0.6) + Vec2::new(-0.6, -0.8) * 3.75;
    let none = Selection::default();
    let p = paint();
    let c = cx(&d, &none, &p);
    assert!(open_end_at(&c, raw, c.tol(5.0).max(c.point_tol()), None).is_none(), "the press itself picks no path");
    assert_eq!(DrawSnap::default().press(&c, raw, &[], None), end, "it snaps to the end, not to the path 1 pt along it");

    let press = |cx: &ToolContext| PenTool::default().pointer(cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    let off = |cx| ToolContext { smart_guides: false, snap_to_point: false, ..cx };
    assert_eq!(
        press(&c),
        vec![
            Action::Exec("select.set".into(), json!({"ids": [other.0]})),
            Action::Exec("path.reverse".into(), json!({"ids": [other.0], "subpath": 0}))
        ]
    );
    let new = json!({"anchors": [{"x": raw.x, "y": raw.y}]});
    assert_eq!(press(&off(c)), vec![Action::Begin("Pen".into()), Action::Preview("path.create".into(), new)]);

    let press = |cx: &ToolContext| PenTool { drawing: true, ..PenTool::default() }.pointer(cx, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    let c = cx(&d, &drawn, &p);
    let mut hovering = PenTool { drawing: true, ..PenTool::default() };
    hovering.pointer(&c, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
    assert_eq!(hovering.hover_object(&c, raw, Mods::default()).map(|h| h.id), Some(other), "the outline names the path it joins");
    let join = json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0], "drawing": true});
    assert_eq!(press(&c), vec![Action::Exec("path.join".into(), join)]);
    let next = json!({"id": id.0, "x": raw.x, "y": raw.y, "subpath": 0});
    assert_eq!(press(&off(c)), vec![Action::Begin("Pen".into()), Action::Preview("path.appendAnchor".into(), next)]);
}

/// The Pen's hover object is the one a press acts on: another object's path where the press starts a
/// new path on it, the path whose end the press continues though another object's corner is nearer, and
/// none where the press adds an anchor to the selected path.
#[test]
fn the_hover_object_is_the_one_a_press_acts_on() {
    let (d, rect) = doc_with_rect();
    let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(112.0, 100.0), Point::new(96.0, 100.0)], false));
    let mut d = d;
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), usize::MAX, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (none, mut selected, p) = (Selection::default(), Selection::default(), paint());
    selected.add(rect);
    let named = |s: &Selection, at: Point| {
        let (c, mut pen) = (cx(&d, s, &p), PenTool::default());
        pen.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        pen.hover_object(&c, at, Mods::default()).map(|h| h.id)
    };
    // The raw pointer picks the line, and the snap takes the nearer rectangle corner.
    let by_end = Point::new(98.5, 100.0);
    let c = cx(&d, &none, &p);
    assert_eq!(open_end_at(&c, by_end, c.tol(5.0).max(c.point_tol()), None), Some((id, 0, false)));
    assert_eq!(DrawSnap::default().press(&c, by_end, &[], None), Point::new(100.0, 100.0));
    assert_eq!(named(&none, by_end), Some(id), "the line's end");
    let edge = Point::new(130.0, 101.0);
    assert_eq!(named(&none, edge), Some(rect), "a new path on the edge");
    assert_eq!(named(&selected, edge), None, "an anchor added to the selected path");
}

/// The rectangle's corner pulls the point within reach of the first anchor of the path being drawn:
/// the press closes that path, so the hover names no object.
#[test]
fn the_hover_object_is_none_where_the_snapped_press_closes_the_path() {
    let points = [Point::new(96.0, 100.0), Point::new(60.0, 60.0), Point::new(60.0, 150.0)];
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&points, false));
    let paint = paint();
    let c = cx(&d, &s, &paint);
    let at = Point::new(102.5, 100.0);
    assert!(at.distance(points[0]) > c.tol(5.0).max(c.point_tol()), "the pointer itself misses the anchor");
    let mut pen = PenTool { drawing: true, ..PenTool::default() };
    pen.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(pen.snap.landed(&c, at), Some(Point::new(100.0, 100.0)));
    assert!(pen.snap.hover_object(&c, at).is_some());
    assert!(pen.hover_object(&c, at, Mods::default()).is_none());
    let acts = pen.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(acts.first(), Some(&Action::Begin("Close Path".into())));
}

/// The artboard's center, which belongs to no object, pulls the point within reach of a path end: the
/// press continues that path, so the hover names it. Where the end is the first one of the path being
/// drawn, the press closes that path and the hover names nothing.
#[test]
fn the_hover_object_follows_a_point_that_snaps_to_no_object() {
    let points = [Point::new(254.0, 250.0), Point::new(354.0, 250.0), Point::new(354.0, 350.0)];
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&points, false));
    let paint = paint();
    let c = cx(&d, &s, &paint);
    let at = Point::new(247.0, 250.0);
    for (drawing, want) in [(false, Some(id)), (true, None)] {
        let mut pen = PenTool { drawing, ..PenTool::default() };
        pen.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(pen.snap.landed(&c, at), Some(Point::new(250.0, 250.0)));
        assert!(pen.snap.hover_object(&c, at).is_none());
        assert_eq!(pen.hover_object(&c, at, Mods::default()).map(|h| h.id), want, "drawing: {drawing}");
        let acts = pen.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let first = if drawing { Action::Begin("Close Path".into()) } else { Action::Exec("path.reverse".into(), json!({"subpath": 0})) };
        assert_eq!(acts.first(), Some(&first));
    }
}

#[test]
fn the_hover_object_names_the_path_a_press_joins() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let (other, active) = (d.alloc_id(), d.alloc_id());
    let line = |id, a, b| vectorcraft_doc::Node::path(id, craft_geom::shapes::line(a, b), vectorcraft_doc::Appearance::default_art());
    d.insert(Some(layer), usize::MAX, line(other, Point::new(112.0, 100.0), Point::new(96.0, 100.0))).unwrap();
    d.insert(Some(layer), usize::MAX, line(active, Point::new(98.5, 20.0), Point::new(98.5, 180.0))).unwrap();
    let (mut s, paint) = (Selection::default(), paint());
    s.set([active]);
    let c = cx(&d, &s, &paint);
    let p = Point::new(98.5, 100.0);
    let tol = c.tol(5.0).max(c.point_tol());
    assert_eq!(open_end_at(&c, p, tol, None), None);
    assert_eq!(open_end_at(&c, p, tol, Some((active, 0))), Some((other, 0, false)));

    let mut pen = PenTool { drawing: true, path: Some(active), subpath: Some(0), ..PenTool::default() };
    pen.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
    assert_eq!(pen.cursor(&c, p, Mods::default()), Cursor::PenJoin);
    assert_eq!(pen.hover, Some(Point::new(100.0, 100.0)));
    assert_eq!(pen.hover_object(&c, p, Mods::default()).map(|h| h.id), Some(other));
    assert_eq!(
        pen.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)),
        vec![Action::Exec("path.join".into(), json!({"ids": [active.0, other.0], "ends": ["last", "last"], "subpaths": [0, 0], "drawing": true}))]
    );
}

#[test]
fn first_click_creates_path() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool::default();
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
    assert_eq!(a[0], Action::Begin("Pen".into()));
    assert!(matches!(&a[1], Action::Preview(c, _) if c == "path.create"));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 10.0, 10.0)), vec![Action::Commit]);
}

#[test]
fn alt_pressed_mid_drag_keeps_the_incoming_handle() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::shapes::line(Point::new(10.0, 300.0), Point::new(60.0, 300.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    let alt = Mods { alt: true, ..Mods::default() };
    let handles = |acts: Vec<Action>| match acts.as_slice() {
        [Action::Preview(c, v)] if c == "path.appendAnchor" => (v["in"].clone(), v["out"].clone()),
        other => panic!("not an anchor preview: {other:?}"),
    };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 420.0));
    let drag = PointerEvent::new(PointerKind::Drag, 450.0, 420.0);
    assert_eq!(handles(t.pointer(&cx, &drag)), (json!([350.0, 420.0]), json!([450.0, 420.0])));
    // Alt goes down: the curve shaped so far stays, and only the outgoing handle moves on.
    let drag = PointerEvent::new(PointerKind::Drag, 450.0, 470.0).with_mods(alt);
    assert_eq!(handles(t.pointer(&cx, &drag)), (json!([350.0, 420.0]), json!([450.0, 470.0])));
    let drag = PointerEvent::new(PointerKind::Drag, 400.0, 480.0).with_mods(alt);
    assert_eq!(handles(t.pointer(&cx, &drag)), (json!([350.0, 420.0]), json!([400.0, 480.0])));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 400.0, 480.0).with_mods(alt)), vec![Action::Commit]);
    // Alt held from the start: the new anchor gets an outgoing handle only.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 440.0).with_mods(alt));
    let drag = PointerEvent::new(PointerKind::Drag, 340.0, 440.0).with_mods(alt);
    assert_eq!(handles(t.pointer(&cx, &drag)), (json!([300.0, 440.0]), json!([340.0, 440.0])));
}

/// The incoming and outgoing handles that the preview `acts` gives the anchor being placed.
fn placed_handles(acts: &[Action]) -> (Point, Point) {
    let anchor = match acts {
        [Action::Preview(c, v)] if c == "path.create" => &v["anchors"][0],
        [Action::Preview(c, v)] if c == "path.appendAnchor" => v,
        other => panic!("not an anchor preview: {other:?}"),
    };
    let at = |key: &str| Point::new(anchor[key][0].as_f64().unwrap(), anchor[key][1].as_f64().unwrap());
    (at("in"), at("out"))
}

const CMD: Mods = Mods { shift: false, alt: false, cmd: true, ctrl: false, space: false };

/// #3851: Cmd/Ctrl pressed while a drag places an anchor keeps the incoming handle, and only the
/// length of the outgoing one follows the pointer, on the first anchor of a path and on a later one.
#[test]
fn cmd_pressed_mid_drag_changes_the_length_of_the_outgoing_handle_alone() {
    let (empty, none) = (vectorcraft_doc::Document::new(800.0, 800.0), Selection::default());
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    for (cx, mut t) in [(plain(&empty, &none, &p), PenTool::default()), (plain(&d, &s, &p), PenTool { drawing: true, ..PenTool::default() })] {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 420.0));
        let mut drag = |x: f64, y: f64, m: Mods| {
            let handles = placed_handles(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(m)));
            let out = handles.1 - Point::new(400.0, 420.0);
            assert_eq!(t.readout(&cx), drag_readout(out.x, out.y), "the Info panel shows the handle drawn");
            handles
        };
        let incoming = Point::new(350.0, 420.0);
        assert_eq!(drag(450.0, 420.0, Mods::default()), (incoming, Point::new(450.0, 420.0)));
        assert_eq!(drag(480.0, 420.0, CMD), (incoming, Point::new(480.0, 420.0)), "longer");
        assert_eq!(drag(430.0, 500.0, CMD), (incoming, Point::new(430.0, 420.0)), "in line, off the pointer");
        let shift = Mods { shift: true, ..CMD };
        assert_eq!(drag(480.0, 450.0, shift), (incoming, Point::new(480.0, 420.0)), "Shift changes nothing");
        // Back over the anchor, the outgoing handle retracts instead of crossing to the other side.
        assert_eq!(drag(370.0, 420.0, CMD), (incoming, Point::new(400.0, 420.0)));
        assert_eq!(drag(460.0, 420.0, CMD), (incoming, Point::new(460.0, 420.0)), "out again");
        // Alt has the say while both are held; letting it go takes the outgoing handle back in line.
        let both = Mods { alt: true, ..CMD };
        assert_eq!(drag(400.0, 480.0, both), (incoming, Point::new(400.0, 480.0)));
        assert_eq!(drag(440.0, 480.0, CMD), (incoming, Point::new(440.0, 420.0)));
        // Without it the handles mirror each other again.
        assert_eq!(drag(400.0, 450.0, Mods::default()), (Point::new(400.0, 390.0), Point::new(400.0, 450.0)));
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 400.0, 450.0)), vec![Action::Commit]);
    }
}

/// Cmd/Ctrl or Alt down before the drag has pulled a handle out: the handles start at the anchor
/// pressed, not where an earlier drag left them. Cmd/Ctrl has no line to keep, so they mirror each
/// other; Alt leaves the incoming one retracted.
#[test]
fn a_modifier_down_before_the_first_handle_starts_at_the_new_anchor() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let at = Point::new(300.0, 200.0);
    let place = |m: Mods, to: [Point; 2]| {
        let mut t = PenTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 100.0));
        t.deactivate(&cx);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        to.map(|q| placed_handles(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x, q.y).with_mods(m))))
    };
    let to = [Point::new(310.0, 200.0), Point::new(300.0, 240.0)];
    assert_eq!(place(CMD, to), [(Point::new(290.0, 200.0), to[0]), (Point::new(300.0, 160.0), to[1])]);
    assert_eq!(place(Mods { alt: true, ..Mods::default() }, to), [(at, to[0]), (at, to[1])]);
}

/// Cmd/Ctrl let go and pressed again with no drag in between keeps the handles shaped by then.
#[test]
fn cmd_pressed_again_between_two_drags_keeps_the_incoming_handle() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
    // Down before a handle was out: the two mirror each other.
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 220.0, 200.0).with_mods(CMD));
    assert_eq!(placed_handles(&acts), (Point::new(180.0, 200.0), Point::new(220.0, 200.0)));
    t.pointer_cmd_released();
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 200.0).with_mods(CMD));
    assert_eq!(placed_handles(&acts), (Point::new(180.0, 200.0), Point::new(260.0, 200.0)));
}

/// Alt pressed and let go while Cmd/Ctrl stays down is no new press of Cmd/Ctrl: handles that mirrored
/// each other because none was out go on doing so, until Cmd/Ctrl itself is let go, with Alt held or not.
#[test]
fn alt_let_go_while_cmd_stays_down_keeps_the_handles_mirrored() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
    let mut drag = |x: f64, y: f64, m: Mods| placed_handles(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(m)));
    let alt = Mods { alt: true, ..Mods::default() };
    let both = Mods { alt: true, ..CMD };
    let incoming = Point::new(180.0, 200.0);
    assert_eq!(drag(220.0, 200.0, CMD), (incoming, Point::new(220.0, 200.0)), "no handle was out");
    assert_eq!(drag(200.0, 240.0, both), (incoming, Point::new(200.0, 240.0)), "Alt keeps the incoming handle");
    assert_eq!(drag(200.0, 260.0, CMD), (Point::new(200.0, 140.0), Point::new(200.0, 260.0)), "still mirrored");
    // Cmd/Ctrl let go and pressed again under Alt is a new press: the incoming handle stays.
    assert_eq!(drag(200.0, 260.0, both), (Point::new(200.0, 140.0), Point::new(200.0, 260.0)));
    assert_eq!(drag(200.0, 260.0, alt), (Point::new(200.0, 140.0), Point::new(200.0, 260.0)));
    assert_eq!(drag(240.0, 280.0, CMD), (Point::new(200.0, 140.0), Point::new(200.0, 280.0)));
}

/// Space with Cmd/Ctrl held moves the anchor with both handles, their lengths kept.
#[test]
fn space_moves_an_anchor_with_handles_of_unequal_length() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 220.0, 200.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 280.0, 200.0).with_mods(CMD));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 290.0, 230.0).with_mods(Mods { space: true, ..CMD }));
    assert_eq!(placed_handles(&acts), (Point::new(190.0, 230.0), Point::new(290.0, 230.0)));
}

#[test]
fn space_pressed_inside_the_drag_threshold_moves_the_anchor_by_the_next_move_only() {
    let (d, s) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default());
    let paint = paint();
    let cx = ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &s, &paint) };
    let space = Mods { space: true, ..Mods::default() };
    let mut pen = PenTool::default();
    pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    // Still inside the threshold, Space held: nothing happens yet.
    assert!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 102.0, 100.0).with_mods(space)).is_empty());
    // The move that crosses it moves the anchor by that move (2 px to 4 px), not by the 4 px since the press.
    let acts = pen.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 104.0, 100.0).with_mods(space));
    let Some(Action::Preview(c, v)) = acts.first() else { panic!("not a preview: {acts:?}") };
    assert_eq!(c, "path.create");
    assert_eq!(v["anchors"][0]["x"], json!(102.0), "moved by the delta");
    assert_eq!(v["anchors"][0]["y"], json!(100.0));
}

#[test]
fn space_moves_the_anchor_being_placed() {
    let (mut d, _) = doc_with_rect();
    let space = Mods { space: true, ..Mods::default() };
    // The first anchor of a new path.
    let (s, p) = (Selection::default(), paint());
    let cx0 = cx(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx0, &PointerEvent::new(PointerKind::Down, 400.0, 420.0));
    t.pointer(&cx0, &PointerEvent::new(PointerKind::Drag, 450.0, 420.0));
    let created = |acts: Vec<Action>| match acts.as_slice() {
        [Action::Preview(c, v)] if c == "path.create" => v["anchors"][0].clone(),
        other => panic!("not a create preview: {other:?}"),
    };
    let a = created(t.pointer(&cx0, &PointerEvent::new(PointerKind::Drag, 450.0, 380.0).with_mods(space)));
    assert_eq!(a, json!({"x": 400.0, "y": 380.0, "out": [450.0, 380.0], "in": [350.0, 380.0]}), "moved, handles and all");
    // Space released: the drag shapes the handles round the anchor's new place.
    let a = created(t.pointer(&cx0, &PointerEvent::new(PointerKind::Drag, 460.0, 380.0)));
    assert_eq!(a, json!({"x": 400.0, "y": 380.0, "out": [460.0, 380.0], "in": [340.0, 380.0]}));
    // An anchor added to an open path, its handles broken by Alt: the kept incoming handle
    // moves with it.
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::shapes::line(Point::new(10.0, 300.0), Point::new(60.0, 300.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let cx = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    let alt = Mods { alt: true, ..Mods::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 420.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 420.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 470.0).with_mods(alt));
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 450.0).with_mods(Mods { space: true, ..alt }));
    assert_eq!(
        acts,
        vec![Action::Preview(
            "path.appendAnchor".into(),
            json!({"id": id.0, "x": 400.0, "y": 400.0, "in": [350.0, 400.0], "out": [450.0, 450.0], "subpath": 0})
        )]
    );
}

/// A document with an open path of `anchors`, selected, being drawn by a Pen.
fn drawing(anchors: craft_geom::SubPath) -> (vectorcraft_doc::Document, NodeId, Selection) {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let path = craft_geom::PathData::single(anchors);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    (d, id, s)
}

fn set_out(id: NodeId, ai: usize, x: f64, y: f64) -> Action {
    Action::Preview("path.setHandle".into(), json!({"id": id.0, "subpath": 0, "anchor": ai, "which": "out", "x": x, "y": y, "independent": true}))
}

#[test]
fn clicking_the_last_anchor_retracts_its_handle_and_dragging_pulls_a_new_one() {
    // The last anchor is smooth: handles at 40 and 80 either side of (60, 300).
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false);
    sp.anchors[1].h_in = Point::new(40.0, 300.0);
    sp.anchors[1].h_out = Point::new(80.0, 300.0);
    let (d, id, s) = drawing(sp);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.cursor(&cx, Point::new(61.0, 301.0), Mods::default()), Cursor::PenConvert);
    // A click retracts the outgoing handle and adds no anchor.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 61.0, 301.0));
    assert_eq!(a, vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 60.0, 300.0)]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 61.0, 301.0)), vec![Action::Commit]);
    // A drag pulls a new outgoing handle out.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 60.0, 300.0));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 70.0, 280.0)), vec![set_out(id, 1, 70.0, 280.0)]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 70.0, 280.0)), vec![Action::Commit]);
    // Elsewhere a click still adds an anchor, and the first anchor still closes the path.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 400.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor"), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 400.0));
    assert_eq!(t.cursor(&cx, Point::new(10.0, 300.0), Mods::default()), Cursor::PenClose);
}

/// #544: picking the terminal anchor uses the pointer, even when new points snap elsewhere.
#[test]
fn terminal_anchor_conversion_precedes_grid_snapping() {
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(13.0, 303.0), Point::new(63.0, 303.0)], false));
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let p = paint();
    let cx = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.cursor(&cx, Point::new(63.0, 303.0), Mods::default()), Cursor::PenConvert);
    assert_eq!(
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 63.0, 303.0)),
        vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 63.0, 303.0)]
    );
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 63.0, 303.0)), vec![Action::Commit]);
    // The same raw picking applies when resuming the path and when closing it.
    let mut t = PenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(63.0, 303.0), Mods::default()), Cursor::PenContinue);
    assert!(click(&mut t, &cx, 63.0, 303.0, Mods::default()).is_empty());
    assert_eq!(t.active(&cx).map(|a| a.0), Some(id));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 13.0, 303.0)), close_press(id, Point::new(13.0, 303.0)));
}

#[test]
fn smart_guides_cannot_steal_a_terminal_anchor_press() {
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let other = d.alloc_id();
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(66.0, 300.0, 76.0, 310.0));
    d.insert(Some(d.layers[0].id), 2, vectorcraft_doc::Node::path(other, rect, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let pos = Point::new(63.0, 300.0);
    assert_eq!(crate::guides::snap_draw(&cx, pos, &[id]).0, Point::new(66.0, 300.0));
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::PenConvert);
    assert_eq!(
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pos.x, pos.y)),
        vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 60.0, 300.0)]
    );
}

/// Nearby endpoints share a pick radius: use the closest one for cursor and press.
#[test]
fn overlapping_endpoint_tolerances_pick_the_nearest_end() {
    let paint = paint();
    let mut failures = vec![];
    for zoom in [0.5, 1.0, 2.0] {
        let first = Point::new(100.0, 300.0);
        let last = Point::new(100.0 + 6.0 / zoom, 300.0);
        let (d, id, selection) = drawing(craft_geom::SubPath::polyline(&[first, last], false));
        for grid in [false, true] {
            let cx = ToolContext {
                zoom,
                selection_tolerance: 8.0,
                smart_guides: false,
                snap_to_point: false,
                snap_to_grid: grid,
                ..cx(&d, &selection, &paint)
            };
            for shift in [false, true] {
                let mods = Mods { shift, ..Mods::default() };
                // Include off-anchor clicks in both halves of the overlap and the midpoint.
                for offset in [6.0, 0.0, 1.0, 3.0, 5.0] {
                    let at = Point::new(first.x + offset / zoom, first.y);
                    let first_end = offset <= 3.0;
                    let mut pen = PenTool { drawing: true, ..PenTool::default() };
                    let cursor = if first_end { Cursor::PenClose } else { Cursor::PenConvert };
                    let actual_cursor = pen.cursor(&cx, at, mods);
                    let expected = if first_end {
                        close_press(id, first)
                    } else {
                        vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, last.x, last.y)]
                    };
                    let actual = pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
                    if actual_cursor != cursor || actual != expected {
                        failures.push((zoom, grid, shift, offset, actual_cursor, actual));
                    }
                    assert_eq!(pen.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y)), vec![Action::Commit]);
                }
            }
        }
    }
    assert!(failures.is_empty(), "cursor and press must pick the closest eligible endpoint: {failures:?}");
}

#[test]
fn overlapping_endpoint_tolerances_continue_from_the_nearest_end() {
    let paint = paint();
    let mut failures = vec![];
    for zoom in [0.5, 1.0, 2.0] {
        let first = Point::new(100.0, 300.0);
        let last = Point::new(100.0 + 6.0 / zoom, 300.0);
        let (d, id, selection) = drawing(craft_geom::SubPath::polyline(&[first, last], false));
        for grid in [false, true] {
            let cx = ToolContext {
                zoom,
                selection_tolerance: 8.0,
                smart_guides: false,
                snap_to_point: false,
                snap_to_grid: grid,
                ..cx(&d, &selection, &paint)
            };
            for offset in [6.0, 0.0, 1.0, 3.0, 5.0] {
                let at = Point::new(first.x + offset / zoom, first.y);
                let mut pen = PenTool::default();
                assert_eq!(pen.cursor(&cx, at, Mods::default()), Cursor::PenContinue);
                let expected = if offset < 3.0 { vec![Action::Exec("path.reverse".into(), json!({"subpath": 0}))] } else { vec![] };
                let actual = click(&mut pen, &cx, at.x, at.y, Mods::default());
                if actual != expected {
                    failures.push((zoom, grid, offset, actual));
                }
                assert_eq!(pen.active(&cx).map(|a| a.0), Some(id));
            }
        }
    }
    assert!(failures.is_empty(), "resuming must reverse only for the closest first endpoint: {failures:?}");
}

#[test]
fn coincident_endpoints_keep_the_prior_tie_choice() {
    let at = Point::new(100.0, 300.0);
    let (d, id, selection) = drawing(craft_geom::SubPath::polyline(&[at, at], false));
    let paint = paint();
    for zoom in [0.5, 1.0, 2.0] {
        let cx = ToolContext { zoom, smart_guides: false, snap_to_point: false, ..cx(&d, &selection, &paint) };
        let mut drawing = PenTool { drawing: true, ..PenTool::default() };
        assert_eq!(drawing.cursor(&cx, at, Mods::default()), Cursor::PenClose);
        assert_eq!(click(&mut drawing, &cx, at.x, at.y, Mods::default()), close_press(id, at));
        let mut resuming = PenTool::default();
        assert_eq!(resuming.cursor(&cx, at, Mods::default()), Cursor::PenContinue);
        assert!(click(&mut resuming, &cx, at.x, at.y, Mods::default()).is_empty());
    }
}

#[test]
fn terminal_anchor_uses_the_selection_tolerance_at_each_zoom() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    for zoom in [0.5, 2.0] {
        let cx = ToolContext { zoom, selection_tolerance: 8.0, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let pos = Point::new(60.0, 300.0 + 6.0 / zoom);
        let mut t = PenTool { drawing: true, ..PenTool::default() };
        assert_eq!(t.cursor(&cx, pos, Mods::default()), Cursor::PenConvert);
        assert_eq!(
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pos.x, pos.y)),
            vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 60.0, 300.0)]
        );
        let narrow = ToolContext { selection_tolerance: 1.0, ..cx };
        // The upstream point picker retains a minimum screen radius at low tolerance.
        let near = Point::new(60.0, 300.0 + 4.0 / zoom);
        let mut narrow_pen = PenTool { drawing: true, ..PenTool::default() };
        assert_eq!(narrow_pen.cursor(&narrow, near, Mods::default()), Cursor::PenConvert);
        assert_eq!(
            click(&mut narrow_pen, &narrow, near.x, near.y, Mods::default()),
            vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 60.0, 300.0)]
        );
        assert_eq!(narrow_pen.cursor(&narrow, Point::new(60.0, 300.0 + 6.0 / zoom), Mods::default()), Cursor::PenDrawing);
    }
}

/// Upstream's point radius grows with the drawn anchor; cursor and press keep agreeing.
#[test]
fn enlarged_anchor_radius_is_used_for_endpoints_and_alt_conversion() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    for zoom in [0.5, 1.0, 2.0] {
        let cx = ToolContext { zoom, selection_tolerance: 1.0, anchor_size: 7, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let at = Point::new(60.0 + 6.0 / zoom, 300.0);
        let mut terminal = PenTool { drawing: true, ..PenTool::default() };
        assert_eq!(terminal.cursor(&cx, at, Mods::default()), Cursor::PenConvert);
        assert_eq!(
            click(&mut terminal, &cx, at.x, at.y, Mods::default()),
            vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 1, 60.0, 300.0)]
        );
        let mut continuing = PenTool::default();
        assert_eq!(continuing.cursor(&cx, at, Mods::default()), Cursor::PenContinue);
        assert!(click(&mut continuing, &cx, at.x, at.y, Mods::default()).is_empty());
        assert_eq!(continuing.active(&cx).map(|a| a.0), Some(id));
        let mut closing = PenTool { drawing: true, ..PenTool::default() };
        let first = Point::new(10.0 - 6.0 / zoom, 300.0);
        assert_eq!(closing.cursor(&cx, first, Mods::default()), Cursor::PenClose);
        assert_eq!(click(&mut closing, &cx, first.x, first.y, Mods::default()), close_press(id, Point::new(10.0, 300.0)));
        let mut alt_pen = PenTool { drawing: true, ..PenTool::default() };
        let alt = Mods { alt: true, ..Mods::default() };
        assert!(alt_pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(alt)).is_empty());
        assert!(alt_pen.busy(), "Alt must reach the enlarged terminal-anchor target");
        assert!(alt_pen.convert.is_some());
        let away_from_segment = Point::new(35.0, 300.0 + 4.0 / zoom);
        assert!(!alt_converts(&cx, away_from_segment, alt), "segment picking retains the smaller selection radius");
    }
}

/// #516: Alt on the terminal anchor borrows Anchor Point, just like the other anchors.
#[test]
fn alt_on_the_terminal_anchor_pulls_symmetric_handles() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0).with_mods(alt)).is_empty());
    assert_eq!(
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 230.0, 330.0).with_mods(alt)),
        vec![
            Action::Begin("Convert Anchor Point".into()),
            Action::Preview("path.convertAnchor".into(), json!({"id": id.0, "subpath": 0, "anchor": 1, "to": "smooth", "x": 230.0, "y": 330.0}))
        ]
    );
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 230.0, 330.0)), vec![Action::Commit]);
    assert!(
        matches!(click(&mut t, &cx, 300.0, 400.0, Mods::default()).as_slice(), [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor")
    );
}

#[test]
fn ending_during_a_pen_gesture_commits_and_clears_it() {
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    for terminal in [false, true] {
        for key in [Some(ToolKey::Escape), Some(ToolKey::Enter), None] {
            let mut t = PenTool { drawing: true, ..PenTool::default() };
            let x = if terminal { 200.0 } else { 300.0 };
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, x, 300.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 20.0, 330.0));
            let acts = match key {
                Some(k) => t.key(&cx, k, Mods::default()),
                None => t.deactivate(&cx),
            };
            assert_eq!(acts, vec![Action::Commit]);
            assert!(!t.busy());
            assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x + 20.0, 330.0)).is_empty());
            assert_eq!(t.cursor(&cx, Point::new(400.0, 400.0), Mods::default()), Cursor::Pen);
        }
    }
}

/// Choosing the Pen again ends the path being drawn as Escape does, with the rubber band on or off
/// and for a one-anchor path: the preview goes, nothing is added to the document, and the next
/// click starts a new path. Mid-drag it commits the anchor being placed first. With no path being
/// drawn it changes nothing.
#[test]
fn choosing_the_pen_again_ends_the_path() {
    let p = paint();
    let created = |acts: &[Action]| matches!(acts, [Action::Begin(_), Action::Preview(c, _)] if c == "path.create");
    let preview = |o: &[Overlay]| o.iter().any(|o| matches!(o, Overlay::Path { .. } | Overlay::Measure { .. }));
    for pts in [vec![Point::new(100.0, 300.0), Point::new(200.0, 300.0)], vec![Point::new(100.0, 300.0)]] {
        let (d, _, s) = drawing(craft_geom::SubPath::polyline(&pts, false));
        for band in [true, false] {
            let cx = ToolContext { pen_rubber_band: band, ..cx(&d, &s, &p) };
            let mut t = PenTool { drawing: true, ..PenTool::default() };
            t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 300.0, 410.0));
            assert!(preview(&t.overlays(&cx)), "band {band}");
            assert_eq!(t.cursor(&cx, Point::new(300.0, 410.0), Mods::default()), Cursor::PenDrawing);
            assert!(t.chosen_again(&cx).is_empty(), "nothing to commit");
            assert!(!preview(&t.overlays(&cx)), "band {band}");
            assert_eq!(t.cursor(&cx, Point::new(300.0, 410.0), Mods::default()), Cursor::Pen);
            let acts = click(&mut t, &cx, 300.0, 410.0, Mods::default());
            assert!(created(&acts), "{} anchors, band {band}: {acts:?}", pts.len());
        }
        // Chosen again (through `tool.select`) while a drag places an anchor: it is committed.
        let cx = cx(&d, &s, &p);
        let mut t = PenTool { drawing: true, ..PenTool::default() };
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 410.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 320.0, 440.0));
        assert_eq!(t.chosen_again(&cx), vec![Action::Commit]);
        assert!(!t.busy());
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 320.0, 440.0)).is_empty());
        assert!(created(&click(&mut t, &cx, 300.0, 500.0, Mods::default())));
    }
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false));
    let cx = cx(&d, &s, &p);
    let mut t = PenTool::default();
    assert!(t.chosen_again(&cx).is_empty());
    assert_eq!(t.cursor(&cx, Point::new(300.0, 410.0), Mods::default()), Cursor::Pen);
}

/// Choosing the Pen again while it draws a path inside a compound path ends that path as Escape
/// and Enter do: the compound path is selected, the path is not closed, no undo step is added,
/// and the next click starts a new path. Ending a path outside any compound path sends no
/// selection change.
#[test]
fn choosing_the_pen_again_selects_the_compound_parent_of_the_path_being_drawn() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let (a, b, compound) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let open = |x: f64| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(x, 300.0), Point::new(x + 100.0, 300.0)], false));
    let path = |id, x| std::sync::Arc::new(vectorcraft_doc::Node::path(id, open(x), vectorcraft_doc::Appearance::default_art()));
    let mut node = vectorcraft_doc::Node::new(
        compound,
        NodeKind::Compound { children: vec![path(a, 10.0), path(b, 300.0)], rule: craft_geom::FillRule::NonZero },
    );
    node.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 1, node).unwrap();
    let p = paint();
    // The member path alone is the selection while the Pen draws it.
    let mut s = Selection::default();
    s.set([a]);
    let inside = cx(&d, &s, &p);
    // The selection once the engine ran `select.set`: the compound path.
    let mut sc = Selection::default();
    sc.set([compound]);
    let after = cx(&d, &sc, &p);
    let select_compound = vec![Action::Exec("select.set".into(), json!({"ids": [compound.0]}))];
    for key in [None, Some(ToolKey::Escape), Some(ToolKey::Enter)] {
        let mut t = PenTool { drawing: true, path: Some(a), subpath: Some(0), ..PenTool::default() };
        assert_eq!(t.cursor(&inside, Point::new(250.0, 450.0), Mods::default()), Cursor::PenDrawing, "{key:?}");
        let acts = match key {
            Some(k) => t.key(&inside, k, Mods::default()),
            None => t.chosen_again(&inside),
        };
        assert_eq!(acts, select_compound, "{key:?}: only the selection changes, with no close and no undo step");
        assert!(!t.busy() && t.active(&after).is_none(), "{key:?}: the path is done");
        assert_eq!(t.cursor(&after, Point::new(250.0, 450.0), Mods::default()), Cursor::Pen, "{key:?}");
        let next = click(&mut t, &after, 250.0, 450.0, Mods::default());
        assert!(
            matches!(next.as_slice(), [Action::Begin(_), Action::Preview(c, _)] if c == "path.create"),
            "{key:?}: the next click starts a new path: {next:?}"
        );
    }
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false));
    let plain = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, path: Some(id), subpath: Some(0), ..PenTool::default() };
    assert!(t.chosen_again(&plain).is_empty());
    assert!(!t.busy() && t.active(&plain).is_none());
}

/// #501: a press on the first anchor closes the path, however far the drag then goes: the
/// closing preview leaves the path closed (so not one the pen extends), and each move still
/// previews the close with the incoming handle mirroring the pointer (Alt keeps the outgoing one
/// where it is), released as a close.
#[test]
fn a_drag_from_the_first_anchor_always_closes() {
    let pts = [Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(200.0, 400.0)];
    let (mut d, id, s) = drawing(craft_geom::SubPath::polyline(&pts, false));
    let p = paint();
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    let a = t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 101.0, 301.0));
    assert_eq!(a, close_press(id, pts[0]));
    // What the tool sees once the preview applied: the path closed.
    d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].closed = true;
    let c = cx(&d, &s, &p);
    let close = |x: f64, y: f64| {
        vec![Action::Preview("path.close".into(), json!({"id": id.0, "in": [200.0 - x, 600.0 - y], "independent": false, "subpath": 0}))]
    };
    for (x, y) in [(105.0, 290.0), (130.0, 260.0), (160.0, 240.0)] {
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, x, y)), close(x, y), "at ({x}, {y})");
    }
    let alt = Mods { alt: true, ..Mods::default() };
    let alt_close = json!({"id": id.0, "in": [30.0, 350.0], "out": [100.0, 300.0], "independent": true, "subpath": 0});
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 250.0).with_mods(alt)),
        vec![Action::Preview("path.close".into(), alt_close)]
    );
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 170.0, 250.0)), vec![Action::Commit]);
    assert!(!t.busy() && t.active(&c).is_none(), "the path is done");
}

/// [`drawing`] with the path the only member of a compound path, which is selected in its place.
fn drawing_in_compound(anchors: craft_geom::SubPath) -> (vectorcraft_doc::Document, NodeId, Selection) {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let (id, whole) = (d.alloc_id(), d.alloc_id());
    let member = Node::path(id, craft_geom::PathData::single(anchors), vectorcraft_doc::Appearance::default_art());
    let mut compound = Node::new(whole, NodeKind::Compound { children: vec![std::sync::Arc::new(member)], rule: Default::default() });
    compound.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 1, compound).unwrap();
    let mut s = Selection::default();
    s.set([whole]);
    (d, id, s)
}

/// The Pen and the Smart Pen, each drawing on from the end at `last` of the selected path.
fn pens_drawing_from(last: Point, c: &ToolContext) -> [Box<dyn Tool>; 2] {
    let mut smart = crate::addons::smart_pen::SmartPenTool::default();
    for kind in [PointerKind::Down, PointerKind::Up] {
        smart.pointer(c, &PointerEvent::new(kind, last.x, last.y));
    }
    [Box::new(PenTool { drawing: true, ..PenTool::default() }), Box::new(smart)]
}

fn handle_marks(tool: &dyn Tool, c: &ToolContext) -> Vec<Point> {
    tool.overlays(c).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect()
}

/// The canvas shows the handles of a path selected itself with the preference on, and never those of
/// a path inside a selected compound path.
#[test]
fn pen_and_smart_pen_show_only_the_first_anchors_handles_during_a_closing_drag() {
    let first = Point::new(100.0, 300.0);
    let last = Point::new(200.0, 400.0);
    let drag = Point::new(130.0, 260.0);
    let incoming = first - (drag - first);
    let mut subpath = craft_geom::SubPath::polyline(&[first, Point::new(200.0, 300.0), last], false);
    subpath.anchors.get_mut(1).unwrap().h_out = Point::new(220.0, 320.0);
    let p = paint();
    for (in_compound, (d, id, s)) in [(false, drawing(subpath.clone())), (true, drawing_in_compound(subpath))] {
        for mut tool in pens_drawing_from(last, &plain(&d, &s, &p)) {
            let mut d = d.clone();
            let c = plain(&d, &s, &p);
            let down = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, first.x, first.y));
            assert!(down.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.close" || cmd == "addon.pen.close")));
            d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].closed = true;
            let acts = tool.pointer(&plain(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, drag.x, drag.y));
            assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.close")));
            // Apply the closing preview before asking for overlays.
            d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 0).unwrap().h_in = incoming;
            let c = ToolContext { handles_multiple: false, ..plain(&d, &s, &p) };
            let color = d.layer_color(id);
            let handles = |cx: &ToolContext| {
                tool.overlays(cx).into_iter().filter(|o| matches!(o, Overlay::Handle { .. } | Overlay::Line { .. })).collect::<Vec<_>>()
            };
            let shaped = [Overlay::Line { a: first, b: incoming, color, dashed: false }, Overlay::Handle { p: incoming, color }];
            assert_eq!(handles(&c), shaped, "{}, in a compound path: {in_compound}", tool.id());
            let on = handles(&ToolContext { handles_multiple: true, ..plain(&d, &s, &p) });
            assert_eq!(on, if in_compound { shaped.to_vec() } else { vec![] }, "{}, in a compound path: {in_compound}", tool.id());
            tool.pointer(&c, &PointerEvent::new(PointerKind::Up, drag.x, drag.y));
            assert!(handle_marks(&*tool, &c).is_empty());
        }
    }
}

/// An anchor added to a path inside a selected compound path shows its handles while a drag pulls
/// them out. Until the document holds the new anchor, the anchor before it shows none.
#[test]
fn pen_and_smart_pen_show_the_handles_of_an_anchor_added_in_a_compound_path() {
    let last = Point::new(200.0, 400.0);
    let before = Anchor::smooth(last, Point::new(220.0, 420.0));
    let (d, id, s) = drawing_in_compound(craft_geom::SubPath::new(vec![Anchor::corner(Point::new(100.0, 300.0)), before], false));
    let p = paint();
    let (at, end) = (Point::new(300.0, 300.0), Point::new(330.0, 280.0));
    for mut tool in pens_drawing_from(last, &plain(&d, &s, &p)) {
        let began = &d;
        let mut d = d.clone();
        tool.pointer(&plain(&d, &s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let acts = tool.pointer(&plain(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, end.x, end.y));
        assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.appendAnchor" || cmd == "addon.pen.append")));
        let pending = ToolContext { handles_multiple: false, interaction_doc: Some(began), ..plain(&d, &s, &p) };
        assert!(handle_marks(&*tool, &pending).is_empty(), "{}", tool.id());
        // Apply the preview before asking for overlays.
        let added = Anchor::smooth(at, end);
        d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].anchors.push(added);
        let c = ToolContext { handles_multiple: false, interaction_doc: Some(began), ..plain(&d, &s, &p) };
        assert_eq!(handle_marks(&*tool, &c), [added.h_in, added.h_out], "{}", tool.id());
    }
}

/// With the preference off, a handle pulled out of an anchor of a path selected whole shows: the
/// last anchor's with the Pen, any anchor's with an Alt-drag of the Smart Pen.
#[test]
fn pen_and_smart_pen_show_a_handle_pulled_out_of_an_anchor() {
    let last = Point::new(200.0, 400.0);
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), last], false));
    let p = paint();
    let end = Point::new(230.0, 380.0);
    let smart = crate::addons::smart_pen::SmartPenTool::default();
    let pen = PenTool { drawing: true, ..PenTool::default() };
    for (mut tool, alt) in [(Box::new(pen) as Box<dyn Tool>, false), (Box::new(smart), true)] {
        let mut d = d.clone();
        let mods = Mods { alt, ..Mods::default() };
        tool.pointer(&plain(&d, &s, &p), &PointerEvent::new(PointerKind::Down, last.x, last.y).with_mods(mods));
        let acts = tool.pointer(&plain(&d, &s, &p), &PointerEvent::new(PointerKind::Drag, end.x, end.y).with_mods(mods));
        assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.setHandle")));
        // Apply the preview before asking for overlays.
        d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 1).unwrap().h_out = end;
        let c = ToolContext { handles_multiple: false, ..plain(&d, &s, &p) };
        assert_eq!(handle_marks(&*tool, &c), [end], "{}", tool.id());
    }
}

/// #6634: on a smooth first anchor the closing drag turns the outgoing handle in line with the
/// incoming one; Alt pressed mid-drag sends the outgoing handle where the drag had turned it.
#[test]
fn alt_mid_close_keeps_the_turned_outgoing_handle() {
    use craft_geom::{Anchor, SubPath};
    let anchors = vec![Anchor::smooth(Point::new(100.0, 300.0), Point::new(150.0, 300.0)), Anchor::corner(Point::new(200.0, 200.0))];
    let (mut d, id, s) = drawing(SubPath::new(anchors, false));
    let p = paint();
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 100.0, 300.0)), close_press(id, Point::new(100.0, 300.0)));
    d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].closed = true;
    let c = cx(&d, &s, &p);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 100.0, 200.0)),
        vec![Action::Preview("path.close".into(), json!({"id": id.0, "in": [100.0, 400.0], "independent": false, "subpath": 0}))]
    );
    let alt = Mods { alt: true, ..Mods::default() };
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 200.0).with_mods(alt)),
        vec![Action::Preview(
            "path.close".into(),
            json!({"id": id.0, "in": [70.0, 400.0], "out": [100.0, 250.0], "independent": true, "subpath": 0})
        )]
    );
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 130.0, 200.0)), vec![Action::Commit]);
}

/// Space held during a closing drag moves the first anchor, handles and all, by as far as the
/// pointer moves; released, the drag shapes the handles round the anchor's new place.
#[test]
fn space_moves_the_closing_anchor() {
    use craft_geom::{Anchor, SubPath};
    let anchors = vec![Anchor::smooth(Point::new(100.0, 300.0), Point::new(150.0, 300.0)), Anchor::corner(Point::new(200.0, 200.0))];
    let (mut d, id, s) = drawing(SubPath::new(anchors, false));
    let p = paint();
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 100.0, 300.0)), close_press(id, Point::new(100.0, 300.0)));
    d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].closed = true;
    let c = cx(&d, &s, &p);
    let close = |v: serde_json::Value| vec![Action::Preview("path.close".into(), v)];
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 100.0, 200.0)),
        close(json!({"id": id.0, "in": [100.0, 400.0], "independent": false, "subpath": 0}))
    );
    let space = Mods { space: true, ..Mods::default() };
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 180.0).with_mods(space)),
        close(json!({"id": id.0, "at": [130.0, 280.0], "in": [130.0, 380.0], "independent": false, "subpath": 0})),
        "moved, handles and all"
    );
    // Space released: the drag shapes the handles round the anchor's new place.
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 230.0)),
        close(json!({"id": id.0, "at": [130.0, 280.0], "in": [130.0, 330.0], "independent": false, "subpath": 0}))
    );
    // Alt keeps the outgoing handle where the drag had turned it, moved with the anchor.
    let alt = Mods { alt: true, ..Mods::default() };
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, 230.0).with_mods(alt)),
        close(json!({"id": id.0, "at": [130.0, 280.0], "in": [100.0, 330.0], "out": [130.0, 230.0], "independent": true, "subpath": 0}))
    );
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 230.0)), vec![Action::Commit]);
}

#[test]
fn a_one_anchor_path_does_not_close_on_itself() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.cursor(&cx, Point::new(10.0, 300.0), Mods::default()), Cursor::PenConvert);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 300.0));
    assert_eq!(a, vec![Action::Begin("Convert Anchor Point".into()), set_out(id, 0, 10.0, 300.0)]);
}

#[test]
fn clicking_a_selected_blend_spine_adds_a_point() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let key = |id: NodeId, x: f64| {
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
    };
    let (g, k1, k2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 1, vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 100.0), key(k2, 200.0)], spec: Default::default() }))
        .unwrap();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(160.0, 311.0), Mods::default()), Cursor::PenAdd);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 311.0));
    assert_eq!(a, vec![Action::Exec("object.blend.spine.addAnchor".into(), json!({"id": g.0, "x": 160.0, "y": 310.0}))]);
    // A key's own point is left alone (the click snaps to the spine line).
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 310.0)), vec![]);
}

/// A path end near a selected blend's spine pulls the point within reach of the spine: the press adds
/// an anchor to the spine, so the hover does not name the path.
#[test]
fn the_hover_object_is_none_where_the_snapped_press_edits_a_spine() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let key = |id: NodeId, x: f64| {
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 304.0, x + 4.0, 308.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
    };
    let (g, k1, k2, line) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let blend = NodeKind::Blend { children: vec![key(k1, 100.0), key(k2, 200.0)], spec: Default::default() };
    d.insert(Some(l), 1, vectorcraft_doc::Node::new(g, blend)).unwrap();
    let end = Point::new(160.0, 310.5);
    let path = craft_geom::shapes::line(end, Point::new(160.0, 400.0));
    d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::path(line, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    let at = Point::new(160.0, 313.5);
    for (on_spine, want) in [(false, Some(line)), (true, None)] {
        if on_spine {
            s.set([g]);
        }
        let cx = cx(&d, &s, &p);
        let mut pen = PenTool::default();
        pen.pointer(&cx, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(pen.snap.landed(&cx, at), Some(end));
        assert_eq!(pen.cursor(&cx, at, Mods::default()), Cursor::PenContinue);
        assert_eq!(pen.hover_object(&cx, at, Mods::default()).map(|h| h.id), want, "spine selected: {on_spine}");
        if on_spine {
            let acts = pen.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            assert_eq!(acts, vec![Action::Exec("object.blend.spine.addAnchor".into(), json!({"id": g.0, "x": end.x, "y": end.y}))]);
        }
    }
}

fn click(t: &mut PenTool, cx: &ToolContext, x: f64, y: f64, m: Mods) -> Vec<Action> {
    let acts = t.pointer(cx, &PointerEvent::new(PointerKind::Down, x, y).with_mods(m));
    t.pointer(cx, &PointerEvent::new(PointerKind::Up, x, y).with_mods(m));
    acts
}

#[test]
fn clicking_a_selected_path_adds_or_deletes_an_anchor() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let pts = [Point::new(300.0, 400.0), Point::new(350.0, 300.0), Point::new(400.0, 400.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, false));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let off = ToolContext { auto_add_delete: false, ..cx(&d, &s, &p) };
    let cx = cx(&d, &s, &p);
    let none = Mods::default();
    let mut t = PenTool::default();
    // On a segment: add an anchor there.
    assert_eq!(t.cursor(&cx, Point::new(325.0, 351.0), none), Cursor::PenAdd);
    let a = click(&mut t, &cx, 325.0, 351.0, none);
    assert!(matches!(&a[..], [Action::Exec(c, v)] if c == "path.insertAnchor" && v["id"] == id.0 && v["segment"] == 0), "{a:?}");
    // On an anchor: delete it.
    assert_eq!(t.cursor(&cx, Point::new(350.0, 302.0), none), Cursor::PenDelete);
    let a = click(&mut t, &cx, 350.0, 302.0, none);
    assert_eq!(a, vec![Action::Exec("path.removeAnchor".into(), json!({"id": id.0, "subpath": 0, "anchor": 1}))]);
    // An end still continues the path.
    assert_eq!(t.cursor(&cx, Point::new(400.0, 400.0), none), Cursor::PenContinue);
    // Shift, or the preference turned off, starts a new path instead.
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(t.cursor(&cx, Point::new(325.0, 351.0), shift), Cursor::Pen);
    assert_eq!(t.cursor(&off, Point::new(350.0, 302.0), none), Cursor::Pen);
    let a = click(&mut t, &off, 350.0, 302.0, none);
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.create"), "{a:?}");
    // While a path is being drawn, a click goes on drawing it.
    let a = click(&mut t, &cx, 325.0, 351.0, none);
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor"), "{a:?}");
    let mut t = PenTool::default();
    let a = click(&mut t, &cx, 325.0, 351.0, shift);
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.create"), "{a:?}");
}

/// The next segment's label stays right of and below the pointer in a view turned with Rotate View,
/// also where the grid moves the segment's end away from the pointer.
#[test]
fn the_measurement_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    let to = Point::new(150.0, 340.0);
    for snap_to_grid in [false, true] {
        let c = ToolContext { snap_to_grid, ..plain(&d, &s, &p) };
        check_label_beside_point("pen", &c, |c| {
            let mut t = PenTool { drawing: true, ..PenTool::default() };
            t.pointer(c, &PointerEvent::new(PointerKind::Move, to.x, to.y));
            (Box::new(t), to)
        });
    }
}

/// Each anchor snaps to Smart Guides (#506): hovering shows where it goes (the rubber band ends
/// there), in line with another object's centre; Shift slides it along its 45° step into line.
#[test]
fn anchors_snap_to_smart_guides() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 152.0, 318.0));
    let o = t.overlays(&cx);
    assert!(o.iter().any(|o| matches!(o, Overlay::Label { text, p, .. } if text == "align" && *p == Point::new(150.0, 318.0))), "{o:?}");
    assert!(
        o.iter()
            .any(|o| matches!(o, Overlay::Path { path, .. } if path.elements().last().and_then(|e| e.end_point()) == Some(Point::new(150.0, 318.0))))
    );
    let from = Point::new(60.0, 300.0);
    let to = Point::new(150.0, 318.0);
    assert!(o.iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &cx.segment_measure_label(from, to))));
    let a = click(&mut t, &cx, 152.0, 318.0, Mods::default());
    assert_eq!(a[1], Action::Preview("path.appendAnchor".into(), json!({"id": id.0, "x": 150.0, "y": 318.0, "subpath": 0})));
    let shift = Mods { shift: true, ..Mods::default() };
    let a = click(&mut t, &cx, 152.0, 310.0, shift);
    assert_eq!(a[1], Action::Preview("path.appendAnchor".into(), json!({"id": id.0, "x": 150.0, "y": 300.0, "subpath": 0})));
    // The first anchor of a new path lands on the rect's corner.
    let mut t = PenTool::default();
    let a = click(&mut t, &cx, 102.0, 99.0, Mods::default());
    assert_eq!(a[1], Action::Preview("path.create".into(), json!({"anchors": [{"x": 100.0, "y": 100.0}]})));
}

/// The rubber band after a smooth anchor is the curve the click then adds: it leaves along the
/// anchor's outgoing handle and arrives at the new corner anchor without a handle, so the segment
/// keeps its shape when the anchor goes down (#8296).
#[test]
fn rubber_band_is_the_segment_a_click_adds() {
    let (last, out) = (Point::new(60.0, 300.0), Point::new(110.0, 250.0));
    let sub = craft_geom::SubPath::new(vec![Anchor::corner(Point::new(10.0, 300.0)), Anchor::smooth(last, out)], false);
    let (d, id, s) = drawing(sub);
    let p = paint();
    let cx = ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &s, &p) };
    let h = Point::new(237.0, 361.0);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, h.x, h.y));
    let band: Vec<_> =
        t.overlays(&cx).into_iter().filter_map(|o| if let Overlay::Path { path, .. } = o { Some(path.elements().to_vec()) } else { None }).collect();
    assert_eq!(band, vec![vec![craft_geom::PathEl::MoveTo(last), craft_geom::PathEl::CurveTo(out, h, h)]]);
    // The click adds a corner anchor there: the segment drawn is the one previewed.
    let a = click(&mut t, &cx, h.x, h.y, Mods::default());
    assert_eq!(a[1], Action::Preview("path.appendAnchor".into(), json!({"id": id.0, "x": h.x, "y": h.y, "subpath": 0})));
}

/// With Enable Rubber Band off, the preview segment is hidden but Measurement Labels still shows
/// the D / Angle / dX / dY readout at the snapped point before the next click.
#[test]
fn measurement_label_shows_with_the_rubber_band_off() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    let on = cx(&d, &s, &p);
    let off = ToolContext { pen_rubber_band: false, ..cx(&d, &s, &p) };
    let from = Point::new(60.0, 300.0);
    let to = Point::new(150.0, 318.0);
    let measure =
        |o: &[Overlay]| o.iter().filter_map(|o| if let Overlay::Measure { text, .. } = o { Some(text.clone()) } else { None }).collect::<Vec<_>>();
    let preview = |o: &[Overlay]| {
        o.iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.elements().first().and_then(|e| e.end_point()) == Some(from)))
    };
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, 152.0, 318.0));
    let o = t.overlays(&off);
    assert_eq!(measure(&o), vec![off.segment_measure_label(from, to)], "{o:?}");
    assert!(!preview(&o), "{o:?}");
    // The rubber band on still shows both.
    let o = t.overlays(&on);
    assert_eq!(measure(&o), vec![on.segment_measure_label(from, to)], "{o:?}");
    assert!(preview(&o), "{o:?}");
    // Measurement Labels off shows no readout either way.
    for band in [true, false] {
        let quiet = ToolContext { pen_rubber_band: band, measurement_labels: false, ..cx(&d, &s, &p) };
        assert!(measure(&t.overlays(&quiet)).is_empty());
    }
    // The click places the same anchor as with the rubber band on.
    let a = click(&mut t, &off, 152.0, 318.0, Mods::default());
    assert_eq!(a[1], Action::Preview("path.appendAnchor".into(), json!({"id": id.0, "x": 150.0, "y": 318.0, "subpath": 0})));
    // Hovering exactly on the last anchor measures no segment.
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, 60.0, 300.0));
    assert!(measure(&t.overlays(&off)).is_empty());
    // With no path being drawn there is nothing to measure from.
    let mut t = PenTool::default();
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, 152.0, 318.0));
    assert!(measure(&t.overlays(&off)).is_empty());
}

#[test]
fn alt_over_a_shown_handle_or_an_anchor_converts() {
    // The middle anchor is smooth: handles at (150, 100) and (250, 100) round (200, 100).
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 200.0), Point::new(200.0, 100.0), Point::new(300.0, 200.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 100.0), Point::new(250.0, 100.0));
    let (d, id, mut s) = drawing(sp);
    let p = paint();
    let alt = Mods { alt: true, ..Mods::default() };
    let t = PenTool::default();
    let cx0 = cx(&d, &s, &p);
    // Alt lends the Anchor Point tool, and its caret with it.
    assert_eq!(t.cursor(&cx0, Point::new(250.0, 101.0), alt), Cursor::AnchorPoint);
    assert_eq!(t.cursor(&cx0, Point::new(200.0, 101.0), alt), Cursor::AnchorPoint);
    assert_eq!(t.cursor(&cx0, Point::new(250.0, 101.0), Mods::default()), Cursor::Pen);
    assert_eq!(t.cursor(&cx0, Point::new(150.0, 300.0), alt), Cursor::Pen);
    // A drag of the handle moves it alone, as one gesture.
    let mut t = PenTool::default();
    assert_eq!(t.pointer(&cx0, &PointerEvent::new(PointerKind::Down, 250.0, 101.0).with_mods(alt)), vec![]);
    assert!(t.busy());
    let a = t.pointer(&cx0, &PointerEvent::new(PointerKind::Drag, 260.0, 140.0).with_mods(alt));
    assert_eq!(
        a,
        vec![
            Action::Begin("Reshape".into()),
            Action::Preview(
                "path.setHandle".into(),
                json!({"id": id.0, "subpath": 0, "anchor": 1, "which": "out", "x": 260.0, "y": 140.0, "independent": true})
            )
        ]
    );
    // Alt let go mid-drag: the gesture goes on to its end.
    assert_eq!(t.pointer(&cx0, &PointerEvent::new(PointerKind::Up, 260.0, 140.0)), vec![Action::Commit]);
    assert!(!t.busy());
    // With other anchors direct-selected the handles of this one are hidden, and not grabbed.
    s.anchors.insert(id, std::collections::BTreeSet::from([(0, 0)]));
    let cx1 = cx(&d, &s, &p);
    assert_eq!(t.cursor(&cx1, Point::new(250.0, 101.0), alt), Cursor::Pen);
}

#[test]
fn pen_labels_a_handle_only_while_alt_lends_anchor_point() {
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 200.0), Point::new(200.0, 100.0), Point::new(300.0, 200.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 100.0), Point::new(250.0, 100.0));
    let (d, _, s) = drawing(sp);
    let p = paint();
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = PenTool::default();
    let label = |t: &PenTool, c: &ToolContext| {
        t.overlays(c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(250.0, 100.0) && text == "handle"))
    };
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 250.0, 101.0));
    assert!(!label(&t, &c));
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 250.0, 101.0).with_mods(alt));
    assert!(label(&t, &c));
    assert!(!label(&t, &ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) }));
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 250.0, 101.0));
    assert!(!label(&t, &c));
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 250.0, 101.0).with_mods(alt));
    t.hover_ended(&c);
    assert!(!label(&t, &c));
}

/// #494: Alt held over a segment of a selected path reshapes it as the Anchor Point tool does,
/// while drawing too; Alt away from paths still places an anchor.
#[test]
fn alt_over_a_segment_reshapes_it() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    assert_eq!(t.cursor(&cx, Point::new(150.0, 302.0), alt), Cursor::ReshapeSegment);
    assert_eq!(t.cursor(&cx, Point::new(150.0, 302.0), Mods::default()), Cursor::PenDrawing);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 302.0).with_mods(alt)), vec![]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 262.0).with_mods(alt));
    assert_eq!(t.cursor(&cx, Point::new(150.0, 262.0), alt), Cursor::ReshapeSegment, "kept during the reshape");
    assert_eq!(a[0], Action::Begin("Reshape".into()));
    assert!(
        matches!(&a[1], Action::Preview(c, v) if c == "path.reshapeSegment" && v["id"] == id.0 && v["segment"] == 0 && v["dy"] == -40.0 && v["perpendicular"] == false),
        "{a:?}"
    );
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 262.0)), vec![Action::Commit]);
    // Shift held too keeps the handles at right angles to the line between the anchors.
    let alt_shift = Mods { shift: true, ..alt };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 302.0).with_mods(alt));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 262.0).with_mods(alt_shift));
    assert!(matches!(&a[1], Action::Preview(c, v) if c == "path.reshapeSegment" && v["perpendicular"] == true), "{a:?}");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 262.0)), vec![Action::Commit]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 250.0, 400.0).with_mods(alt));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor"), "{a:?}");
}

/// #494: the Pen goes on drawing the path it drew while that path stays selected (after a Cmd
/// drag with Direct Selection), but never another open path selected meanwhile.
#[test]
fn the_pen_draws_on_the_path_it_began_only() {
    let (mut d, a, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let l = d.layers[0].id;
    let b = d.alloc_id();
    let line = craft_geom::shapes::line(Point::new(10.0, 400.0), Point::new(60.0, 400.0));
    d.insert(Some(l), 2, vectorcraft_doc::Node::path(b, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    let cx_a = cx(&d, &s, &p);
    let appended = |acts: &[Action]| match acts {
        [Action::Begin(_), Action::Preview(c, v)] if c == "path.appendAnchor" => v["id"].as_u64(),
        _ => None,
    };
    assert_eq!(appended(&click(&mut t, &cx_a, 100.0, 320.0, Mods::default())), Some(a.0));
    // Path B selected instead: the next click starts a new path.
    let mut sb = Selection::default();
    sb.set([b]);
    let cx_b = cx(&d, &sb, &p);
    assert_eq!(t.cursor(&cx_b, Point::new(150.0, 350.0), Mods::default()), Cursor::Pen);
    // An end of B shows what a click there does: it goes on drawing B.
    assert_eq!(t.cursor(&cx_b, Point::new(60.0, 400.0), Mods::default()), Cursor::PenContinue);
    let acts = click(&mut t, &cx_b, 150.0, 350.0, Mods::default());
    assert!(matches!(&acts[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.create"), "{acts:?}");
}

/// The new-path asterisk shows until a path is started; while one is being drawn the pen has no
/// badge, and the asterisk comes back once the path is finished.
#[test]
fn the_new_path_asterisk_shows_only_before_a_path_is_started() {
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0)], false));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let empty = Point::new(250.0, 450.0);
    let mut t = PenTool::default();
    assert_eq!(t.cursor(&cx, empty, Mods::default()), Cursor::Pen, "no path started");
    t.drawing = true;
    assert_eq!(t.cursor(&cx, empty, Mods::default()), Cursor::PenDrawing, "after the first anchor");
    let a = click(&mut t, &cx, empty.x, empty.y, Mods::default());
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor"), "{a:?}");
    assert_eq!(t.cursor(&cx, empty, Mods::default()), Cursor::PenDrawing);
    assert_eq!(t.cursor(&cx, empty, Mods { shift: true, ..Mods::default() }), Cursor::PenDrawing, "Shift constrains the next anchor");
    t.key(&cx, ToolKey::Enter, Mods::default());
    assert_eq!(t.cursor(&cx, empty, Mods::default()), Cursor::Pen, "the path is finished");
    assert_eq!(Cursor::PenDrawing.precise(), Cursor::Crosshair);
}

/// Continuing an open path inside a compound path at its first anchor names the path it
/// reverses. The same press selects the compound, and `path.reverse` without `ids` would then
/// walk the compound and flip that subpath of every member.
#[test]
fn continuing_a_compound_member_at_its_first_anchor_reverses_that_path_by_id() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let (a, b, compound) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let two_subpaths = |x: f64| {
        craft_geom::PathData::new(vec![
            craft_geom::SubPath::polyline(&[Point::new(x, 300.0), Point::new(x + 100.0, 300.0)], false),
            craft_geom::SubPath::polyline(&[Point::new(x, 350.0), Point::new(x + 100.0, 350.0)], false),
        ])
    };
    let path = |id, x| std::sync::Arc::new(vectorcraft_doc::Node::path(id, two_subpaths(x), vectorcraft_doc::Appearance::default_art()));
    let mut c = vectorcraft_doc::Node::new(
        compound,
        NodeKind::Compound { children: vec![path(a, 10.0), path(b, 300.0)], rule: craft_geom::FillRule::NonZero },
    );
    c.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 1, c).unwrap();
    let p = paint();
    // The member path alone is the selection, as a direct selection inside the compound leaves it.
    let mut s = Selection::default();
    s.set([a]);
    let cx = ToolContext { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..cx(&d, &s, &p) };
    let mut pen = PenTool::default();
    assert_eq!(
        click(&mut pen, &cx, 10.0, 300.0, Mods::default()),
        vec![
            Action::Exec("select.set".into(), json!({"ids": [compound.0]})),
            Action::Exec("path.reverse".into(), json!({"ids": [a.0], "subpath": 0})),
        ],
        "the reverse names the member path, not the compound the select.set just selected"
    );
    assert_eq!((pen.path, pen.subpath), (Some(a), Some(0)));
}

/// A context with snapping off, so each point goes where the pointer is.
fn plain<'a>(d: &'a vectorcraft_doc::Document, s: &'a Selection, p: &'a crate::PaintDefaults) -> ToolContext<'a> {
    ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..cx(d, s, p) }
}

fn drag_readout(dx: f64, dy: f64) -> Option<crate::Readout> {
    Some(crate::Readout::Drag { dx, dy })
}

/// The Info panel shows the handle a drag pulls out of a new anchor, from the anchor to the
/// handle's end, once the drag passes the threshold and until the button comes up.
#[test]
fn info_readout_tracks_the_handle_of_a_new_anchor() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    assert_eq!(t.readout(&cx), None, "hovering");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert_eq!(t.readout(&cx), None, "pressed");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 101.0, 101.0));
    assert_eq!(t.readout(&cx), None, "inside the drag threshold");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 130.0, 60.0));
    let r = t.readout(&cx);
    assert_eq!(r, drag_readout(30.0, -40.0));
    let (dist, angle) = r.and_then(|r| r.distance_angle()).unwrap_or_default();
    assert!((dist - 50.0).abs() < 1e-9 && (angle - 53.130_102_354_155_98).abs() < 1e-9, "{dist} {angle}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 130.0, 60.0));
    assert_eq!(t.readout(&cx), None, "released");
    // A click shows nothing.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 201.0, 200.0));
    assert_eq!(t.readout(&cx), None);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 201.0, 200.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 250.0, 250.0));
    assert_eq!(t.readout(&cx), None, "hovering after a click");
}

/// An anchor added to the path being drawn and the first anchor closing it: the handle the drag
/// shapes is measured from the anchor it belongs to.
#[test]
fn info_readout_tracks_added_and_closing_anchors() {
    let pts = [Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(200.0, 400.0)];
    let (d, _, s) = drawing(craft_geom::SubPath::polyline(&pts, false));
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 400.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.appendAnchor"), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 330.0, 440.0));
    assert_eq!(t.readout(&cx), drag_readout(30.0, 40.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 330.0, 440.0));
    assert_eq!(t.readout(&cx), None);
    // A press on the first anchor, a pixel off it, closes: the readout is that anchor's incoming
    // handle, which mirrors the pointer.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 101.0, 301.0));
    assert!(matches!(&a[..], [Action::Begin(c), _] if c == "Close Path"), "{a:?}");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 130.0, 260.0));
    let [Action::Preview(c, v)] = acts.as_slice() else { panic!("not a close preview: {acts:?}") };
    assert_eq!((c.as_str(), &v["in"]), ("path.close", &json!([70.0, 340.0])));
    assert_eq!(t.readout(&cx), drag_readout(-30.0, 40.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 130.0, 260.0));
    assert_eq!(t.readout(&cx), None);
}

/// A drag from the last anchor pulls its outgoing handle out on its own; with Shift the readout
/// gives the constrained handle the preview shows.
#[test]
fn info_readout_tracks_the_last_anchor_handle() {
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&[Point::new(10.0, 300.0), Point::new(60.0, 300.0)], false));
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = PenTool { drawing: true, ..PenTool::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 60.0, 300.0));
    assert_eq!(t.readout(&cx), None, "a click retracts the handle");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 70.0, 280.0)), vec![set_out(id, 1, 70.0, 280.0)]);
    assert_eq!(t.readout(&cx), drag_readout(10.0, -20.0));
    let shift = Mods { shift: true, ..Mods::default() };
    // 26.6° from the anchor: Shift turns it to the 45° step nearest.
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 290.0).with_mods(shift));
    let [Action::Preview(_, v)] = acts.as_slice() else { panic!("not a handle preview: {acts:?}") };
    let (hx, hy) = (v["x"].as_f64().unwrap_or(f64::NAN), v["y"].as_f64().unwrap_or(f64::NAN));
    assert!(((hx - 60.0) + (hy - 300.0)).abs() < 1e-9, "constrained to 45°: {v}");
    assert_eq!(t.readout(&cx), drag_readout(hx - 60.0, hy - 300.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 80.0, 290.0));
    assert_eq!(t.readout(&cx), None);
}

/// Space moves the anchor and its handles together, so the handle keeps its length; Alt leaves
/// the incoming handle behind and the readout follows the outgoing one.
#[test]
fn info_readout_follows_space_and_alt() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 420.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 420.0));
    assert_eq!(t.readout(&cx), drag_readout(50.0, 0.0));
    let space = Mods { space: true, ..Mods::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 450.0, 380.0).with_mods(space));
    assert_eq!(t.readout(&cx), drag_readout(50.0, 0.0), "the anchor moved with the handle");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 460.0, 400.0));
    assert_eq!(t.readout(&cx), drag_readout(60.0, 20.0), "measured from the moved anchor");
    let alt = Mods { alt: true, ..Mods::default() };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 400.0, 450.0).with_mods(alt));
    assert_eq!(t.readout(&cx), drag_readout(0.0, 70.0));
}

/// With Snap to Pixel on, Smart Guides label the anchor that a press takes, not what the whole pixel
/// beside it lines up with, from the hover through the press: an end of the path being drawn, and
/// while none is drawn also a middle anchor, which the click deletes.
#[test]
fn an_anchor_a_press_takes_is_labeled_with_snap_to_pixel() {
    let anchors = [Point::new(250.0, 300.0), Point::new(350.0, 350.0), Point::new(400.0, 250.0)];
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&anchors, false));
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    for (drawing, at) in [(true, anchors[0]), (true, anchors[2]), (false, anchors[1])] {
        let path = drawing.then_some(id);
        let mut t = PenTool { drawing, path, subpath: path.map(|_| 0), ..PenTool::default() };
        for kind in [PointerKind::Move, PointerKind::Down] {
            t.pointer(&c, &PointerEvent::new(kind, at.x + 3.2, at.y + 0.1));
            let guides = t.snap.guides();
            assert!(matches!(guides, [Overlay::Label { p, text, .. }] if *p == at && text == "anchor"), "{kind:?} at {at:?}: {guides:?}");
            assert_eq!(labels(&t, &c), [(at, "anchor".into())], "{kind:?} at {at:?}");
        }
    }
}

/// The labels the canvas draws for `t`.
fn labels(t: &PenTool, cx: &ToolContext) -> Vec<(Point, String)> {
    let label = |o| if let Overlay::Label { p, text, .. } = o { Some((p, text)) } else { None };
    t.overlays(cx).into_iter().filter_map(label).collect()
}

/// With Alt over an anchor of the path being drawn, the label is at the anchor that the press
/// converts, also beside the path's last one, and at the first anchor, where the press closes the
/// path. Without Alt it is at the last anchor, whose handle the press pulls out.
#[test]
fn an_anchor_alt_converts_is_labeled_before_the_last_one() {
    let anchors = [Point::new(250.0, 300.0), Point::new(398.0, 300.0), Point::new(400.0, 300.0)];
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&anchors, false));
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    for (alt, over, at) in [(true, anchors[1], anchors[1]), (false, anchors[1], anchors[2]), (true, anchors[0], anchors[0])] {
        let mut t = PenTool { drawing: true, path: Some(id), subpath: Some(0), ..PenTool::default() };
        let mods = Mods { alt, ..Mods::default() };
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, over.x, over.y).with_mods(mods));
        assert_eq!(labels(&t, &c), [(at, "anchor".into())], "alt={alt} over {over:?}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, over.x, over.y).with_mods(mods));
        assert_eq!(t.convert.is_some(), alt && over == anchors[1], "alt={alt} over {over:?}");
    }
}

/// Halfway between the ends of a short path, the label names the end that the press takes: the first
/// one, which closes the path being drawn, and the last one, from which a selected path goes on. With
/// Alt the press converts the first anchor of a selected path instead, and from the press on the
/// Anchor Point tool's own guides show in place of the label, as with Snap to Pixel off.
#[test]
fn an_end_as_near_as_the_other_is_labeled_where_the_press_takes_it() {
    let ends = [Point::new(300.0, 300.0), Point::new(308.0, 300.0)];
    let (d, id, s) = drawing(craft_geom::SubPath::polyline(&ends, false));
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    for (drawing, alt, at) in [(true, false, ends[0]), (false, false, ends[1]), (false, true, ends[0])] {
        let path = drawing.then_some(id);
        let mut t = PenTool { drawing, path, subpath: path.map(|_| 0), ..PenTool::default() };
        for kind in [PointerKind::Move, PointerKind::Down] {
            let actions = t.pointer(&c, &PointerEvent::new(kind, 304.0, 300.0).with_mods(Mods { alt, ..Mods::default() }));
            let guides = t.snap.guides();
            assert!(matches!(guides, [Overlay::Label { p, text, .. }] if *p == at && text == "anchor"), "{kind:?} at {at:?}: {guides:?}");
            let drawn = if alt && kind == PointerKind::Down { vec![] } else { vec![(at, "anchor".to_owned())] };
            assert_eq!(labels(&t, &c), drawn, "{kind:?} at {at:?}");
            // Going on from the first end would reverse the path, and closing it begins an edit.
            assert_eq!(actions.is_empty(), kind == PointerKind::Move || !drawing, "{kind:?} at {at:?}: {actions:?}");
        }
        assert_eq!(t.convert.is_some(), alt, "with Alt the press converts the anchor");
    }
}

/// A dropped press and switching tools clear the readout.
#[test]
fn info_readout_clears_on_a_dropped_press_and_deactivate() {
    let (d, s, p) = (vectorcraft_doc::Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = PenTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0));
    assert_eq!(t.readout(&cx), drag_readout(20.0, 0.0));
    t.drop_press(&cx);
    assert_eq!(t.readout(&cx), None, "dropped");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 130.0));
    assert_eq!(t.readout(&cx), drag_readout(0.0, 30.0));
    t.deactivate(&cx);
    assert_eq!(t.readout(&cx), None, "deactivated");
}
