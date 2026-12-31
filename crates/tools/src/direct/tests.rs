use super::*;
use crate::testutil::*;
use vectorcraft_doc::Selection;

/// Direct Selection and Group Selection grab a selected clipped object (picked in the Layers
/// panel) where its mask hides it, as on its visible part: a drag moves it. With nothing of it
/// selected there, a press starts a marquee.
#[test]
fn a_press_where_a_mask_hides_a_selected_object_drags_it() {
    let (d, _, _, art) = doc_with_masked_square();
    let p = paint();
    let mut picked = Selection::default();
    picked.add(art);
    let none = Selection::default();
    // (370, 450): on the art, outside the mask (400..500).
    for group in [false, true] {
        let c = cx(&d, &picked, &p);
        let mut t = DirectSelectionTool::new(group);
        let down = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 370.0, 450.0));
        assert!(!down.iter().any(|a| matches!(a, Action::Exec(c, _) if c.starts_with("select."))), "{down:?} (group: {group})");
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 390.0, 470.0));
        assert!(a.iter().any(|a| matches!(a, Action::Begin(n) if n == "Move")), "{a:?} (group: {group})");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 390.0, 470.0));
        // With Shift, a marquee.
        let shift = Mods { shift: true, ..Mods::default() };
        let mut t = DirectSelectionTool::new(group);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 370.0, 450.0).with_mods(shift));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 390.0, 470.0).with_mods(shift));
        assert!(!a.iter().any(|a| matches!(a, Action::Begin(_))), "{a:?} (group: {group})");
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))), "a marquee (group: {group})");
        let c = cx(&d, &none, &p);
        let mut t = DirectSelectionTool::new(group);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 370.0, 450.0));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 390.0, 470.0));
        assert!(!a.iter().any(|a| matches!(a, Action::Begin(_))), "{a:?} (group: {group})");
    }
}

/// The document is searched for shared points on the press and as the drag begins, not on each move
/// after that, and never with Direct Selection.
#[test]
fn shared_points_are_searched_for_on_the_press_and_as_the_drag_begins() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let mut sel = Selection::default();
    sel.add(id);
    sel.anchors.insert(id, [(0, 0)].into());
    let searches = |mut t: DirectSelectionTool| {
        let c = cx(&d, &sel, &p);
        let mut count = |kind: PointerKind, x: f64| {
            let before = shared::SEARCHES.get();
            t.pointer(&c, &PointerEvent::new(kind, x, 100.0));
            shared::SEARCHES.get() - before
        };
        [count(PointerKind::Down, 100.0), count(PointerKind::Drag, 120.0), count(PointerKind::Drag, 130.0), count(PointerKind::Drag, 140.0)]
    };
    // The pressed anchor is selected already, so the press has nothing to pick. The drag looks for the anchors at its
    // place, the edges it lies on and the anchors on the edges beside it.
    assert_eq!(searches(DirectSelectionTool::shared_points()), [0, 3, 0, 0]);
    assert_eq!(searches(DirectSelectionTool::new(false)), [0; 4]);
    let none = Selection::default();
    let c = cx(&d, &none, &p);
    let before = shared::SEARCHES.get();
    DirectSelectionTool::shared_points().pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert_eq!(shared::SEARCHES.get(), before + 1, "a press that picks an anchor");
    let before = shared::SEARCHES.get();
    let cmd = Mods { cmd: true, ..Mods::default() };
    DirectSelectionTool::shared_points().pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(cmd));
    assert_eq!(shared::SEARCHES.get(), before + 1, "a press that deletes anchors");
}

/// The pointer moving along one edge searches for the shapes that share it once, and again after an edit.
#[test]
fn an_edge_under_the_pointer_is_searched_for_once() {
    let (d, arch) = arch_doc();
    let path = d.node(arch).unwrap().path_data().unwrap().clone();
    let (none, p) = (Selection::default(), paint());
    let c = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::shared_points();
    let before = shared::SEARCHES.get();
    let mut hover = |c: &ToolContext, along: f64| {
        let at = craft_geom::ParamCurve::eval(&path.subpaths[0].segment(0), along);
        t.pointer(c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        (t.overlays(c).iter().filter(|o| matches!(o, Overlay::Path { .. })).count(), shared::SEARCHES.get() - before)
    };
    assert_eq!([0.4, 0.5, 0.6].map(|along| hover(&c, along)), [(1, 1); 3]);
    let edited = ToolContext { revision: (1, 0), ..c };
    assert_eq!(hover(&edited, 0.6), (1, 2));
}

/// After the view pans, the edge that was under the pointer is not marked until the pointer finds it again.
#[test]
fn a_pan_ends_the_mark_of_the_edge_under_the_pointer() {
    let (d, arch) = arch_doc();
    let at = craft_geom::ParamCurve::eval(&d.node(arch).unwrap().path_data().unwrap().subpaths[0].segment(0), 0.5);
    let (none, p) = (Selection::default(), paint());
    let view = |x: f64| {
        let (right, down) = (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0));
        let screen = crate::ScreenFrame { origin: Point::new(x, 0.0), right, down, size: (400.0, 400.0), bars: (0.0, 0.0) };
        ToolContext { screen: Some(screen), ..cx(&d, &none, &p) }
    };
    let (before, after) = (view(0.0), view(50.0));
    let mut t = DirectSelectionTool::shared_points();
    let marks = |t: &DirectSelectionTool, c: &ToolContext| t.overlays(c).iter().filter(|o| matches!(o, Overlay::Path { .. })).count();
    t.pointer(&before, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!((marks(&t, &before), marks(&t, &after)), (1, 0));
    t.pointer(&after, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(marks(&t, &after), 1);
}

/// The pointer over a corner on another shape's edge marks that edge, which a drag from there adds an anchor to, and
/// searches for it once. A modifier, hidden edges, a shape selected whole and Direct Selection mark nothing there.
#[test]
fn a_corner_on_an_edge_marks_that_edge() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let line = PathData::single(craft_geom::SubPath::polyline(&[Point::new(200.0, 150.0), Point::new(300.0, 160.0)], false));
    d.insert(Some(layer), 1, Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (none, p) = (Selection::default(), paint());
    let edges = |t: &mut DirectSelectionTool, c: &ToolContext, x: f64, mods: Mods| {
        t.pointer(c, &PointerEvent::new(PointerKind::Move, x, 150.0).with_mods(mods));
        let marked = |o: &Overlay| if let Overlay::Path { path, .. } = o { Some(craft_geom::Shape::bounding_box(path)) } else { None };
        t.overlays(c).iter().filter_map(marked).collect::<Vec<_>>()
    };
    let c = ToolContext { highlight_anchors: false, ..cx(&d, &none, &p) };
    let mut t = DirectSelectionTool::shared_points();
    let before = shared::SEARCHES.get();
    for x in [200.0, 201.0, 200.5] {
        assert_eq!(edges(&mut t, &c, x, Mods::default()), [Rect::new(200.0, 100.0, 200.0, 200.0)], "{x}");
    }
    let once = shared::SEARCHES.get() - before;
    assert_eq!(once, 2, "one for the anchors at the corner's place and one for the edges there");
    let mut whole = Selection::default();
    whole.set([id]);
    let hidden = ToolContext { edges: false, ..c };
    let selected = ToolContext { selection: &whole, ..c };
    let cmd = Mods { cmd: true, ..Mods::default() };
    for (mut tool, c, mods) in [
        (DirectSelectionTool::shared_points(), &hidden, Mods::default()),
        (DirectSelectionTool::shared_points(), &selected, Mods::default()),
        (DirectSelectionTool::shared_points(), &c, cmd),
        (DirectSelectionTool::new(false), &c, Mods::default()),
    ] {
        edges(&mut tool, c, 200.0, mods);
        assert!(tool.edge_hover.is_none(), "{mods:?}");
    }
}

/// The search for a handle's twins compares only what is near it: with many shapes, one walk of the document finds
/// them and one the anchors on the edge that changes, and a drag that goes on searches no more.
#[test]
fn a_handle_drag_searches_for_its_twins_once() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let mut sel = Selection::default();
    let mut ids = vec![];
    for i in 0..40 {
        let id = d.alloc_id();
        let x = if i < 2 { 100.0 } else { 100.0 + 10.0 * f64::from(i) };
        let mut sp = craft_geom::SubPath::polyline(&[Point::new(x, 100.0), Point::new(x, 300.0)], false);
        sp.anchors[0].h_out = Point::new(x + 50.0, 150.0);
        d.insert(Some(layer), 0, Node::path(id, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
        ids.push(id);
    }
    sel.add(ids[1]);
    sel.anchors.insert(ids[1], [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &sel, &p);
    let mut t = DirectSelectionTool::shared_points();
    let before = shared::SEARCHES.get();
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    let first = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 160.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 180.0, 170.0));
    assert_eq!(shared::SEARCHES.get(), before + 2);
    let [Action::Preview(command, params)] = first.as_slice() else { panic!("{first:?}") };
    assert_eq!(command, "path.setHandle");
    assert_eq!(params["with"], json!([{"id": ids[0].0, "subpath": 0, "anchor": 0, "which": "out"}]));
}

/// With Show Handles When Multiple Anchors Are Selected off, anchors picked together at one place
/// keep their handles with the Shared Points tool; anchors apart don't.
#[test]
fn shared_points_picked_together_keep_their_handles() {
    let (mut d, arch) = arch_doc();
    let layer = d.layers[0].id;
    let twin = d.alloc_id();
    let path = d.node(arch).unwrap().path_data().unwrap().clone();
    d.insert(Some(layer), 2, vectorcraft_doc::Node::path(twin, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let handle_paths = |t: DirectSelectionTool, twin_anchor: usize| -> BTreeSet<NodeId> {
        let mut sel = Selection::default();
        for (id, i) in [(arch, 1), (twin, twin_anchor)] {
            sel.add(id);
            sel.anchors.insert(id, [(0, i)].into());
        }
        handle_anchors(&t.context(&ToolContext { handles_multiple: false, ..cx(&d, &sel, &p) }))
            .into_iter()
            .filter_map(|(id, _, _, anchor)| (anchor.has_in() || anchor.has_out()).then_some(id))
            .collect()
    };
    let (shared, direct) = (DirectSelectionTool::shared_points, DirectSelectionTool::new(false));
    assert_eq!(handle_paths(shared(), 1), BTreeSet::from([arch, twin]));
    assert_eq!(handle_paths(direct, 1), BTreeSet::new());
    assert_eq!(handle_paths(shared(), 0), BTreeSet::new());
}

/// Shared Points shows its own cursors for path points and edges, moves, and copies.
/// A straight spine segment that a press moves keeps Direct Selection's cursor.
#[test]
fn the_shared_points_pointers_follow_what_is_under_them() {
    let (d, arch) = arch_doc();
    let p = paint();
    let none = Selection::default();
    let c = cx(&d, &none, &p);
    let path = d.node(arch).unwrap().path_data().unwrap().clone();
    let (corner, edge) = (path.subpaths[0].anchors[0].p, craft_geom::ParamCurve::eval(&path.subpaths[0].segment(0), 0.5));
    let mut t = DirectSelectionTool::shared_points();
    assert_eq!(t.cursor(&c, corner, Mods::default()), Cursor::SharedPointsAnchor);
    let before = shared::SEARCHES.get();
    assert_eq!(t.cursor(&c, edge, Mods::default()), Cursor::SharedPointsSegment);
    assert_eq!(shared::SEARCHES.get(), before, "a pointer over a curve searches for no shared segments");
    assert_eq!(t.cursor(&c, Point::new(-500.0, -500.0), Mods::default()), Cursor::SharedPoints);
    let mut sel = Selection::default();
    sel.add(arch);
    sel.anchors.insert(arch, [(0, 0)].into());
    let c = cx(&d, &sel, &p);
    assert_eq!(t.cursor(&c, corner, Mods::default()), Cursor::SharedPointsAnchorSelected);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, corner.x, corner.y));
    let to = Point::new(corner.x + 30.0, corner.y + 40.0);
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
    assert_eq!(t.cursor(&c, to, Mods::default()), Cursor::SharedPointsMove);
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = cx(&d, &whole, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = DirectSelectionTool::shared_points();
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, edge.x, edge.y));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(alt));
    assert_eq!(t.cursor(&c, to, alt), Cursor::SharedPointsCopy);

    // Alt adds anchors and Cmd deletes them, whatever is under the pointer; the other modifiers go with neither.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let t = DirectSelectionTool::shared_points();
    let before = shared::SEARCHES.get();
    for at in [corner, edge, Point::new(-500.0, -500.0)] {
        assert_eq!(t.cursor(&c, at, alt), Cursor::SharedPointsAdd);
        assert_eq!(t.cursor(&c, at, cmd), Cursor::SharedPointsDelete);
        assert!(t.keeps_cmd_press(&c, at, cmd) && !DirectSelectionTool::new(false).keeps_cmd_press(&c, at, cmd));
    }
    assert_eq!(shared::SEARCHES.get(), before, "the pointers search for no shared points");
    let away = Point::new(-500.0, -500.0);
    assert_eq!(t.cursor(&c, away, Mods { shift: true, ..alt }), Cursor::GroupSelection);

    let (d, blend) = blend_doc_with_three_spine_points();
    whole.set([blend]);
    let c = cx(&d, &whole, &p);
    let t = DirectSelectionTool::shared_points();
    let at = Point::new(135.0, 310.0);
    assert_eq!(t.cursor(&c, at, Mods::default()), Cursor::ArrowHollow);
    assert_eq!(t.cursor(&c, at, Mods { shift: true, ..Mods::default() }), Cursor::SharedPoints);
}

/// Over an edge with a tiny handle that lies on another shape's straight edge, the Shared Points tool
/// shows its plain pointer, as a drag there moves the two. Where both have the handle, a drag bends
/// them, and the pointer says so.
#[test]
fn a_shared_edge_that_is_straight_in_one_shape_does_not_offer_to_bend() {
    let on_edge = Point::new(200.0, 150.0);
    for (bent, want) in [([true, false], Cursor::SharedPoints), ([false, true], Cursor::SharedPoints), ([true, true], Cursor::SharedPointsSegment)] {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        for (i, bent) in bent.into_iter().enumerate() {
            let id = d.alloc_id();
            let mut sp = craft_geom::SubPath::polyline(&[Point::new(200.0, 100.0), Point::new(200.0, 200.0)], false);
            if bent {
                sp.anchors[1].h_in = Point::new(200.0, 199.999);
            }
            d.insert(Some(l), i, Node::path(id, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
        }
        let (none, p) = (Selection::default(), paint());
        let c = cx(&d, &none, &p);
        assert_eq!(DirectSelectionTool::shared_points().cursor(&c, on_edge, Mods::default()), want, "bent: {bent:?}");
    }
}

/// #414: a ruler guide is picked over the art, but an anchor on it is picked first.
#[test]
fn direct_and_group_selection_pick_ruler_guides() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let down = |t: &mut DirectSelectionTool, y: f64| t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, y));
    let pick = vec![Action::Exec("guide.select".into(), json!({"indexes": [0]}))];
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        assert_eq!(down(&mut t, 150.0), pick, "on the rect's edge (group: {group})");
        assert!(t.busy());
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 150.0));
        assert_eq!(t.cursor(&c, Point::new(101.0, 300.0), Mods::default()), Cursor::ResizeH);
    }
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(down(&mut t, 100.0), vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]);
}

#[test]
fn a_ruler_guide_drag_keeps_its_cursor_over_a_straight_spine_segment() {
    let (mut d, blend) = blend_doc_with_three_spine_points();
    let guide = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 300.0));
    let mut s = Selection::default();
    s.set([blend]);
    s.guides.push(guide);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let at = Point::new(135.0, 310.0);
    assert_eq!(t.cursor(&c, at, Mods::default()), Cursor::ArrowHollow);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, at.y)), vec![]);
    let drag = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x, at.y));
    assert_eq!(drag.first(), Some(&Action::Begin("Move Guide".into())));
    assert_eq!(t.cursor(&c, at, Mods::default()), Cursor::ResizeH);
}

/// A Cmd/Ctrl+Shift double-click with Direct Selection or Group Selection releases the ruler
/// guide or the guide path under the pointer; a plain double-click on a ruler guide, or one while
/// guides are hidden or locked, releases nothing.
#[test]
fn a_cmd_shift_double_click_releases_the_guide_under_the_pointer() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 300.0));
    let Some(NodeKind::Path { guide, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the rectangle is a path") };
    *guide = true;
    let (s, p) = (Selection::default(), paint());
    let both = Mods { cmd: true, shift: true, ..Mods::default() };
    let index = vec![Action::Exec("view.guides.release".into(), json!({"index": 0}))];
    let ids = vec![Action::Exec("view.guides.release".into(), json!({"ids": [id.0]}))];
    let locked = ToolContext { guides_pickable: false, ..cx(&d, &s, &p) };
    for group in [false, true] {
        let dbl = |c: &ToolContext, x: f64, y: f64, m: Mods| {
            DirectSelectionTool::new(group).pointer(c, &PointerEvent::new(PointerKind::DoubleClick, x, y).with_mods(m))
        };
        let c = cx(&d, &s, &p);
        assert_eq!(dbl(&c, 350.0, 301.0, both), index, "on the ruler guide (group: {group})");
        assert_eq!(dbl(&c, 200.0, 150.0, both), ids, "on the guide path (group: {group})");
        assert!(dbl(&c, 350.0, 301.0, Mods::default()).is_empty(), "a plain double-click (group: {group})");
        assert!(dbl(&c, 350.0, 301.0, Mods { cmd: true, ..Mods::default() }).is_empty(), "Cmd/Ctrl alone (group: {group})");
        assert!(dbl(&locked, 350.0, 301.0, both).is_empty(), "guides locked (group: {group})");
        assert!(dbl(&locked, 200.0, 150.0, both).is_empty(), "guides locked (group: {group})");
    }
}

/// An anchor is picked from 2 px past its drawn square even where its segment is nearer, and
/// further with a larger anchor Size or Tolerance (#593); away from it the segment is.
#[test]
fn anchors_are_picked_before_the_segments_through_them() {
    let (d, id) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let corner = vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))];
    let press = |cx: &ToolContext, x: f64, y: f64| DirectSelectionTool::new(false).pointer(cx, &PointerEvent::new(PointerKind::Down, x, y));
    let c = cx(&d, &s, &p);
    // 4.3 px from the corner, 0.5 px from the top edge.
    assert_eq!(press(&c, 104.2, 100.5), corner);
    assert_ne!(press(&c, 110.0, 100.5), corner, "the segment, away from the anchor");
    assert_ne!(press(&c, 105.0, 100.5), corner, "past the default reach (4.5 px)");
    let large = ToolContext { anchor_size: 7, ..cx(&d, &s, &p) };
    assert_eq!(press(&large, 106.0, 100.5), corner, "Size 7 draws them 9 px wide");
    let small = ToolContext { anchor_size: 1, selection_tolerance: 2.0, ..cx(&d, &s, &p) };
    assert_eq!(press(&small, 102.8, 100.0), corner, "Size 1 draws them 2 px wide (reach 3.0 px)");
    assert_ne!(press(&small, 103.2, 100.0), corner, "past Size 1 reach (3.0 px)");
    let loose = ToolContext { selection_tolerance: 8.0, ..cx(&d, &s, &p) };
    assert_eq!(press(&loose, 107.5, 100.5), corner);
    // On screen: at 200% the reach is half as far in the document.
    let zoomed = ToolContext { zoom: 2.0, ..cx(&d, &s, &p) };
    assert_eq!(press(&zoomed, 102.1, 100.2), corner);
    assert_ne!(press(&zoomed, 102.6, 100.2), corner);
}

/// The hover mark and cursor also reach an unselected endpoint outside the
/// artwork's ordinary hit tolerance, just as the press does.
#[test]
fn unselected_anchor_hover_reaches_the_click_radius() {
    let (d, id) = arch_doc();
    let (selection, paint) = (Selection::default(), paint());
    let anchor = Point::new(100.0, 300.0);
    for outline in [false, true] {
        let c = ToolContext { outline, ..cx(&d, &selection, &paint) };
        let p = Point::new(95.75, 300.0);
        assert!(hit_test(&d, p, c.selection_hit_options()).is_none());
        let mut tool = DirectSelectionTool::new(false);
        assert_eq!(tool.cursor(&c, p, Mods::default()), Cursor::DirectAnchor);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
        assert_eq!(tool.hover_mark(&c), Some((id, anchor)));
        assert_eq!(
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)),
            vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]
        );
        let p = Point::new(94.0, 300.0);
        assert_eq!(hovered_anchor(&c, p), None);
    }
}

#[test]
fn expanded_hover_uses_a_lower_anchor_when_upper_art_has_no_nearby_anchor() {
    let (mut d, id) = arch_doc();
    let layer = d.layers[0].id;
    let upper = d.alloc_id();
    let path = PathData::single(craft_geom::SubPath::polyline(&[Point::new(99.75, 280.0), Point::new(99.75, 320.0)], false));
    d.insert(Some(layer), 2, Node::path(upper, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { outline: true, ..cx(&d, &selection, &paint) };
    let p = Point::new(95.75, 300.0);
    assert!(hit_test(&d, p, c.selection_hit_options()).is_none());
    let wide = vectorcraft_doc::hit::HitOptions { tol: c.point_tol(), ..c.selection_hit_options() };
    assert_eq!(hit_test(&d, p, wide).map(|h| h.leaf), Some(upper));
    let mut tool = DirectSelectionTool::new(false);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
    assert_eq!(tool.hover_mark(&c), Some((id, Point::new(100.0, 300.0))));
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)),
        vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]
    );
}

#[test]
fn expanded_anchor_hover_yields_to_a_visible_direction_handle() {
    let (mut d, _) = arch_doc();
    let layer = d.layers[0].id;
    let selected = d.alloc_id();
    let p = Point::new(95.75, 300.0);
    let mut path = craft_geom::SubPath::polyline(&[Point::new(150.0, 350.0), Point::new(180.0, 350.0)], false);
    path.anchors[0].h_out = p;
    d.insert(Some(layer), 2, Node::path(selected, PathData::single(path), vectorcraft_doc::Appearance::default_art())).unwrap();
    let selection = anchors_of(selected, &[(0, 0)]);
    let paint = paint();
    let c = ToolContext { outline: true, ..cx(&d, &selection, &paint) };
    assert!(hit_test(&d, p, c.selection_hit_options()).is_none());
    assert!(hit_handle(&c, p, c.point_tol()).is_some());
    let mut tool = DirectSelectionTool::new(false);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
    assert_eq!(tool.hover_mark(&c), None);
    assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)), vec![Action::Begin("Reshape".into())]);
}

#[test]
fn expanded_anchor_hover_yields_to_blend_spine_point_and_handle() {
    for focused_handle in [false, true] {
        let (mut d, blend) = blend_doc_with_three_spine_points();
        let middle = Point::new(160.0, 310.0);
        let handle = Point::new(160.0, 250.0);
        let Some(NodeKind::Blend { spec, .. }) = d.node_mut(blend).map(|n| &mut n.kind) else { panic!("blend") };
        spec.spacing = vectorcraft_doc::live::BlendSpacing::Steps(1);
        if focused_handle {
            spec.spine.as_mut().unwrap().subpaths[0].anchors[1].h_out = handle;
        }
        let p = if focused_handle { handle } else { middle };
        let layer = d.layers[0].id;
        let path_id = d.alloc_id();
        let path = PathData::single(craft_geom::SubPath::polyline(&[p + Vec2::new(4.25, 0.0), p + Vec2::new(40.0, 0.0)], false));
        d.insert(Some(layer), 2, Node::path(path_id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        if focused_handle {
            d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, p.y));
        }
        let mut selection = Selection::default();
        selection.set([blend]);
        let paint = paint();
        let c = ToolContext { outline: true, ..cx(&d, &selection, &paint) };
        assert!(hit_test(&d, p, c.selection_hit_options()).is_none());
        let wide = vectorcraft_doc::hit::HitOptions { tol: c.point_tol(), ..c.selection_hit_options() };
        assert_eq!(hit_test(&d, p, wide).map(|h| h.leaf), Some(path_id));
        let mut tool = DirectSelectionTool::new(false);
        if focused_handle {
            tool.spine = Some((blend, 1));
            assert!(hit_spine_handle(&c, (blend, 1), p, c.point_tol()).is_some());
        } else {
            assert!(hit_spine_point(&c, p, c.point_tol()).is_some());
        }
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
        assert_eq!(tool.hover_mark(&c), None);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y));
        if focused_handle {
            assert!(matches!(tool.state, State::SpineHandle { id, .. } if id == blend));
            // Deselecting the blend can leave its last focus stored in the tool,
            // but the hidden handle must no longer suppress an anchor hover or press.
            let none = Selection::default();
            let c = ToolContext { selection: &none, ..c };
            let mut tool = DirectSelectionTool::new(false);
            tool.spine = Some((blend, 1));
            tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
            assert_eq!(tool.hover_mark(&c), Some((path_id, p + Vec2::new(4.25, 0.0))));
            let reselected = ToolContext { selection: &selection, ..c };
            assert_eq!(tool.hover_mark(&reselected), None, "the now-visible focused handle hides the cached anchor ring");
            assert!(tool.guide.cursor(&reselected, p).is_some(), "a ruler guide is also at the pointer");
            assert_eq!(tool.cursor(&reselected, p, Mods::default()), Cursor::ArrowHollow, "the focused handle takes the press before the guide");
            assert_eq!(tool.cursor(&c, p, Mods::default()), Cursor::DirectAnchor);
            assert_eq!(
                tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)),
                vec![Action::Exec("select.anchors".into(), json!({"id": path_id.0, "anchors": [[0, 0]], "mode": "set"}))]
            );
        } else {
            assert!(matches!(tool.state, State::SpinePoint { id, .. } if id == blend));
        }
    }
}

/// A press on a clip group's clipping path, where the art it clips lies over its edge, takes
/// the clipping path's segment, so the mask can be reshaped on the canvas; inside the mask the
/// art is taken, as before.
#[test]
fn a_press_on_a_clipping_path_takes_its_segment_over_the_art() {
    let (d, _, clip, art) = doc_with_masked_square();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let press = |x: f64, y: f64| DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, x, y));
    let names = |actions: &[Action], id: NodeId| {
        actions.iter().any(|a| matches!(a, Action::Exec(_, v) if v["id"] == json!(id.0) || v["ids"] == json!([id.0])))
    };
    // The middle of the right edge, on it and just inside it.
    for x in [500.0, 498.5] {
        let a = press(x, 450.0);
        assert!(names(&a, clip), "at {x}: {a:?}");
    }
    let a = press(450.0, 450.0);
    assert!(names(&a, art) && !names(&a, clip), "{a:?}");
}

/// Beside the edge of a locked clipping path, a press takes the segment that shows within reach past
/// a nearer one that the mask hides, and a drag holds it there. With only the hidden one in reach it
/// takes the whole path, or that segment where its stroke paints the spot pressed.
#[test]
fn a_press_takes_a_shown_segment_past_a_nearer_hidden_one() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};
    // The last press lies within reach of the hidden segment's stroke, beside its paint.
    let cases = [(1.0, (499.0, 450.0), Some(0)), (1.0, (499.0, 430.0), None), (8.0, (499.0, 430.0), Some(1)), (6.0, (495.5, 430.0), None)];
    for (width, (x, y), segment) in cases {
        let (mut d, _, clip, art) = doc_with_masked_square();
        d.node_mut(clip).unwrap().locked = true;
        // The mask ends at x = 500, just short of the second segment.
        let line = |y: f64, right: f64| {
            let points = [Point::new(420.0, y), Point::new(right, y), Point::new(right, 420.0)];
            let stroked = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), width);
            Node::path(art, PathData::single(craft_geom::SubPath::polyline(&points, false)), stroked)
        };
        *d.node_mut(art).unwrap() = line(452.0, 500.5);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let at = Point::new(x, y);
        assert_eq!(hit_test(&d, at, c.selection_hit_options()).map(|h| (h.leaf, h.kind)), Some((art, HitKind::Stroke)));
        let press = PointerEvent::new(PointerKind::Down, x, y);
        let down = DirectSelectionTool::new(false).pointer(&c, &press);
        let taken = match segment {
            Some(seg) => Action::Exec("select.segments".into(), json!({"id": art.0, "segments": [[0, seg]]})),
            None => Action::Exec("select.set".into(), json!({"ids": [art.0]})),
        };
        assert_eq!(down, vec![taken], "at {at:?} with a stroke {width} pt wide");
        if segment == Some(0) {
            // Held by the pointer once an edit has moved the shown segment away, and by the same
            // point where the edit moved only the hidden one, a little or out of reach.
            let shown = Point::new(499.0, 452.0);
            for (y, right, held) in [(452.0, 500.5, shown), (453.0, 500.5, at), (452.0, 500.75, shown), (452.0, 510.0, shown)] {
                let mut now = d.clone();
                *now.node_mut(art).unwrap() = line(y, right);
                let mut tool = DirectSelectionTool::new(false);
                tool.press_shown(&c, &cx(&now, &s, &p), &press);
                let State::MoveAnchors { grab, segment: true, .. } = tool.state else { panic!("a press on a straight segment") };
                assert!(grab.distance(held) < 1e-3, "{grab:?} with the art at y {y}, its hidden segment at x {right}");
            }
            // The first segment moves away and the third segment crosses the original grab point.
            let mut now = d.clone();
            let points = [Point::new(420.0, 440.0), Point::new(500.5, 440.0), Point::new(500.5, 452.0), Point::new(420.0, 452.0)];
            *now.node_mut(art).unwrap().path_data_mut().unwrap() = PathData::single(craft_geom::SubPath::polyline(&points, false));
            let mut tool = DirectSelectionTool::new(false);
            tool.press_shown(&c, &cx(&now, &s, &p), &press);
            let State::MoveAnchors { grab, segment: true, .. } = tool.state else { panic!("a press on a straight segment") };
            assert_eq!(grab, at, "a different segment crosses the original grab point");

            // Held by the pointer where the edit also makes the mask end between it and the shown
            // segment, which hides that segment.
            let mut now = d.clone();
            *now.node_mut(art).unwrap() = line(452.0, 510.0);
            let above = craft_geom::shapes::rectangle(Rect::new(400.0, 400.0, 500.0, 451.0));
            *now.node_mut(clip).unwrap().path_data_mut().unwrap() = above;
            let mut tool = DirectSelectionTool::new(false);
            tool.press_shown(&c, &cx(&now, &s, &p), &press);
            let State::MoveAnchors { grab, segment: true, .. } = tool.state else { panic!("a press on a straight segment") };
            assert_eq!(grab, at, "the segment pressed no longer shows");
        }
    }
}

/// Past the open end of a hidden segment, a press on paint that belongs to another segment takes the
/// whole path. It takes the hidden segment where a projecting cap of it paints the spot.
#[test]
fn a_press_past_a_hidden_open_end_takes_the_segment_only_where_its_cap_paints() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, Arrowhead, LineCap, Node};
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(499.0, 450.0);
    // The mask ends at x = 500, just short of the second line. The first is 20 pt from the press.
    let shown = craft_geom::SubPath::polyline(&[Point::new(479.0, 410.0), Point::new(479.0, 490.0)], false);
    let ends = [Point::new(501.0, 450.0), Point::new(540.0, 450.0)];
    // The start arrowhead is on the first line, away from the press.
    let caps = [
        (LineCap::Butt, None, false),
        (LineCap::Butt, Some(Arrowhead::Triangle), false),
        (LineCap::Round, None, true),
        (LineCap::Square, None, true),
    ];
    for (cap, arrow, taken) in caps {
        // Its first or its last anchor is the end beside the press.
        for (points, seg) in [([ends[0], ends[1], Point::new(540.0, 480.0)], 0), ([Point::new(540.0, 480.0), ends[1], ends[0]], 1)] {
            let (mut d, _, clip, art) = doc_with_masked_square();
            d.node_mut(clip).unwrap().locked = true;
            let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 50.0);
            for item in &mut stroked.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    (stroke.cap, stroke.start_arrow, stroke.arrow_scale) = (cap, arrow.clone(), (10.0, 10.0));
                }
            }
            let mut path = PathData::single(shown.clone());
            path.subpaths.push(craft_geom::SubPath::polyline(&points, false));
            *d.node_mut(art).unwrap() = Node::path(art, path, stroked);
            let c = cx(&d, &s, &p);
            let painted = hit_test(&d, at, HitOptions { tol: 0.0, ..c.selection_hit_options() });
            assert_eq!(painted.map(|h| (h.leaf, h.kind)), Some((art, HitKind::Stroke)));
            let down = DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            let action = if taken {
                Action::Exec("select.segments".into(), json!({"id": art.0, "segments": [[1, seg]]}))
            } else {
                Action::Exec("select.set".into(), json!({"ids": [art.0]}))
            };
            assert_eq!(down, vec![action], "{cap:?} cap at segment {seg}, arrowhead {arrow:?}");
        }
    }
}

/// [`hidden_segment_of_path_taken`] for a path of one subpath.
fn hidden_segment_taken(sp: craft_geom::SubPath, edit: impl Fn(&mut StrokeLayer)) -> Option<usize> {
    hidden_segment_of_path_taken(PathData::single(sp), edit)
}

/// Presses Direct Selection at (499, 450) on `path`, stroked with a 50 pt line that `edit` changes,
/// behind a mask that ends at x = 500. The stroke has to paint the spot. → the segment of the first
/// subpath the press takes, or `None` for the whole path.
fn hidden_segment_of_path_taken(path: PathData, edit: impl Fn(&mut StrokeLayer)) -> Option<usize> {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem};
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(499.0, 450.0);
    let (mut d, _, clip, art) = doc_with_masked_square();
    d.node_mut(clip).unwrap().locked = true;
    let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 50.0);
    for item in &mut stroked.items {
        if let AppearanceItem::Stroke(stroke) = item {
            edit(stroke);
        }
    }
    let segments = path.subpaths[0].segment_count();
    *d.node_mut(art).unwrap() = Node::path(art, path, stroked);
    let c = cx(&d, &s, &p);
    let painted = hit_test(&d, at, HitOptions { tol: 0.0, ..c.selection_hit_options() });
    assert_eq!(painted.map(|h| (h.leaf, h.kind)), Some((art, HitKind::Stroke)));
    let down = DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let taken = (0..segments).find(|seg| down == [Action::Exec("select.segments".into(), json!({"id": art.0, "segments": [[0, seg]]}))]);
    if taken.is_none() {
        assert_eq!(down, vec![Action::Exec("select.set".into(), json!({"ids": [art.0]}))]);
    }
    taken
}

/// Past the hidden open end of a dashed or profiled stroke, the visible part of the same line does not
/// make the press take the end segment: only a projecting cap of the end does.
#[test]
fn a_press_past_a_hidden_end_of_a_dashed_or_profiled_line_needs_its_cap() {
    type Edit<'a> = (&'a str, &'a dyn Fn(&mut StrokeLayer));
    let line = [(479.0, 400.0), (479.0, 490.0), (540.0, 490.0), (540.0, 450.0), (501.0, 450.0)].map(|(x, y)| Point::new(x, y));
    let mut back = line;
    back.reverse();
    let dashed = |s: &mut StrokeLayer| s.dash = Some(Dash { pattern: vec![12.0, 6.0], offset: 0.0, align_corners: false });
    let profiled = |s: &mut StrokeLayer| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    let edits: [Edit; 2] = [("dashed", &dashed), ("profiled", &profiled)];
    for (name, edit) in edits {
        for (points, end) in [(line, 3), (back, 0)] {
            for (cap, taken) in [(LineCap::Butt, None), (LineCap::Round, Some(end))] {
                let sp = craft_geom::SubPath::polyline(&points, false);
                let got = hidden_segment_taken(sp, |s| {
                    edit(s);
                    s.cap = cap;
                });
                assert_eq!(got, taken, "{name}, {cap:?} cap, hidden segment {end}");
            }
        }
    }
}

/// Beside a hidden segment that its width profile draws too narrow to reach the press, the wide visible
/// part of the same path does not make the press take that segment, on an open or a closed path.
#[test]
fn a_press_beside_a_hidden_segment_needs_its_own_width() {
    let points = [(479.0, 410.0), (479.0, 490.0), (501.0, 490.0), (501.0, 410.0)].map(|(x, y)| Point::new(x, y));
    let narrow = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.45, 1.0, 1.0), (0.5, 0.02, 0.02), (1.0, 0.02, 0.02)] };
    let wide_end = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.2, 0.9, 0.9), (1.0, 1.0, 1.0)] };
    for closed in [false, true] {
        for (profile, taken) in [(None, Some(2)), (Some(&narrow), None), (Some(&wide_end), Some(2))] {
            let got = hidden_segment_taken(craft_geom::SubPath::polyline(&points, closed), |s| s.profile = profile.cloned());
            assert_eq!(got, taken, "closed: {closed}, {profile:?}");
        }
    }
}

/// An inside stroke along a closed subpath is as wide as the whole path has it: the narrow part of its
/// profile reaches 3 pt from the hidden segment, and a press 2 pt beside it takes the segment. Where an
/// open subpath ends the path, the stroke is centered and reaches 1.5 pt.
#[test]
fn a_press_beside_a_hidden_segment_goes_by_how_the_whole_path_ends() {
    let corners = [(479.0, 410.0), (479.0, 490.0), (501.0, 490.0), (501.0, 410.0)].map(|(x, y)| Point::new(x, y));
    let square = craft_geom::SubPath::polyline(&corners, true);
    let line = craft_geom::SubPath::polyline(&[Point::new(600.0, 700.0), Point::new(700.0, 700.0)], false);
    let narrow = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.45, 1.0, 1.0), (0.5, 0.06, 0.06), (1.0, 0.06, 0.06)] };
    for (subpaths, taken) in [(vec![square.clone()], Some(2)), (vec![square, line], None)] {
        let count = subpaths.len();
        let got = hidden_segment_of_path_taken(PathData::new(subpaths), |s| {
            (s.align, s.profile) = (StrokeAlign::Inside, Some(narrow.clone()));
        });
        assert_eq!(got, taken, "{count} subpaths");
    }
}

/// The wide round cap of an open end takes a press for the hidden curve that folds back past it, though the
/// middle of the curve is nearer to the press and too narrow to reach it, also where the path runs on after
/// the curve. Where the curve is cut from a wide segment before it, it has no cap, and that segment's stroke
/// does not make the press take the curve.
#[test]
fn a_press_on_the_cap_of_a_hidden_hook_takes_it_only_at_an_open_end() {
    // Beside the press, the hook comes nearest at x = 501, in its middle.
    let hook = [
        Anchor::with_handles(Point::new(510.0, 450.0), Point::new(510.0, 450.0), Point::new(560.0, 450.0)),
        Anchor::with_handles(Point::new(560.0, 450.0), Point::new(432.0, 450.0), Point::new(560.0, 450.0)),
    ];
    let after = Anchor::corner(Point::new(560.0, 490.0));
    let before = Anchor::corner(Point::new(505.0, 490.0));
    let wide_start = vec![(0.0, 1.0, 1.0), (0.0001, 0.02, 0.02), (1.0, 0.02, 0.02)];
    // The segment before the hook is 0.3038 of the length of the path.
    let wide_before = vec![(0.0, 1.0, 1.0), (0.304, 1.0, 1.0), (0.3041, 0.02, 0.02), (1.0, 0.02, 0.02)];
    let cases = [
        ("the hook alone", hook.to_vec(), &wide_start, Some(0)),
        ("a segment after the hook", vec![hook[0], hook[1], after], &wide_start, Some(0)),
        ("a wide segment before the hook", vec![before, hook[0], hook[1]], &wide_before, None),
    ];
    for (name, anchors, points, taken) in cases {
        let got = hidden_segment_taken(craft_geom::SubPath::new(anchors, false), |s| {
            s.cap = LineCap::Round;
            s.profile = Some(WidthProfile { points: points.clone() });
        });
        assert_eq!(got, taken, "{name}");
    }
}

/// The miter tip where a closed subpath of one curved segment closes takes a press for that segment, though
/// the mask hides the whole curve. The curve starts and ends in one place, at an anchor for each end: a
/// subpath of a single anchor has no segment to paint.
#[test]
fn a_press_on_the_visible_tip_of_a_hidden_loop_takes_its_segment() {
    let at = Point::new(510.0, 450.0);
    let loop_ends = vec![Anchor::with_handles(at, at, Point::new(560.0, 430.0)), Anchor::with_handles(at, Point::new(560.0, 470.0), at)];
    assert_eq!(hidden_segment_taken(craft_geom::SubPath::new(loop_ends, true), |_| {}), Some(0));
}

/// The part of a width profile taken for some segments of a subpath has the widths the whole profile has
/// there, also with steps, a shifted start and a part that runs past the start of a closed subpath.
#[test]
fn the_width_profile_of_a_part_keeps_its_widths() {
    let mut s = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 10.0);
    let stepped = WidthProfile { points: vec![(0.1, 0.5, 0.2), (0.4, 1.0, 0.8), (0.4, 0.3, 0.3), (0.9, 0.6, 1.0)] };
    let mut smooth = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.3, 1.0, 0.5), (0.7, 0.2, 0.9), (1.0, 0.0, 0.0)] };
    WidthProfile::snap_seam(&mut smooth.points);
    assert!(smooth.smooth_seam());
    let parts = [(false, 0.0, (0.15, 0.85)), (true, 0.0, (0.8, 1.3)), (true, 0.35, (0.05, 0.6)), (true, 0.35, (0.7, 1.4))];
    // Two points so close count as one step, also where the part is short.
    let near_step = WidthProfile { points: vec![(0.0, 0.2, 0.2), (0.4, 0.3, 0.3), (0.4 + 5e-8, 1.0, 1.0), (1.0, 0.5, 0.5)] };
    for profile in [stepped, near_step, smooth] {
        for (closed, start, (from, to)) in parts {
            s.profile = Some(profile.clone());
            s.profile_start = start;
            let part = profile_of_part(&s, &profile, closed, (from, to));
            for k in 1..40 {
                let u = f64::from(k) / 40.0 + 0.001;
                let at = from + (to - from) * u;
                let (was, is) = (s.profile_width_at(&profile, at.rem_euclid(1.0), closed), part.at(u));
                assert!((was.0 - is.0).abs() < 1e-6 && (was.1 - is.1).abs() < 1e-6, "at {at}, closed: {closed}, start {start}: {was:?}, {is:?}");
            }
        }
    }
}

/// #3748: in isolation mode Direct Selection and Group Selection take the art that the
/// isolated clip group hides outside its mask, and a drag from there moves it; outside
/// isolation mode a press there does not take it.
#[test]
fn isolation_lets_direct_selection_take_the_art_a_clip_group_hides() {
    let (d, g, _, art) = doc_with_masked_square();
    let (s, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(art);
    let names = |actions: &[Action]| actions.iter().any(|a| matches!(a, Action::Exec(_, v) if v["id"] == json!(art.0) || v["ids"] == json!([art.0])));
    for group in [false, true] {
        let isolated = ToolContext { isolation: Some(g), ..cx(&d, &s, &p) };
        let mut t = DirectSelectionTool::new(group);
        let a = t.pointer(&isolated, &PointerEvent::new(PointerKind::Down, 530.0, 450.0));
        assert!(names(&a), "group {group}: {a:?}");
        // The press selected the art: the drag that follows moves it.
        let isolated = ToolContext { isolation: Some(g), ..cx(&d, &picked, &p) };
        let a = t.pointer(&isolated, &PointerEvent::new(PointerKind::Drag, 510.0, 470.0));
        assert!(a.iter().any(|a| matches!(a, Action::Begin(n) if n == "Move")), "group {group}: {a:?}");
        assert!(a.iter().any(|a| matches!(a, Action::Preview(..))), "group {group}: {a:?}");
        let a = DirectSelectionTool::new(group).pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 530.0, 450.0));
        assert!(!names(&a), "group {group}, not isolated: {a:?}");
    }
}

/// #15227: a click where a clipping mask hides a corner of the art, or its interior, selects
/// nothing, also while the clip group is selected; the cursor and the hover mark offer no anchor.
#[test]
fn a_click_on_an_anchor_a_mask_hides_selects_nothing() {
    let (d, g, _, _) = doc_with_masked_square();
    let p = paint();
    let mut group = Selection::default();
    group.add(g);
    for s in [Selection::default(), group] {
        let c = cx(&d, &s, &p);
        for (x, y) in [(350.0, 350.0), (530.0, 450.0)] {
            let mut t = DirectSelectionTool::new(false);
            assert_eq!(hovered_anchor(&c, Point::new(x, y)), None);
            assert!(!over_selected_part(&c, Point::new(x, y)));
            assert_eq!(t.cursor(&c, Point::new(x, y), Mods::default()), Cursor::ArrowHollow);
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, x, y)), vec![], "at ({x}, {y}) with {:?} selected", s.objects);
            let up = t.pointer(&c, &PointerEvent::new(PointerKind::Up, x, y));
            assert_eq!(up, vec![Action::Exec("select.none".into(), json!({}))], "at ({x}, {y}) with {:?} selected", s.objects);
        }
    }
}

/// The anchors a mask hides are still picked in isolation mode, in Outline view, with the layer's
/// Preview off and on art that is itself selected. The clipping path's own anchors are always picked.
#[test]
fn hidden_anchors_are_picked_where_the_masked_art_is_edited_or_shown_whole() {
    let (mut d, g, clip, art) = doc_with_masked_square();
    let (none, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(art);
    let mut group = Selection::default();
    group.add(g);
    let corner = Point::new(350.0, 350.0);
    let base = cx(&d, &none, &p);
    let isolated = ToolContext { isolation: Some(g), ..base };
    let outline = ToolContext { outline: true, ..base };
    let selected = ToolContext { selection: &picked, ..base };
    for (c, name) in [(&isolated, "isolated"), (&outline, "outline"), (&selected, "selected")] {
        assert_eq!(hit_anchor(c, corner, c.point_tol()), Some((art, 0, 0, corner)), "{name}");
        assert_eq!(hovered_anchor(c, corner), Some((art, corner)), "{name}");
    }
    assert!(over_selected_part(&selected, corner));
    let own = Point::new(400.0, 400.0);
    for s in [&none, &group] {
        let c = ToolContext { selection: s, ..base };
        assert_eq!(hit_anchor(&c, own, c.point_tol()), Some((clip, 0, 0, own)), "the clipping path's corner");
    }
    let layer = d.layers[0].id;
    let Some(NodeKind::Layer { preview, .. }) = d.node_mut(layer).map(|n| &mut n.kind) else { panic!("a layer") };
    *preview = false;
    let c = cx(&d, &none, &p);
    assert_eq!(hit_anchor(&c, corner, c.point_tol()), Some((art, 0, 0, corner)), "Preview off");
}

/// Selecting a group inside a clip group shows its paths whole, so their hidden anchors are picked;
/// selecting the clip group around it does not.
#[test]
fn a_selected_group_inside_a_mask_offers_its_hidden_anchors() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, g, clip, inner) = doc_with_masked_square();
    let path = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(350.0, 350.0, 550.0, 550.0));
    *d.node_mut(inner).unwrap() = Node::group(inner, vec![std::sync::Arc::new(Node::path(path, square, Appearance::default_art()))]);
    let p = paint();
    let corner = Point::new(350.0, 350.0);
    for (id, found) in [(inner, Some((path, 0, 0, corner))), (g, None)] {
        let mut s = Selection::default();
        s.add(id);
        let c = cx(&d, &s, &p);
        assert_eq!(hit_anchor(&c, corner, c.point_tol()), found);
    }
    // The mark on the hidden corner goes when the selection that showed it does, without a move.
    let (mut group, mut around, mut both) = (Selection::default(), Selection::default(), Selection::default());
    group.add(inner);
    around.add(g);
    both.set([g, inner]);
    let mut tool = DirectSelectionTool::new(false);
    tool.pointer(&cx(&d, &group, &p), &PointerEvent::new(PointerKind::Move, corner.x, corner.y));
    for (s, mark) in [(&group, Some((path, corner))), (&both, Some((path, corner))), (&around, None), (&Selection::default(), None)] {
        assert_eq!(tool.hover_mark(&cx(&d, s, &p)), mark, "with {:?} selected", s.objects);
    }
    // The mark on the clipping path's own corner, which always shows, stays when the group is selected.
    let (none, own) = (Selection::default(), Point::new(400.0, 400.0));
    tool.pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::Move, own.x, own.y));
    for s in [&none, &around] {
        assert_eq!(tool.hover_mark(&cx(&d, s, &p)), Some((clip, own)), "with {:?} selected", s.objects);
    }
    // An anchor of the art inside the mask or on its edge shows without the inner group too, so its mark stays.
    for x in [450.0, 500.0] {
        let end = Point::new(x, 450.0);
        let line = PathData::single(craft_geom::SubPath::polyline(&[Point::new(420.0, 420.0), end], false));
        *d.node_mut(path).unwrap().path_data_mut().unwrap() = line;
        tool.pointer(&cx(&d, &group, &p), &PointerEvent::new(PointerKind::Move, end.x, end.y));
        for s in [&group, &around, &none] {
            let c = cx(&d, s, &p);
            assert_eq!(hit_anchor(&c, end, c.point_tol()), Some((path, 0, 1, end)), "with {:?} selected", s.objects);
            assert_eq!(tool.hover_mark(&c), Some((path, end)), "with {:?} selected", s.objects);
        }
    }
    // It goes once a press there takes the anchor of a path above, or none under a fill. That is looked up once.
    let (layer, over, end) = (d.layers[0].id, d.alloc_id(), Point::new(500.0, 450.0));
    let line = PathData::single(craft_geom::SubPath::polyline(&[Point::new(499.0, 450.0), Point::new(499.0, 300.0)], false));
    for (cover, taken) in [(line, Some(over)), (craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 600.0, 600.0)), None)] {
        let mut d = d.clone();
        d.insert(Some(layer), 2, Node::path(over, cover, Appearance::default_art())).unwrap();
        tool.pointer(&cx(&d, &group, &p), &PointerEvent::new(PointerKind::Move, end.x, end.y));
        for (s, id, checks) in [(&group, Some(path), 0), (&none, taken, 1)] {
            let c = cx(&d, s, &p);
            assert_eq!(hit_anchor(&c, end, c.point_tol()).map(|(id, ..)| id), id, "with {:?} selected", s.objects);
            let before = MARKS_CHECKED.get();
            for _ in 0..3 {
                assert_eq!(tool.hover_mark(&c), (checks == 0).then_some((path, end)), "with {:?} selected", s.objects);
            }
            assert_eq!(MARKS_CHECKED.get() - before, checks);
        }
    }
}

/// Leaving isolation mode selects the clip group and brings its mask back: the mark on an anchor that
/// the mask hides goes then, before the pointer moves.
#[test]
fn the_mark_on_a_hidden_anchor_goes_when_isolation_ends() {
    let (d, g, _, art) = doc_with_masked_square();
    let (none, p, corner) = (Selection::default(), paint(), Point::new(350.0, 350.0));
    let mut group = Selection::default();
    group.add(g);
    let isolated = ToolContext { isolation: Some(g), ..cx(&d, &none, &p) };
    let mut tool = DirectSelectionTool::new(false);
    tool.pointer(&isolated, &PointerEvent::new(PointerKind::Move, corner.x, corner.y));
    assert_eq!(tool.hover_mark(&isolated), Some((art, corner)));
    for s in [&group, &none] {
        assert_eq!(tool.hover_mark(&cx(&d, s, &p)), None, "with {:?} selected", s.objects);
    }
}

/// An anchor on the mask's edge shows, so a press takes it past a nearer one that the mask hides.
#[test]
fn a_press_takes_the_anchor_on_a_masks_edge_past_a_nearer_hidden_one() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _, _, art) = doc_with_masked_square();
    let points = [Point::new(450.0, 450.0), Point::new(500.0, 450.0), Point::new(503.0, 450.0)];
    let line = PathData::single(craft_geom::SubPath::polyline(&points, false));
    *d.node_mut(art).unwrap() = Node::path(art, line, Appearance::default_art());
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let down = DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, 502.0, 450.0));
    assert_eq!(down, vec![Action::Exec("select.anchors".into(), json!({"id": art.0, "anchors": [[0, 1]], "mode": "set"}))]);
}

/// Beside a hidden anchor of the art under the pointer, and on the mask's edge, the cursor and the
/// hover mark show the anchor of the path behind that a click there takes. A handle's end that takes
/// the click first leaves no mark.
#[test]
fn hover_shows_the_anchor_a_press_takes_past_a_mask() {
    use vectorcraft_doc::{Appearance, Node};
    let line = |id, points: &[Point]| Node::path(id, PathData::single(craft_geom::SubPath::polyline(points, false)), Appearance::default_art());
    let (mut d, _, clip, art) = doc_with_masked_square();
    // The mask ends at x = 500, just short of the end of the line it clips.
    *d.node_mut(art).unwrap() = line(art, &[Point::new(450.0, 450.0), Point::new(500.5, 450.0)]);
    let (layer, behind) = (d.layers[0].id, d.alloc_id());
    let end = Point::new(498.0, 452.0);
    let (none, paint) = (Selection::default(), paint());
    let without = d.clone();
    d.insert(Some(layer), 0, line(behind, &[end, Point::new(498.0, 480.0)])).unwrap();
    let mut handled = d.clone();
    let selected = handled.alloc_id();
    let mut path = craft_geom::SubPath::polyline(&[Point::new(600.0, 600.0), Point::new(620.0, 600.0)], false);
    path.anchors[0].h_out = Point::new(497.5, 450.0);
    handled.insert(Some(layer), 0, Node::path(selected, PathData::single(path), Appearance::default_art())).unwrap();
    let handle = anchors_of(selected, &[(0, 0)]);
    for (p, hit) in [(Point::new(496.5, 450.0), art), (Point::new(499.0, 450.0), clip)] {
        let c = cx(&d, &none, &paint);
        assert_eq!(hit_test(&d, p, c.selection_hit_options()).map(|h| h.leaf), Some(hit));
        let mut tool = DirectSelectionTool::new(false);
        assert_eq!(tool.cursor(&c, p, Mods::default()), Cursor::DirectAnchor, "{p:?}");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
        assert_eq!(tool.hover_mark(&c), Some((behind, end)), "{p:?}");
        assert_eq!(
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)),
            vec![Action::Exec("select.anchors".into(), json!({"id": behind.0, "anchors": [[0, 0]], "mode": "set"}))]
        );
        assert_eq!(hovered_anchor(&cx(&without, &none, &paint), p), None, "nothing behind at {p:?}");
        let c = cx(&handled, &handle, &paint);
        let mut tool = DirectSelectionTool::new(false);
        assert_eq!(hovered_anchor(&c, p), None, "a handle's end at {p:?}");
        assert_eq!(tool.cursor(&c, p, Mods::default()), Cursor::ArrowHollow, "a handle's end at {p:?}");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, p.x, p.y));
        assert_eq!(tool.hover_mark(&c), None, "a handle's end at {p:?}");
        assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y)), vec![Action::Begin("Reshape".into())]);
    }
}

/// Beside a corner of the mask, the anchor of the art drawn over it is marked, as a press takes it,
/// and not the corner; away from that anchor the corner is. Neither is where a handle's end takes the press.
#[test]
fn hover_marks_the_clipped_arts_anchor_over_the_masks_corner() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, g, clip, art) = doc_with_masked_square();
    let (end, corner) = (Point::new(498.0, 403.0), Point::new(500.0, 400.0));
    let line = PathData::single(craft_geom::SubPath::polyline(&[Point::new(450.0, 450.0), end], false));
    *d.node_mut(art).unwrap() = Node::path(art, line, Appearance::default_art());
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    assert_eq!(hit_test(&d, end, c.selection_hit_options()).map(|h| h.leaf), Some(clip));
    for (at, id, anchor) in [(end, art, end), (Point::new(501.0, 399.0), clip, corner)] {
        assert_eq!(hovered_anchor(&c, at), Some((id, anchor)), "{at:?}");
        assert_eq!(
            DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)),
            vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"}))]
        );
    }
    // Also with the clip group selected, whose anchors come first.
    for (at, group) in [(end, None), (Point::new(501.0, 399.0), Some(g))] {
        let mut d = d.clone();
        let mut path = craft_geom::SubPath::polyline(&[Point::new(600.0, 600.0), Point::new(620.0, 600.0)], false);
        path.anchors[0].h_out = at;
        let (layer, handled) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(layer), 0, Node::path(handled, PathData::single(path), Appearance::default_art())).unwrap();
        let mut s = anchors_of(handled, &[(0, 0)]);
        if let Some(g) = group {
            s.add(g);
        }
        let c = ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) };
        assert_eq!(hit_handle(&c, at, c.point_tol()), Some((handled, 0, 0, true)), "{at:?}");
        let mut tool = DirectSelectionTool::new(false);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(tool.hover_mark(&c), None, "the handle's end at {at:?}");
    }
}

/// A lone anchor that a mask hides opens no way to the anchors around it.
#[test]
fn a_lone_anchor_a_mask_hides_is_passed_over() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, g, _, art) = doc_with_masked_square();
    let at = Point::new(530.0, 450.0);
    *d.node_mut(art).unwrap() = Node::path(art, PathData::single(craft_geom::SubPath::polyline(&[at], false)), Appearance::default_art());
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    assert!(!lone_anchor_near(&c, at, c.point_tol(), None));
    assert_eq!(hovered_anchor(&c, at), None);
    let c = ToolContext { isolation: Some(g), ..c };
    assert!(lone_anchor_near(&c, at, c.point_tol(), None));
    assert_eq!(hovered_anchor(&c, at), Some((art, at)));
}

/// A direction handle's end keeps its press over an anchor that the mask of a selected clip group
/// hides, and leaves it to one that shows.
#[test]
fn a_handle_end_yields_only_to_anchors_that_show() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, g, _, _) = doc_with_masked_square();
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let p = paint();
    // The hidden corner of the art, then the corner of the clipping path.
    for (corner, takes) in [(350.0, true), (400.0, false)] {
        let mut path = craft_geom::SubPath::polyline(&[Point::new(300.0, 300.0), Point::new(320.0, 300.0)], false);
        path.anchors[0].h_out = Point::new(corner + 2.0, corner);
        let _ = d.remove(id);
        d.insert(Some(layer), 2, Node::path(id, PathData::single(path), Appearance::default_art())).unwrap();
        let mut s = anchors_of(id, &[(0, 0)]);
        s.add(g);
        let c = cx(&d, &s, &p);
        let found = hit_handle(&c, Point::new(corner + 1.0, corner), c.point_tol());
        assert_eq!(found, takes.then_some((id, 0, 0, true)), "beside ({corner}, {corner})");
    }
}

/// The spine point of a blend is taken only where no mask hides it, or once the blend itself or one
/// of its key objects is selected, which shows the whole spine.
#[test]
fn a_spine_point_a_mask_hides_is_passed_over() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, blend, key) = blend_doc();
    let layer = d.layers[0].id;
    let art = d.remove(blend).unwrap();
    let mask = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(150.0, 250.0, 300.0, 400.0)), Appearance::default_art());
    let g = d.alloc_id();
    d.insert(Some(layer), 1, Node::new(g, NodeKind::Group { children: vec![std::sync::Arc::new(mask), art], clip: true })).unwrap();
    let p = paint();
    let (hidden, shown) = (Point::new(110.0, 310.0), Point::new(210.0, 310.0));
    for (ids, reached) in [(vec![], false), (vec![g], false), (vec![blend], true), (vec![key], true)] {
        let mut s = Selection::default();
        s.set(ids);
        let c = cx(&d, &s, &p);
        let at = |q| hit_spine_point(&c, q, c.point_tol()).map(|(id, ..)| id);
        assert_eq!(at(shown), Some(blend));
        assert_eq!(at(hidden), reached.then_some(blend), "{:?} selected", s.objects);
    }
}

/// A selected blend that is itself a key of another blend shows its own spine, not the outer one: a
/// point of the outer spine that a mask hides is passed over then, and taken with a plain key selected.
#[test]
fn a_selected_inner_blend_leaves_the_outer_spines_hidden_points() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, inner, _) = blend_doc();
    let layer = d.layers[0].id;
    let second = d.remove(inner).unwrap();
    let [mask, first, outer, g] = std::array::from_fn(|_| d.alloc_id());
    let square = |id: NodeId, r: Rect| std::sync::Arc::new(Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art()));
    let keys = vec![square(first, Rect::new(50.0, 300.0, 70.0, 320.0)), second];
    let blend = std::sync::Arc::new(Node::new(outer, NodeKind::Blend { children: keys, spec: Default::default() }));
    let children = vec![square(mask, Rect::new(150.0, 250.0, 300.0, 400.0)), blend];
    d.insert(Some(layer), 1, Node::new(g, NodeKind::Group { children, clip: true })).unwrap();
    let p = paint();
    for (id, reached) in [(first, true), (inner, false)] {
        let mut s = Selection::default();
        s.set([id]);
        let c = cx(&d, &s, &p);
        let found = hit_spine_point(&c, Point::new(60.0, 310.0), c.point_tol()).map(|(id, ..)| id);
        assert_eq!(found, reached.then_some(outer), "{id:?} selected");
    }
}

/// A blend inside another blend's turned key has its spine points where they are stored; the mask
/// drawn turned with the key hides the ones whose drawn place lies outside it.
#[test]
fn a_spine_point_in_a_turned_key_counts_where_its_mask_is_drawn() {
    use vectorcraft_doc::{Appearance, Node};
    for (reach, shown) in [(20.0, true), (40.0, false)] {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let [mask, first, second, blend, group] = std::array::from_fn(|_| d.alloc_id());
        let path = |id: NodeId, r: Rect| std::sync::Arc::new(Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art()));
        let key = |id: NodeId, x: f64| path(id, Rect::new(x - 5.0, 95.0, x + 5.0, 105.0));
        let keys = vec![key(first, 100.0 - reach), key(second, 100.0 + reach)];
        let blend_node = Node::new(blend, NodeKind::Blend { children: keys, spec: Default::default() });
        let children = vec![path(mask, Rect::new(70.0, 90.0, 130.0, 110.0)), std::sync::Arc::new(blend_node)];
        add_turned_blend_key(&mut d, Node::new(group, NodeKind::Group { children, clip: true }));
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let found = hit_spine_point(&c, Point::new(100.0 - reach, 100.0), c.point_tol()).map(|(id, ..)| id);
        assert_eq!(found, shown.then_some(blend), "{reach} pt from the middle");
    }
}

/// A visible edge of an area type frame is taken past a nearer one that the mask cuts off.
#[test]
fn a_press_takes_a_shown_frame_edge_past_a_nearer_hidden_one() {
    let (mut d, source) = doc_with_area_type();
    let mut text = d.node(source).unwrap().clone();
    text.id = d.alloc_id();
    let id = text.id;
    d.remove(source).unwrap();
    // The frame is (300, 300)-(420, 340); the mask ends just short of its right edge.
    add_masked_layer(&mut d, Rect::new(250.0, 250.0, 419.5, 400.0), text);
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    assert_eq!(hit_frame_edge(&c, Point::new(419.0, 302.0), c.pick_tol()), Some((id, vec![(0, 0), (0, 1)])), "the top edge");
}

/// The Selection tool can hold a move by a hidden anchor of a selected clip group's art: it stands
/// still while the art stays, and not once the art has moved, also under another path's anchor.
#[test]
fn a_hidden_anchor_that_holds_a_move_is_found_again() {
    let (mut d, g, _, art) = doc_with_masked_square();
    let (layer, over) = (d.layers[0].id, d.alloc_id());
    let square = craft_geom::shapes::rectangle(Rect::new(330.0, 330.0, 350.0, 350.0));
    d.insert(Some(layer), 2, Node::path(over, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut moved = d.clone();
    let square = craft_geom::shapes::rectangle(Rect::new(360.0, 350.0, 560.0, 550.0));
    *moved.node_mut(art).unwrap() = Node::path(art, square, vectorcraft_doc::Appearance::default_art());
    let p = paint();
    let mut s = Selection::default();
    s.add(g);
    let (shown, after) = (cx(&d, &s, &p), cx(&moved, &s, &p));
    let corner = Point::new(350.0, 350.0);
    assert!(anchor_still_at(&shown, &shown, corner));
    assert!(!anchor_still_at(&shown, &after, corner));
}

/// Objects behind the same mask share its prepared region within a query; the clipping path itself
/// has none around it.
#[test]
fn objects_behind_one_mask_share_it_prepared() {
    let (mut d, g, clip, art) = doc_with_masked_square();
    let other = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(350.0, 350.0, 380.0, 380.0));
    d.insert(Some(g), 2, Node::path(other, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let masks = Masks::new(&c);
    assert!(Arc::ptr_eq(&masks.around(art).unwrap(), &masks.around(other).unwrap()));
    assert!(!masks.show(other)(Point::new(350.0, 350.0)));
    assert!(masks.show(clip)(Point::new(350.0, 350.0)));
}

/// The edge of an area type frame is taken only where a layer's clipping mask shows it, or once the
/// type itself is selected.
#[test]
fn a_frame_edge_a_mask_hides_is_passed_over() {
    let (d, id, _) = doc_with_type_on_a_layer_masks_edge();
    let p = paint();
    let (shown, hidden) = (Point::new(300.0, 320.0), Point::new(420.0, 320.0));
    let mut picked = Selection::default();
    picked.add(id);
    for (s, reached) in [(Selection::default(), false), (picked, true)] {
        let c = cx(&d, &s, &p);
        let at = |q| hit_frame_edge(&c, q, c.pick_tol()).map(|(id, _)| id);
        assert_eq!(at(shown), Some(id));
        assert_eq!(at(hidden), reached.then_some(id));
    }
}

/// A blend of two 20 pt squares centred on (110, 310) and (210, 310), selected.
fn blend_doc() -> (vectorcraft_doc::Document, NodeId, NodeId) {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let key = |id: NodeId, x: f64| {
        let r = craft_geom::shapes::rectangle(Rect::new(x, 300.0, x + 20.0, 320.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
    };
    let (g, k1, k2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let b = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 100.0), key(k2, 200.0)], spec: Default::default() });
    d.insert(Some(l), 1, b).unwrap();
    (d, g, k1)
}

/// Highlight anchors on mouse over (#394): the anchor under the pointer, within the selection
/// tolerance, shows a ring. The ring disappears away from anchors or with the preference off.
#[test]
fn the_anchor_under_the_pointer_is_highlighted() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let mut t = DirectSelectionTool::new(false);
    let on = cx(&d, &s, &p);
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, 102.0, 101.0));
    assert_eq!(hover_mark(&t, &on), Some(Point::new(100.0, 100.0)), "the corner of {id:?}");
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, 150.0, 100.0));
    assert_eq!(hover_mark(&t, &on), None, "mid-segment: no anchor");
    let off = ToolContext { highlight_anchors: false, ..on };
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, 102.0, 101.0));
    assert_eq!(hover_mark(&t, &off), None, "preference off");
}

/// The rectangle of [`doc_with_rect`] made a 2×2 gradient mesh: the document, the mesh, its
/// top-left corner point and a point inside it.
fn doc_with_mesh() -> (vectorcraft_doc::Document, NodeId, Point, Point) {
    let (mut d, id) = doc_with_rect();
    let grid = vectorcraft_doc::live::GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| {
        vectorcraft_color::Color::WHITE
    });
    let corner = grid.points.first().map(|q| q.p).unwrap();
    let inner = grid.points.iter().map(|q| q.p).find(|q| q.x > 101.0 && q.x < 199.0 && q.y > 101.0 && q.y < 199.0).unwrap();
    d.node_mut(id).unwrap().kind = NodeKind::Mesh(grid);
    (d, id, corner, inner)
}

/// Place a gradient mesh on top of the first layer with its top-left point at `at`.
fn add_mesh_at(d: &mut vectorcraft_doc::Document, at: Point) -> NodeId {
    let mesh = d.alloc_id();
    let grid =
        vectorcraft_doc::live::GradientMesh::from_surface(2, 2, &|u, v| at + Vec2::new(80.0 * u, 80.0 * v), &|_, _| vectorcraft_color::Color::WHITE);
    d.insert(Some(d.layers[0].id), usize::MAX, Node::new(mesh, NodeKind::Mesh(grid))).unwrap();
    mesh
}

/// The point Highlight anchors on mouse over marks: the center of the ring around it.
fn hover_mark(t: &DirectSelectionTool, cx: &ToolContext) -> Option<Point> {
    let side = 2.0 * cx.tol(HOVER_RING);
    t.overlays(cx).into_iter().find_map(|o| match o {
        Overlay::Path { path, .. } => {
            let b = path.bounding_box();
            ((b.width() - side).abs() < cx.tol(0.5) && (b.height() - side).abs() < cx.tol(0.5)).then(|| b.center())
        }
        _ => None,
    })
}

/// An arrow-key nudge, an edit outside the tool, leaving the canvas and a double-click each clear
/// the mesh point's hover mark until the pointer moves again.
#[test]
fn the_mesh_point_hover_mark_clears_until_the_next_move() {
    let (d, id, _, inner) = doc_with_mesh();
    let p = paint();
    let mut selected = Selection::default();
    selected.set([id]);
    let on = cx(&d, &selected, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&on, &PointerEvent::new(PointerKind::Down, inner.x, inner.y));
    t.pointer(&on, &PointerEvent::new(PointerKind::Up, inner.x, inner.y));
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), Some(inner), "before the nudge");
    let squares: Vec<bool> = t
        .overlays(&on)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Anchor { p, filled, .. } if p == inner => Some(filled),
            _ => None,
        })
        .collect();
    assert_eq!(squares, [true], "the picked point keeps its filled square under the mark");
    let nudge = t.key(&on, ToolKey::Right, Mods::default());
    assert!(matches!(nudge.as_slice(), [Action::Exec(cmd, _)] if cmd == "object.mesh.movePoints"), "{nudge:?}");
    assert_eq!(hover_mark(&t, &on), None, "after the nudge");

    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), Some(inner), "before history moves");
    Tool::history_moved(&mut t);
    assert_eq!(hover_mark(&t, &on), None, "after history moves");

    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), Some(inner), "before leaving the canvas");
    Tool::hover_ended(&mut t, &on);
    assert_eq!(hover_mark(&t, &on), None, "after leaving the canvas");

    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), Some(inner), "before the double-click");
    t.pointer(&on, &PointerEvent::new(PointerKind::DoubleClick, 300.0, 300.0));
    assert_eq!(hover_mark(&t, &on), None, "after a double-click on empty canvas");
}

#[test]
fn the_mesh_point_hover_mark_clears_on_deselection_until_the_next_move() {
    let (d, id, _, inner) = doc_with_mesh();
    let p = paint();
    let mut selected = Selection::default();
    selected.set([id]);
    let empty = Selection::default();
    let on = cx(&d, &selected, &p);
    let off = cx(&d, &empty, &p);
    let mut t = DirectSelectionTool::new(false);
    let move_at_inner = PointerEvent::new(PointerKind::Move, inner.x, inner.y);

    t.pointer(&on, &move_at_inner);
    assert_eq!(hover_mark(&t, &on), Some(inner));
    assert_eq!(hover_mark(&t, &off), None);
    t.pointer(&off, &move_at_inner);
    assert_eq!(hover_mark(&t, &off), Some(inner));
}

/// Highlight anchors on mouse over marks a gradient mesh's points, interior and boundary alike,
/// whether the mesh is selected or not; not with the preference off or away from the points, and
/// not where the point was before a drag moved it.
#[test]
fn the_mesh_point_under_the_pointer_is_highlighted() {
    let (d, id, corner, inner) = doc_with_mesh();
    let p = paint();
    let mut selected = Selection::default();
    selected.set([id]);
    for (name, s) in [("unselected", Selection::default()), ("selected", selected)] {
        let mut t = DirectSelectionTool::new(false);
        let on = cx(&d, &s, &p);
        for at in [corner, inner] {
            t.pointer(&on, &PointerEvent::new(PointerKind::Move, at.x + 2.0, at.y + 1.0));
            assert_eq!(hover_mark(&t, &on), Some(at), "{name}: the mesh point at {at:?}");
            // A ring around it shows the mark over the square the canvas draws at any anchor
            // size. The ring is wider than the diagonal of the largest square (9 screen points).
            let ring = t.overlays(&on).into_iter().find_map(|o| match o {
                Overlay::Path { path, .. } => Some(path.bounding_box()),
                _ => None,
            });
            let ring = ring.unwrap_or_else(|| panic!("{name}: a ring at {at:?}"));
            assert!(ring.center().distance(at) < 1e-6 && ring.width() > on.tol(9.0) * std::f64::consts::SQRT_2, "{name}: {ring:?}");
        }
        let away = Point::new((corner.x + inner.x) / 2.0, (corner.y + inner.y) / 2.0 + 3.0);
        t.pointer(&on, &PointerEvent::new(PointerKind::Move, away.x, away.y));
        assert_eq!(hover_mark(&t, &on), None, "{name}: inside a patch, away from its points");
        let at_inner = PointerEvent::new(PointerKind::Move, inner.x, inner.y);
        let off = ToolContext { highlight_anchors: false, ..cx(&d, &s, &p) };
        t.pointer(&on, &at_inner);
        assert_eq!(hover_mark(&t, &on), Some(inner), "{name}: before turning the preference off");
        assert_eq!(hover_mark(&t, &off), None, "{name}: turning the preference off hides the ring under a resting pointer");
        t.pointer(&on, &at_inner);
        assert_eq!(hover_mark(&t, &on), Some(inner), "{name}: before moving with the preference off");
        t.pointer(&off, &PointerEvent::new(PointerKind::Move, inner.x + 1.0, inner.y));
        assert_eq!(hover_mark(&t, &on), None, "{name}: turning the preference back on after a move while off leaves no ring");
        // A drag moves the point away from the highlight: the release leaves none behind.
        t.pointer(&on, &at_inner);
        assert_eq!(hover_mark(&t, &on), Some(inner), "{name}: before the drag");
        t.pointer(&on, &PointerEvent::new(PointerKind::Down, inner.x, inner.y));
        let drag = t.pointer(&on, &PointerEvent::new(PointerKind::Drag, inner.x + 20.0, inner.y + 20.0));
        assert!(
            matches!(drag.as_slice(), [Action::Preview(cmd, _)] if cmd == "object.mesh.movePoint" || cmd == "object.mesh.movePoints"),
            "{drag:?}"
        );
        t.pointer(&on, &PointerEvent::new(PointerKind::Up, inner.x + 20.0, inner.y + 20.0));
        assert_eq!(hover_mark(&t, &on), None, "{name}: after the drag");
    }
}

/// A mesh point is not highlighted where a press does not pick it: with Alt or Cmd held,
/// under a ruler guide or under a selected path's direction handle, which take the press first.
#[test]
fn an_unselected_mesh_point_yields_its_hover_mark_to_what_a_press_takes_first() {
    let (d, id, corner, inner) = doc_with_mesh();
    let p = paint();
    let s = Selection::default();
    let on = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let alt = Mods { alt: true, ..Mods::default() };
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y).with_mods(alt));
    assert_eq!(hover_mark(&t, &on), None, "Alt");
    // Cmd (Ctrl elsewhere) lends the press to Selection, which takes the whole mesh: no mark, on
    // an unselected or a selected mesh.
    let cmd = Mods { cmd: true, ..Mods::default() };
    assert!(!t.keeps_cmd_press(&on, inner, cmd), "a Cmd press here is lent");
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y).with_mods(cmd));
    assert_eq!(hover_mark(&t, &on), None, "Cmd, unselected");
    let mut picked = Selection::default();
    picked.set([id]);
    let on_picked = cx(&d, &picked, &p);
    t.pointer(&on_picked, &PointerEvent::new(PointerKind::Move, inner.x, inner.y).with_mods(cmd));
    assert_eq!(hover_mark(&t, &on_picked), None, "Cmd, selected");
    t.pointer(&on_picked, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on_picked), Some(inner), "Cmd let go");
    let mut guided = d.clone();
    guided.add_ruler_guide(&vectorcraft_doc::Guide::new(true, inner.x));
    let on = cx(&guided, &s, &p);
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), None, "under a ruler guide");
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, corner.x, corner.y));
    assert_eq!(hover_mark(&t, &on), Some(corner), "away from the guide");
    // Nor under a selected path's direction handle, which a press drags first.
    let mut handled = d.clone();
    let curve = handled.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(300.0, 150.0), Point::new(400.0, 150.0)], false);
    sp.anchors[0].h_out = inner;
    let layer = handled.layers[0].id;
    let at = handled.layers[0].children().map_or(0, |children| children.len());
    handled.insert(Some(layer), at, Node::path(curve, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([curve]);
    let on = cx(&handled, &s, &p);
    assert!(hit_handle(&on, inner, on.point_tol()).is_some(), "the handle's end is at the mesh point");
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, inner.x, inner.y));
    assert_eq!(hover_mark(&t, &on), None, "under a direction handle");
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, corner.x, corner.y));
    assert_eq!(hover_mark(&t, &on), Some(corner), "away from the handle");
}

/// A path anchor beneath an unselected mesh's outline, which a press takes first, is marked instead
/// of the mesh point; a type on a path bracket takes the mark from a mesh point, selected or not.
#[test]
fn a_path_anchor_or_a_bracket_takes_the_hover_mark_from_a_mesh_point() {
    let (d, id, corner, _) = doc_with_mesh();
    let p = paint();
    let mut t = DirectSelectionTool::new(false);
    let mut overlapped = d.clone();
    let layer = overlapped.layers[0].id;
    let path = overlapped.alloc_id();
    let anchor = corner - Vec2::new(2.0, 1.0);
    let shape = craft_geom::shapes::rectangle(Rect::new(anchor.x - 40.0, anchor.y - 40.0, anchor.x, anchor.y));
    overlapped.insert(Some(layer), 0, Node::path(path, shape, vectorcraft_doc::Appearance::default_art())).unwrap();
    let none = Selection::default();
    let on = cx(&overlapped, &none, &p);
    assert!(matches!(hit_test(&overlapped, corner, on.selection_hit_options()), Some(Hit { leaf, kind: HitKind::Outline, .. }) if leaf == id));
    assert_eq!(hit_anchor(&on, corner, on.point_tol()).map(|(id, .., q)| (id, q)), Some((path, anchor)));
    t.pointer(&on, &PointerEvent::new(PointerKind::Move, corner.x, corner.y));
    assert_eq!(hover_mark(&t, &on), Some(anchor), "the mesh point yields to the path anchor");

    // The end bracket's stem takes the press before a mesh point, with either selection.
    let (mut bracketed, text) = doc_with_path_type();
    let at = Point::new(400.0, 290.0);
    let mesh = add_mesh_at(&mut bracketed, at);
    let moved = PointerEvent::new(PointerKind::Move, at.x, at.y);
    let on = cx(&bracketed, &none, &p);
    t.pointer(&on, &moved);
    assert_eq!(hover_mark(&t, &on), Some(at), "unselected mesh with the bracket hidden");

    let mut s = Selection::default();
    s.set([text]);
    let on = cx(&bracketed, &s, &p);
    t.pointer(&on, &moved);
    assert_eq!(hover_mark(&t, &on), None, "unselected mesh under the bracket");
    t.pointer(&on, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::Bracket(_)));

    s.add(mesh);
    let on = cx(&bracketed, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&on, &moved);
    assert_eq!(hover_mark(&t, &on), None, "selected mesh under the bracket");
}

/// Check the same mesh point with and without the overlapping control.
fn assert_mesh_hover_yields(t: &mut DirectSelectionTool, at: Point, clear: &ToolContext, covered: &ToolContext) {
    let moved = PointerEvent::new(PointerKind::Move, at.x, at.y);
    t.pointer(clear, &moved);
    assert!(hover_mark(t, clear).is_some_and(|mark| mark.distance(at) < 1e-6), "the mesh point shows a ring without the control");
    t.pointer(covered, &moved);
    assert_eq!(hover_mark(t, covered), None, "the control hides the ring");
}

#[test]
fn a_corner_widget_takes_priority_over_a_selected_mesh_point() {
    let (mut d, rect) = doc_with_rect();
    let p = paint();
    let mut s = Selection::default();
    s.set([rect]);
    let at = corners::CornerWidgets::for_tool(&cx(&d, &s, &p), true).unwrap().visible().next().unwrap();
    let mesh = add_mesh_at(&mut d, at);
    s.add(mesh);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let clear = ToolContext { corner_widgets: false, ..cx(&d, &s, &p) };
    assert_mesh_hover_yields(&mut t, at, &clear, &c);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::Corner(_)));
}

#[test]
fn a_focused_blend_spine_handle_takes_priority_over_a_selected_mesh_point() {
    let (mut d, blend, _, _) = blend_doc_with_spread_spine();
    let p = paint();
    let mut s = Selection::default();
    s.set([blend]);
    let anchor = spine_anchor(&cx(&d, &s, &p), (blend, 0)).unwrap();
    let at = anchor.h_out;
    let mesh = add_mesh_at(&mut d, at);
    s.add(mesh);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let moved = PointerEvent::new(PointerKind::Move, at.x, at.y);
    t.pointer(&c, &moved);
    assert!(hover_mark(&t, &c).is_some_and(|mark| mark.distance(at) < 1e-6), "the mesh point shows a ring before focusing the spine");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, anchor.p.x, anchor.p.y));
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, anchor.p.x, anchor.p.y));
    t.pointer(&c, &moved);
    assert_eq!(hover_mark(&t, &c), None, "the focused spine handle hides the ring");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::SpineHandle { id, out: true, .. } if id == blend));
}

#[test]
fn a_blend_spine_point_takes_priority_over_an_unselected_mesh_point() {
    let (mut d, blend) = blend_doc_with_three_spine_points();
    let at = Point::new(160.0, 310.0);
    add_mesh_at(&mut d, at);
    let mut clear = d.clone();
    clear.remove(blend).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_mesh_hover_yields(&mut t, at, &cx(&clear, &s, &p), &c);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::SpinePoint { id, .. } if id == blend));
}

#[test]
fn an_object_center_takes_priority_over_an_unselected_mesh_point() {
    let (mut d, rect) = doc_with_rect();
    d.node_mut(rect).unwrap().edit_attrs(|a| a.show_center = Some(true));
    let at = Point::new(150.0, 150.0);
    add_mesh_at(&mut d, at);
    let (none, p) = (Selection::default(), paint());
    let picked = anchors_of(rect, &[(0, 0)]);
    let c = cx(&d, &picked, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_mesh_hover_yields(&mut t, at, &cx(&d, &none, &p), &c);
    let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({"ids": [rect.0]}))]);
}

/// #13042: with nothing selected, a press on the center point of an unfilled shape that shows it
/// selects the whole shape to move it, while a press elsewhere in its interior draws a marquee.
#[test]
fn a_press_on_an_unselected_unfilled_shapes_center_point_selects_the_whole_shape() {
    let (d, id) = doc_with_live_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert!(matches!(t.state, State::MoveObject { hold, .. } if hold == Point::new(150.0, 150.0)), "{:?}", t.state);

    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 175.0)).is_empty());
    assert!(matches!(t.state, State::Marquee { .. }), "{:?}", t.state);

    for mods in [Mods { alt: true, ..Mods::default() }, Mods { shift: true, ..Mods::default() }] {
        let mut t = DirectSelectionTool::new(false);
        let down = PointerEvent { mods, ..PointerEvent::new(PointerKind::Down, 150.0, 150.0) };
        assert!(t.pointer(&c, &down).is_empty(), "{mods:?}");
        assert!(matches!(t.state, State::Marquee { .. }), "{mods:?} keeps its marquee: {:?}", t.state);
    }

    let mut hidden = d.clone();
    hidden.node_mut(id).unwrap().edit_attrs(|a| a.show_center = Some(false));
    let c = cx(&hidden, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    assert!(matches!(t.state, State::Marquee { .. }), "no center point is shown: {:?}", t.state);
}

#[test]
fn a_type_frame_edge_takes_priority_over_an_unselected_mesh_point() {
    let (mut d, text) = doc_with_area_type();
    let at = Point::new(360.0, 300.0);
    add_mesh_at(&mut d, at);
    let mut clear = d.clone();
    clear.remove(text).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_mesh_hover_yields(&mut t, at, &cx(&clear, &s, &p), &c);
    let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(actions, vec![select_type_path(text, "set")]);
    assert!(matches!(t.state, State::TypeArea { .. }));
}

#[test]
fn a_curved_blend_spine_segment_takes_priority_over_an_unselected_mesh_point() {
    let (mut d, blend, _, _) = blend_doc_with_spread_spine();
    let at = Point::new(160.0, 330.0);
    add_mesh_at(&mut d, at);
    let (none, p) = (Selection::default(), paint());
    let mut s = Selection::default();
    s.set([blend]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_mesh_hover_yields(&mut t, at, &cx(&d, &none, &p), &c);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::SpineSegment { id, .. } if id == blend));
}

#[test]
fn dragging_a_spine_point_moves_it() {
    let (d, g, _) = blend_doc();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 211.0, 310.0)), vec![]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 221.0, 350.0));
    assert_eq!(a[0], Action::Begin("Reshape Spine".into()));
    assert_eq!(a[1], Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": g.0, "anchor": 1, "x": 220.0, "y": 350.0})));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 221.0, 350.0)), vec![Action::Commit]);
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })), "the clicked point shows");
}

/// Shift keeps the handle of a spine point at 45° steps round where the point is in the document the previews run
/// on, also when a command moved the blend after the press.
#[test]
fn a_mirrored_spine_handle_turns_round_the_point_a_command_moved() {
    let (mut d, g) = blend_doc_with_three_spine_points();
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    for a in &mut spec.spine.as_mut().unwrap().subpaths[0].anchors {
        a.translate(Vec2::new(0.0, 50.0));
    }
    let (s, p) = (Selection::default(), paint());
    let moved = ToolContext { interaction_doc: Some(&d), ..cx(&d, &s, &p) };
    let at = Point::new(200.0, 365.0);
    let ev = PointerEvent::new(PointerKind::Drag, at.x, at.y).with_mods(Mods { shift: true, ..Mods::default() });
    let out = drag_spine_handle(&moved, &ev, (g, 1, true, Point::new(160.0, 310.0)), at, Some(Pairing::Mirror));
    let [Action::Preview(_, params)] = &out[..] else { panic!("{out:?}") };
    assert!((params["y"].as_f64().unwrap() - 360.0).abs() < 1e-6, "level with the moved point: {params}");
}

/// A Shift-press or a Shift marquee adds to the selection when it selects something that is not selected. Taking
/// objects, anchors, segments or guides away adds nothing.
#[test]
fn shift_actions_that_only_take_away_select_no_more() {
    let (mut d, a) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut copy = d.node(a).cloned().unwrap();
    copy.id = d.alloc_id();
    let b = copy.id;
    d.insert(Some(layer), 0, copy).unwrap();
    let guide = d.add_ruler_guide(&vectorcraft_doc::Guide { layer: Some(layer), ..vectorcraft_doc::Guide::new(true, 5.0) });
    let p = paint();
    let none = Selection::default();
    let mut whole = Selection::default();
    whole.set([a]);
    let mut both = Selection::default();
    both.set([a, b]);
    let mut part = whole.clone();
    part.anchors.insert(a, BTreeSet::from([(0, 0), (0, 1)]));
    let mut segment = part.clone();
    segment.segments.insert(a, BTreeSet::from([(0, 0)]));
    let guided = Selection { guides: vec![guide], ..Default::default() };
    let anchors = |refs: Value, mode: &str| Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": a.0, "anchors": refs}], "mode": mode}));
    let object = || Action::Exec("select.toggle".into(), json!({"id": a.0}));
    let anchor = |ai: usize| Action::Exec("select.anchors".into(), json!({"id": a.0, "anchors": [[0, ai]], "mode": "toggle"}));
    let edge = |seg: usize| Action::Exec("select.segments".into(), json!({"id": a.0, "segments": [[0, seg]], "mode": "toggle"}));
    let ruler = || Action::Exec("guide.select".into(), json!({"indexes": [0], "toggle": true}));
    let added = |ids: &[NodeId]| Action::Exec("select.add".into(), json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    for (what, selection, action, more) in [
        ("an object", &none, object(), true),
        ("a selected object", &whole, object(), false),
        ("an added object", &whole, added(&[a, b]), true),
        ("an added object that is selected", &whole, added(&[a]), false),
        ("a partly selected object", &part, object(), false),
        ("anchors of a path", &none, anchors(json!([[0, 0]]), "toggle"), true),
        ("anchors of a whole path", &whole, anchors(json!([[0, 0], [0, 1]]), "toggle"), false),
        ("selected anchors", &part, anchors(json!([[0, 0]]), "toggle"), false),
        ("a selected anchor and another", &part, anchors(json!([[0, 1], [0, 2]]), "toggle"), true),
        ("the ends of a selected segment", &segment, anchors(json!([[0, 0]]), "toggle"), true),
        ("anchors taken away", &segment, anchors(json!([[0, 0]]), "subtract"), false),
        ("one anchor", &part, anchor(2), true),
        ("one selected anchor", &part, anchor(0), false),
        ("one anchor of the only path, selected whole", &whole, anchor(0), false),
        ("one anchor of a whole path beside another, which leaves just that anchor", &both, anchor(0), true),
        ("a segment", &segment, edge(2), true),
        ("a selected segment", &segment, edge(0), false),
        ("a segment of a whole path, which leaves just that segment", &whole, edge(0), true),
        ("a guide", &none, ruler(), true),
        ("a selected guide", &guided, ruler(), false),
        ("nothing", &none, Action::Commit, false),
    ] {
        assert_eq!(selects_more(&cx(&d, selection, &p), &[action]), more, "{what}");
    }
    // An object inside a selected one joins the selection itself in mode add. In mode toggle one inside a group leaves
    // it, and a key of a blend, which stays whole, joins it.
    let (mut d, blend, key) = blend_doc();
    let (group, member) = (d.alloc_id(), d.alloc_id());
    let mut path = d.node(key).cloned().unwrap();
    path.id = member;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, vectorcraft_doc::Node::group(group, vec![std::sync::Arc::new(path)])).unwrap();
    for (around, inside, mode, more) in
        [(group, member, "add", true), (group, member, "toggle", false), (blend, key, "add", true), (blend, key, "toggle", true)]
    {
        let mut s = Selection::default();
        s.set([around]);
        let action = Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": inside.0, "anchors": [[0, 0]]}], "mode": mode}));
        assert_eq!(selects_more(&cx(&d, &s, &p), &[action]), more, "{inside:?} in {around:?}, {mode}");
    }
}

/// #5285: Shift-click picks several points of a blend's spine, as of a path; dragging one of them
/// moves them all (`with`), and Shift-click on a picked point takes it away again.
#[test]
fn shift_click_picks_several_spine_points_which_drag_together() {
    let (mut d, g, _) = blend_doc();
    let sp = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(160.0, 310.0), Point::new(210.0, 310.0)], false);
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![0, 2]);
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let filled = |t: &DirectSelectionTool| t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Anchor { filled: true, .. })).count();
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 210.0, 310.0).with_mods(shift));
    assert_eq!(filled(&t), 2, "both picked points show");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 210.0, 330.0));
    assert_eq!(
        a.last(),
        Some(&Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": g.0, "anchor": 2, "x": 210.0, "y": 330.0, "with": [1]})))
    );
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 210.0, 330.0)), vec![Action::Commit]);
    // A plain press on a picked point keeps both.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 300.0));
    assert!(matches!(a.last(), Some(Action::Preview(_, v)) if v["anchor"] == 1 && v["with"] == json!([2])), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 300.0));
    // Shift-click takes one away; a plain click on another point picks it alone.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 210.0, 310.0).with_mods(shift));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 210.0, 310.0).with_mods(shift));
    assert_eq!(filled(&t), 1);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 310.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 110.0, 330.0));
    assert!(matches!(a.last(), Some(Action::Preview(_, v)) if v["anchor"] == 0 && v.get("with").is_none()), "{a:?}");
}

/// [`blend_doc`] with a spine through (110, 310), (160, 310) and (210, 310).
fn blend_doc_with_three_spine_points() -> (vectorcraft_doc::Document, NodeId) {
    let (mut d, g, _) = blend_doc();
    let sp = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(160.0, 310.0), Point::new(210.0, 310.0)], false);
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![0, 2]);
    (d, g)
}

/// A marquee drawn with Direct Selection from `from` to `to`, released.
fn spine_marquee(t: &mut DirectSelectionTool, cx: &ToolContext, from: (f64, f64), to: (f64, f64), mods: Mods) -> Vec<Action> {
    assert_eq!(t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1).with_mods(mods)), vec![]);
    t.pointer(cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(mods));
    assert!(t.overlays(cx).iter().any(|o| matches!(o, Overlay::Marquee(_))), "a marquee");
    t.pointer(cx, &PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(mods))
}

/// Dragging another object's fill moves the picked spine points of the only selected blend.
#[test]
fn a_shared_points_fill_drag_moves_the_picked_spine_points() {
    let (d, blend) = blend_doc_with_three_spine_points();
    let (mut selection, paint) = (Selection::default(), paint());
    selection.set([blend]);
    let c = cx(&d, &selection, &paint);
    let mut t = DirectSelectionTool::shared_points();
    spine_marquee(&mut t, &c, (230.0, 330.0), (160.0, 290.0), Mods::default());
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 165.0));
    assert_eq!(
        out,
        vec![
            Action::Begin("Reshape Spine".into()),
            Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": blend.0, "anchor": 2, "x": 230.0, "y": 325.0, "with": [1]})),
        ]
    );
}

/// A Direct Selection marquee picks the points of a selected blend's spine inside it, which then
/// drag together, and keeps the blend selected; a marquee around none of them drops the picks.
#[test]
fn marquee_picks_selected_blend_spine_points_which_drag_together() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let filled = |t: &DirectSelectionTool| t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Anchor { filled: true, .. })).count();
    let mut t = DirectSelectionTool::new(false);
    // Around (160, 310) and (210, 310), the second on the rect's edge.
    let a = spine_marquee(&mut t, &cx, (230.0, 330.0), (160.0, 290.0), Mods::default());
    assert!(
        matches!(a.first(), Some(Action::Exec(c, v)) if c == "select.anchorsMany" && v["mode"] == "set" && v["items"].as_array().is_some_and(|i| i.iter().any(|i| i["id"] == g.0))),
        "the blend stays selected: {a:?}"
    );
    assert_eq!(filled(&t), 2, "both picked points show");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 210.0, 310.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 210.0, 330.0));
    assert_eq!(
        a.last(),
        Some(&Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": g.0, "anchor": 2, "x": 210.0, "y": 330.0, "with": [1]})))
    );
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 210.0, 330.0)), vec![Action::Commit]);
    // A marquee around none of the points drops them.
    spine_marquee(&mut t, &cx, (300.0, 330.0), (240.0, 290.0), Mods::default());
    assert_eq!((t.spine, filled(&t)), (None, 0));
}

#[test]
fn an_empty_shared_point_edit_keeps_picked_spine_points() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::shared_points();
    spine_marquee(&mut t, &cx, (230.0, 330.0), (150.0, 290.0), Mods::default());
    let before = (t.spine, t.spine_more.clone());
    assert_eq!(before.1.len(), 1);
    for mods in [Mods { alt: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() }] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            assert!(t.pointer(&cx, &PointerEvent::new(kind, 300.0, 330.0).with_mods(mods)).is_empty());
        }
        assert_eq!((t.spine, &t.spine_more), (before.0, &before.1));
        assert!(t.spine_numbers.as_ref().is_some_and(|numbers| numbers.hold(&SpineNumbers::of(&d, g).unwrap())));
    }
}

/// With Shift, a Direct Selection marquee toggles the spine points inside it: a picked one leaves,
/// another joins, and those outside it keep their state; the blend is not toggled away.
#[test]
fn shift_marquee_toggles_selected_blend_spine_points() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
    let a = spine_marquee(&mut t, &cx, (230.0, 330.0), (150.0, 290.0), shift);
    assert!(
        matches!(a.first(), Some(Action::Exec(c, v)) if c == "select.anchorsMany" && v["items"].as_array().is_some_and(|i| !i.iter().any(|i| i["id"] == g.0))),
        "the blend is not toggled: {a:?}"
    );
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 2)), vec![]));
    spine_marquee(&mut t, &cx, (130.0, 330.0), (90.0, 290.0), shift);
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 2)), vec![0]));
    // A Shift-marquee around none of them keeps them, and keeps the blend selected when it
    // touches the blend's art.
    spine_marquee(&mut t, &cx, (300.0, 330.0), (240.0, 290.0), shift);
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 2)), vec![0]));
    let a = spine_marquee(&mut t, &cx, (230.0, 330.0), (205.0, 315.0), shift);
    assert!(
        matches!(a.first(), Some(Action::Exec(c, v)) if c == "select.anchorsMany" && v["items"].as_array().is_some_and(|i| !i.iter().any(|i| i["id"] == g.0))),
        "the blend is not toggled: {a:?}"
    );
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 2)), vec![0]));
}

/// A Direct Selection marquee does not pick the spine points of a blend that is not selected, or
/// of a selected blend that is locked or hidden.
#[test]
fn marquee_skips_unselected_locked_and_hidden_blend_spines() {
    let (d, g) = blend_doc_with_three_spine_points();
    let p = paint();
    let mut s = Selection::default();
    let none = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    spine_marquee(&mut t, &none, (230.0, 330.0), (150.0, 290.0), Mods::default());
    assert_eq!(t.spine, None, "not selected");
    s.set([g]);
    for lock in [true, false] {
        let mut d = d.clone();
        let Some(n) = d.node_mut(g) else { panic!("blend") };
        if lock {
            n.locked = true;
        } else {
            n.visible = false;
        }
        let c = cx(&d, &s, &p);
        let mut t = DirectSelectionTool::new(false);
        spine_marquee(&mut t, &c, (230.0, 330.0), (150.0, 290.0), Mods::default());
        assert_eq!(t.spine, None, "locked: {lock}");
    }
    // The same marquee on the selected blend picks them.
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    spine_marquee(&mut t, &c, (230.0, 330.0), (150.0, 290.0), Mods::default());
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 2)), vec![1]));
}

/// Escape during a Direct Selection marquee cancels it and keeps the spine points picked before.
#[test]
fn escape_cancels_a_marquee_and_keeps_the_picked_spine_points() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 330.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 90.0, 290.0));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 90.0, 290.0)), vec![]);
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 1)), vec![]));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. })), "the picked point shows");
}

/// An arrow key moves the picked points of the selected blend's spine by Keyboard Increment, ten
/// times as far with Shift.
#[test]
fn the_arrow_keys_nudge_the_picked_spine_points() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let c = ToolContext { keyboard_increment: 2.0, ..cx(&d, &s, &p) };
    let shift = Mods { shift: true, ..Mods::default() };
    let moved = |params: Value| vec![Action::Exec("object.blend.spine.moveAnchor".into(), params)];
    let mut t = DirectSelectionTool::new(false);
    assert!(!t.claims_key(&c, ToolKey::Right), "no point is picked");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    assert!(!t.claims_key(&c, ToolKey::Right), "the press is still held");
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
    assert!(t.claims_key(&c, ToolKey::Right) && !t.claims_key(&c, ToolKey::Delete));
    let alt = Mods { alt: true, ..Mods::default() };
    assert!(!t.claims_key_with(&c, ToolKey::Right, alt), "Alt nudges a copy of the selection");
    assert_eq!(t.key(&c, ToolKey::Right, alt), vec![]);
    assert_eq!(t.key(&c, ToolKey::Right, Mods::default()), moved(json!({"id": g.0, "anchor": 1, "x": 162.0, "y": 310.0})));
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 210.0, 310.0).with_mods(shift));
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 210.0, 310.0).with_mods(shift));
    assert_eq!(t.key(&c, ToolKey::Up, shift), moved(json!({"id": g.0, "anchor": 2, "x": 210.0, "y": 290.0, "with": [1]})));
}

/// A command that adds a spine point renumbers the others. The points picked before are let go, so an arrow key
/// moves none of them, also after another command brings the number of points back.
#[test]
fn spine_points_picked_before_another_edit_added_one_are_let_go() {
    let (before, g) = blend_doc_with_three_spine_points();
    let mut after = before.clone();
    let Some(NodeKind::Blend { spec, .. }) = after.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    let spine = spec.spine.as_mut().unwrap();
    spine.subpaths[0].anchors.insert(1, craft_geom::Anchor::corner(Point::new(130.0, 310.0)));
    spec.key_anchors = vec![0, 3];
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let (c, edited) = (cx(&before, &s, &p), cx(&after, &s, &p));
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
    let marked = |t: &DirectSelectionTool, c: &ToolContext| t.overlays(c).iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. }));
    assert_eq!(t.after_command(&c), vec![]);
    assert!(marked(&t, &c) && t.claims_key(&c, ToolKey::Right), "a command that left the spine alone");
    assert!(!marked(&t, &edited) && !t.claims_key(&edited, ToolKey::Right));
    assert_eq!(t.key(&edited, ToolKey::Right, Mods::default()), vec![]);
    assert_eq!(t.after_command(&edited), vec![]);
    assert!(!marked(&t, &c) && !t.claims_key(&c, ToolKey::Right), "as many points as before, and not the same ones");

    // The command runs while a Shift marquee is drawn, or while a spine point is pressed and not dragged yet.
    let shift = Mods { shift: true, ..Mods::default() };
    for (at, mods, to) in [((300.0, 400.0), shift, (300.0, 400.0)), ((160.0, 310.0), Mods::default(), (180.0, 330.0))] {
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 310.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods));
        assert_eq!((t.after_command(&c), t.spine), (vec![], Some((g, 1))), "pressed at {at:?}");
        assert_eq!((t.after_command(&edited), t.spine), (vec![], None), "pressed at {at:?}");
        for kind in [PointerKind::Drag, PointerKind::Up] {
            assert_eq!(t.pointer(&edited, &PointerEvent::new(kind, to.0, to.1).with_mods(mods)), vec![], "pressed at {at:?}");
        }
        assert!(!marked(&t, &c) && !t.claims_key(&c, ToolKey::Right), "pressed at {at:?}");
    }
}

/// A panel preview that renumbers a spine hides its pick. Renumbering in the document under the preview clears it.
#[test]
fn a_pressed_spine_point_stays_picked_through_a_preview_that_adds_one() {
    let (before, g) = blend_doc_with_three_spine_points();
    let mut after = before.clone();
    let Some(NodeKind::Blend { spec, .. }) = after.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    spec.spine.as_mut().unwrap().subpaths[0].anchors.insert(1, craft_geom::Anchor::corner(Point::new(130.0, 310.0)));
    spec.key_anchors = vec![0, 3];
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let c = cx(&before, &s, &p);
    let marked = |t: &DirectSelectionTool, c: &ToolContext| t.overlays(c).iter().any(|o| matches!(o, Overlay::Anchor { filled: true, .. }));
    for (under, picked) in [(&before, Some((g, 1))), (&after, None)] {
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
        let previewed = ToolContext { interaction_doc: Some(under), ..cx(&after, &s, &p) };
        assert!(!marked(&t, &previewed), "the preview hides the pick while pressed");
        assert_eq!(t.pointer(&previewed, &PointerEvent::new(PointerKind::Up, 160.0, 310.0)), vec![]);
        assert_eq!(t.spine, picked);
        assert_eq!(marked(&t, &c), picked.is_some(), "the pick shows again if the press kept it");
    }
}

/// A drag of a curved spine segment builds the spine again only once the document under its preview has changed.
#[test]
fn a_spine_segment_drag_does_not_build_the_spine_for_each_move() {
    let (d, g, _, _) = blend_doc_with_spread_spine();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 330.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, 340.0));
    assert!(matches!(t.state, State::SpineSegment { began: true, .. }), "{:?}", t.state);
    let mut built = |revision, y| {
        let c = ToolContext { interaction_doc: Some(&d), interaction_base: Some((&s, revision)), ..cx(&d, &s, &p) };
        let before = vectorcraft_doc::blend::spines_built();
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, y));
        vectorcraft_doc::blend::spines_built() - before
    };
    assert!(built(1, 345.0) > 0, "the numbers are checked in the changed document");
    assert_eq!(built(1, 350.0), 0);
}

/// The points picked on a mesh stay picked when a drag that copies it makes no copy, and are let go once the copy
/// is selected.
#[test]
fn mesh_points_stay_picked_when_a_copy_fails() {
    let (mut d, id, _, inner) = doc_with_mesh();
    let other = add_mesh_at(&mut d, Point::new(600.0, 600.0));
    let copy = add_mesh_at(&mut d, Point::new(800.0, 600.0));
    let p = paint();
    let mut selected = Selection::default();
    selected.set([id, other]);
    let mut copied = Selection::default();
    copied.set([copy]);
    let alt = Mods { alt: true, ..Mods::default() };
    for (after, keeps) in [(&selected, true), (&copied, false)] {
        let c = cx(&d, &selected, &p);
        let mut t = DirectSelectionTool::new(false);
        for (kind, at) in [(PointerKind::Down, 80.0), (PointerKind::Drag, 220.0), (PointerKind::Up, 220.0)] {
            t.pointer(&c, &PointerEvent::new(kind, at, at));
        }
        let picked = t.mesh.selection().clone();
        assert!(!picked.is_empty());
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, inner.x, inner.y).with_mods(alt));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, inner.x + 30.0, inner.y).with_mods(alt));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, inner.x + 30.0, inner.y).with_mods(alt));
        assert_eq!(out, vec![Action::Commit, Action::Notify(MESHES_COPIED.into())]);
        t.notify(&cx(&d, after, &p), MESHES_COPIED);
        assert_eq!(*t.mesh.selection() == picked, keeps);
        assert_eq!(t.mesh.selection().is_empty(), !keeps);
    }
}

/// A press on a mesh point picked with another object holds the point after an edit that the press entered, and
/// the pointer when that edit moved the point.
#[test]
fn a_press_on_a_picked_mesh_point_holds_it_through_the_edit_it_enters() {
    let (mut d, id, _, inner) = doc_with_mesh();
    let other = add_mesh_at(&mut d, Point::new(600.0, 600.0));
    let p = paint();
    let mut selected = Selection::default();
    selected.set([id, other]);
    let shown = cx(&d, &selected, &p);
    let mut moved = d.clone();
    let NodeKind::Mesh(grid) = &mut moved.node_mut(id).unwrap().kind else { panic!("a mesh") };
    grid.points.iter_mut().for_each(|q| q.p.x += 20.0);
    let at = inner + Vec2::new(1.0, 0.0);
    for (now, held) in [(&d, inner), (&moved, at)] {
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&shown, &PointerEvent::new(PointerKind::Down, 80.0, 80.0));
        t.pointer(&shown, &PointerEvent::new(PointerKind::Drag, 220.0, 220.0));
        t.pointer(&shown, &PointerEvent::new(PointerKind::Up, 220.0, 220.0));
        t.press_shown(&shown, &cx(now, &selected, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let State::MoveObject { grab, hold, .. } = t.state else { panic!("a press on a picked mesh point: {:?}", t.state) };
        assert_eq!((grab, hold), (Some(held), held));
    }
}

/// Picked spine points leave the arrow keys to the selection when more than their blend is selected,
/// and when the blend is not selected, is locked or lies outside the isolated object.
#[test]
fn the_arrow_keys_move_the_selection_when_the_spine_points_are_not_alone() {
    let (mut d, g, _) = blend_doc();
    let Some(rect) = d.layers[0].children().into_iter().flatten().map(|n| n.id).find(|id| *id != g) else { panic!("rectangle") };
    let p = paint();
    let mut alone = Selection::default();
    alone.set([g]);
    let mut t = DirectSelectionTool::new(false);
    {
        let c = cx(&d, &alone, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 210.0, 310.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 210.0, 310.0));
        assert!(t.claims_key(&c, ToolKey::Left));
        let isolated = ToolContext { isolation: Some(rect), ..cx(&d, &alone, &p) };
        assert!(!t.claims_key(&isolated, ToolKey::Left), "outside the isolated object");
    }
    let mut both = Selection::default();
    both.set([g, rect]);
    let mut other = Selection::default();
    other.set([rect]);
    let mut anchors = both.clone();
    anchors.anchors.insert(rect, BTreeSet::from([(0, 0)]));
    let mut guide = alone.clone();
    guide.guides.push(rect);
    for (what, s) in [("another object too", &both), ("another object", &other), ("an anchor too", &anchors), ("a ruler guide too", &guide)] {
        let c = cx(&d, s, &p);
        assert!(!t.claims_key(&c, ToolKey::Left), "{what}");
        assert_eq!(t.key(&c, ToolKey::Left, Mods::default()), vec![], "{what}");
    }
    d.node_mut(g).unwrap().locked = true;
    assert!(!t.claims_key(&cx(&d, &alone, &p), ToolKey::Left), "locked");
}

/// #1111: the Anchor Point tool bends a selected blend's straight spine; Direct Selection
/// reshapes a curved spine segment and does not bend a straight one, as with a path's.
#[test]
fn spine_segments_bend_with_the_anchor_point_tool_and_direct_selection() {
    let (mut d, g, _) = blend_doc();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let drag = |t: &mut dyn crate::Tool, cx: &ToolContext| {
        t.pointer(cx, &PointerEvent::new(PointerKind::Down, 160.0, 311.0));
        let a = t.pointer(cx, &PointerEvent::new(PointerKind::Drag, 160.0, 351.0));
        t.pointer(cx, &PointerEvent::new(PointerKind::Up, 160.0, 351.0));
        a
    };
    let straight = cx(&d, &s, &p);
    let a = drag(crate::create("anchorPoint").as_mut(), &straight);
    assert!(
        matches!(a.last(), Some(Action::Preview(c, v)) if c == "object.blend.spine.reshapeSegment" && v["id"] == g.0 && v["segment"] == 0 && v["dy"] == 40.0),
        "{a:?}"
    );
    let a = drag(&mut DirectSelectionTool::new(false), &straight);
    assert!(!a.iter().any(|x| matches!(x, Action::Preview(c, _) if c == "object.blend.spine.reshapeSegment")), "straight: {a:?}");
    // The spine bent upward: Direct Selection takes it from where it passes.
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(210.0, 310.0)], false);
    sp.bend_segment(0, 0.5, craft_geom::Vec2::new(0.0, 20.0));
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![0, 1]);
    let mut t = DirectSelectionTool::new(false);
    let curved = cx(&d, &s, &p);
    t.pointer(&curved, &PointerEvent::new(PointerKind::Down, 160.0, 330.0));
    let a = t.pointer(&curved, &PointerEvent::new(PointerKind::Drag, 160.0, 345.0));
    assert_eq!(a[0], Action::Begin("Reshape Spine".into()));
    assert!(
        matches!(&a[1], Action::Preview(c, v) if c == "object.blend.spine.reshapeSegment" && v["segment"] == 0 && v["dx"] == 0.0 && v["dy"] == 15.0),
        "{a:?}"
    );
    assert_eq!(t.pointer(&curved, &PointerEvent::new(PointerKind::Up, 160.0, 345.0)), vec![Action::Commit]);
}

/// Direct Selection moves a straight segment of a selected blend's spine by its two points, in one
/// undo step, and they stay picked.
#[test]
fn a_drag_of_a_straight_spine_segment_moves_its_two_points() {
    let (d, g) = blend_doc_with_three_spine_points();
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 135.0, 311.0)), vec![]);
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 145.0, 331.0));
    assert_eq!(
        a,
        vec![
            Action::Begin("Reshape Spine".into()),
            Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": g.0, "anchor": 0, "x": 120.0, "y": 330.0, "with": [1]})),
        ]
    );
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 145.0, 331.0)), vec![Action::Commit]);
    assert_eq!((t.spine, t.spine_more.clone()), (Some((g, 0)), vec![1]));
}

/// A drag of a straight spine segment between two picked points moves every picked point; a drag of
/// one with an end that is not picked moves that segment's points alone.
#[test]
fn a_drag_of_a_straight_spine_segment_between_picked_points_moves_them_all() {
    let (mut d, g) = blend_doc_with_three_spine_points();
    let sp = craft_geom::SubPath::polyline(&[110.0, 140.0, 170.0, 210.0].map(|x| Point::new(x, 310.0)), false);
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![0, 3]);
    let mut s = Selection::default();
    s.set([g]);
    let p = paint();
    let c = cx(&d, &s, &p);
    for (at, anchor, x, with) in [(155.0, 1, 140.0, vec![2, 3]), (126.0, 0, 110.0, vec![1])] {
        let mut t = DirectSelectionTool::new(false);
        (t.spine, t.spine_more) = (Some((g, 3)), vec![1, 2]);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at, 310.0));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at, 330.0));
        assert_eq!(
            a.last(),
            Some(&Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": g.0, "anchor": anchor, "x": x, "y": 330.0, "with": with})))
        );
    }
}

/// Shift and Alt keep their object presses. A plain press on blend art moves the blend if every
/// spine point would move. A partial spine move takes priority over the key.
#[test]
fn a_press_on_a_straight_spine_segment_gives_way_to_modifiers_and_a_whole_blend_move() {
    let (d, g) = blend_doc_with_three_spine_points();
    let (mut straight, whole, _) = blend_doc();
    if let Some(NodeKind::Blend { spec, .. }) = straight.node_mut(whole).map(|n| &mut n.kind) {
        spec.spacing = vectorcraft_doc::live::BlendSpacing::Steps(1);
    }
    let p = paint();
    let mut s = Selection::default();
    s.set([g]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 115.0, 310.0)), vec![]);
    assert!(matches!(t.state, State::SpinePoint { id, anchor: 0, .. } if id == g), "the key: {:?}", t.state);
    for (mods, actions) in [
        (Mods { shift: true, ..Mods::default() }, vec![Action::Exec("select.toggle".into(), json!({"id": g.0}))]),
        (Mods { alt: true, ..Mods::default() }, vec![]),
    ] {
        let mut t = DirectSelectionTool::new(false);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 135.0, 310.0).with_mods(mods)), actions, "{mods:?}");
        assert!(matches!(t.state, State::MoveObject { began: false, .. }), "{mods:?}: {:?}", t.state);
    }
    s.set([whole]);
    let c = ToolContext { painted_live_art_only: true, ..cx(&straight, &s, &p) };
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 115.0, 310.0)), vec![]);
    assert!(matches!(t.state, State::MoveObject { .. }), "the key: {:?}", t.state);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    assert!(matches!(t.state, State::MoveObject { .. }), "the step: {:?}", t.state);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 135.0, 310.0));
    assert!(matches!(t.state, State::SpinePoint { anchor: 0, .. }), "the gap: {:?}", t.state);
    assert_eq!(t.spine_more, vec![1]);
}

/// A straight segment of a selected blend's spine takes the press, and the cursor, before a curve
/// and before the point of an unselected mesh that lie under it.
#[test]
fn a_straight_blend_spine_segment_takes_priority_over_the_art_under_it() {
    let (mut d, g) = blend_doc_with_three_spine_points();
    let at = Point::new(135.0, 310.0);
    let (none, p, m) = (Selection::default(), paint(), Mods::default());
    let mut s = Selection::default();
    s.set([g]);
    let mut under_mesh = d.clone();
    add_mesh_at(&mut under_mesh, at);
    let c = cx(&under_mesh, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_mesh_hover_yields(&mut t, at, &cx(&under_mesh, &none, &p), &c);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(matches!(t.state, State::SpinePoint { anchor: 0, .. }), "{:?}", t.state);

    let mut sp = craft_geom::SubPath::polyline(&[at + Vec2::new(-50.0, 0.0), at + Vec2::new(50.0, 0.0)], false);
    sp.anchors[0].h_out = at + Vec2::new(-30.0, -20.0);
    sp.anchors[1].h_in = at + Vec2::new(30.0, 20.0);
    let curve = d.alloc_id();
    d.insert(Some(d.layers[0].id), usize::MAX, Node::path(curve, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let t = DirectSelectionTool::new(false);
    assert_eq!(t.cursor(&cx(&d, &none, &p), at, m), Cursor::ReshapeSegment, "the curve alone");
    assert_eq!(t.cursor(&cx(&d, &s, &p), at, m), Cursor::ArrowHollow, "the spine over it");
}

/// [`selected_spines`] written as a filter of every spine, for comparing results.
fn every_spine_then_selected(cx: &ToolContext) -> Vec<(NodeId, PathData)> {
    spines(cx).into_iter().filter(|(id, _)| cx.selection.contains(*id)).collect()
}

/// [`hit_spine_segment`] written over [`every_spine_then_selected`], for comparing results.
fn hit_spine_segment_of_every_spine(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, f64, bool)> {
    every_spine_then_selected(cx).into_iter().find_map(|(id, path)| {
        let (si, seg, t, _, dist) = path.nearest(p)?;
        (dist <= tol).then(|| (id, seg, t, path.subpaths.get(si).is_some_and(|sp| sp.segment_is_line(seg))))
    })
}

/// [`blend_doc`] with a stored spine the keys are spread along (not pinned to anchors), whose
/// layout builds a [`vectorcraft_doc::blend::Spine`], and the id of the plain rectangle beside it.
fn blend_doc_with_spread_spine() -> (vectorcraft_doc::Document, NodeId, NodeId, NodeId) {
    let (mut d, g, k1) = blend_doc();
    let Some(rect) = d.layers[0].children().into_iter().flatten().map(|n| n.id).find(|id| *id != g) else { panic!("rectangle") };
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(210.0, 310.0)], false);
    sp.bend_segment(0, 0.5, craft_geom::Vec2::new(0.0, 20.0));
    let Some(NodeKind::Blend { spec, .. }) = d.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![]);
    (d, g, k1, rect)
}

/// With no blend among the selected objects, the selected-spine check builds no blend spine; with
/// the blend selected it still finds the spine.
#[test]
fn the_selected_spine_check_builds_no_spine_without_a_selected_blend() {
    let (d, g, _, rect) = blend_doc_with_spread_spine();
    let p = paint();
    let mut s = Selection::default();
    s.set([rect]);
    let c = cx(&d, &s, &p);
    let before = vectorcraft_doc::blend::spines_built();
    assert_eq!(hit_spine_segment(&c, Point::new(160.0, 330.0), 4.0), None);
    assert!(selected_spines(&c).is_empty());
    assert_eq!(vectorcraft_doc::blend::spines_built() - before, 0, "no spine built");
    s.set([rect, g]);
    let c = cx(&d, &s, &p);
    assert!(hit_spine_segment(&c, Point::new(160.0, 330.0), 4.0).is_some_and(|h| h.0 == g));
}

/// The selected-spine check gives what a filter of every spine gives, for selections with and
/// without the blend, its key, a stale id, and the blend locked, hidden or without a spine.
#[test]
fn the_selected_spine_check_matches_a_filter_of_every_spine() {
    let (d, g, k1, rect) = blend_doc_with_spread_spine();
    let p = paint();
    let mut docs = vec![d.clone()];
    for change in 0..3 {
        let mut d = d.clone();
        if let Some(n) = d.node_mut(g) {
            match change {
                0 => n.locked = true,
                1 => n.visible = false,
                _ => {
                    if let NodeKind::Blend { spec, .. } = &mut n.kind {
                        spec.no_spine = true;
                    }
                }
            }
        }
        docs.push(d);
    }
    let selections: [&[NodeId]; 7] = [&[], &[rect], &[g], &[rect, g], &[g, rect], &[k1], &[NodeId(9_999)]];
    for (di, d) in docs.iter().enumerate() {
        for ids in selections {
            let mut s = Selection::default();
            s.set(ids.iter().copied());
            let c = cx(d, &s, &p);
            assert_eq!(selected_spines(&c), every_spine_then_selected(&c), "doc {di}, {ids:?}");
            for x in (90..=230).step_by(5) {
                for y in (295..=340).step_by(5) {
                    let at = Point::new(f64::from(x), f64::from(y));
                    assert_eq!(hit_spine_segment(&c, at, 4.0), hit_spine_segment_of_every_spine(&c, at, 4.0), "doc {di}, {ids:?}, {at:?}");
                }
            }
        }
    }
}

/// Times the selected-spine check on 20,000 paths and 200 blends with curved spines, against the
/// same check written as a filter of every spine, in one process: 500 points, the median of 7
/// runs. Case A selects one plain path, case B one blend.
#[test]
#[ignore = "manual large-document timing"]
fn selected_spine_check_timing() {
    let mut d = vectorcraft_doc::Document::new(4000.0, 4000.0);
    let l = d.layers[0].id;
    for i in 0..20_000_u32 {
        let (x, y) = (f64::from(i % 200) * 20.0, f64::from(i / 200) * 20.0);
        let id = d.alloc_id();
        let r = craft_geom::shapes::rectangle(Rect::new(x, y, x + 10.0, y + 10.0));
        d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    let first_path = d.layers[0].children().into_iter().flatten().map(|n| n.id).next();
    let mut blends = vec![];
    for i in 0..200_u32 {
        let (x, y) = (f64::from(i % 20) * 200.0, 2050.0 + f64::from(i / 20) * 190.0);
        let key = |id: NodeId, x: f64| {
            let r = craft_geom::shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0));
            std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
        };
        let (g, k1, k2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let mut sp = craft_geom::SubPath::polyline(&[Point::new(x + 10.0, y + 10.0), Point::new(x + 110.0, y + 10.0)], false);
        sp.bend_segment(0, 0.5, craft_geom::Vec2::new(0.0, 20.0));
        let spec = vectorcraft_doc::BlendSpec { spine: Some(PathData::single(sp)), ..Default::default() };
        let b = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, x), key(k2, x + 100.0)], spec: Box::new(spec) });
        d.insert(Some(l), 0, b).unwrap();
        blends.push(g);
    }
    let points: Vec<Point> = (0..500_u32).map(|i| Point::new(f64::from(i * 37 % 4000), f64::from(i * 53 % 4000))).collect();
    let p = paint();
    let (Some(plain), Some(&blend)) = (first_path, blends.first()) else { panic!("fixture") };
    for (case, id) in [("A: one plain path selected", plain), ("B: one blend selected", blend)] {
        let mut s = Selection::default();
        s.set([id]);
        let c = cx(&d, &s, &p);
        let (mut old, mut new) = (vec![], vec![]);
        for _ in 0..7 {
            let t = std::time::Instant::now();
            let a: Vec<_> = points.iter().map(|q| hit_spine_segment_of_every_spine(&c, *q, 4.0)).collect();
            old.push(t.elapsed());
            let t = std::time::Instant::now();
            let b: Vec<_> = points.iter().map(|q| hit_spine_segment(&c, *q, 4.0)).collect();
            new.push(t.elapsed());
            assert_eq!(a, b, "{case}");
        }
        old.sort();
        new.sort();
        eprintln!("{case}: 500 checks, median of 7: every spine then filter {:?}, selected spines {:?}", old[3], new[3]);
    }
}

/// Shift held while a curved segment is dragged sends `perpendicular`. The test drags a path's
/// segment with Direct Selection, and a blend spine's segment with Direct Selection and with the
/// Anchor Point tool.
#[test]
fn shift_reshapes_a_segment_perpendicular() {
    let shift = Mods { shift: true, ..Mods::default() };
    let p = paint();
    let drag = |t: &mut dyn crate::Tool, cx: &ToolContext, from: (f64, f64), mods: Mods| {
        t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        let a = t.pointer(cx, &PointerEvent::new(PointerKind::Drag, from.0 + 10.0, from.1 - 20.0).with_mods(mods));
        t.pointer(cx, &PointerEvent::new(PointerKind::Up, from.0 + 10.0, from.1 - 20.0).with_mods(mods));
        a
    };
    let sent = |a: &[Action], cmd: &str| match a.last() {
        Some(Action::Preview(c, v)) if c == cmd => v["perpendicular"].as_bool(),
        _ => None,
    };
    let (d, _) = arch_doc();
    let s = Selection::default();
    let arch = cx(&d, &s, &p);
    let (mut b, g, _) = blend_doc();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(210.0, 310.0)], false);
    sp.bend_segment(0, 0.5, craft_geom::Vec2::new(0.0, 20.0));
    let Some(NodeKind::Blend { spec, .. }) = b.node_mut(g).map(|n| &mut n.kind) else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(sp)), vec![0, 1]);
    let mut bs = Selection::default();
    bs.set([g]);
    let spine = cx(&b, &bs, &p);
    for (mods, perpendicular) in [(Mods::default(), false), (shift, true)] {
        let a = drag(&mut DirectSelectionTool::new(false), &arch, (150.0, 262.5), mods);
        assert_eq!(sent(&a, "path.reshapeSegment"), Some(perpendicular), "{a:?}");
        let a = drag(&mut DirectSelectionTool::new(false), &spine, (160.0, 330.0), mods);
        assert_eq!(sent(&a, "object.blend.spine.reshapeSegment"), Some(perpendicular), "{a:?}");
        let a = drag(crate::create("anchorPoint").as_mut(), &spine, (160.0, 330.0), mods);
        assert_eq!(sent(&a, "object.blend.spine.reshapeSegment"), Some(perpendicular), "{a:?}");
    }
}

#[test]
fn direct_and_group_selection_pick_blend_keys() {
    let (d, g, k1) = blend_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let a = DirectSelectionTool::new(false).pointer(&cx, &PointerEvent::new(PointerKind::Down, 104.0, 304.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [k1.0]}))]);
    let a = DirectSelectionTool::new(true).pointer(&cx, &PointerEvent::new(PointerKind::Down, 104.0, 304.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [k1.0]}))]);
    // A click on a step (between the keys) still selects the blend.
    let a = DirectSelectionTool::new(true).pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 304.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [g.0]}))]);
}

/// Group Selection uses type path commands when Shift adds an area frame to an empty or type
/// path selection, preserves whole-object selection among other objects, and removes type paths
/// on release without clearing the remaining paths.
#[test]
fn group_selection_shift_click_targets_type_paths() {
    let (mut d, text) = doc_with_area_type();
    let rect = d.layers[0].children().unwrap()[0].id;
    let other = d.alloc_id();
    let mut node = d.node(text).unwrap().clone();
    node.id = other;
    node.transform(craft_geom::Affine::translate((200.0, 0.0)), false);
    d.insert(Some(d.layers[0].id), 2, node).unwrap();
    let p = paint();
    let mut paths = Selection::default();
    paths.set_type_paths([other]);
    for s in [Selection::default(), paths] {
        let c = cx(&d, &s, &p);
        let mut t = DirectSelectionTool::new(true);
        let ev = PointerEvent::new(PointerKind::Down, 420.0, 320.0).with_mods(Mods { shift: true, ..Mods::default() });
        assert_eq!(t.pointer(&c, &ev), vec![select_type_path(text, "add")]);
    }
    let mut s = Selection::default();
    s.set([rect]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(true);
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 420.0, 320.0).with_mods(shift)),
        vec![Action::Exec("select.toggle".into(), json!({"id": text.0}))]
    );
    s.set_type_paths([other, text]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(true);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 420.0, 320.0).with_mods(shift)).is_empty());
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 420.0, 320.0).with_mods(shift)), vec![select_type_path(text, "toggle")]);
}

#[test]
fn dragging_a_frame_corner_or_edge_reshapes_area_type() {
    let (d, text) = doc_with_area_type();
    let p = paint();
    let s = Selection::default();
    let cx1 = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    // The bottom-right corner of the 120 × 40 frame at (300, 300) selects the text's type path...
    assert_eq!(
        t.pointer(&cx1, &PointerEvent::new(PointerKind::Down, 421.0, 339.0)),
        vec![Action::Exec("select.typePath".into(), json!({"ids": [text.0], "mode": "set"})), Action::Notify(FRAME_PICKED.into())]
    );
    // ...and drags that corner.
    let a = t.pointer(&cx1, &PointerEvent::new(PointerKind::Drag, 461.0, 399.0));
    assert_eq!(a[0], Action::Begin("Reshape Type Area".into()));
    assert_eq!(a[1], Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 2]], "dx": 40.0, "dy": 60.0})));
    assert_eq!(t.pointer(&cx1, &PointerEvent::new(PointerKind::Up, 461.0, 399.0)), vec![Action::Commit, Action::Notify(FRAME_PICKED.into())]);
    // The top edge drags both its ends; a click alone changes nothing.
    let mut s = Selection::default();
    s.add(text);
    let cx2 = cx(&d, &s, &p);
    assert!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 350.0, 301.0)).is_empty());
    let a = t.pointer(&cx2, &PointerEvent::new(PointerKind::Drag, 350.0, 281.0));
    assert_eq!(a[1], Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 0], [0, 1]], "dx": 0.0, "dy": -20.0})));
    t.pointer(&cx2, &PointerEvent::new(PointerKind::Up, 350.0, 281.0));
    assert_eq!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 300.0, 340.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    assert!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Up, 300.0, 340.0)).is_empty());
    // The selected frame's corners show, the one clicked filled.
    assert_eq!(t.overlays(&cx2).iter().filter(|o| matches!(o, Overlay::Anchor { filled: false, .. })).count(), 3);
    assert_eq!(t.overlays(&cx2).iter().filter(|o| matches!(o, Overlay::Anchor { p, filled: true, .. } if *p == Point::new(300.0, 340.0))).count(), 1);
}

/// The frame anchor squares of the selected area type that `t` draws: (filled, hollow).
fn frame_squares(t: &DirectSelectionTool, c: &ToolContext) -> (Vec<Point>, Vec<Point>) {
    let mut out = (vec![], vec![]);
    for o in t.overlays(c) {
        if let Overlay::Anchor { p, filled, size: 5.0, .. } = o {
            if filled { out.0.push(p) } else { out.1.push(p) }
        }
    }
    out
}

/// With a ruler guide selected too, a fill drag moves the whole blend and the guide, not the picked spine points.
#[test]
fn a_shared_points_fill_drag_with_a_ruler_guide_moves_the_blend() {
    let (mut d, blend) = blend_doc_with_three_spine_points();
    let layer = d.layers[0].id;
    let guide = d.alloc_id();
    let kind = NodeKind::RulerGuide { vertical: true, pos: 500.0, angle: 0.0, artboard: None };
    d.insert(Some(layer), usize::MAX, Node::new(guide, kind)).unwrap();
    let (mut selection, paint) = (Selection::default(), paint());
    selection.set([blend]);
    let mut t = DirectSelectionTool::shared_points();
    spine_marquee(&mut t, &cx(&d, &selection, &paint), (230.0, 330.0), (160.0, 290.0), Mods::default());
    selection.guides.push(guide);
    let c = cx(&d, &selection, &paint);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 165.0));
    let [Action::Begin(label), Action::Preview(command, _)] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((label.as_str(), command.as_str()), ("Move", "object.transform"));
}

/// Dragging another object's fill moves the picked anchors of the only selected type frame.
#[test]
fn a_shared_points_fill_drag_moves_the_picked_frame_anchors() {
    let (d, text) = doc_with_area_type();
    let (mut selection, paint) = (Selection::default(), paint());
    let mut t = DirectSelectionTool::shared_points();
    spine_marquee(&mut t, &cx(&d, &selection, &paint), (400.0, 280.0), (440.0, 360.0), Mods::default());
    selection.set([text]);
    let c = cx(&d, &selection, &paint);
    t.notify(&c, FRAME_PICKED);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 165.0));
    assert_eq!(
        out,
        vec![
            Action::Begin("Reshape Type Area".into()),
            Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 1], [0, 2]], "dx": 20.0, "dy": 15.0})),
        ]
    );
}

/// A Direct Selection marquee selects the frame anchors of area type inside it, which show
/// filled: a drag of one moves them all, the arrow keys nudge them, and Shift toggles them.
#[test]
fn a_marquee_selects_frame_anchors_of_area_type() {
    let (d, text) = doc_with_area_type();
    let p = paint();
    let none = Selection::default();
    let cx1 = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::new(false);
    let ev = |k, x, y| PointerEvent::new(k, x, y);
    let shift = |k, x, y| PointerEvent::new(k, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    // A marquee round the 120 × 40 frame's right-hand corners, (420, 300) and (420, 340).
    assert!(t.pointer(&cx1, &ev(PointerKind::Down, 400.0, 280.0)).is_empty());
    t.pointer(&cx1, &ev(PointerKind::Drag, 440.0, 360.0));
    assert_eq!(
        t.pointer(&cx1, &ev(PointerKind::Up, 440.0, 360.0)),
        vec![
            Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": text.0, "anchors": []}], "mode": "set"})),
            Action::Notify(FRAME_PICKED.into()),
        ]
    );
    let mut s = Selection::default();
    s.add(text);
    let cx2 = cx(&d, &s, &p);
    t.notify(&cx2, FRAME_PICKED);
    let (filled, hollow) = frame_squares(&t, &cx2);
    assert_eq!(filled, vec![Point::new(420.0, 300.0), Point::new(420.0, 340.0)]);
    assert_eq!(hollow, vec![Point::new(300.0, 300.0), Point::new(300.0, 340.0)]);
    // A drag of one of them moves both.
    assert_eq!(t.pointer(&cx2, &ev(PointerKind::Down, 420.0, 340.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    let a = t.pointer(&cx2, &ev(PointerKind::Drag, 440.0, 360.0));
    assert_eq!(a[0], Action::Begin("Reshape Type Area".into()));
    assert_eq!(a[1], Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 1], [0, 2]], "dx": 20.0, "dy": 20.0})));
    assert_eq!(t.pointer(&cx2, &ev(PointerKind::Up, 440.0, 360.0)), vec![Action::Commit, Action::Notify(FRAME_PICKED.into())]);
    // The arrow keys nudge them by the keyboard increment, ten times that with Shift, a tenth with
    // Ctrl/Cmd and one increment with both (#5258).
    let nudged = |anchors: Value, dx: f64, dy: f64| {
        vec![
            Action::Exec("text.reshapeArea".into(), json!({"id": text.0, "anchors": anchors, "dx": dx, "dy": dy})),
            Action::Notify(FRAME_PICKED.into()),
        ]
    };
    assert!(t.claims_key(&cx2, ToolKey::Right) && !t.claims_key(&cx2, ToolKey::Enter));
    let corner = Point::new(420.0, 340.0);
    t.pointer(&cx2, &ev(PointerKind::Move, corner.x, corner.y));
    assert_eq!(hover_mark(&t, &cx2), Some(corner), "before nudging the selected frame anchors");
    assert_eq!(t.key(&cx2, ToolKey::Right, Mods::default()), nudged(json!([[0, 1], [0, 2]]), 1.0, 0.0));
    assert_eq!(hover_mark(&t, &cx2), None, "the nudge clears the ring immediately");
    assert_eq!(t.key(&cx2, ToolKey::Up, Mods { shift: true, ..Mods::default() }), nudged(json!([[0, 1], [0, 2]]), 0.0, -10.0));
    assert_eq!(t.key(&cx2, ToolKey::Left, Mods { cmd: true, ..Mods::default() }), nudged(json!([[0, 1], [0, 2]]), -0.1, 0.0));
    assert_eq!(t.key(&cx2, ToolKey::Down, Mods { shift: true, cmd: true, ..Mods::default() }), nudged(json!([[0, 1], [0, 2]]), 0.0, 1.0));
    // Any other change of the document or the selection (Deselect, then the same type selected
    // again) leaves the type selected whole: the arrow keys are no longer the tool's.
    let mut later = cx(&d, &s, &p);
    later.revision = (0, 1);
    assert!(frame_squares(&t, &later).0.is_empty());
    assert!(!t.claims_key(&later, ToolKey::Right));
    // Shift-click takes one out; the other still nudges.
    assert_eq!(t.pointer(&cx2, &shift(PointerKind::Down, 420.0, 300.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    assert!(t.pointer(&cx2, &shift(PointerKind::Up, 420.0, 300.0)).is_empty());
    assert_eq!(frame_squares(&t, &cx2).0, vec![Point::new(420.0, 340.0)]);
    assert_eq!(t.key(&cx2, ToolKey::Down, Mods::default()), nudged(json!([[0, 2]]), 0.0, 1.0));
    // A Shift-marquee round the bottom corners toggles them: (300, 340) joins, (420, 340) leaves.
    t.pointer(&cx2, &shift(PointerKind::Down, 280.0, 330.0));
    t.pointer(&cx2, &shift(PointerKind::Drag, 440.0, 360.0));
    let a = t.pointer(&cx2, &shift(PointerKind::Up, 440.0, 360.0));
    assert_eq!(a[0], Action::Exec("select.anchorsMany".into(), json!({"items": [], "mode": "toggle"})), "the type stays selected");
    assert_eq!(frame_squares(&t, &cx2).0, vec![Point::new(300.0, 340.0)]);
    // When the selection changes, the frame anchors are no longer selected.
    assert!(frame_squares(&t, &cx1).0.is_empty());
    assert!(!t.claims_key(&cx1, ToolKey::Right) && t.key(&cx1, ToolKey::Right, Mods::default()).is_empty());
    // A marquee that also reaches a path's anchor (the rectangle's corner at (200, 200)) selects
    // the type whole, as before: the arrow keys move the path's anchor and the type alike.
    let rect = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    t.pointer(&cx1, &ev(PointerKind::Down, 440.0, 360.0));
    t.pointer(&cx1, &ev(PointerKind::Drag, 190.0, 190.0));
    let a = t.pointer(&cx1, &ev(PointerKind::Up, 190.0, 190.0));
    let items = json!([{"id": rect.0, "anchors": [[0, 2]]}, {"id": text.0, "anchors": []}]);
    assert_eq!(a[0], Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"})));
    let mut mixed = Selection::default();
    mixed.add(rect);
    mixed.anchors.insert(rect, [(0, 2)].into());
    mixed.add(text);
    let cx3 = cx(&d, &mixed, &p);
    t.notify(&cx3, FRAME_PICKED);
    assert!(frame_squares(&t, &cx3).0.is_empty());
    assert!(!t.claims_key(&cx3, ToolKey::Right));
    // Group Selection's marquee selects the type whole, without its frame anchors.
    let mut g = DirectSelectionTool::new(true);
    g.pointer(&cx1, &ev(PointerKind::Down, 400.0, 280.0));
    g.pointer(&cx1, &ev(PointerKind::Drag, 440.0, 360.0));
    assert_eq!(g.pointer(&cx1, &ev(PointerKind::Up, 440.0, 360.0)), vec![Action::Exec("select.set".into(), json!({"ids": [text.0]}))]);
}

/// A Shift-click on a frame corner while ruler guides are selected picks that corner: it shows
/// filled, the arrow keys and a drag move it with the guides, and another Shift-click on it takes
/// the type path away. A drag of the frame's edge leaves the guides where they are.
#[test]
fn a_shift_click_picks_a_frame_anchor_beside_selected_guides() {
    let (mut d, text) = doc_with_area_type();
    let guide = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 50.0));
    let p = paint();
    let corner = Point::new(420.0, 340.0);
    let shift = |k| PointerEvent::new(k, corner.x, corner.y).with_mods(Mods { shift: true, ..Mods::default() });
    let picks = vec![select_type_path(text, "toggle"), Action::Notify(FRAME_PICKED.into())];
    let mut s = Selection::default();
    s.set_guides([guide]);
    let guides_only = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&guides_only, &shift(PointerKind::Down)), picks);
    let mut with_type = s.clone();
    with_type.toggle_type_paths([text]);
    assert_eq!((with_type.objects.as_slice(), with_type.guides.as_slice()), ([text].as_slice(), [guide].as_slice()));
    let both = cx(&d, &with_type, &p);
    t.notify(&both, FRAME_PICKED);
    assert!(t.pointer(&both, &shift(PointerKind::Up)).is_empty());
    assert_eq!(frame_squares(&t, &both).0, vec![corner]);
    assert!(t.claims_key(&both, ToolKey::Right));
    assert_eq!(
        t.key(&both, ToolKey::Right, Mods::default()),
        vec![
            Action::Exec("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 2]], "dx": 1.0, "dy": 0.0, "guides": [1.0, 0.0]})),
            Action::Notify(FRAME_PICKED.into()),
        ]
    );
    // General › Constrain Angle turns the corner's step; the guides keep to the page's axes.
    let turned = ToolContext { constrain_angle: 90.0, ..both };
    let nudge = t.key(&turned, ToolKey::Right, Mods::default());
    let Some(Action::Exec(_, params)) = nudge.first() else { panic!("{nudge:?}") };
    assert!((params["dy"].as_f64().unwrap() + 1.0).abs() < 1e-9, "{params}");
    assert_eq!(params["guides"], json!([1.0, 0.0]));
    assert_eq!(t.pointer(&both, &PointerEvent::new(PointerKind::Down, 420.0, 340.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    assert_eq!(
        t.pointer(&both, &PointerEvent::new(PointerKind::Drag, 440.0, 360.0))[1],
        Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 2]], "dx": 20.0, "dy": 20.0, "guides": [20.0, 20.0]}))
    );
    t.pointer(&both, &PointerEvent::new(PointerKind::Up, 440.0, 360.0));
    t.notify(&both, FRAME_PICKED);
    assert_eq!(t.pointer(&both, &shift(PointerKind::Down)), picks, "the corner was the only one picked");
    // A plain click on the picked corner, or on one not picked, selects the type path alone.
    let alone = vec![select_type_path(text, "set"), Action::Notify(FRAME_PICKED.into())];
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&guides_only, &shift(PointerKind::Down));
    t.notify(&both, FRAME_PICKED);
    t.pointer(&both, &shift(PointerKind::Up));
    t.pointer(&both, &PointerEvent::new(PointerKind::Down, 420.0, 340.0));
    assert_eq!(t.pointer(&both, &PointerEvent::new(PointerKind::Up, 420.0, 340.0)), alone);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&both, &PointerEvent::new(PointerKind::Down, 420.0, 340.0)), alone);
    // The top edge, away from the corners, drags its two ends alone.
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&both, &PointerEvent::new(PointerKind::Down, 350.0, 301.0)).is_empty());
    assert_eq!(
        t.pointer(&both, &PointerEvent::new(PointerKind::Drag, 350.0, 281.0))[1],
        Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 0], [0, 1]], "dx": 0.0, "dy": -20.0}))
    );
}

/// A click without a drag on one of several selected frame anchors selects it alone, as a click on
/// a selected path anchor does; a drag of it still moves them all.
#[test]
fn a_click_on_a_selected_frame_anchor_selects_it_alone() {
    let (d, text) = doc_with_area_type();
    let p = paint();
    let none = Selection::default();
    let cx1 = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::new(false);
    let ev = |k, x, y| PointerEvent::new(k, x, y);
    // A marquee round the right-hand corners, (420, 300) and (420, 340).
    t.pointer(&cx1, &ev(PointerKind::Down, 400.0, 280.0));
    t.pointer(&cx1, &ev(PointerKind::Drag, 440.0, 360.0));
    t.pointer(&cx1, &ev(PointerKind::Up, 440.0, 360.0));
    let mut s = Selection::default();
    s.add(text);
    let cx2 = cx(&d, &s, &p);
    t.notify(&cx2, FRAME_PICKED);
    assert_eq!(frame_squares(&t, &cx2).0, vec![Point::new(420.0, 300.0), Point::new(420.0, 340.0)]);
    // A click on (420, 340) keeps both until the release, then selects it alone.
    assert_eq!(t.pointer(&cx2, &ev(PointerKind::Down, 420.0, 340.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    assert_eq!(frame_squares(&t, &cx2).0.len(), 2, "both, for a drag");
    assert_eq!(t.pointer(&cx2, &ev(PointerKind::Up, 420.0, 340.0)), vec![Action::Notify(FRAME_PICKED.into())]);
    t.notify(&cx2, FRAME_PICKED);
    assert_eq!(frame_squares(&t, &cx2).0, vec![Point::new(420.0, 340.0)]);
    assert_eq!(
        t.key(&cx2, ToolKey::Right, Mods::default()),
        vec![
            Action::Exec("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 2]], "dx": 1.0, "dy": 0.0})),
            Action::Notify(FRAME_PICKED.into()),
        ]
    );
}

/// A press on a frame edge between two selected frame anchors keeps all the selected ones: a drag
/// moves them, and a click lets them go. An edge with an end that isn't selected moves alone.
#[test]
fn a_drag_of_an_edge_between_selected_frame_anchors_moves_them_all() {
    let (d, text) = doc_with_area_type();
    let p = paint();
    let mut s = Selection::default();
    s.add(text);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let ev = |k, x, y| PointerEvent::new(k, x, y);
    let kept = vec![Action::Notify(FRAME_PICKED.into())];
    // Three corners: a marquee round the right-hand ones, then a Shift-click on (300, 340).
    let pick = |t: &mut DirectSelectionTool| {
        t.pointer(&c, &ev(PointerKind::Down, 400.0, 280.0));
        t.pointer(&c, &ev(PointerKind::Drag, 440.0, 360.0));
        t.pointer(&c, &ev(PointerKind::Up, 440.0, 360.0));
        t.notify(&c, FRAME_PICKED);
        let shift = Mods { shift: true, ..Mods::default() };
        t.pointer(&c, &ev(PointerKind::Down, 300.0, 340.0).with_mods(shift));
        t.pointer(&c, &ev(PointerKind::Up, 300.0, 340.0).with_mods(shift));
        assert_eq!(frame_squares(t, &c).0.len(), 3);
    };
    pick(&mut t);
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 420.0, 320.0)), kept);
    assert_eq!(
        t.pointer(&c, &ev(PointerKind::Drag, 440.0, 320.0))[1],
        Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 1], [0, 2], [0, 3]], "dx": 20.0, "dy": 0.0}))
    );
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 440.0, 320.0)), vec![Action::Commit, Action::Notify(FRAME_PICKED.into())]);
    assert_eq!(frame_squares(&t, &c).0.len(), 3, "still selected after the drag");
    // A click.
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 420.0, 320.0)), kept);
    assert!(t.pointer(&c, &ev(PointerKind::Up, 420.0, 320.0)).is_empty());
    assert!(frame_squares(&t, &c).0.is_empty(), "the click lets them go");
    // The top edge: its left end isn't selected.
    pick(&mut t);
    assert!(t.pointer(&c, &ev(PointerKind::Down, 350.0, 301.0)).is_empty());
    assert_eq!(
        t.pointer(&c, &ev(PointerKind::Drag, 350.0, 281.0))[1],
        Action::Preview("text.reshapeArea".into(), json!({"id": text.0, "anchors": [[0, 0], [0, 1]], "dx": 0.0, "dy": -20.0}))
    );
}

/// #3980: type on a path shows its path's anchors and a drag of one reshapes the path, the last
/// one too although the end bracket stands on it; the bracket's stem above it drags the bracket.
#[test]
fn dragging_an_anchor_of_type_on_a_path_reshapes_its_path() {
    let (d, text) = doc_with_path_type();
    let p = paint();
    let s = Selection::default();
    let cx1 = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(
        t.pointer(&cx1, &PointerEvent::new(PointerKind::Down, 101.0, 301.0)),
        vec![Action::Exec("select.typePath".into(), json!({"ids": [text.0], "mode": "set"}))]
    );
    let a = t.pointer(&cx1, &PointerEvent::new(PointerKind::Drag, 121.0, 261.0));
    assert_eq!(a[0], Action::Begin("Reshape Type Path".into()));
    assert_eq!(a[1], Action::Preview("text.reshapePath".into(), json!({"id": text.0, "anchors": [[0, 0]], "dx": 20.0, "dy": -40.0})));
    assert_eq!(t.pointer(&cx1, &PointerEvent::new(PointerKind::Up, 121.0, 261.0)), vec![Action::Commit]);
    let mut s = Selection::default();
    s.add(text);
    let cx2 = cx(&d, &s, &p);
    let anchors: Vec<Point> =
        t.overlays(&cx2).iter().filter_map(|o| if let Overlay::Anchor { p, filled: false, .. } = o { Some(*p) } else { None }).collect();
    assert_eq!(anchors, vec![Point::new(100.0, 300.0), Point::new(400.0, 300.0)]);
    assert!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 400.0, 300.0)).is_empty());
    let a = t.pointer(&cx2, &PointerEvent::new(PointerKind::Drag, 400.0, 260.0));
    assert_eq!(a.last(), Some(&Action::Preview("text.reshapePath".into(), json!({"id": text.0, "anchors": [[0, 1]], "dx": 0.0, "dy": -40.0}))));
    t.pointer(&cx2, &PointerEvent::new(PointerKind::Up, 400.0, 260.0));
    t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 400.0, 290.0));
    let a = t.pointer(&cx2, &PointerEvent::new(PointerKind::Drag, 340.0, 290.0));
    assert!(matches!(a.last(), Some(Action::Preview(c, _)) if c == "type.pathOptions"), "{a:?}");
}

#[test]
fn click_anchor_selects_it() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]);
}

/// Pressing an anchor of a path whose anchors are all selected (stored as the whole path)
/// keeps them all selected, so the drag moves them all; Shift still deselects that anchor.
#[test]
fn pressing_an_anchor_of_a_fully_selected_path_keeps_the_selection() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0));
    assert!(matches!(a.as_slice(), [Action::Begin(_), Action::Preview(c, _)] if c == "object.transform"), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 120.0, 100.0));
    let shift = Mods { shift: true, ..Default::default() };
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "toggle"}))]);
}

/// Smart Guides › Snap to Last Location: a path selected whole that Direct Selection moves held by
/// one of its anchors goes back to where it began within Snapping Tolerance, labeled "last
/// location", a move Shift keeps to its line too; farther out, or with the option off, it moves as
/// dragged.
#[test]
fn snap_to_last_location_puts_a_path_moved_by_its_anchor_back() {
    let (mut d, id) = doc_with_rect();
    // An artboard whose edges and center are out of reach.
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let on = ToolContext { snap_to_last_location: true, snapping_tolerance: 10.0, ..cx(&d, &s, &p) };
    // A press on the top-left anchor, then a drag to `to` with `m` held.
    let moved = |c: &ToolContext, to: (f64, f64), m: Mods| {
        let mut t = DirectSelectionTool::new(false);
        assert!(t.pointer(c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
        let a = t.pointer(c, &PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(m));
        let Some(Action::Preview(command, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(command, "object.transform");
        let labels: Vec<String> =
            t.overlays(c).into_iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text) } else { None }).collect();
        (Vec2::new(v["matrix"][4].as_f64().unwrap_or(f64::NAN), v["matrix"][5].as_f64().unwrap_or(f64::NAN)), labels)
    };
    let none = Mods::default();
    let (back, labels) = moved(&on, (106.0, 105.0), none);
    assert!(back.hypot() < 1e-9, "{back:?}: 7.8 pt away, within 10");
    assert_eq!(labels, ["last location"]);
    let shift = Mods { shift: true, ..none };
    let (back, _) = moved(&on, (107.0, 100.0), shift);
    assert!(back.hypot() < 1e-9, "{back:?}: a Shift move goes back too");
    let (out, labels) = moved(&on, (109.0, 108.0), none);
    assert!((out - Vec2::new(9.0, 8.0)).hypot() < 1e-9, "{out:?}: 12 pt away, out of reach");
    assert!(labels.is_empty(), "{labels:?}");
    let off = ToolContext { snap_to_last_location: false, ..on };
    let (stays, _) = moved(&off, (106.0, 105.0), none);
    assert!((stays - Vec2::new(6.0, 5.0)).hypot() < 1e-9, "{stays:?}: the option off");
}

/// View › Snap to Pixel wins over Smart Guides › Snap to Last Location for a path selected whole
/// that Direct Selection moves held by an anchor: a short move puts the held anchor, off the
/// pixel grid before, on whole pixels and shows no "last location" label.
#[test]
fn snap_to_pixel_wins_over_snap_to_last_location_for_a_path_moved_by_its_anchor() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.3, 100.4, 200.3, 200.4));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, snap_to_last_location: true, snapping_tolerance: 10.0, ..cx(&d, &s, &p) };
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.3, 100.4)).is_empty());
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 106.3, 105.4));
    let Some(Action::Preview(command, v)) = a.last() else { panic!("{a:?}") };
    assert_eq!(command, "object.transform");
    let m = Vec2::new(v["matrix"][4].as_f64().unwrap_or(f64::NAN), v["matrix"][5].as_f64().unwrap_or(f64::NAN));
    // The held anchor (106.3, 105.4) rounds to (106, 105).
    assert!((m - Vec2::new(5.7, 4.6)).hypot() < 1e-9, "{m:?}");
    let labels: Vec<String> =
        t.overlays(&c).into_iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text) } else { None }).collect();
    assert!(labels.is_empty(), "{labels:?}");
}

/// Pixel Snapping Options › While Moving off: a direct-selected anchor dragged with Snap to Pixel
/// on keeps its fractional offset; with the option on it lands on whole pixels.
#[test]
fn an_anchor_drag_follows_the_while_moving_option() {
    use crate::PixelSnap;
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.3, 100.4, 200.3, 200.4));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let s = anchors_of(id, &[(0, 0)]);
    let p = paint();
    let moved = |pixel_snap: PixelSnap| {
        let c = ToolContext { snap_to_pixel: true, pixel_snap, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.3, 100.4));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 106.3, 105.4));
        let Some(Action::Preview(command, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(command, "path.moveAnchors");
        Vec2::new(v["dx"].as_f64().unwrap_or(f64::NAN), v["dy"].as_f64().unwrap_or(f64::NAN))
    };
    let m = moved(PixelSnap { moving: false, ..PixelSnap::default() });
    assert!((m - Vec2::new(6.0, 5.0)).hypot() < 1e-9, "{m:?}");
    let m = moved(PixelSnap { drawing: false, scaling: false, moving: true });
    assert!((m - Vec2::new(5.7, 4.6)).hypot() < 1e-9, "{m:?}");
}

/// A click (no drag) on an anchor of a path selected whole selects that anchor alone, as in
/// Illustrator: a press keeps the selection so a drag moves it all, the release without a drag
/// narrows it. An anchor not yet selected is selected on the press.
#[test]
fn a_click_on_a_selected_anchor_selects_it_alone() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let alone = vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))];
    let mut whole = Selection::default();
    whole.set([id]);
    let cx_whole = cx(&d, &whole, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&cx_whole, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    assert_eq!(t.pointer(&cx_whole, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)), alone);
    // Dragged instead: moved, selection kept.
    assert!(t.pointer(&cx_whole, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    t.pointer(&cx_whole, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0));
    assert_eq!(t.pointer(&cx_whole, &PointerEvent::new(PointerKind::Up, 120.0, 100.0)), vec![Action::Commit]);

    // An anchor not yet selected is selected on the press, and the release adds nothing.
    let none = Selection::default();
    let cx_none = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&cx_none, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)), alone);
    assert!(t.pointer(&cx_none, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)).is_empty());
}

/// #1636: when multiple anchors are selected with Direct Selection, clicking an already-selected
/// anchor without modifiers designates it as the key anchor. Clicking it again, or pressing Escape,
/// clears the key anchor designation.
#[test]
fn clicking_selected_anchor_designates_and_clears_key_anchor() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let s = anchors_of(id, &[(0, 0), (0, 1)]);
    let cx_base = cx(&d, &s, &p);

    // Clicking already-selected anchor (0, 0) designates it as Key Anchor.
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&cx_base, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    assert_eq!(
        t.pointer(&cx_base, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)),
        vec![Action::Exec("select.key".into(), json!({"id": id.0, "anchor": [0, 0]}))]
    );

    // Dragging instead moves anchors, committing the move.
    assert!(t.pointer(&cx_base, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    t.pointer(&cx_base, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0));
    assert_eq!(t.pointer(&cx_base, &PointerEvent::new(PointerKind::Up, 120.0, 100.0)), vec![Action::Commit]);

    // When the anchor is already designated as the key anchor:
    let mut with_key = s.clone();
    with_key.key_anchor = Some((id, (0, 0)));
    let cx_key = cx(&d, &with_key, &p);

    // Clicking it again cancels the key anchor.
    let mut t2 = DirectSelectionTool::new(false);
    assert!(t2.pointer(&cx_key, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty());
    assert_eq!(t2.pointer(&cx_key, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)), vec![Action::Exec("select.key".into(), json!({}))]);

    // Pressing Escape cancels the key anchor.
    let mut t3 = DirectSelectionTool::new(false);
    assert!(t3.claims_key(&cx_key, ToolKey::Escape));
    assert_eq!(t3.key(&cx_key, ToolKey::Escape, Mods::default()), vec![Action::Exec("select.key".into(), json!({}))]);

    // Clicking canvas clears selection and key anchor.
    let mut t4 = DirectSelectionTool::new(false);
    assert!(t4.pointer(&cx_key, &PointerEvent::new(PointerKind::Down, 500.0, 500.0)).is_empty());
    assert_eq!(t4.pointer(&cx_key, &PointerEvent::new(PointerKind::Up, 500.0, 500.0)), vec![Action::Exec("select.none".into(), json!({}))]);
}

/// Alt-pressing an anchor picks the whole path, as Alt on a segment does, and the drag copies
/// it as the Selection tool's Alt-drag does.
#[test]
fn alt_dragging_an_anchor_copies_the_whole_path() {
    let (d, id) = doc_with_rect();
    let alt = Mods { alt: true, ..Default::default() };
    let mut whole = Selection::default();
    whole.set([id]);
    let p = paint();
    for (s, pick) in [(Selection::default(), true), (anchors_of(id, &[(0, 0)]), true), (whole, false)] {
        let cx = cx(&d, &s, &p);
        let mut t = DirectSelectionTool::new(false);
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(alt));
        let set = vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
        assert_eq!(a, if pick { set } else { vec![] }, "{s:?}");
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0).with_mods(alt));
        assert!(matches!(a.as_slice(), [Action::Begin(_), Action::Preview(c, v)] if c == "object.transform" && v["copy"] == true), "{a:?}");
    }
}

#[test]
fn marquee_selects_anchors() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 150.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
    assert_eq!(a, vec![Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": id.0, "anchors": [[0, 1]]}], "mode": "set"}))]);
}

/// #4654: a marquee over part of a segment, with neither of its anchors inside, selects that
/// segment as a click on it does; with Shift it toggles it. Group Selection selects objects.
#[test]
fn a_marquee_over_part_of_a_segment_selects_it() {
    let (d, id) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    // Across the middle of the square's top edge, (100, 100)–(200, 100).
    let drag = |t: &mut DirectSelectionTool, m: Mods| {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 140.0, 80.0).with_mods(m));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 120.0).with_mods(m));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 120.0).with_mods(m))
    };
    let segment = |mode: &str| Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[0, 0]], "mode": mode}));
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(drag(&mut t, Mods::default()), vec![Action::Exec("select.anchorsMany".into(), json!({"items": [], "mode": "set"})), segment("add")]);
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(drag(&mut t, shift).get(1), Some(&segment("toggle")));
    let mut g = DirectSelectionTool::new(true);
    assert!(!drag(&mut g, Mods::default()).iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.segments")));
}

/// The segments `r` crosses, found by testing a two-anchor path built for each segment with
/// `hit::intersects_rect`. `crossed_segments` gives the same result without building the paths.
fn crossed_by_pieces(path: &PathData, r: Rect) -> Vec<AnchorRef> {
    let mut out = vec![];
    for (si, sp) in path.subpaths.iter().enumerate() {
        let n = sp.anchors.len();
        let count = if sp.closed { n } else { n.saturating_sub(1) };
        for seg in 0..count {
            let (Some(a), Some(b)) = (sp.anchors.get(seg), sp.anchors.get((seg + 1) % n)) else { continue };
            if r.contains(a.p) || r.contains(b.p) {
                continue;
            }
            let piece = PathData::single(craft_geom::SubPath::new(vec![*a, *b], false));
            if craft_geom::hit::intersects_rect(&piece, r) {
                out.push((si, seg));
            }
        }
    }
    out
}

/// A cubic segment from `p0` to `p3` with handles `p1` and `p2`, as an open path.
fn curve(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64)) -> PathData {
    let a = Anchor::with_handles(p0.into(), p0.into(), p1.into());
    let b = Anchor::with_handles(p3.into(), p2.into(), p3.into());
    PathData::single(craft_geom::SubPath::new(vec![a, b], false))
}

fn polyline(points: &[(f64, f64)], closed: bool) -> PathData {
    let pts: Vec<Point> = points.iter().map(|p| (*p).into()).collect();
    PathData::single(craft_geom::SubPath::polyline(&pts, closed))
}

/// A Direct Selection marquee crosses a segment, with neither of its anchors inside, only where
/// the segment itself meets the marquee: a straight segment, a curve that reaches the marquee only
/// between its anchors, and not a curve whose handles reach it while the curve stays outside.
#[test]
fn a_marquee_crosses_a_segment_only_where_the_segment_meets_it() {
    let line = polyline(&[(0.0, 0.0), (100.0, 0.0)], false);
    assert_eq!(crossed_segments(&line, Rect::new(40.0, -10.0, 60.0, 10.0)), vec![(0, 0)], "across a straight segment");
    assert!(crossed_segments(&line, Rect::new(40.0, 5.0, 60.0, 10.0)).is_empty(), "beside it");
    // The curve rises to y = 67.5 between its anchors on y = 0; its handles reach y = 90.
    let arch = curve((0.0, 0.0), (0.0, 90.0), (100.0, 90.0), (100.0, 0.0));
    assert_eq!(crossed_segments(&arch, Rect::new(40.0, 60.0, 60.0, 70.0)), vec![(0, 0)], "the curve crosses between its anchors");
    assert!(crossed_segments(&arch, Rect::new(40.0, 75.0, 60.0, 85.0)).is_empty(), "only the handles reach the marquee");
    // Within the curve's box, above the curve where it leaves (0, 0): at x = 10 it is near y = 42.
    assert!(crossed_segments(&arch, Rect::new(0.5, 55.0, 10.0, 66.0)).is_empty(), "the curve's box reaches the marquee");
    assert!(crossed_segments(&arch, Rect::new(40.0, 95.0, 60.0, 105.0)).is_empty(), "the handles stop short of it");
}

/// A segment that touches the marquee's edge is crossed as `hit::intersects_rect` judges it: a
/// straight segment along the edge is crossed, and a curve whose top only touches it is not.
#[test]
fn a_marquee_touching_a_segment_crosses_it_as_the_hit_test_does() {
    let along = polyline(&[(0.0, 10.0), (100.0, 10.0)], false);
    let r = Rect::new(40.0, 10.0, 60.0, 20.0);
    assert_eq!(crossed_segments(&along, r), crossed_by_pieces(&along, r));
    assert_eq!(crossed_segments(&along, r), vec![(0, 0)], "a straight segment along the edge");
    // The curve's top is at y = 67.5.
    let arch = curve((0.0, 0.0), (0.0, 90.0), (100.0, 90.0), (100.0, 0.0));
    let r = Rect::new(40.0, 67.5, 60.0, 80.0);
    assert_eq!(crossed_segments(&arch, r), crossed_by_pieces(&arch, r));
    assert!(crossed_segments(&arch, r).is_empty(), "a curve whose top touches the edge");
    let r = Rect::new(40.0, 67.0, 60.0, 80.0);
    assert_eq!(crossed_segments(&arch, r), vec![(0, 0)], "the same curve a little into the marquee");
}

/// Empty and one-anchor paths have no segments to cross; an open path's last anchor has no
/// segment after it, a closed path's closing segment is crossed, and each subpath of a compound
/// path is tested with its own index.
#[test]
fn a_marquee_crosses_segments_of_open_closed_and_compound_paths() {
    let r = Rect::new(-10.0, 40.0, 10.0, 60.0);
    assert!(crossed_segments(&PathData::default(), r).is_empty(), "an empty path");
    for closed in [false, true] {
        assert!(crossed_segments(&polyline(&[(0.0, 50.0)], closed), r).is_empty(), "one anchor (closed: {closed})");
    }
    let square = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
    assert!(crossed_segments(&polyline(&square, false), r).is_empty(), "an open path has no segment from its last anchor");
    assert_eq!(crossed_segments(&polyline(&square, true), r), vec![(0, 3)], "the closing segment");
    let mut compound = polyline(&square, true);
    compound.subpaths.extend(polyline(&[(200.0, 0.0), (200.0, 100.0), (300.0, 100.0)], false).subpaths);
    let r = Rect::new(190.0, 40.0, 210.0, 60.0);
    assert_eq!(crossed_segments(&compound, r), vec![(1, 0)], "the second subpath");
    let wide = Rect::new(-10.0, 40.0, 210.0, 60.0);
    assert_eq!(crossed_segments(&compound, wide), vec![(0, 1), (0, 3), (1, 0)], "both subpaths");
}

/// Over a grid of marquees, zero-width ones and ones touching anchors and edges included,
/// `crossed_segments` picks the same segments as testing a path built for each segment.
#[test]
fn crossed_segments_match_testing_a_path_for_each_segment() {
    let mut compound = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true);
    compound.subpaths.extend(curve((20.0, 20.0), (20.0, 90.0), (80.0, 90.0), (80.0, 20.0)).subpaths);
    let mut loops = curve((0.0, 50.0), (150.0, -40.0), (-50.0, -40.0), (100.0, 50.0));
    loops.subpaths[0].closed = true;
    let paths = [
        polyline(&[(0.0, 0.0), (100.0, 0.0)], false),
        polyline(&[(0.0, 10.0), (100.0, 10.0)], false),
        polyline(&[(0.0, 0.0), (100.0, 100.0)], false),
        polyline(&[(50.0, -20.0), (50.0, 120.0), (90.0, 30.0)], false),
        curve((0.0, 0.0), (0.0, 90.0), (100.0, 90.0), (100.0, 0.0)),
        curve((0.0, 100.0), (30.0, -50.0), (70.0, 150.0), (100.0, 0.0)),
        loops,
        compound,
        polyline(&[(30.0, 30.0)], true),
        PathData::default(),
    ];
    let sizes = [0.0, 5.0, 10.0, 35.0, 120.0];
    let mut crossings = 0;
    for path in &paths {
        for x in (-30..=120).step_by(5) {
            for y in (-30..=120).step_by(5) {
                for w in sizes {
                    for h in sizes {
                        let r = Rect::new(f64::from(x), f64::from(y), f64::from(x) + w, f64::from(y) + h);
                        let want = crossed_by_pieces(path, r);
                        assert_eq!(crossed_segments(path, r), want, "{r:?} over {path:?}");
                        crossings += want.len();
                    }
                }
            }
        }
    }
    assert!(crossings > 1000, "the grid crosses segments ({crossings})");
}

#[test]
fn marquee_selects_ruler_guides() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 80.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 150.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
    assert_eq!(
        a,
        vec![
            Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": id.0, "anchors": [[0, 1]]}], "mode": "set"})),
            Action::Exec("guide.select".into(), json!({"indexes": [0], "toggle": true})),
        ]
    );
}

/// #2441: Group Selection picks one path of a compound path (the outer shape or a hole);
/// a second click on it adds the compound path, like a group around a member.
#[test]
fn group_selection_picks_a_path_of_a_compound_path() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, hole, compound) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let rect = |id, a: f64, b: f64| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(Rect::new(a, a, b, b)), Default::default()))
    };
    let mut c = vectorcraft_doc::Node::new(
        compound,
        vectorcraft_doc::NodeKind::Compound { children: vec![rect(outer, 0.0, 200.0), rect(hole, 50.0, 150.0)], rule: craft_geom::FillRule::EvenOdd },
    );
    c.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 0, c).unwrap();
    let p = paint();
    let none = Selection::default();
    let click = |s: &Selection, x, y| {
        let mut t = DirectSelectionTool::new(true);
        let context = cx(&d, s, &p);
        let mut actions = t.pointer(&context, &PointerEvent::new(PointerKind::Down, x, y));
        actions.extend(t.pointer(&context, &PointerEvent::new(PointerKind::Up, x, y)));
        actions
    };
    let set = |id: NodeId| vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
    assert_eq!(click(&none, 25.0, 100.0), set(outer), "the fill between the outline and the hole");
    assert_eq!(click(&none, 50.0, 100.0), set(hole), "the hole's outline");
    assert_eq!(click(&none, 100.0, 100.0), vec![Action::Exec("select.none".into(), json!({}))], "a click inside the hole clears selection");
    let mut s = Selection::default();
    s.set([outer]);
    assert_eq!(click(&s, 25.0, 100.0), vec![Action::Exec("select.add".into(), json!({"ids": [compound.0]}))]);
}

/// Group Selection Shift-click on a selected compound-path member deselects it on release.
#[test]
fn group_selection_shift_click_deselects_a_compound_path_member() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, hole, compound) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let rect = |id, a: f64, b: f64| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(Rect::new(a, a, b, b)), Default::default()))
    };
    let mut c = vectorcraft_doc::Node::new(
        compound,
        vectorcraft_doc::NodeKind::Compound { children: vec![rect(outer, 0.0, 200.0), rect(hole, 50.0, 150.0)], rule: craft_geom::FillRule::EvenOdd },
    );
    c.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 0, c).unwrap();
    let p = paint();
    let mut s = Selection::default();
    s.set([outer]);
    let shift = Mods { shift: true, ..Mods::default() };
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(true);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 25.0, 100.0).with_mods(shift));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 25.0, 100.0).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.toggle".into(), json!({"id": outer.0}))]);
}

/// A path inside an inner group, a sibling path outside it, and the groups' ids.
/// The inside path is the rectangle at (100, 100); the outside one at (300, 300).
fn nested_group_doc() -> (vectorcraft_doc::Document, NodeId, NodeId, NodeId, NodeId) {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (inside, outside, inner, outer) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id, x| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::rectangle(Rect::new(x, x, x + 100.0, x + 100.0)),
            vectorcraft_doc::Appearance::default_art(),
        ))
    };
    let inner_g = vectorcraft_doc::Node::group(inner, vec![path(inside, 100.0)]);
    let outer_g = vectorcraft_doc::Node::group(outer, vec![std::sync::Arc::new(inner_g), path(outside, 300.0)]);
    d.insert(Some(l), 0, outer_g).unwrap();
    (d, inside, outside, inner, outer)
}

/// A selected component drags independently; only a completed click adds its group.
#[test]
fn group_selection_distinguishes_selected_leaf_drags_from_clicks() {
    let (d, inside, _, inner, _) = nested_group_doc();
    let paint = paint();
    let mut selected = Selection::default();
    selected.set([inside]);
    let context = cx(&d, &selected, &paint);
    let mut t = DirectSelectionTool::new(true);
    let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
    assert!(t.pointer(&context, &down).is_empty());
    let actions = t.pointer(&context, &PointerEvent::new(PointerKind::Drag, 180.0, 165.0));
    assert!(matches!(actions.as_slice(), [Action::Begin(_), Action::Preview(command, _)] if command=="object.transform"));
    assert_eq!(t.pointer(&context, &PointerEvent::new(PointerKind::Up, 180.0, 165.0)), vec![Action::Commit]);
    assert!(t.pointer(&context, &down).is_empty());
    assert_eq!(
        t.pointer(&context, &PointerEvent::new(PointerKind::Up, 150.0, 150.0)),
        vec![Action::Exec("select.add".into(), json!({"ids":[inner.0]}))]
    );
    assert!(t.pointer(&context, &down).is_empty());
    assert_eq!(t.key(&context, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&context, &PointerEvent::new(PointerKind::Up, 150.0, 150.0)).is_empty());
}

/// A path inside a selected group counts as selected whole. With Direct Selection a click on its
/// fill keeps the group, a drag from its fill or an anchor moves the group whole, and a click on an
/// anchor selects that anchor alone; its anchors show the selected-anchor cursor and an object
/// above the group does not take a press on one. With Group Selection a click adds the next group
/// up and keeps the selection at the outermost one, and a drag moves the selection.
#[test]
fn a_press_inside_a_selected_group_keeps_the_group() {
    let (mut d, inside, _, inner, outer) = nested_group_doc();
    let p = paint();
    let mut s = Selection::default();
    s.set([outer]);
    let moves = |a: &[Action]| matches!(a, [Action::Begin(n), Action::Preview(c, _)] if n == "Move" && c == "object.transform");
    for group in [false, true] {
        let c = cx(&d, &s, &p);
        let mut t = DirectSelectionTool::new(group);
        let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        assert!(t.pointer(&c, &down).is_empty(), "a press on the fill (group: {group})");
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 150.0)).is_empty(), "a click on the fill (group: {group})");
        assert!(t.pointer(&c, &down).is_empty());
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 180.0, 165.0));
        assert!(moves(&a), "a drag from the fill (group: {group}): {a:?}");
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 180.0, 165.0)), vec![Action::Commit]);
    }
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let corner = PointerEvent::new(PointerKind::Down, 100.0, 100.0);
    assert!(t.pointer(&c, &corner).is_empty(), "a press on an anchor");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 115.0));
    assert!(moves(&a), "a drag from an anchor: {a:?}");
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 130.0, 115.0));
    t.pointer(&c, &corner);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)),
        vec![Action::Exec("select.anchors".into(), json!({"id": inside.0, "anchors": [[0, 0]], "mode": "set"}))],
        "a click on an anchor"
    );
    assert_eq!(DirectSelectionTool::new(false).cursor(&c, Point::new(100.0, 100.0), Mods::default()), Cursor::DirectAnchorSelected);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0)).is_empty(), "a press on a segment");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 100.0));
    assert!(matches!(a.as_slice(), [Action::Exec(c, v)] if c == "select.segments" && v["id"] == inside.0), "a click on a segment: {a:?}");
    // Group Selection climbs from a selected inner group to the group around it.
    let mut climb = Selection::default();
    climb.set([inner]);
    let c = cx(&d, &climb, &p);
    let mut t = DirectSelectionTool::new(true);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 150.0)), vec![Action::Exec("select.add".into(), json!({"ids": [outer.0]}))]);
    // With two anchors of a path beside the group selected too, the click still selects the anchor
    // alone: the key anchor is on a path selected itself.
    let l = d.layers[0].id;
    let beside = d.alloc_id();
    let rect = craft_geom::shapes::rectangle(Rect::new(420.0, 420.0, 480.0, 480.0));
    d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::path(beside, rect, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut mixed = Selection::default();
    mixed.set([outer, beside]);
    mixed.anchors.insert(beside, BTreeSet::from([(0, 0), (0, 1)]));
    let c = cx(&d, &mixed, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &corner).is_empty());
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)),
        vec![Action::Exec("select.anchors".into(), json!({"id": inside.0, "anchors": [[0, 0]], "mode": "set"}))],
        "a click on an anchor with anchors of {beside:?} selected"
    );
    // An opaque object above the group, over the anchor.
    let cover = d.alloc_id();
    let rect = craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 250.0, 250.0));
    d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::path(cover, rect, vectorcraft_doc::Appearance::default_art())).unwrap();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(hovered_anchor(&c, Point::new(100.0, 100.0)), Some((inside, Point::new(100.0, 100.0))), "the anchor under {cover:?} is highlighted");
    assert_eq!(t.cursor(&c, Point::new(100.0, 100.0), Mods::default()), Cursor::DirectAnchorSelected);
    assert!(t.pointer(&c, &corner).is_empty(), "a press on an anchor under {cover:?}");
    assert!(moves(&t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 115.0))));
}

/// With Direct Selection, a Shift-press on the fill of a path inside a selected group deselects
/// the path and keeps the group's other objects selected (`select.remove`), and a drag from it
/// moves nothing. A Shift-press on one of the path's anchors toggles that anchor, which the engine
/// deselects alone. A Shift-press on a path selected itself still toggles it.
#[test]
fn a_shift_press_inside_a_selected_group_deselects_the_path() {
    let (d, inside, outside, _, outer) = nested_group_doc();
    let p = paint();
    let shift = Mods { shift: true, ..Mods::default() };
    let mut s = Selection::default();
    s.set([outer]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(shift)),
        vec![Action::Exec("select.remove".into(), json!({"id": inside.0}))],
        "a Shift-press on the fill"
    );
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 180.0, 165.0).with_mods(shift)).is_empty(), "a Shift-drag from the fill");
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 180.0, 165.0).with_mods(shift)).is_empty());
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(shift)),
        vec![Action::Exec("select.anchors".into(), json!({"id": inside.0, "anchors": [[0, 0]], "mode": "toggle"}))],
        "a Shift-press on an anchor"
    );
    let mut both = Selection::default();
    both.set([inside, outer]);
    let c = cx(&d, &both, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(shift)),
        vec![Action::Exec("select.remove".into(), json!({"id": inside.0}))],
        "a Shift-press on a path selected beside the group around it"
    );
    let mut own = Selection::default();
    own.set([outside]);
    let c = cx(&d, &own, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 350.0).with_mods(shift)),
        vec![Action::Exec("select.toggle".into(), json!({"id": outside.0}))],
        "a Shift-press on a path selected itself"
    );
}

/// Isolation mode: a marquee and an anchor click take the path inside the isolated group and
/// leave the path beside it. Group Selection stops at the isolated group instead of adding
/// the group around it.
#[test]
fn isolation_mode_leaves_art_outside_the_isolated_group() {
    let (d, inside, outside, inner, outer) = nested_group_doc();
    let p = paint();
    let none = Selection::default();
    let isolated = ToolContext { isolation: Some(inner), ..cx(&d, &none, &p) };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&isolated, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
    let a = t.pointer(&isolated, &PointerEvent::new(PointerKind::Up, 450.0, 450.0));
    let items = a.first().and_then(|act| match act {
        Action::Exec(c, v) if c == "select.anchorsMany" => v.get("items").cloned(),
        _ => None,
    });
    let items = items.unwrap();
    assert!(items.as_array().is_some_and(|a| a.iter().all(|item| item["id"] == inside.0)), "marquee: {a:?}");
    assert!(items.as_array().is_some_and(|a| !a.is_empty()), "the path inside is still selected: {a:?}");

    let a = DirectSelectionTool::new(false).pointer(&isolated, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
    assert!(a.is_empty(), "a click on {outside:?}, outside isolation, starts a marquee: {a:?}");
    let a = DirectSelectionTool::new(false).pointer(&isolated, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": inside.0, "anchors": [[0, 0]], "mode": "set"}))]);

    let mut s = Selection::default();
    s.set([inside, inner]);
    let climbed = ToolContext { isolation: Some(inner), ..cx(&d, &s, &p) };
    let a = DirectSelectionTool::new(true).pointer(&climbed, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert!(a.is_empty(), "does not add the group outside isolation ({outer:?}): {a:?}");
}

/// #4466: in isolation mode a Direct Selection double-click outside the isolated art (on the
/// object beside it, or on nothing) leaves isolation mode, as the Selection tool's does; on the
/// isolated art it doesn't.
#[test]
fn a_double_click_outside_isolation_leaves_it() {
    let (d, _, _, inner, _) = nested_group_doc();
    let p = paint();
    let none = Selection::default();
    let isolated = ToolContext { isolation: Some(inner), ..cx(&d, &none, &p) };
    let double = |x: f64, y: f64| DirectSelectionTool::new(false).pointer(&isolated, &PointerEvent::new(PointerKind::DoubleClick, x, y));
    let exit = vec![Action::Exec("object.exitIsolation".into(), json!({}))];
    assert_eq!(double(350.0, 350.0), exit, "on the object beside the isolated group");
    assert_eq!(double(700.0, 700.0), exit, "on nothing");
    assert!(double(150.0, 150.0).is_empty(), "on the isolated art");
    assert!(DirectSelectionTool::new(false).pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::DoubleClick, 700.0, 700.0)).is_empty());
}

/// The anchor a Direct Selection double-click at `at` adds: (path, subpath, segment, t).
fn double_click_adds(cx: &ToolContext, at: (f64, f64), mods: Mods) -> Option<(u64, usize, usize, f64)> {
    let a = DirectSelectionTool::new(false).pointer(cx, &PointerEvent::new(PointerKind::DoubleClick, at.0, at.1).with_mods(mods));
    a.iter().find_map(|a| match a {
        Action::Exec(c, p) if c == "path.insertAnchor" => {
            assert_eq!(p["selectAnchor"], true, "the new anchor is selected: {p}");
            Some((p["id"].as_u64()?, p["subpath"].as_u64()? as usize, p["segment"].as_u64()? as usize, p["t"].as_f64()?))
        }
        _ => None,
    })
}

/// With General › Double-Click Adds Anchor Points on, a plain
/// Direct Selection double-click on a segment of a selected or unselected path adds an anchor at
/// the clicked point. Off, Group Selection, a modifier, an anchor or the fill add none.
#[test]
fn with_the_preference_on_a_double_click_on_a_segment_adds_an_anchor_there() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let mut whole = Selection::default();
    whole.add(id);
    let none = Selection::default();
    let top = d.node(id).and_then(|n| n.path_data()).map(|pd| pd.subpaths[0].clone()).unwrap_or_else(|| panic!("the rectangle"));
    for sel in [&none, &whole] {
        let on = ToolContext { double_click_adds_anchor: true, ..cx(&d, sel, &p) };
        let (path, si, seg, t) = double_click_adds(&on, (150.0, 101.0), Mods::default()).unwrap_or_else(|| panic!("an anchor is added"));
        assert_eq!((path, si), (id.0, 0));
        let c = top.segment(seg);
        assert!(c.p0.y == 100.0 && c.p3.y == 100.0, "on the top edge: {c:?}");
        let at = craft_geom::ParamCurve::eval(&c, t);
        assert!(at.distance(Point::new(150.0, 100.0)) < 1e-6, "at the clicked point: {at:?}");
        assert_eq!(double_click_adds(&on, (100.0, 100.0), Mods::default()), None, "on an anchor");
        assert_eq!(double_click_adds(&on, (150.0, 150.0), Mods::default()), None, "in the middle of the fill");
        for m in [Mods { shift: true, ..Mods::default() }, Mods { alt: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() }] {
            assert_eq!(double_click_adds(&on, (150.0, 101.0), m), None, "with {m:?}");
        }
        let group = DirectSelectionTool::new(true).pointer(&on, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 101.0));
        assert!(group.is_empty(), "Group Selection: {group:?}");
        let off = cx(&d, sel, &p);
        assert!(DirectSelectionTool::new(false).pointer(&off, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 101.0)).is_empty(), "off");
    }
    // On a 40 pt stroke 15 pt above the path, the stroke is hit but the path is out of reach.
    let mut wide = d.clone();
    if let Some(s) = wide.node_mut(id).and_then(|n| n.appearance.stroke_mut()) {
        s.width = 40.0;
    }
    let on = ToolContext { double_click_adds_anchor: true, ..cx(&wide, &none, &p) };
    assert!(hit_test(&wide, Point::new(150.0, 85.0), on.selection_hit_options()).is_some_and(|h| matches!(h.kind, HitKind::Stroke)));
    assert_eq!(double_click_adds(&on, (150.0, 85.0), Mods::default()), None, "away from the path");
    assert!(double_click_adds(&on, (150.0, 101.0), Mods::default()).is_some(), "on the path");
    // Without a stroke, the edge is taken within the tolerance, and the fill just past it is not.
    let mut unstroked = d.clone();
    if let Some(n) = unstroked.node_mut(id) {
        n.appearance.set_stroke(vectorcraft_color::Paint::None);
    }
    let on = ToolContext { double_click_adds_anchor: true, ..cx(&unstroked, &none, &p) };
    assert!(double_click_adds(&on, (150.0, 101.0), Mods::default()).is_some(), "on the edge of the fill");
    assert!(hit_test(&unstroked, Point::new(150.0, 104.0), on.selection_hit_options()).is_some_and(|h| matches!(h.kind, HitKind::Fill)));
    assert_eq!(double_click_adds(&on, (150.0, 104.0), Mods::default()), None, "on the fill past the tolerance");
}

/// With the preference on, a double-click on a segment of a path in a group adds the anchor to
/// that path; on the group's fill it does what it did before (nothing), and outside isolated art it
/// still leaves isolation mode.
#[test]
fn with_the_preference_on_a_double_click_in_a_group_adds_only_on_a_segment() {
    let (d, inside, outside, inner, _) = nested_group_doc();
    let p = paint();
    let none = Selection::default();
    let on = ToolContext { double_click_adds_anchor: true, ..cx(&d, &none, &p) };
    assert_eq!(double_click_adds(&on, (150.0, 101.0), Mods::default()).map(|a| a.0), Some(inside.0));
    assert_eq!(double_click_adds(&on, (350.0, 301.0), Mods::default()).map(|a| a.0), Some(outside.0));
    assert!(DirectSelectionTool::new(false).pointer(&on, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 150.0)).is_empty(), "the fill");
    let isolated = ToolContext { isolation: Some(inner), ..on };
    assert_eq!(double_click_adds(&isolated, (150.0, 101.0), Mods::default()).map(|a| a.0), Some(inside.0), "isolated art");
    let exit = vec![Action::Exec("object.exitIsolation".into(), json!({}))];
    assert_eq!(DirectSelectionTool::new(false).pointer(&isolated, &PointerEvent::new(PointerKind::DoubleClick, 350.0, 301.0)), exit);
}

/// With the preference on, a double-click on a blend's spine point, which a press takes before the
/// path under it, adds no anchor to that path; on the same path away from the spine point it does.
/// A clipping path's segment, which a press takes over the art it clips, gets the anchor.
#[test]
fn with_the_preference_on_a_double_click_gives_way_to_spine_points_and_reaches_clipping_paths() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let key = |id: NodeId, x: f64| {
        let line = craft_geom::shapes::line(Point::new(x, 310.0), Point::new(x + 40.0, 310.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art()))
    };
    let (g, k1, k2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let b = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 100.0), key(k2, 200.0)], spec: Default::default() });
    d.insert(Some(l), 1, b).unwrap();
    let p = paint();
    let none = Selection::default();
    let on = ToolContext { double_click_adds_anchor: true, ..cx(&d, &none, &p) };
    assert_eq!(double_click_adds(&on, (130.0, 310.0), Mods::default()).map(|a| a.0), Some(k1.0), "on the line");
    assert_eq!(double_click_adds(&on, (120.0, 310.0), Mods::default()), None, "on the spine point at its center");

    let (d, _, clip, _) = doc_with_masked_square();
    let on = ToolContext { double_click_adds_anchor: true, ..cx(&d, &none, &p) };
    assert_eq!(double_click_adds(&on, (500.0, 450.0), Mods::default()).map(|a| a.0), Some(clip.0), "on the clipping path");
}

/// With Direct Selection, an Alt-click on a path selected whole adds its group on release, and
/// each further Alt-click adds the next group up, as Group Selection's clicks do, on an anchor,
/// a segment and the fill alike. The climb stops below the layer and at the isolated group.
#[test]
fn alt_clicks_on_a_path_selected_whole_add_its_groups() {
    let (d, inside, _, inner, outer) = nested_group_doc();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let add = |id: NodeId| vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))];
    let click = |cx: &ToolContext, x: f64, y: f64| {
        let mut t = DirectSelectionTool::new(false);
        let down = t.pointer(cx, &PointerEvent::new(PointerKind::Down, x, y).with_mods(alt));
        assert!(down.is_empty(), "({x}, {y}): {down:?}");
        t.pointer(cx, &PointerEvent::new(PointerKind::Up, x, y).with_mods(alt))
    };
    for (x, y) in [(100.0, 100.0), (150.0, 100.0), (150.0, 150.0)] {
        let mut s = Selection::default();
        s.set([inside]);
        assert_eq!(click(&cx(&d, &s, &p), x, y), add(inner), "({x}, {y}): the path's group");
        s.set([inside, inner]);
        assert_eq!(click(&cx(&d, &s, &p), x, y), add(outer), "({x}, {y}): the group around it");
        s.set([inside, inner, outer]);
        assert!(click(&cx(&d, &s, &p), x, y).is_empty(), "({x}, {y}): the layer is not added");
        s.set([inside, inner]);
        let isolated = ToolContext { isolation: Some(inner), ..cx(&d, &s, &p) };
        assert!(click(&isolated, x, y).is_empty(), "({x}, {y}): not the group outside isolation");
    }
}

/// In a sublayer, a Group Selection click and a Direct Selection Alt-click climb to the group
/// and stop there: the sublayer is not added.
#[test]
fn group_clicks_in_a_sublayer_stop_below_the_sublayer() {
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (sub, g, a) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    d.insert(Some(sub), 0, Node::group(g, vec![])).unwrap();
    d.insert(Some(g), 0, Node::path(a, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art())).unwrap();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let click = |s: &Selection, group: bool, mods: Mods| {
        let c = cx(&d, s, &p);
        let mut t = DirectSelectionTool::new(group);
        let down = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(mods));
        let up = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 150.0).with_mods(mods));
        [down, up].concat()
    };
    let add = |id: NodeId| vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))];
    let mut s = Selection::default();
    s.set([a]);
    assert_eq!(click(&s, true, Mods::default()), add(g), "Group Selection adds the group");
    assert_eq!(click(&s, false, alt), add(g), "an Alt-click adds the group");
    s.set([a, g]);
    assert!(click(&s, true, Mods::default()).is_empty(), "Group Selection does not add the sublayer");
    assert!(click(&s, false, alt).is_empty(), "an Alt-click does not add the sublayer");
}

/// When a group holds a sublayer, the climb stops at the sublayer: it adds neither the sublayer
/// nor the group above it.
#[test]
fn group_clicks_stop_at_a_sublayer_inside_a_group() {
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, sub, g, a) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::group(outer, vec![])).unwrap();
    d.insert(Some(outer), 0, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    d.insert(Some(sub), 0, Node::group(g, vec![])).unwrap();
    d.insert(Some(g), 0, Node::path(a, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art())).unwrap();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let click = |s: &Selection, group: bool, mods: Mods| {
        let c = cx(&d, s, &p);
        let mut t = DirectSelectionTool::new(group);
        let down = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(mods));
        let up = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 150.0).with_mods(mods));
        [down, up].concat()
    };
    let add = |id: NodeId| vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))];
    let mut s = Selection::default();
    s.set([a]);
    assert_eq!(click(&s, true, Mods::default()), add(g), "Group Selection adds the group");
    assert_eq!(click(&s, false, alt), add(g), "an Alt-click adds the group");
    s.set([a, g]);
    assert!(click(&s, true, Mods::default()).is_empty(), "Group Selection does not add the sublayer");
    assert!(click(&s, false, alt).is_empty(), "an Alt-click does not add the sublayer");
}

/// An Alt-drag from a path selected whole inside a group copies the path and adds no group, and
/// Alt+Shift-click on a segment or the fill still toggles the path, adding no group either.
#[test]
fn alt_drags_and_alt_shift_clicks_on_a_path_in_a_group_add_no_group() {
    let (d, inside, ..) = nested_group_doc();
    let p = paint();
    let mut s = Selection::default();
    s.set([inside]);
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    for (x, y) in [(100.0, 100.0), (150.0, 100.0), (150.0, 150.0)] {
        let mut t = DirectSelectionTool::new(false);
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, x, y).with_mods(alt)).is_empty());
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 20.0, y).with_mods(alt));
        assert!(matches!(a.as_slice(), [Action::Begin(_), Action::Preview(c, v)] if c == "object.transform" && v["copy"] == true), "{a:?}");
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x + 20.0, y).with_mods(alt)), vec![Action::Commit]);
    }
    let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
    for (x, y) in [(150.0, 100.0), (150.0, 150.0)] {
        let mut t = DirectSelectionTool::new(false);
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, x, y).with_mods(alt_shift));
        assert_eq!(a, vec![Action::Exec("select.toggle".into(), json!({"id": inside.0}))], "({x}, {y})");
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x, y).with_mods(alt_shift)).is_empty(), "({x}, {y})");
    }
    // Deletion still targets a straight segment without selecting its group.
    let cmd_alt = Mods { alt: true, cmd: true, ..Default::default() };
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 100.0).with_mods(cmd_alt)).is_empty());
    let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 100.0).with_mods(cmd_alt));
    assert!(
        matches!(
            actions.as_slice(),
            [Action::Exec(cmd, args)] if cmd == "path.editSegment" && args["id"] == inside.0 && args["operation"] == "delete"
        ),
        "{actions:?}"
    );
}

/// #927: a marquee across type selects the type object whole, beside the anchors it holds.
#[test]
fn marquee_selects_type_it_touches() {
    // The rectangle at (100, 100)–(200, 200) and area type at (300, 300).
    let (d, text) = doc_with_area_type();
    let rect = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    // From empty canvas across the type to inside the rectangle (its bottom-right corner).
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 450.0, 450.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 150.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 150.0));
    let items = json!([{"id": rect.0, "anchors": [[0, 2]]}, {"id": text.0, "anchors": []}]);
    // The frame's corners are inside too: they are selected with the type.
    assert_eq!(a, vec![Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"})), Action::Notify(FRAME_PICKED.into())]);
    // Away from the type, only anchors.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
    assert_eq!(a, vec![Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": rect.0, "anchors": [[0, 1]]}], "mode": "set"}))]);
}

/// A Direct Selection marquee that reaches only a linked PDF page selects the page whole and says
/// once, in the status bar, why it picks no anchor points; one that also picks a path's anchors
/// says nothing, and so does Group Selection's marquee.
#[test]
fn a_marquee_over_only_a_linked_page_says_why_it_picks_no_anchors() {
    let (mut d, rect) = doc_with_rect();
    let page = add_linked_page(&mut d, Rect::new(300.0, 100.0, 400.0, 200.0), "/art/reference.pdf");
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 365.0));
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let marquee = |t: &mut DirectSelectionTool, from: (f64, f64), to: (f64, f64)| {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, to.0, to.1))
    };
    // From the empty canvas above the page into it.
    let a = marquee(&mut DirectSelectionTool::new(false), (280.0, 80.0), (350.0, 150.0));
    assert_eq!(
        a,
        vec![
            Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": page.0, "anchors": []}], "mode": "set"})),
            Action::Status(crate::xform::LINKED_PAGE.into())
        ]
    );
    // From below the rectangle, across its bottom-right corner and into the page.
    let a = marquee(&mut DirectSelectionTool::new(false), (150.0, 250.0), (350.0, 150.0));
    assert!(!a.iter().any(|x| matches!(x, Action::Status(_))), "{a:?}");
    assert!(matches!(&a[0], Action::Exec(_, v) if v["items"][0]["id"] == rect.0), "{a:?}");
    let a = marquee(&mut DirectSelectionTool::new(true), (280.0, 80.0), (350.0, 150.0));
    assert!(!a.iter().any(|x| matches!(x, Action::Status(_))), "{a:?}");
    let a = marquee(&mut DirectSelectionTool::new(false), (280.0, 80.0), (375.0, 150.0));
    assert_eq!(
        a,
        vec![
            Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": page.0, "anchors": []}], "mode": "set"})),
            Action::Exec("guide.select".into(), json!({"indexes": [0], "toggle": true}))
        ]
    );
}

/// A Direct Selection marquee across a member of an Intertwine group selects the member's anchors,
/// as in a plain group, and not the Intertwine group whole; a Group Selection marquee selects the
/// member whole.
#[test]
fn marquee_selects_the_anchors_of_intertwine_members() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (a, b, g) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id, x| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)),
            vectorcraft_doc::Appearance::default_art(),
        ))
    };
    let intertwine = vectorcraft_doc::Node::new(g, vectorcraft_doc::NodeKind::Intertwine { children: vec![path(a, 100.0), path(b, 300.0)] });
    d.insert(Some(l), 0, intertwine).unwrap();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        // Around the first member's top-right corner.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0));
        let actions = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0));
        let items = json!([{"id": a.0, "anchors": [[0, 1]]}]);
        let want = if group {
            Action::Exec("select.set".into(), json!({"ids": [a.0]}))
        } else {
            Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"}))
        };
        assert_eq!(actions, vec![want], "group: {group}");
    }
}

/// Shift-drag a marquee: the anchors inside toggle (#483); with Group Selection, the objects it
/// touches toggle whole.
#[test]
fn shift_marquee_toggles_anchors() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 150.0).with_mods(shift));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0).with_mods(shift));
        let want = if group {
            Action::Exec("select.toggle".into(), json!({"ids": [id.0]}))
        } else {
            Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": id.0, "anchors": [[0, 1]]}], "mode": "toggle"}))
        };
        assert_eq!(a, vec![want], "group: {group}");
    }
}

/// #8047: a Group Selection marquee across part of two members of a group selects both members
/// whole, not the anchors inside it and not the group, and leaves the member it misses.
#[test]
fn a_group_selection_marquee_selects_the_members_it_touches_whole() {
    let mut d = vectorcraft_doc::Document::new(600.0, 400.0);
    let l = d.layers[0].id;
    let (g, a, b, c) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id, x: f64| {
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::rectangle(Rect::new(x, 120.0, x + 100.0, 240.0)),
            vectorcraft_doc::Appearance::default_art(),
        )
    };
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(g, vec![])).unwrap();
    for (i, (id, x)) in [(a, 100.0), (b, 250.0), (c, 400.0)].into_iter().enumerate() {
        d.insert(Some(g), i, path(id, x)).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(true);
    // From (150, 95) to (300, 265): the right side of A and the left side of B.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 95.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 265.0));
    let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 300.0, 265.0));
    let Some(Action::Exec(cmd, params)) = up.first() else { panic!("{up:?}") };
    assert_eq!(cmd, "select.set");
    let ids: BTreeSet<String> = params["ids"].as_array().unwrap().iter().map(|v| v.to_string()).collect();
    assert_eq!(ids, [json!(a.0), json!(b.0)].iter().map(|v| v.to_string()).collect());
}

/// #4890: Alt held at the press makes a Direct Selection marquee Group Selection's for the drag:
/// it selects each path it touches whole (with Shift, toggles it), not the anchors inside it, and
/// leaves the paths it misses; the Group Selection cursor stays until the release.
#[test]
fn an_alt_marquee_selects_the_paths_it_touches_whole() {
    let (d, a, _) = two_squares();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Default::default() };
    let alt_shift = Mods { shift: true, ..alt };
    for (mods, cmd) in [(alt, "select.set"), (alt_shift, "select.toggle")] {
        let mut t = DirectSelectionTool::new(false);
        // Round A's top-right corner only; B (300..400) is left out.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0).with_mods(mods));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 150.0).with_mods(mods));
        assert_eq!(t.cursor(&cx, Point::new(250.0, 150.0), mods), Cursor::GroupSelection, "{mods:?}");
        let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 150.0).with_mods(mods));
        assert_eq!(up, vec![Action::Exec(cmd.into(), json!({"ids": [a.0]}))], "{mods:?}");
    }
}

/// #4891: a press on the centre point a selected object shows (Show Center) selects it whole, and
/// a drag from there moves it by the drag as one Move; the square is unfilled, so the press finds
/// no fill there.
#[test]
fn the_centre_point_selects_and_moves_the_object_whole() {
    let (mut d, id) = doc_with_rect();
    let n = d.node_mut(id).unwrap();
    n.appearance.items.retain(|i| !matches!(i, vectorcraft_doc::AppearanceItem::Fill(_)));
    n.edit_attrs(|a| a.show_center = Some(true));
    let p = paint();
    // One anchor selected: the square shows its centre, (150, 150).
    let one = anchors_of(id, &[(0, 0)]);
    let mut t = DirectSelectionTool::new(false);
    let c = cx(&d, &one, &p);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 151.0, 149.0)), vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 151.0, 149.0)).is_empty());
    // Selected whole: the press keeps the selection and the drag moves the square.
    let mut whole = Selection::default();
    whole.set([id]);
    let c = ToolContext { smart_guides: false, ..cx(&d, &whole, &p) };
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 140.0));
    let moved = json!({"matrix": matrix_json(craft_geom::Affine::translate(Vec2::new(20.0, -10.0))), "copy": false});
    assert_eq!(a, vec![Action::Begin("Move".into()), Action::Preview("object.transform".into(), moved)]);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 170.0, 140.0)), vec![Action::Commit]);
    // Unselected, the centre isn't shown and a press there starts a marquee (with Object Selection
    // by Path Only, where the inside of the unfilled square takes no press).
    let none = Selection::default();
    let mut t = DirectSelectionTool::new(false);
    let c = ToolContext { path_only: true, ..cx(&d, &none, &p) };
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty());
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 170.0, 140.0));
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))));
    // Without it and with Select Inside Unfilled Shapes on, a press inside the unfilled square
    // selects it (#9175).
    let mut t = DirectSelectionTool::new(false);
    let c = ToolContext { unfilled_interiors: true, ..cx(&d, &none, &p) };
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)), vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
}

/// Group Selection: E pressed during a marquee drag makes it select the objects entirely inside
/// it whole, a group's member without its group. Direct Selection does not take E.
#[test]
fn e_during_a_group_selection_marquee_selects_the_objects_inside() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let rect = |id, r| Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art());
    let (g, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 1, Node::group(g, vec![])).unwrap();
    d.insert(Some(g), 0, rect(a, Rect::new(100.0, 220.0, 120.0, 240.0))).unwrap();
    d.insert(Some(g), 1, rect(b, Rect::new(100.0, 300.0, 120.0, 320.0))).unwrap();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let e = ToolKey::Letter('e');
    let drag = |group: bool, mods: Mods| {
        let mut t = DirectSelectionTool::new(group);
        assert!(!t.claims_key(&cx, e), "no marquee yet");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 50.0).with_mods(mods));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 250.0).with_mods(mods));
        assert_eq!(t.claims_key(&cx, e), group);
        t.key(&cx, e, Mods::default());
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 300.0, 250.0).with_mods(mods))
    };
    assert_eq!(drag(true, Mods::default()), vec![Action::Exec("select.set".into(), json!({"ids": [id.0, a.0]}))]);
    let shift = Mods { shift: true, ..Default::default() };
    assert_eq!(drag(true, shift), vec![Action::Exec("select.toggle".into(), json!({"ids": [id.0, a.0]}))]);
    // Direct Selection's marquee still selects the anchors inside it.
    let anchors = |id: NodeId, list: Value| json!({"id": id.0, "anchors": list});
    let all = json!([[0, 0], [0, 1], [0, 2], [0, 3]]);
    assert_eq!(
        drag(false, Mods::default()),
        vec![Action::Exec("select.anchorsMany".into(), json!({"items": [anchors(id, all.clone()), anchors(a, all)], "mode": "set"}))]
    );
}

/// An open path from (100, 300) to (200, 300) arching up through (150, 262.5).
fn arch_doc() -> (vectorcraft_doc::Document, NodeId) {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false);
    sp.anchors[0].h_out = Point::new(100.0, 250.0);
    sp.anchors[1].h_in = Point::new(200.0, 250.0);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    (d, id)
}

/// A preview must offer the same target that takes the press, including overlapping controls.
#[test]
fn segment_preview_yields_to_corner_widgets_and_ruler_guides() {
    let (mut d, rect) = doc_with_rect();
    let layer = d.layers[0].id;
    let curve = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(60.0, 110.0), Point::new(160.0, 110.0)], false);
    sp.anchors[0].h_out = Point::new(80.0, 90.0);
    sp.anchors[1].h_in = Point::new(140.0, 130.0);
    d.insert(Some(layer), 1, Node::path(curve, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selection = Selection::default();
    selection.set([rect]);
    let paint = paint();
    let c = cx(&d, &selection, &paint);
    let at = Point::new(110.0, 110.0);
    for mods in [Mods { shift: true, alt: true, ..Mods::default() }, Mods { cmd: true, alt: true, ..Mods::default() }] {
        let mut t = DirectSelectionTool::new(false);
        let no_widgets = ToolContext { corner_widgets: false, ..c };
        assert!(t.segment_edit_at(&no_widgets, at, mods).is_some(), "the curve is editable without the widget");
        let mut shared = DirectSelectionTool::shared_points();
        let hidden = ToolContext { edges: false, ..no_widgets };
        let hover = PointerEvent::new(PointerKind::Move, at.x, at.y).with_mods(mods);
        shared.pointer(&ToolContext { edges: true, ..no_widgets }, &hover);
        assert!(shared.edge_hover.is_some());
        shared.pointer(&hidden, &hover);
        assert!(shared.edge_hover.is_none());
        assert!(shared.segment_hover.is_some());
        assert!(t.segment_edit_at(&c, at, mods).is_none(), "the widget takes priority over the curve");
        assert!(!t.keeps_cmd_press(&c, at, mods), "the segment must not retain the command press");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y).with_mods(mods));
        assert!(t.segment_hover.is_none());
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
        assert!(matches!(t.state, State::Corner(_)));
        let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(mods));
        assert!(matches!(actions.as_slice(), [Action::Exec(cmd, _)] if cmd == "object.setLiveShape"), "{actions:?}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
        t.key(&c, ToolKey::Escape, mods);
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(mods)).is_empty());
    }
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, at.x));
    let c = ToolContext { corner_widgets: false, ..cx(&d, &selection, &paint) };
    let mods = Mods { alt: true, cmd: true, ..Mods::default() };
    let mut t = DirectSelectionTool::new(false);
    assert!(t.segment_edit_at(&ToolContext { guides_pickable: false, ..c }, at, mods).is_some());
    assert!(t.segment_edit_at(&c, at, mods).is_none(), "the ruler guide takes priority too");
    let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
    assert!(matches!(actions.as_slice(), [Action::Exec(cmd, _)] if cmd == "guide.select"), "{actions:?}");
    assert!(
        !t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(mods))
            .iter()
            .any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "path.editSegment"))
    );
}

#[test]
fn segment_preview_yields_to_text_mesh_and_blend_controls() {
    let (brackets, text) = doc_with_path_type();
    let (frame, area) = doc_with_area_type();
    let (mut mesh, mesh_id) = doc_with_rect();
    let grid = vectorcraft_doc::live::GradientMesh::from_surface(2, 2, &|u, v| Point::new(300.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| {
        vectorcraft_color::Color::WHITE
    });
    mesh.node_mut(mesh_id).unwrap().kind = NodeKind::Mesh(grid);
    let (mut blend, blend_id, _) = blend_doc();
    let mut spine = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(210.0, 310.0)], false);
    spine.bend_segment(0, 0.5, Vec2::new(0.0, 20.0));
    let handle = spine.anchors[0].h_out;
    let NodeKind::Blend { spec, .. } = &mut blend.node_mut(blend_id).unwrap().kind else { panic!("blend") };
    (spec.spine, spec.key_anchors) = (Some(PathData::single(spine)), vec![0, 1]);
    for (name, mut d, owner, at, picked_spine) in [
        ("bracket", brackets, text, Point::new(400.0, 290.0), None),
        ("frame", frame, area, Point::new(360.0, 300.0), None),
        ("mesh", mesh, mesh_id, Point::new(350.0, 150.0), None),
        ("spine point", blend.clone(), blend_id, Point::new(110.0, 310.0), None),
        ("spine handle", blend.clone(), blend_id, handle, Some((blend_id, 0))),
        ("spine segment", blend, blend_id, Point::new(160.0, 330.0), None),
    ] {
        let curve = d.alloc_id();
        let mut sp = craft_geom::SubPath::polyline(&[at + Vec2::new(-50.0, 0.0), at + Vec2::new(50.0, 0.0)], false);
        sp.anchors[0].h_out = at + Vec2::new(-30.0, -20.0);
        sp.anchors[1].h_in = at + Vec2::new(30.0, 20.0);
        let layer = d.layers[0].id;
        d.insert(
            Some(layer),
            d.layers[0].children().map_or(0, |children| children.len()),
            Node::path(curve, PathData::single(sp), vectorcraft_doc::Appearance::default_art()),
        )
        .unwrap();
        let mut selection = Selection::default();
        selection.set([owner]);
        let paint = paint();
        for mods in [Mods { shift: true, alt: true, ..Mods::default() }, Mods { cmd: true, alt: true, ..Mods::default() }] {
            let c = cx(&d, &selection, &paint);
            let mut t = DirectSelectionTool::new(false);
            t.spine = picked_spine;
            assert!(t.segment_edit_at(&c, at, mods).is_none(), "{name}");
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
            assert!(!matches!(t.state, State::SegmentEdit { .. }), "{name}");
            t.key(&c, ToolKey::Escape, mods);
            let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(mods));
            assert!(!actions.iter().any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "path.editSegment")), "{name}: {actions:?}");
        }
        d.remove(owner).unwrap();
        let c = cx(&d, &selection, &paint);
        let mods = Mods { shift: true, alt: true, ..Mods::default() };
        assert!(DirectSelectionTool::new(false).segment_edit_at(&c, at, mods).is_some(), "without {name}, the curve is editable");
    }
}

#[test]
fn segment_preview_rejects_stale_indices_and_missing_geometry() {
    let (mut d, id) = arch_doc();
    let selection = Selection::default();
    let paint = paint();
    let mods = Mods { shift: true, alt: true, ..Mods::default() };
    let c = cx(&d, &selection, &paint);
    let target = DirectSelectionTool::new(false).segment_edit_at(&c, Point::new(150.0, 262.5), mods).unwrap();
    assert!(target.overlay(&c).is_some());
    for revision in [(0, 1), (1, 0)] {
        assert!(target.overlay(&ToolContext { revision, ..c }).is_none());
    }
    assert!(target.overlay(&ToolContext { outline: true, ..c }).is_none(), "Outline view was switched on since");
    assert!(target.overlay(&ToolContext { isolation: Some(id), ..c }).is_none(), "the path was isolated since");
    let mut invalid = target;
    invalid.segment = 99;
    assert!(invalid.overlay(&c).is_none());
    invalid = target;
    invalid.subpath = 99;
    assert!(invalid.overlay(&c).is_none());
    d.remove(id).unwrap();
    assert!(target.overlay(&cx(&d, &selection, &paint)).is_none());
}

/// A segment hidden by trimming loses its preview and cannot be edited by a pending click.
#[test]
fn segment_edit_expires_when_trimming_hides_the_segment() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let (doc, a, b) = doc_with_stroke_lobe_clip();
    let (selection, paint) = (Selection::default(), paint());
    let cx = cx(&doc, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);
    let at = a.midpoint(b);
    let mods = Mods { cmd: true, alt: true, ..Default::default() };
    let event = |kind| PointerEvent::new(kind, at.x, at.y).with_mods(mods);
    let hover = with_trim_inner_lobes(false, || {
        let target = tool.segment_edit_at(&cx, at, mods).unwrap();
        assert!(target.overlay(&cx).is_some());
        assert!(tool.pointer(&cx, &event(PointerKind::Down)).is_empty());
        assert!(matches!(tool.state, State::SegmentEdit { .. }));
        target
    });
    with_trim_inner_lobes(true, || {
        assert!(tool.segment_edit_at(&cx, at, mods).is_none());
        assert!(hover.overlay(&cx).is_none());
        assert!(tool.pointer(&cx, &event(PointerKind::Up)).is_empty());
        assert!(matches!(tool.state, State::Idle));
    });
}

/// The mark on an anchor that a clipping mask hides goes when Outline view or the isolation that showed
/// the anchor ends, before the pointer moves again.
#[test]
fn the_mark_on_a_hidden_anchor_goes_with_the_view_that_showed_it() {
    let (d, g, _, _) = doc_with_masked_square();
    let (s, p) = (Selection::default(), paint());
    let normal = cx(&d, &s, &p);
    let corner = Point::new(350.0, 350.0);
    for (c, name) in [(ToolContext { outline: true, ..normal }, "Outline view"), (ToolContext { isolation: Some(g), ..normal }, "isolation")] {
        let mut t = DirectSelectionTool::new(false);
        let over = PointerEvent::new(PointerKind::Move, corner.x, corner.y);
        t.pointer(&c, &over);
        assert_eq!(hover_mark(&t, &c), Some(corner), "{name}");
        assert_eq!(hover_mark(&t, &normal), None, "after {name} ends");
        t.pointer(&normal, &over);
        assert_eq!(hover_mark(&t, &normal), None, "the mask hides the anchor");
    }
}

/// The anchor ring and the handle label under a resting pointer go when stroke trimming is switched,
/// which can change what a clipping mask shows.
#[test]
fn hover_marks_go_when_stroke_trimming_is_switched() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let (d, arch) = arch_doc();
    let paint = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &whole, &paint) };
    let label = |t: &DirectSelectionTool| t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "handle"));
    let mut t = DirectSelectionTool::new(false);
    let shown = with_trim_inner_lobes(false, || {
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 101.0, 251.0));
        label(&t)
    });
    assert!(shown && !with_trim_inner_lobes(true, || label(&t)), "the handle label");

    let anchor = Point::new(100.0, 300.0);
    let mark = with_trim_inner_lobes(false, || {
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, anchor.x, anchor.y));
        hover_mark(&t, &c)
    });
    assert_eq!(mark, Some(anchor));
    assert_eq!(with_trim_inner_lobes(true, || hover_mark(&t, &c)), None, "the anchor ring");
}

/// A pending click on a segment does nothing when it is let go with Outline view or isolation changed
/// since the press.
#[test]
fn pending_segment_edit_expires_when_outline_view_or_isolation_changes() {
    let (d, arch) = arch_doc();
    let (selection, paint) = (Selection::default(), paint());
    let c = cx(&d, &selection, &paint);
    let mods = Mods { cmd: true, alt: true, ..Mods::default() };
    let event = |kind| PointerEvent::new(kind, 150.0, 262.5).with_mods(mods);
    let release = |released: &ToolContext| {
        let mut t = DirectSelectionTool::new(false);
        assert!(t.pointer(&c, &event(PointerKind::Down)).is_empty());
        let up = t.pointer(released, &event(PointerKind::Up));
        assert!(matches!(t.state, State::Idle));
        up
    };
    let same = release(&c);
    assert!(matches!(same.as_slice(), [Action::Exec(cmd, _)] if cmd == "path.editSegment"), "{same:?}");
    assert_eq!(release(&ToolContext { outline: true, ..c }), vec![], "Outline view");
    assert_eq!(release(&ToolContext { isolation: Some(arch), ..c }), vec![], "isolation");
}

#[test]
fn pending_segment_edit_rejects_changed_document_identity_or_revision() {
    let (d, _) = arch_doc();
    let selection = Selection::default();
    let paint = paint();
    let c = cx(&d, &selection, &paint);
    for revision in [(0, 1), (1, 0)] {
        for kind in [PointerKind::Up, PointerKind::Drag] {
            for mods in [Mods { shift: true, alt: true, ..Mods::default() }, Mods { cmd: true, alt: true, ..Mods::default() }] {
                let mut t = DirectSelectionTool::new(false);
                let event = |kind, x| PointerEvent::new(kind, x, 262.5).with_mods(mods);
                assert!(t.pointer(&c, &event(PointerKind::Down, 150.0)).is_empty());
                assert!(matches!(t.state, State::SegmentEdit { .. }));
                let changed = ToolContext { revision, ..c };
                let x = if kind == PointerKind::Drag { 182.0 } else { 150.0 };
                assert!(t.pointer(&changed, &event(kind, x)).is_empty(), "stale {kind:?} at {revision:?}");
                assert!(matches!(t.state, State::Idle));
                assert!(t.pointer(&changed, &event(PointerKind::Up, x)).is_empty());
                t.pointer(&changed, &event(PointerKind::Down, 150.0));
                let actions = t.pointer(&changed, &event(PointerKind::Up, 150.0));
                assert!(matches!(actions.as_slice(), [Action::Exec(cmd, _)] if cmd == "path.editSegment"));
            }
        }
    }
}

#[test]
fn group_selection_modified_segment_clicks_keep_the_group_gesture() {
    let (d, _) = arch_doc();
    let selection = Selection::default();
    let paint = paint();
    let c = cx(&d, &selection, &paint);
    for mods in [Mods { shift: true, alt: true, ..Mods::default() }, Mods { cmd: true, alt: true, ..Mods::default() }] {
        let mut t = DirectSelectionTool::new(true);
        let at = Point::new(150.0, 262.5);
        assert!(t.segment_edit_at(&c, at, mods).is_none());
        let actions = t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
        assert!(matches!(t.state, State::MoveObject { .. }), "{actions:?}");
        let release = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(mods));
        assert!(!actions.iter().chain(&release).any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "path.editSegment")));
    }
}

/// #1743: Escape mid-drag cancels it; the release after it does nothing more.
#[test]
fn escape_cancels_a_drag() {
    let (d, _) = arch_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 262.5));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 240.0));
    assert!(t.busy());
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(!t.busy());
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 220.0)), vec![]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 220.0)), vec![]);
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![], "nothing to cancel");
}

/// Escape also cancels a corner widget drag and a drag of the brackets of type on a path, and
/// the release after it does nothing. After a press on a widget that has not moved, Escape drops
/// the press, so its release selects no corner.
#[test]
fn escape_cancels_a_corner_widget_or_bracket_drag() {
    let p = paint();
    let (d, rect) = doc_with_rect();
    let mut s = Selection::default();
    s.set([rect]);
    let corners = cx(&d, &s, &p);
    let (d2, text) = doc_with_path_type();
    let mut s2 = Selection::default();
    s2.add(text);
    let brackets = cx(&d2, &s2, &p);
    // (what, its context, the press, the drag's first step)
    for (what, c, from, to) in [
        ("corner widget", &corners, Point::new(110.0, 110.0), Point::new(120.0, 120.0)),
        ("bracket", &brackets, Point::new(400.0, 290.0), Point::new(340.0, 290.0)),
    ] {
        let mut t = DirectSelectionTool::new(false);
        assert!(t.pointer(c, &PointerEvent::new(PointerKind::Down, from.x, from.y)).is_empty(), "{what}");
        let a = t.pointer(c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        assert!(matches!(a.first(), Some(Action::Begin(_))), "{what}: {a:?}");
        assert!(t.busy(), "{what}");
        assert_eq!(t.key(c, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}: Escape cancels the drag");
        assert!(!t.busy(), "{what}");
        assert!(t.pointer(c, &PointerEvent::new(PointerKind::Drag, to.x - 5.0, to.y)).is_empty(), "{what}: the drag is over");
        assert!(t.pointer(c, &PointerEvent::new(PointerKind::Up, to.x - 5.0, to.y)).is_empty(), "{what}: the release does nothing");
    }
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&corners, &PointerEvent::new(PointerKind::Down, 110.0, 110.0));
    assert_eq!(t.key(&corners, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&corners, &PointerEvent::new(PointerKind::Up, 110.0, 110.0)).is_empty(), "the click selects no corner");
}

#[test]
fn a_press_on_a_turned_blend_key_selects_its_drawn_segment() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, BlendOrientation, BlendSpacing, BlendSpec, Document};

    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let (blend, lead, first, last) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let bar = |id, y: f64| {
        let path = polyline(&[(70.0, y - 10.0), (130.0, y - 10.0), (130.0, y + 10.0), (70.0, y + 10.0)], true);
        Arc::new(Node::path(id, path, Appearance::default_art()))
    };
    // The spine leaves the leading key to the right and runs down through the two bars.
    let mut lead = Node::clone(&bar(lead, -100.0));
    lead.transform(Affine::translate((-300.0, 0.0)), false);
    let spec = BlendSpec {
        spacing: BlendSpacing::Steps(1),
        orientation: BlendOrientation::AlignToPath,
        spine: Some(polyline(&[(-200.0, -100.0), (100.0, -100.0), (100.0, 100.0), (100.0, 300.0)], false)),
        key_anchors: vec![0, 2, 3],
        ..Default::default()
    };
    let blend = Node::new(blend, NodeKind::Blend { children: vec![Arc::new(lead), bar(first, 100.0), bar(last, 300.0)], spec: Box::new(spec) });
    // The leading key, a step, then the first bar.
    let drawn = vectorcraft_doc::live::expand_live(&blend);
    let drawn_path = drawn[2].path_data().unwrap();
    let short_side = 1;
    let end = drawn_path.subpaths[0].segment(short_side);
    let at = end.p0.lerp(end.p3, 0.5);
    d.insert(Some(layer), 0, blend).unwrap();

    let stored = d.node(first).unwrap().path_data().unwrap();
    let (_, nearest, ..) = stored.nearest(at).unwrap();
    assert!(matches!(nearest, 0 | 2), "the canvas point is nearest a stored long side");
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let actions = DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(actions, vec![Action::Exec("select.segments".into(), json!({"id": first.0, "segments": [[0, short_side]]}))]);
}

/// The bar (70, 90)–(130, 110) as a blend key turned a quarter turn about its center: the document,
/// the bar and the transform from where it is stored to where it is drawn.
fn turned_bar() -> (vectorcraft_doc::Document, NodeId, Affine) {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let path = polyline(&[(70.0, 90.0), (130.0, 90.0), (130.0, 110.0), (70.0, 110.0)], true);
    let m = add_turned_blend_key(&mut d, Node::path(id, path, vectorcraft_doc::Appearance::default_art()));
    (d, id, m)
}

#[test]
fn releasing_alt_moves_the_turned_original_with_its_neighbor() {
    let (mut doc, bar, transform) = turned_bar();
    let neighbor = doc.alloc_id();
    let layer = doc.layers[0].id;
    let at = transform * Point::new(70.0, 90.0);
    let path = polyline(&[(at.x, at.y), (150.0, 50.0)], false);
    doc.insert(Some(layer), 0, Node::path(neighbor, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selection = Selection::default();
    selection.set([bar]);
    let paint = paint();
    let c = ToolContext { smart_guides: false, snap_to_point: false, allow_snapping: false, ..cx(&doc, &selection, &paint) };
    let mut tool = DirectSelectionTool::shared_points();
    let start = Point::new(100.0, 100.0);
    let drag = PointerEvent::new(PointerKind::Drag, 120.0, 100.0).with_mods(Mods { alt: true, ..Mods::default() });
    let out = tool.drag_move_object(&c, &drag, drag.pos, (start, None, start, false, false));
    let Some(Action::Preview(command, params)) = out.last() else { panic!("{out:?}") };
    assert_eq!((command.as_str(), &params["copy"], &params["drawn"]), ("object.transform", &json!(true), &json!(true)));

    let mut previewed = doc.clone();
    let copy = previewed.alloc_id();
    let path = craft_geom::shapes::rectangle(Rect::new(110.0, 70.0, 130.0, 130.0));
    previewed.insert(Some(layer), 0, Node::path(copy, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut copies = Selection::default();
    copies.set([copy]);
    let c = ToolContext { doc: &previewed, selection: &copies, interaction_doc: Some(&doc), interaction_base: Some((&selection, 0)), ..c };
    let out = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 110.0));
    assert_eq!(
        out,
        [Action::Preview(
            "path.moveAnchors".into(),
            json!({"dx": 30.0, "dy": 10.0, "drawn": true, "with": [{"id": neighbor, "anchors": [[0, 0]], "select": false}]}),
        )]
    );
}

/// With a blend and anchors of its turned key selected, Snap to Grid goes by the box round both where
/// they are drawn, (-210, -110)–(110, 130), and not by the anchors' stored place, 20 pt to the right.
#[test]
fn a_blend_moved_with_anchors_of_its_turned_key_snaps_by_the_drawn_box() {
    let (mut d, bar, _) = turned_bar();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 70.0, subdivisions: 1 };
    let mut s = anchors_of(bar, &[(0, 1), (0, 2)]);
    s.objects.insert(0, d.parent_of(bar).unwrap());
    let p = paint();
    let c = ToolContext { snap_to_grid: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let snap = PointSnap::moving(&c, || Targets::for_move(&c, &s.objects));
    // The left side goes back to the gridline it is on, and the bottom goes on to y = 140.
    let (moved, _) = partial_grid(&c).snap_grid_only(&c, &snap, Point::new(100.0, 130.0), Vec2::new(8.0, 0.0), false);
    assert!((moved - Vec2::new(0.0, 10.0)).hypot() < 1e-6, "{moved:?}");
}

/// The offset on the canvas (`drawn`) a drag's last preview sends.
fn previewed_offset(actions: &[Action], cmd: &str) -> Vec2 {
    match actions.last() {
        Some(Action::Preview(c, v)) if c == cmd && v["drawn"] == true => Vec2::new(v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap()),
        _ => panic!("no {cmd} preview: {actions:?}"),
    }
}

/// A marquee, the search for lone anchors and the list of a selected group's parts find what a
/// turned blend key holds where it is drawn, and look the key up no more often for forty paths than
/// for one.
#[test]
fn walks_read_a_turned_blend_key_as_often_whatever_it_holds() {
    let lookups = |count: u32| {
        let (d, group, rows, mesh) = doc_with_turned_rows(count);
        let (none, p) = (Selection::default(), paint());
        let c = cx(&d, &none, &p);
        let read = || drawn::OBJECT_READS.get();
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 60.0, 125.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 140.0, 135.0));
        let before = read();
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 140.0, 135.0));
        let marquee = read() - before;
        let mut items: Vec<Value> = rows.iter().map(|id| json!({"id": id.0, "anchors": [[0, 1]]})).collect();
        items.push(json!({"id": mesh.0, "anchors": []}));
        assert_eq!(a, [Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"}))]);

        let before = read();
        assert!(lone_anchor_near(&c, Point::new(110.0, 80.0), 1.0, None), "the first path's, where it is drawn");
        let lone = read() - before;
        assert!(!lone_anchor_near(&c, Point::new(80.0, 90.0), 1.0, None), "where it is stored");

        let mut s = Selection::default();
        s.add(group);
        let before = read();
        let boxes = selected_part_boxes(&cx(&d, &s, &p));
        let parts = read() - before;
        assert_eq!(boxes.iter().map(|(id, _)| *id).collect::<Vec<_>>(), rows.iter().rev().copied().collect::<Vec<_>>());
        let first = boxes[boxes.len() - 1].1;
        assert!((first.origin() - Point::new(110.0, 70.0)).hypot() < 1e-6 && (first.height() - 60.0).abs() < 1e-6, "{first:?}");
        [marquee, lone, parts]
    };
    assert_eq!(lookups(40), lookups(1));
}

/// A press on a turned blend key's edge holds the drawn edge, the point that snaps.
#[test]
fn a_press_on_a_turned_blend_key_holds_its_drawn_edge() {
    let (d, bar, m) = turned_bar();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    // The stored right edge is drawn as the bottom edge.
    let edge = m * Point::new(130.0, 100.0);
    let press = edge + Vec2::new(0.0, 0.25);
    let h = hit_test(&d, press, c.selection_hit_options()).unwrap();
    assert_eq!(h.leaf, bar);
    let held = hold_point(&c, &h, press);
    assert!(held.distance(edge) < 1e-6, "{held:?} is not on the drawn edge at {edge:?}");
}

/// A drag of a turned blend key's segment follows the pointer where the key is drawn.
#[test]
fn a_segment_drag_on_a_turned_blend_key_follows_the_pointer() {
    let drag = Vec2::new(20.0, 0.0);
    let p = paint();
    let dragged = |d: &vectorcraft_doc::Document, s: &Selection, at: Point| {
        let c = cx(d, s, &p);
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let to = at + drag;
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y))
    };
    let (d, bar, m) = turned_bar();
    let mut edge = anchors_of(bar, &[(0, 1), (0, 2)]);
    edge.segments.insert(bar, [(0, 1)].into_iter().collect());
    let moved = previewed_offset(&dragged(&d, &edge, m * Point::new(130.0, 100.0)), "path.moveAnchors");
    assert!((moved - drag).hypot() < 1e-6, "a straight segment moves by {moved:?}");

    // A curve whose box is centered on (100, 100).
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(70.0, 115.0), Point::new(130.0, 115.0)], false);
    sp.anchors[0].h_out = Point::new(70.0, 75.0);
    sp.anchors[1].h_in = Point::new(130.0, 75.0);
    let m = add_turned_blend_key(&mut d, Node::path(id, PathData::single(sp), vectorcraft_doc::Appearance::default_art()));
    let bent = previewed_offset(&dragged(&d, &Selection::default(), m * Point::new(100.0, 85.0)), "path.reshapeSegment");
    assert!((bent - drag).hypot() < 1e-6, "a curved segment bends by {bent:?}");
}

/// With Snap to Grid, a drag of a turned blend key's segment lands the anchors it draws, and not
/// the point held, on the 9 pt grid: the drawn edge (90, 130)–(110, 130) goes to (108, 135)–(128, 135).
#[test]
fn a_segment_drag_on_a_turned_blend_key_lands_its_drawn_anchors_on_the_grid() {
    let (d, bar, m) = turned_bar();
    let p = paint();
    let mut s = anchors_of(bar, &[(0, 1), (0, 2)]);
    s.segments.insert(bar, [(0, 1)].into_iter().collect());
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let at = m * Point::new(130.0, 100.0);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y + 3.0));
    let moved = previewed_offset(&a, "path.moveAnchors");
    assert!((moved - Vec2::new(18.0, 5.0)).hypot() < 1e-6, "{moved:?}");
}

/// The anchors and handles of a turned blend key are picked, marked and dragged where the key is
/// drawn, not where it is stored, and the drags send canvas coordinates.
#[test]
fn anchors_and_handles_of_a_turned_blend_key_are_picked_where_they_are_drawn() {
    let (mut d, bar, m) = turned_bar();
    let p = paint();
    let whole = anchors_of(bar, &[]);
    let press = |d: &vectorcraft_doc::Document, s: &Selection, at: Point| {
        DirectSelectionTool::new(false).pointer(&cx(d, s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y))
    };
    let corner = Point::new(130.0, 90.0);
    let picked = |actions: &[Action]| {
        actions.iter().any(|a| matches!(a, Action::Exec(c, v) if c.starts_with("select.anchors") && v.to_string().contains("[[0,1]]")))
    };
    let at = press(&d, &whole, m * corner);
    assert!(picked(&at), "the drawn corner: {at:?}");
    let away = press(&d, &whole, corner);
    assert!(!picked(&away), "the stored corner, where nothing is drawn: {away:?}");

    // A marquee round the drawn bottom edge takes its two anchors.
    let none = Selection::default();
    let c = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 85.0, 140.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 115.0, 125.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 115.0, 125.0));
    let items = a.iter().find_map(|a| match a {
        Action::Exec(c, v) if c == "select.anchorsMany" => Some(v["items"].clone()),
        _ => None,
    });
    assert_eq!(items, Some(json!([{"id": bar.0, "anchors": [[0, 1], [0, 2]]}])), "{a:?}");

    // The handle of a selected anchor.
    let end = Point::new(130.0, 70.0);
    if let Some(NodeKind::Path { path, .. }) = d.node_mut(bar).map(|n| &mut n.kind) {
        path.subpaths[0].anchors[1].h_out = end;
    }
    let m = drawn_transform(&d, bar);
    let (one, from) = (anchors_of(bar, &[(0, 1)]), m * end);
    let c = cx(&d, &one, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y)), vec![Action::Begin("Reshape".into())]);
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, from.x + 12.0, from.y + 7.0));
    let Some(Action::Preview(cmd, v)) = a.last() else { panic!("{a:?}") };
    assert_eq!((cmd.as_str(), &v["anchor"], &v["which"], &v["drawn"]), ("path.setHandle", &json!(1), &json!("out"), &json!(true)));
    let to = Point::new(v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap());
    assert!(to.distance(from + Vec2::new(12.0, 7.0)) < 1e-6, "{to:?}");
}

/// One drag over anchors of a turned blend key and of a path no blend moves sends one canvas
/// offset; a drag of that path alone sends the same params as ever.
#[test]
fn anchors_of_a_turned_blend_key_and_another_path_drag_by_the_canvas_offset() {
    let (mut d, bar, _) = turned_bar();
    let (layer, plain) = (d.layers[0].id, d.alloc_id());
    let square = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 340.0, 340.0));
    d.insert(Some(layer), 0, Node::path(plain, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let drag = |s: &Selection| {
        let c = cx(&d, s, &p);
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 320.0, 311.0))
    };
    let alone = anchors_of(plain, &[(0, 0)]);
    assert_eq!(drag(&alone).last(), Some(&Action::Preview("path.moveAnchors".into(), json!({"dx": 20.0, "dy": 11.0}))));
    let mut both = alone.clone();
    both.objects.push(bar);
    both.anchors.insert(bar, [(0, 1), (0, 2)].into_iter().collect());
    let moved = previewed_offset(&drag(&both), "path.moveAnchors");
    assert!((moved - Vec2::new(20.0, 11.0)).hypot() < 1e-6, "{moved:?}");
}

/// A double-click adds no anchor on a turned blend key's drawn corner, and adds one on its drawn
/// edge.
#[test]
fn a_double_click_on_a_turned_blend_keys_drawn_corner_adds_no_anchor() {
    let (d, bar, m) = turned_bar();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { double_click_adds_anchor: true, ..cx(&d, &s, &p) };
    let double_click = |at: Point| DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
    assert_eq!(double_click(m * Point::new(130.0, 110.0)), vec![], "the drawn corner");
    let edge = double_click(m * Point::new(130.0, 100.0));
    assert!(
        matches!(edge.as_slice(), [Action::Exec(cmd, v)] if cmd == "path.insertAnchor" && v["id"] == bar.0 && v["segment"] == 1),
        "the drawn edge: {edge:?}"
    );
}

/// The segment a Cmd+Alt press would delete is marked where a turned blend key draws it.
#[test]
fn the_segment_to_edit_on_a_turned_blend_key_is_marked_where_it_is_drawn() {
    let (d, _, m) = turned_bar();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mods = Mods { alt: true, cmd: true, ..Default::default() };
    let target = DirectSelectionTool::new(false).segment_edit_at(&c, m * Point::new(130.0, 100.0), mods).unwrap();
    let Some(Overlay::Path { path, .. }) = target.overlay(&c) else { panic!("no mark") };
    let (marked, drawn) = (path.bounding_box(), Rect::from_points(m * Point::new(130.0, 90.0), m * Point::new(130.0, 110.0)));
    assert!((marked.center() - drawn.center()).hypot() < 1e-6 && (marked.width() - drawn.width()).abs() < 1e-6, "{marked:?}");
}

/// A press on a turned blend key that is an instance of a dynamic symbol picks the object drawn
/// under the pointer, and one on a gradient mesh picks and drags the points drawn there.
#[test]
fn a_press_on_a_turned_blend_key_picks_the_symbol_part_and_mesh_point_drawn_there() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Symbol};
    let (s, p) = (Selection::default(), paint());

    let mut d = Document::new(500.0, 500.0);
    let square =
        |x: f64| Arc::new(Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(x, -10.0, x + 20.0, 10.0)), Appearance::default_art()));
    d.symbols.push(Symbol { dynamic: true, name: "Pair".into(), art: Arc::new(Node::group(NodeId(0), vec![square(-30.0), square(10.0)])) });
    let id = d.alloc_id();
    let xf = Affine::translate((100.0, 100.0));
    let m = add_turned_blend_key(&mut d, Node::new(id, NodeKind::SymbolInstance { symbol: "Pair".into(), xf }));
    for (i, x) in [80.0, 120.0].into_iter().enumerate() {
        let at = m * Point::new(x, 100.0);
        let a = DirectSelectionTool::new(false).pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert_eq!(a, vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": [i]}))]);
    }

    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let grid = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(70.0 + 60.0 * u, 90.0 + 20.0 * v), &|_, _| {
        vectorcraft_color::Color::WHITE
    });
    let corner = Point::new(130.0, 90.0);
    let index = grid.points.iter().position(|q| q.p.distance(corner) < 1e-6).unwrap();
    let m = add_turned_blend_key(&mut d, Node::new(id, NodeKind::Mesh(grid)));
    let c = ToolContext { highlight_anchors: true, ..cx(&d, &s, &p) };
    let at = m * corner;
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert!(hover_mark(&t, &c).is_some_and(|q| q.distance(at) < 1e-6), "the point is marked where it is drawn");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y));
    let Some(Action::Preview(cmd, v)) = a.last() else { panic!("{a:?}") };
    assert_eq!((cmd.as_str(), &v["id"], &v["index"]), ("object.mesh.movePoint", &json!(id.0), &json!(index)));
    let to = Point::new(v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap());
    assert!(v["drawn"] == true && to.distance(at + Vec2::new(20.0, 0.0)) < 1e-6, "{v}");
}

/// Points of a turned blend key's mesh picked with those of a mesh no blend moves drag together by
/// the pointer's offset on the canvas.
#[test]
fn mesh_points_of_a_turned_blend_key_and_another_mesh_drag_by_the_canvas_offset() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let (plain_at, plain) = (Point::new(300.0, 300.0), add_mesh_at(&mut d, Point::new(300.0, 300.0)));
    let id = d.alloc_id();
    let grid = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(70.0 + 60.0 * u, 90.0 + 20.0 * v), &|_, _| {
        vectorcraft_color::Color::WHITE
    });
    let m = add_turned_blend_key(&mut d, Node::new(id, NodeKind::Mesh(grid)));
    let mut s = Selection::default();
    s.set([plain, id]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    for kind in [PointerKind::Down, PointerKind::Up] {
        t.pointer(&c, &PointerEvent::new(kind, plain_at.x, plain_at.y));
    }
    let shift = Mods { shift: true, ..Default::default() };
    let at = m * Point::new(130.0, 90.0);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y).with_mods(shift));
    assert!(matches!(a.last(), Some(Action::Preview(_, v)) if v["items"].as_array().is_some_and(|items| items.len() == 2)), "{a:?}");
    let moved = previewed_offset(&a, "object.mesh.movePoints");
    assert!((moved - Vec2::new(20.0, 0.0)).hypot() < 1e-6, "{moved:?}");
}

/// A Shift-drag with the Mesh tool slides a point of a turned key along the mesh line drawn nearest
/// the pointer.
#[test]
fn a_mesh_point_of_a_turned_blend_key_slides_along_its_drawn_line() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let grid = vectorcraft_doc::live::GradientMesh::from_surface(4, 4, &|u, v| Point::new(70.0 + 60.0 * u, 90.0 + 20.0 * v), &|_, _| {
        vectorcraft_color::Color::WHITE
    });
    let m = add_turned_blend_key(&mut d, Node::new(id, NodeKind::Mesh(grid)));
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = crate::meshblend::MeshTool::default();
    let shift = Mods { shift: true, ..Default::default() };
    let (at, to) = (m * Point::new(85.0, 95.0), m * Point::new(85.0, 98.5));
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(shift));
    let Some(Action::Preview(cmd, v)) = a.last() else { panic!("{a:?}") };
    assert_eq!((cmd.as_str(), &v["index"], &v["line"], &v["drawn"]), ("object.mesh.slidePoint", &json!(6), &json!("column"), &json!(true)));
    assert_eq!((v["x"].as_f64(), v["y"].as_f64()), (Some(to.x), Some(to.y)));
}

#[test]
fn dragging_a_curved_segment_reshapes_it_and_a_straight_one_moves_its_anchors() {
    let (d, arch) = arch_doc();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    // The arch: its segment gets selected, and the drag bends it.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 262.5));
    assert_eq!(a, vec![Action::Exec("select.segments".into(), json!({"id": arch.0, "segments": [[0, 0]]}))]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 242.5));
    assert_eq!(a[0], Action::Begin("Reshape".into()));
    let Action::Preview(cmd, v) = &a[1] else { panic!("{a:?}") };
    assert_eq!(
        (cmd.as_str(), v["id"].clone(), v["segment"].clone(), v["dx"].clone(), v["dy"].clone()),
        ("path.reshapeSegment", json!(arch.0), json!(0), json!(0.0), json!(-20.0))
    );
    assert!((v["t"].as_f64().unwrap() - 0.5).abs() < 0.01, "{v}");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 242.5)), vec![Action::Commit]);
    // A straight edge of the rectangle: its two anchors get selected and move.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 101.0));
    assert!(matches!(&a[..], [Action::Exec(c, v)] if c == "select.segments" && v["segments"] == json!([[0, 0]])), "{a:?}");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 81.0));
    assert_eq!(a[1], Action::Preview("path.moveAnchors".into(), json!({"dx": 0.0, "dy": -20.0})));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 81.0));
    // Alt on the stroke picks the whole path, and Alt-drag copies it.
    let alt = Mods { alt: true, ..Default::default() };
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 101.0).with_mods(alt));
    assert!(matches!(&a[..], [Action::Exec(c, _)] if c == "select.set"), "{a:?}");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 81.0).with_mods(alt));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, v)] if c == "object.transform" && v["copy"] == true), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 81.0).with_mods(alt));
    // The fill still selects the whole path, and a path selected as a whole still moves whole.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert!(matches!(&a[..], [Action::Exec(c, _)] if c == "select.set"), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 150.0));
    let rect = d.layers[0].children().unwrap()[0].id;
    let mut whole = Selection::default();
    whole.set([rect]);
    let cx = crate::testutil::cx(&d, &whole, &p);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 101.0)), vec![]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 81.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "object.transform"), "{a:?}");
}

/// #494: the handles shown are the handles dragged. A path selected as a whole (the one the
/// Pen just drew) shows all its handles, and they drag; the direct-selected anchors' handles
/// and the ones facing them only otherwise; none with Show handles when multiple anchors are selected off and several
/// anchors selected. A handle shorter than the tolerance leaves its anchor to be picked, and
/// the tolerance is the preference's, in screen pixels at any zoom.
#[test]
fn the_handles_shown_are_the_handles_dragged() {
    let (d, arch) = arch_doc();
    let p = paint();
    // Does a press at (x, y) take a handle?
    let handle = |c: &ToolContext, x: f64, y: f64| {
        DirectSelectionTool::new(false).pointer(c, &PointerEvent::new(PointerKind::Down, x, y)) == vec![Action::Begin("Reshape".into())]
    };
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = cx(&d, &whole, &p);
    assert!(handle(&c, 101.0, 251.0), "the first anchor's handle, the path selected whole");
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 251.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 120.0, 240.0));
    assert!(matches!(&a[..], [Action::Preview(c, v)] if c == "path.setHandle" && v["anchor"] == 0 && v["which"] == "out"), "{a:?}");
    // Only the second anchor direct-selected: its own handle drags, and so does the first one's, which faces it.
    let second = anchors_of(arch, &[(0, 1)]);
    assert!(handle(&cx(&d, &second, &p), 101.0, 251.0));
    assert!(handle(&cx(&d, &second, &p), 201.0, 251.0));
    // Show handles when multiple anchors are selected off: the whole path's are hidden.
    assert!(!handle(&ToolContext { handles_multiple: false, ..cx(&d, &whole, &p) }, 101.0, 251.0));
    assert!(handle(&ToolContext { handles_multiple: false, ..cx(&d, &second, &p) }, 201.0, 251.0));
    // The tolerance is the preference's, in screen pixels: 3 px is 0.75 pt at 400%.
    let zoomed = ToolContext { zoom: 4.0, ..cx(&d, &whole, &p) };
    assert!(!handle(&zoomed, 101.0, 251.0));
    assert!(handle(&zoomed, 100.5, 250.5));
    assert!(handle(&ToolContext { selection_tolerance: 8.0, ..cx(&d, &whole, &p) }, 106.0, 254.0));
}

/// A path with more selected anchors than the canvas marks shows no handles, so a press takes none.
/// The handles of a few anchors selected on it show, and they drag.
#[test]
fn a_press_takes_no_handle_of_more_anchors_than_the_canvas_marks() {
    let (mut d, arch) = arch_doc();
    let p = paint();
    let NodeKind::Path { path, .. } = &mut d.node_mut(arch).unwrap().kind else { panic!("the arch is a path") };
    let shape = &mut path.subpaths[0];
    // Far from the arch's handles, up to the limit exactly.
    let far = craft_geom::SubPath::polyline(&[Point::new(900.0, 900.0), Point::new(910.0, 900.0)], false).anchors;
    shape.anchors.extend(far.iter().copied().cycle().take(MAX_MARKED_ANCHORS - shape.anchors.len()));
    let mut whole = Selection::default();
    whole.set([arch]);
    let at = Point::new(100.0, 250.0);
    let taken = |d: &vectorcraft_doc::Document, s: &Selection| {
        let c = cx(d, s, &p);
        hit_handle(&c, at, c.point_tol())
    };
    assert_eq!(taken(&d, &whole), Some((arch, 0, 0, true)), "at the limit every handle shows");
    let NodeKind::Path { path, .. } = &mut d.node_mut(arch).unwrap().kind else { panic!("the arch is a path") };
    path.subpaths[0].anchors.push(far[0]);
    assert_eq!(taken(&d, &whole), None, "past the limit none shows");
    assert_eq!(taken(&d, &anchors_of(arch, &[(0, 0)])), Some((arch, 0, 0, true)), "a selected anchor's handle shows");
}

/// The selected anchors of a path are marked in its order. A selection can still name an anchor that the path
/// lost, and that one is left out.
#[test]
fn marked_anchors_are_the_selected_ones_that_the_path_has() {
    let (d, arch) = arch_doc();
    let marked = |s: &Selection| marked_anchors(&d, s).into_iter().map(|(id, si, ai, _)| (id, si, ai)).collect::<Vec<_>>();
    assert_eq!(marked(&anchors_of(arch, &[(1, 0), (0, 9), (0, 1), (0, 0)])), [(arch, 0, 0), (arch, 0, 1)]);
    let mut whole = Selection::default();
    whole.set([arch]);
    let count = d.node(arch).unwrap().path_data().unwrap().anchors().count();
    assert_eq!(marked(&whole).len(), count);
}

/// On a path with too many points to mark, only the selected anchors show. One that does not show
/// leaves the handle end under it to the press, and a selected one takes the press.
#[test]
fn an_anchor_the_canvas_leaves_unmarked_leaves_a_handle_end_its_press() {
    let (mut d, arch) = arch_doc();
    let p = paint();
    let NodeKind::Path { path, .. } = &mut d.node_mut(arch).unwrap().kind else { panic!("the arch is a path") };
    let anchors = &mut path.subpaths[0].anchors;
    // The third anchor is on the end of the first one's handle; the others are far away, up to the limit exactly.
    let at = Point::new(100.0, 250.0);
    anchors.push(craft_geom::Anchor::corner(at));
    let far = craft_geom::Anchor::corner(Point::new(900.0, 900.0));
    anchors.extend(std::iter::repeat_n(far, MAX_MARKED_ANCHORS - anchors.len()));
    let taken = |d: &vectorcraft_doc::Document, picked: &[AnchorRef]| {
        let s = anchors_of(arch, picked);
        let c = cx(d, &s, &p);
        hit_handle(&c, at, c.point_tol())
    };
    assert_eq!(taken(&d, &[(0, 0)]), None, "at the limit every anchor shows, so the one on the end takes the press");
    let NodeKind::Path { path, .. } = &mut d.node_mut(arch).unwrap().kind else { panic!("the arch is a path") };
    path.subpaths[0].anchors.push(far);
    assert_eq!(taken(&d, &[(0, 0)]), Some((arch, 0, 0, true)), "past the limit the anchor on the end does not show");
    assert_eq!(taken(&d, &[(0, 0), (0, 2)]), None, "a selected anchor on the end shows and takes the press");
}

#[test]
fn smart_guides_label_the_visible_direction_handle_tip() {
    let (d, arch) = arch_doc();
    let paint = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &whole, &paint) };
    let mut t = DirectSelectionTool::new(false);
    let label = |t: &DirectSelectionTool, c: &ToolContext| {
        t.overlays(c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(100.0, 250.0) && text == "handle"))
    };
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 101.0, 251.0));
    assert!(label(&t, &c));
    assert!(!label(&t, &ToolContext { zoom: 2.0, ..c }));
    assert!(!label(&t, &ToolContext { outline: true, ..c }), "Outline view was switched on since");
    assert!(!label(&t, &ToolContext { isolation: Some(arch), ..c }), "the path was isolated since");
    assert!(!label(&t, &ToolContext { smart_guides: false, anchor_path_labels: true, ..cx(&d, &whole, &paint) }));
    assert!(!label(&t, &ToolContext { smart_guides: true, anchor_path_labels: false, ..cx(&d, &whole, &paint) }));
    t.hover_ended(&c);
    assert!(!label(&t, &c));

    let c = ToolContext { smart_guides: true, anchor_path_labels: true, handles_multiple: false, ..cx(&d, &whole, &paint) };
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 101.0, 251.0));
    assert!(!label(&t, &c), "the first anchor's handle is hidden");
}

/// The direction handles a press takes for each kind of selection, with Show handles when multiple
/// anchors are selected on and off. A selected segment keeps its own two in both states, and only
/// one selected anchor on its own, with the handles that face it, does.
#[test]
fn selected_segments_keep_their_handles_with_several_points_selected() {
    let mut d = vectorcraft_doc::Document::new(600.0, 600.0);
    let layer = d.layers[0].id;
    // A row of four anchors `y` pt down, their handle ends 50 pt above them.
    let mut row = |y: f64| {
        let anchors = [100.0, 200.0, 300.0, 400.0].map(|x| {
            let mut a = Anchor::corner(Point::new(x, y));
            (a.h_in, a.h_out) = (Point::new(x - 15.0, y - 50.0), Point::new(x + 15.0, y - 50.0));
            a
        });
        let id = d.alloc_id();
        let path = PathData::single(craft_geom::SubPath::new(anchors.to_vec(), false));
        d.insert(Some(layer), 0, Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let (id, other) = (row(200.0), row(400.0));
    let p = paint();
    // The (path, anchor, is out) of every handle whose end takes a press.
    let taken = |s: &Selection, handles_multiple: bool| -> Vec<(NodeId, usize, bool)> {
        let c = ToolContext { handles_multiple, ..cx(&d, s, &p) };
        let mut taken = vec![];
        for path in [id, other] {
            for (si, ai, a) in d.node(path).unwrap().path_data().unwrap().anchors() {
                for (out, end) in [(false, a.h_in), (true, a.h_out)] {
                    if hit_handle(&c, end, c.point_tol()) == Some((path, si, ai, out)) {
                        taken.push((path, ai, out));
                    }
                }
            }
        }
        taken
    };
    let segments = |picked: &[usize]| {
        let ends: Vec<AnchorRef> = picked.iter().flat_map(|s| [(0, *s), (0, s + 1)]).collect();
        let mut s = anchors_of(id, &ends);
        s.segments.insert(id, picked.iter().map(|s| (0, *s)).collect());
        s
    };
    for multiple in [true, false] {
        assert_eq!(taken(&segments(&[1]), multiple), [(id, 1, true), (id, 2, false)], "one segment, {multiple}");
        let two = [(id, 0, true), (id, 1, false), (id, 2, true), (id, 3, false)];
        assert_eq!(taken(&segments(&[0, 2]), multiple), two, "two segments, {multiple}");
        let one = [(id, 0, true), (id, 1, false), (id, 1, true), (id, 2, false)];
        assert_eq!(taken(&anchors_of(id, &[(0, 1)]), multiple), one, "one anchor and the handles facing it, {multiple}");
    }
    let mut mixed = segments(&[1]);
    mixed.add(other);
    mixed.anchors.insert(other, [(0, 0)].into());
    let of_segment = [(id, 1, true), (id, 2, false)];
    assert_eq!(taken(&mixed, false), of_segment, "the anchor beside the segment hides its own");
    assert_eq!(taken(&mixed, true).len(), 5, "and shows its two and the one facing it with the setting on");
    assert!(taken(&anchors_of(id, &[(0, 1), (0, 2)]), false).is_empty(), "two anchors");
    let mut whole = Selection::default();
    whole.set([id]);
    assert!(taken(&whole, false).is_empty(), "the whole path");
}

/// The handles that face a selected anchor across the seam of a closed path take a press, and those
/// past the ends of an open one, which face nothing, do not.
#[test]
fn handles_face_a_selected_anchor_across_a_closed_paths_seam() {
    let corners = [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)].map(|(x, y)| Point::new(x, y));
    let sides = |closed: bool| {
        let sp = craft_geom::SubPath::polyline(&corners, closed);
        [0, 1, 2, 3].map(|ai| sides_beside(&[(0, 0)].into(), 0, ai, &sp))
    };
    assert_eq!(sides(true), [(true, true), (true, false), (false, false), (false, true)]);
    assert_eq!(sides(false), [(true, true), (true, false), (false, false), (false, false)]);
}

/// #494: a handle 2 pt long, inside the tolerance round its anchor, doesn't hide the anchor.
#[test]
fn a_short_handle_leaves_its_anchor_to_be_picked() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false);
    sp.anchors[0].h_out = Point::new(102.0, 300.0);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let s = anchors_of(id, &[(0, 0)]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 300.0)), vec![], "the anchor, already selected");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 90.0, 290.0));
    assert_eq!(a[0], Action::Begin("Move".into()));
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 90.0, 290.0));
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 102.5, 300.0)), vec![Action::Begin("Reshape".into())], "the handle");
}

/// Direct Selection's cursors from Illustrator's manual: the white arrow at rest; over an anchor
/// a square, hollow on an unselected path and filled on a selected one; the Reshape Segment
/// cursor over a curved segment a drag reshapes, not over a straight one (which moves) or a
/// path selected whole (which moves whole); Group Selection's plus with Alt and as its tool.
#[test]
fn hovering_shows_the_anchor_square_reshape_and_group_cursors() {
    let (d, arch) = arch_doc();
    let p = paint();
    let m = Mods::default();
    let pt = Point::new;
    let none = Selection::default();
    let c = cx(&d, &none, &p);
    let t = DirectSelectionTool::new(false);
    assert_eq!(t.cursor(&c, pt(20.0, 20.0), m), Cursor::ArrowHollow);
    assert_eq!(t.cursor(&c, pt(100.0, 300.0), m), Cursor::DirectAnchor);
    assert_eq!(t.cursor(&c, pt(150.0, 262.5), m), Cursor::ReshapeSegment);
    assert_eq!(t.cursor(&c, pt(150.0, 100.0), m), Cursor::ArrowHollow, "a straight segment moves");
    assert_eq!(t.cursor(&c, pt(150.0, 150.0), m), Cursor::ArrowHollow, "the fill");
    let alt = Mods { alt: true, ..m };
    assert_eq!(t.cursor(&c, pt(100.0, 300.0), alt), Cursor::GroupSelection);
    assert_eq!(DirectSelectionTool::new(true).cursor(&c, pt(100.0, 300.0), m), Cursor::GroupSelection);
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = cx(&d, &whole, &p);
    assert_eq!(t.cursor(&c, pt(200.0, 300.0), m), Cursor::DirectAnchorSelected);
    assert_eq!(t.cursor(&c, pt(150.0, 262.5), m), Cursor::ArrowHollow, "a path selected whole moves whole");
    // One anchor selected: its handle end shows and keeps the plain arrow, Alt or not (a press
    // takes the handle).
    let s = anchors_of(arch, &[(0, 0)]);
    let c = cx(&d, &s, &p);
    assert_eq!(t.cursor(&c, pt(100.0, 250.0), m), Cursor::ArrowHollow, "a handle end");
    assert_eq!(t.cursor(&c, pt(100.0, 250.0), alt), Cursor::ArrowHollow, "a handle end with Alt");
    assert_eq!(t.cursor(&c, pt(200.0, 300.0), m), Cursor::DirectAnchorSelected);
    // Bending the curve keeps the Reshape Segment cursor.
    let mut t = DirectSelectionTool::new(false);
    let c = cx(&d, &none, &p);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 262.5));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 150.0, 230.0));
    assert_eq!(t.cursor(&c, pt(150.0, 230.0), m), Cursor::ReshapeSegment);
}

/// A drag shows the filled arrow, hollow while it snaps to a point; an Alt-drag copy shows the
/// double arrowhead.
#[test]
fn drags_show_the_filled_arrow_hollow_on_a_snap_and_alt_the_copy_cursor() {
    let (d, _, b) = two_squares();
    let p = paint();
    let none = Mods::default();
    let at = |kind, x, y, m: Mods| PointerEvent::new(kind, x, y).with_mods(m);
    let one = anchors_of(b, &[(0, 0)]);
    let c = cx(&d, &one, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &at(PointerKind::Down, 300.0, 300.0, none));
    t.pointer(&c, &at(PointerKind::Drag, 250.0, 260.0, none));
    assert_eq!(t.cursor(&c, Point::new(250.0, 260.0), none), Cursor::Arrow);
    // Onto A's bottom-right corner.
    t.pointer(&c, &at(PointerKind::Drag, 203.0, 199.0, none));
    assert_eq!(t.cursor(&c, Point::new(203.0, 199.0), none), Cursor::ArrowHollow);
    t.pointer(&c, &at(PointerKind::Up, 203.0, 199.0, none));
    // Shift with a Constrain Angle of 10°: the constraint alone isn't a snap.
    let shift = Mods { shift: true, ..none };
    let tilted = ToolContext { constrain_angle: 10.0, ..cx(&d, &one, &p) };
    t.pointer(&tilted, &at(PointerKind::Down, 300.0, 300.0, shift));
    t.pointer(&tilted, &at(PointerKind::Drag, 380.0, 262.0, shift));
    assert_eq!(t.cursor(&tilted, Point::new(380.0, 262.0), shift), Cursor::Arrow);
    t.pointer(&tilted, &at(PointerKind::Up, 380.0, 262.0, shift));
    let mut whole = Selection::default();
    whole.set([b]);
    let c = cx(&d, &whole, &p);
    let alt = Mods { alt: true, ..none };
    t.pointer(&c, &at(PointerKind::Down, 300.0, 300.0, alt));
    t.pointer(&c, &at(PointerKind::Drag, 250.0, 260.0, alt));
    assert_eq!(t.cursor(&c, Point::new(250.0, 260.0), alt), Cursor::SelectionCopy);
}

/// [`doc_with_rect`] (A, 100..200) and a second square B, 300..400: (A, B).
fn two_squares() -> (vectorcraft_doc::Document, NodeId, NodeId) {
    let (mut d, a) = doc_with_rect();
    let l = d.layers[0].id;
    let b = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    (d, a, b)
}

/// An anchor of a selected path is picked before the one of an unselected path on a layer
/// above that covers it, as Highlight anchors on mouse over already marks it (#1508); with
/// nothing selected, the topmost path's anchor is picked.
#[test]
fn a_selected_path_s_anchor_is_picked_before_one_above_it() {
    let (mut d, a) = doc_with_rect();
    let top = d.add_layer(None);
    let b = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(101.0, 100.0, 201.0, 200.0));
    d.insert(Some(top), 0, vectorcraft_doc::Node::path(b, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let pick = |id: NodeId| vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))];
    let s = anchors_of(a, &[(0, 2)]);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 101.0, 100.0)), pick(a));
    let mut whole = Selection::default();
    whole.set([a]);
    let mut t = DirectSelectionTool::new(false);
    let cx2 = cx(&d, &whole, &p);
    assert!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 101.0, 100.0)).is_empty());
    assert_eq!(t.pointer(&cx2, &PointerEvent::new(PointerKind::Up, 101.0, 100.0)), pick(a));
    let none = Selection::default();
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::Down, 101.0, 100.0)), pick(b));
}

/// The anchors `anchors` of path `id` direct-selected.
fn anchors_of(id: NodeId, anchors: &[AnchorRef]) -> Selection {
    let mut s = Selection::default();
    s.set([id]);
    s.anchors.insert(id, anchors.iter().copied().collect());
    s
}

/// Press at `from`, drag to `to`: the move the drag previews, and the smart guide labels shown.
fn drag(t: &mut DirectSelectionTool, cx: &ToolContext, from: (f64, f64), to: (f64, f64), mods: Mods) -> (Value, Vec<String>) {
    t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1).with_mods(mods));
    let a = t.pointer(cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(mods));
    let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
    let labels = t
        .overlays(cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Label { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(t.pointer(cx, &PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(mods)), vec![Action::Commit]);
    assert!(t.overlays(cx).iter().all(|o| !matches!(o, Overlay::Label { .. })), "the guides go with the drag");
    (v.clone(), labels)
}

/// Alt-dragging a path by an anchor copies it, and that anchor snaps as a dragged anchor does:
/// onto another path's anchor, or onto an anchor of the original the copy leaves behind.
#[test]
fn alt_dragged_copies_snap_by_the_anchor_pressed() {
    let (d, _, b) = two_squares();
    let p = paint();
    let alt = Mods { alt: true, ..Default::default() };
    let mut whole = Selection::default();
    whole.set([b]);
    let c = cx(&d, &whole, &p);
    let mut t = DirectSelectionTool::new(false);
    let copy = |dx: f64, dy: f64| json!({"matrix": matrix_json(craft_geom::Affine::translate(craft_geom::Vec2::new(dx, dy))), "copy": true, "drawBehind": true});
    // B's top-left corner, pressed 1 pt off, onto A's bottom-right one.
    let (v, labels) = drag(&mut t, &c, (301.0, 301.0), (203.0, 199.0), alt);
    assert_eq!((v, labels), (copy(-100.0, -100.0), vec!["anchor".to_string()]));
    // B's top-left corner onto the original B's top-right one: the copy sits beside it.
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (402.0, 301.0), alt);
    assert_eq!((v, labels), (copy(100.0, 0.0), vec!["anchor".to_string()]));
    // The history says what the drag did.
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0).with_mods(alt));
    let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 250.0, 250.0).with_mods(alt));
    assert_eq!(out.first(), Some(&Action::Begin("Copy".into())));
}

/// Dragging a fully selected path by an anchor moves it whole, so Alt pressed or released
/// during the drag turns the copy on and off, as with the Selection tool; the anchor pressed
/// snaps all along, onto the original only while it is left behind.
#[test]
fn alt_during_a_drag_by_an_anchor_toggles_the_copy() {
    let (d, _, b) = two_squares();
    let p = paint();
    let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
    let mut whole = Selection::default();
    whole.set([b]);
    let c = cx(&d, &whole, &p);
    let mut t = DirectSelectionTool::new(false);
    // A copy follows Draw Behind (`drawBehind`); a move sends no such key.
    let preview = |dx: f64, dy: f64, copy: bool| {
        let mut params = json!({"matrix": matrix_json(craft_geom::Affine::translate(craft_geom::Vec2::new(dx, dy))), "copy": copy});
        if copy {
            params["drawBehind"] = json!(true);
        }
        Action::Preview("object.transform".into(), params)
    };
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0)).is_empty());
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 250.0, 250.0)), vec![Action::Begin("Move".into()), preview(-50.0, -50.0, false)]);
    // The tool sees the document as previewed: B moved along, not where the copy leaves it.
    let (mut moved, _, b2) = two_squares();
    let l = moved.layers[0].id;
    let sq = craft_geom::shapes::rectangle(Rect::new(250.0, 250.0, 350.0, 350.0));
    moved.remove(b2).unwrap();
    moved.insert(Some(l), 1, vectorcraft_doc::Node::path(b, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    let c = cx(&moved, &whole, &p);
    // Alt down mid-drag: a copy, whose pressed corner can land on the original's top-right one.
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 402.0, 301.0).with_mods(alt)), vec![preview(100.0, 0.0, true)]);
    // Alt up: a move again, which leaves nothing behind to snap to.
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 402.0, 301.0).with_mods(none)), vec![preview(102.0, 1.0, false)]);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 402.0, 301.0)), vec![Action::Commit]);
    // With only some anchors selected, the drag still moves just those.
    let one = anchors_of(b, &[(0, 0)]);
    let c = cx(&d, &one, &p);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 250.0, 260.0).with_mods(alt));
    assert!(matches!(a.last(), Some(Action::Preview(c, _)) if c == "path.moveAnchors"), "{a:?}");
}

/// A press on an image outline can drag the selection with or without Alt.
#[test]
fn a_shared_points_alt_drag_from_an_image_outline_moves_the_selection() {
    let (mut d, picked, image) = two_squares();
    let im = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 100,
        height: 100,
        xf: craft_geom::Affine::translate((300.0, 300.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.node_mut(image).unwrap().kind = NodeKind::Image(Box::new(im));
    let (mut selection, paint) = (Selection::default(), paint());
    selection.set([picked]);
    let c = ToolContext { outline: true, ..cx(&d, &selection, &paint) };
    let alt = Mods { alt: true, ..Mods::default() };
    for mods in [Mods::default(), alt] {
        let mut t = DirectSelectionTool::shared_points();
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 300.0).with_mods(mods)).is_empty());
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 370.0, 315.0).with_mods(mods));
        assert!(
            matches!(out.as_slice(), [Action::Begin(label), Action::Preview(cmd, params)]
            if label == "Move" && cmd == "object.transform" && params["copy"] == false),
            "{out:?}"
        );
    }
    // A path corner with no anchor to insert leaves the Alt press idle.
    let mut t = DirectSelectionTool::shared_points();
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(alt)).is_empty());
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 120.0, 115.0).with_mods(alt)).is_empty());
}

/// A drag from the fill of a path selected whole, while another path has some anchors selected,
/// moves the selected anchors and the paths selected whole (`path.moveAnchors`), as a drag of
/// an anchor does, with Direct Selection and Group Selection alike. Alt, pressed or released at
/// any time during the drag, turns the copy of the selected objects on and off, and a selection
/// of whole paths only still moves as objects.
#[test]
fn a_drag_from_a_fill_with_anchors_selected_moves_the_anchors() {
    let (d, a, b) = two_squares();
    let p = paint();
    let mut mixed = anchors_of(b, &[(0, 0)]);
    mixed.objects.insert(0, a);
    let mut whole = Selection::default();
    whole.set([a, b]);
    let alt = Mods { alt: true, ..Default::default() };
    for group in [false, true] {
        let c = cx(&d, &mixed, &p);
        let mut t = DirectSelectionTool::new(group);
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0)).is_empty(), "group: {group}");
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 171.0, 153.0));
        assert_eq!(
            out,
            vec![Action::Begin("Move".into()), Action::Preview("path.moveAnchors".into(), json!({"dx": 21.0, "dy": 3.0}))],
            "group: {group}"
        );
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 171.0, 153.0)), vec![Action::Commit]);
        // Alt held at the start, released and pressed again: a copy, a move, a copy.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(alt));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 171.0, 153.0).with_mods(alt));
        assert!(matches!(out.last(), Some(Action::Preview(c, v)) if c == "object.transform" && v["copy"] == true), "group: {group} {out:?}");
        assert_eq!(out.first(), Some(&Action::Begin("Move".into())), "the history names it by the last preview");
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 172.0, 153.0));
        assert_eq!(out, vec![Action::Preview("path.moveAnchors".into(), json!({"dx": 22.0, "dy": 3.0}))], "group: {group}");
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 173.0, 153.0).with_mods(alt));
        assert!(matches!(out.as_slice(), [Action::Preview(c, v)] if c == "object.transform" && v["copy"] == true), "group: {group} {out:?}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 173.0, 153.0).with_mods(alt));
        let c = cx(&d, &whole, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 171.0, 153.0));
        assert!(matches!(out.last(), Some(Action::Preview(c, _)) if c == "object.transform"), "group: {group} {out:?}");
    }
}

/// With [`ToolContext::alt_drag_keeps_copy`] on, Direct Selection and Group Selection go on copying
/// once Alt is let go: the cursor stays the one shown with Alt down (the copy cursor, and Group
/// Selection's own), the pressed anchor still snaps onto the original left behind, and a drag with
/// direct-selected anchors copies on instead of moving them. The next drag without Alt moves.
#[test]
fn a_kept_copy_snaps_and_shows_its_cursor_as_with_alt_down() {
    let (d, a, b) = two_squares();
    let p = paint();
    let (none, alt) = (Mods::default(), Mods { alt: true, ..Default::default() });
    let at = |kind, x: f64, y: f64, m: Mods| PointerEvent::new(kind, x, y).with_mods(m);
    let mut whole = Selection::default();
    whole.set([b]);
    let mut mixed = anchors_of(b, &[(0, 0)]);
    mixed.objects.insert(0, a);
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        let c = ToolContext { alt_drag_keeps_copy: true, ..cx(&d, &whole, &p) };
        t.pointer(&c, &at(PointerKind::Down, 300.0, 300.0, alt));
        t.pointer(&c, &at(PointerKind::Drag, 350.0, 320.0, alt));
        // B's top-left corner onto the original's top-right one, which only a copy leaves there.
        let out = t.pointer(&c, &at(PointerKind::Drag, 402.0, 301.0, none));
        let matrix = matrix_json(craft_geom::Affine::translate(craft_geom::Vec2::new(100.0, 0.0)));
        let copy = Action::Preview("object.transform".into(), json!({"matrix": matrix, "copy": true, "drawBehind": true}));
        assert_eq!(out, vec![copy], "group: {group}");
        let cursor = if group { Cursor::GroupSelection } else { Cursor::SelectionCopy };
        assert_eq!([alt, none].map(|m| t.cursor(&c, Point::new(402.0, 301.0), m)), [cursor, cursor], "group: {group}");
        t.pointer(&c, &at(PointerKind::Up, 402.0, 301.0, none));
        t.pointer(&c, &at(PointerKind::Down, 300.0, 300.0, none));
        let out = t.pointer(&c, &at(PointerKind::Drag, 350.0, 320.0, none));
        assert!(matches!(out.last(), Some(Action::Preview(_, v)) if v["copy"] == false), "group: {group}: the next drag {out:?}");
        t.pointer(&c, &at(PointerKind::Up, 350.0, 320.0, none));

        let c = ToolContext { alt_drag_keeps_copy: true, ..cx(&d, &mixed, &p) };
        t.pointer(&c, &at(PointerKind::Down, 150.0, 150.0, none));
        let moved = t.pointer(&c, &at(PointerKind::Drag, 171.0, 153.0, none));
        assert!(matches!(moved.last(), Some(Action::Preview(c, _)) if c == "path.moveAnchors"), "group: {group} {moved:?}");
        t.pointer(&c, &at(PointerKind::Drag, 172.0, 153.0, alt));
        let out = t.pointer(&c, &at(PointerKind::Drag, 173.0, 153.0, none));
        assert!(matches!(out.as_slice(), [Action::Preview(c, v)] if c == "object.transform" && v["copy"] == true), "group: {group} {out:?}");
        t.pointer(&c, &at(PointerKind::Up, 173.0, 153.0, none));
    }
}

/// A drag from the fill of A, selected whole, while B's top-left anchor is selected snaps the
/// point it holds as a dragged anchor does: near an anchor of B that stays put, it lands on it.
/// With Snap to Grid on, the box around A and B's selected anchor, (100, 100)–(300, 300), lands an
/// edge on the 9 pt grid instead: moved by (21, 3), its right side and bottom (321, 303) are
/// nearest the gridlines 324 and 306, and with Shift the level move by 13 lands the right side on
/// 315.
#[test]
fn a_drag_from_a_fill_with_anchors_selected_snaps() {
    let (d, a, b) = two_squares();
    let p = paint();
    let mut mixed = anchors_of(b, &[(0, 0)]);
    mixed.objects.insert(0, a);
    let none = Mods::default();
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        let c = cx(&d, &mixed, &p);
        let (v, labels) = drag(&mut t, &c, (150.0, 150.0), (298.0, 401.0), none);
        assert_eq!((v, labels), (json!({"dx": 150.0, "dy": 250.0}), vec!["anchor".to_string()]), "group: {group}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 298.0, 401.0));
        let c = ToolContext { snap_to_grid: true, ..cx(&d, &mixed, &p) };
        assert_eq!(drag(&mut t, &c, (150.0, 150.0), (171.0, 153.0), none).0, json!({"dx": 24.0, "dy": 6.0}), "group: {group}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 171.0, 153.0));
        let (v, _) = drag(&mut t, &c, (150.0, 150.0), (163.0, 151.0), Mods { shift: true, ..none });
        let (x, y) = (v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap());
        assert!((x - 15.0).abs() < 1e-9 && y.abs() < 1e-9, "group: {group}: {v}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 163.0, 151.0));
    }
}

/// A drag step to `to` with `m` held: the move it previews, and whether it shows a smart guide label.
fn step(t: &mut DirectSelectionTool, c: &ToolContext, to: (f64, f64), m: Mods) -> (Value, bool) {
    let a = t.pointer(c, &PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(m));
    let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
    (v.clone(), t.overlays(c).iter().any(|o| matches!(o, Overlay::Label { .. })))
}

/// #1745: Cmd/Ctrl pressed during a drag suspends snapping while it is down, for a dragged anchor,
/// a path moved whole and a drag from a fill that moves direct-selected anchors: the drag follows
/// the pointer, and snaps again once Cmd/Ctrl is let go.
#[test]
fn cmd_pressed_during_a_drag_suspends_snapping() {
    let (d, a, b) = two_squares();
    let p = paint();
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    // B's top-left corner, pressed 1 pt off, near A's bottom-right one.
    let one = anchors_of(b, &[(0, 0)]);
    let c = cx(&d, &one, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 301.0, 301.0));
    assert_eq!(step(&mut t, &c, (203.0, 199.0), cmd), (json!({"dx": -98.0, "dy": -102.0}), false));
    assert_eq!(step(&mut t, &c, (203.0, 199.0), none), (json!({"dx": -100.0, "dy": -100.0}), true));
    assert_eq!(step(&mut t, &c, (203.0, 199.0), cmd), (json!({"dx": -98.0, "dy": -102.0}), false), "pressed again");
    // B moved whole from its fill: its left side lines up with A's right one only without Cmd/Ctrl.
    let mut whole = Selection::default();
    whole.set([b]);
    let c = cx(&d, &whole, &p);
    for group in [false, true] {
        let mut t = DirectSelectionTool::new(group);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 350.0));
        assert_eq!(step(&mut t, &c, (253.0, 351.0), cmd).0["matrix"][4], json!(-97.0), "group: {group}");
        assert_eq!(step(&mut t, &c, (253.0, 351.0), none).0["matrix"][4], json!(-100.0), "group: {group}");
    }
    // A moved from its fill with B's top-left anchor selected: the held point lands on B's
    // bottom-left anchor only without Cmd/Ctrl.
    let mut mixed = anchors_of(b, &[(0, 0)]);
    mixed.objects.insert(0, a);
    let c = cx(&d, &mixed, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert_eq!(step(&mut t, &c, (298.0, 401.0), cmd), (json!({"dx": 148.0, "dy": 251.0}), false));
    assert_eq!(step(&mut t, &c, (298.0, 401.0), none), (json!({"dx": 150.0, "dy": 250.0}), true));
}

/// #1745: a path moved whole by its anchor with Direct Selection also stops going back to its last
/// location while Cmd/Ctrl, pressed during the drag, is down.
#[test]
fn cmd_pressed_during_a_drag_suspends_snap_to_last_location() {
    let (mut d, id) = doc_with_rect();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = ToolContext { snap_to_last_location: true, snapping_tolerance: 10.0, ..cx(&d, &s, &p) };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    let across = |v: Value| (v["matrix"][4].as_f64().unwrap_or(f64::NAN), v["matrix"][5].as_f64().unwrap_or(f64::NAN));
    let cmd = Mods { cmd: true, ..Mods::default() };
    assert_eq!(across(step(&mut t, &c, (106.0, 105.0), cmd).0), (6.0, 5.0));
    assert_eq!(across(step(&mut t, &c, (106.0, 105.0), Mods::default()).0), (0.0, 0.0));
}

/// #1745: the Cmd/Ctrl that lent Direct Selection for one gesture (`lentByCmd`), as from the Pen,
/// keeps the drag snapping while it stays down; let go and pressed again, it suspends snapping.
#[test]
fn a_lent_cmd_keeps_a_drag_snapping() {
    let (d, _, b) = two_squares();
    let p = paint();
    let cmd = Mods { cmd: true, ..Mods::default() };
    let one = anchors_of(b, &[(0, 0)]);
    let c = cx(&d, &one, &p);
    let mut t = DirectSelectionTool::new(false);
    t.set_option("lentByCmd", &json!(true));
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 301.0, 301.0));
    assert_eq!(step(&mut t, &c, (203.0, 199.0), cmd), (json!({"dx": -100.0, "dy": -100.0}), true));
    step(&mut t, &c, (203.0, 199.0), Mods::default());
    assert_eq!(step(&mut t, &c, (203.0, 199.0), cmd), (json!({"dx": -98.0, "dy": -102.0}), false));
}

/// #1745: a direction handle dragged with Cmd/Ctrl still snaps, since Cmd/Ctrl there mirrors the
/// opposite handle (#8585): the handle lands on a ruler guide, mirrored.
#[test]
fn a_handle_dragged_with_cmd_mirrors_and_snaps() {
    let (mut d, arch) = arch_doc();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 121.0));
    let p = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = cx(&d, &whole, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 251.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 120.0, 240.0).with_mods(Mods { cmd: true, ..Mods::default() }));
    let Some(Action::Preview(command, v)) = a.last() else { panic!("{a:?}") };
    assert_eq!((command.as_str(), &v["x"], &v["symmetric"]), ("path.setHandle", &json!(121.0), &json!(true)), "{v}");
}

/// A dragged direction handle and a dragged anchor land on a ruler guide, locked or not, with Smart
/// Guides on or off, and follow the pointer once the guides are hidden.
#[test]
fn a_dragged_handle_and_anchor_land_on_a_locked_ruler_guide() {
    let (mut arch_d, arch) = arch_doc();
    arch_d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 121.0));
    let mut whole = Selection::default();
    whole.set([arch]);
    let (mut squares, _, b) = two_squares();
    // Clear of the artboard's center line, which Smart Guides line the anchor up with too.
    squares.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 260.0));
    let (p, corner, none) = (paint(), anchors_of(b, &[(0, 0)]), Mods::default());
    for smart_guides in [true, false] {
        // Whether the guides can be picked and whether they show, where the handle dragged to x = 120
        // goes, and how far the anchor dragged from x = 300 to 261 moves.
        for (guides, guides_visible, handle_x, anchor_dx) in [(true, true, 121.0, -40.0), (false, true, 121.0, -40.0), (false, false, 120.0, -39.0)] {
            let state = format!("smart guides {smart_guides}, unlocked {guides}, shown {guides_visible}");
            let c = ToolContext { smart_guides, guides_pickable: guides, guides_visible, ..cx(&arch_d, &whole, &p) };
            let (v, _) = drag(&mut DirectSelectionTool::new(false), &c, (100.0, 250.0), (120.0, 240.0), none);
            assert_eq!(v["x"], json!(handle_x), "{state}: {v}");
            let c = ToolContext { smart_guides, guides_pickable: guides, guides_visible, ..cx(&squares, &corner, &p) };
            let (v, _) = drag(&mut DirectSelectionTool::new(false), &c, (300.0, 300.0), (261.0, 240.0), none);
            assert_eq!(v["dx"], json!(anchor_dx), "{state}: {v}");
        }
    }
}

/// With Cmd/Ctrl-Drag Scales Both Handles in Proportion on, the same drag passes the pointer on as
/// it is, off the guide, since both handles stay on their lines. Cmd/Ctrl let go, the handle snaps.
#[test]
fn a_handle_dragged_with_cmd_to_scale_both_does_not_snap() {
    let (mut d, arch) = arch_doc();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 121.0));
    let p = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = ToolContext { cmd_drag_scales_handles: true, ..cx(&d, &whole, &p) };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 251.0));
    let mut to = |cmd: bool| {
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 120.0, 240.0).with_mods(Mods { cmd, ..Mods::default() }));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        (v["x"].clone(), v["proportional"].clone(), v["symmetric"].clone())
    };
    assert_eq!(to(true), (json!(120.0), json!(true), Value::Null));
    assert_eq!(to(false), (json!(121.0), Value::Null, Value::Null));
}

/// A handle that snapped to a guide keeps its distance from the pointer through Space, and a
/// scaling drag then takes the pointer itself. Cmd/Ctrl let go, the handle is back where it was.
#[test]
fn a_scaling_drag_ignores_a_snap_carried_through_space() {
    let (mut d, arch) = arch_doc();
    // A horizontal guide snaps the vertical handle along its own line.
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 240.0));
    let p = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = ToolContext { cmd_drag_scales_handles: true, ..cx(&d, &whole, &p) };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 250.0));
    let none = Mods::default();
    let (v, _) = step(&mut t, &c, (100.0, 241.0), none);
    assert_eq!((&v["x"], &v["y"]), (&json!(100.0), &json!(240.0)));
    let to = (110.0, 261.0);
    step(&mut t, &c, to, Mods { space: true, ..none });
    let (v, _) = step(&mut t, &c, to, Mods { space: true, cmd: true, ..none });
    assert_eq!((&v["y"], &v["proportional"]), (&json!(261.0), &json!(true)));
    assert_eq!(step(&mut t, &c, to, Mods { space: true, ..none }).0["y"], json!(260.0));
    assert_eq!(step(&mut t, &c, to, none).0["y"], json!(260.0));
    let (v, _) = step(&mut t, &c, to, Mods { cmd: true, ..none });
    assert_eq!((&v["x"], &v["y"]), (&json!(110.0), &json!(261.0)));
    assert_eq!((&v["at"], &v["proportional"]), (&json!([110.0, 320.0]), &json!(true)));
}

/// A handle pressed 2 pt off its end and dragged with Cmd/Ctrl and Space from the start moves with
/// its anchor at the same length, and scales from there once Space is let go.
#[test]
fn a_scaling_drag_that_starts_with_space_keeps_the_handle_length() {
    let (d, arch) = arch_doc();
    let p = paint();
    let mut whole = Selection::default();
    whole.set([arch]);
    let c = ToolContext { cmd_drag_scales_handles: true, ..cx(&d, &whole, &p) };
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 252.0));
    let cmd = Mods { cmd: true, ..Mods::default() };
    let to = (110.0, 262.0);
    let (v, _) = step(&mut t, &c, to, Mods { space: true, ..cmd });
    assert_eq!((&v["x"], &v["y"], &v["at"]), (&json!(110.0), &json!(260.0), &json!([110.0, 310.0])));
    assert_eq!(step(&mut t, &c, to, cmd).0["y"], json!(260.0));
    assert_eq!(step(&mut t, &c, (110.0, 272.0), cmd).0["y"], json!(270.0));
}

/// A path inside a selected group moves whole with the group, even with some of its anchors
/// direct-selected, so a drag from a fill does not snap to its other anchors: here to the
/// bottom-right corner (400, 400) of the path at (300, 300)–(400, 400).
#[test]
fn a_drag_from_a_fill_skips_the_anchors_of_a_path_in_a_selected_group() {
    let (d, _, outside, _, outer) = nested_group_doc();
    let p = paint();
    let mut sel = anchors_of(outside, &[(0, 0)]);
    sel.objects.insert(0, outer);
    let c = cx(&d, &sel, &p);
    let mut t = DirectSelectionTool::new(true);
    let (v, labels) = drag(&mut t, &c, (150.0, 150.0), (398.0, 401.0), Mods::default());
    assert_eq!((v, labels), (json!({"dx": 248.0, "dy": 251.0}), Vec::<String>::new()));
}

/// #8568: Direct Selection and Group Selection move a path selected whole held by a point of its
/// edge (a press on the fill 3 points inside the bottom edge holds (150, 200); with Group
/// Selection also a press on that edge), and with Smart Guides that point lands on another path
/// ("path"), as with the Selection tool. A press farther inside holds no edge, and the pressed
/// point does not land on the path.
#[test]
fn a_whole_path_held_by_its_edge_lands_on_another_path() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(500.0, 300.0));
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let n = d.alloc_id();
    let line = PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
    d.insert(Some(l), 1, Node::path(n, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let off_line = |q: Point| ((b - a).cross(q - a) / (b - a).hypot()).abs();
    let p = paint();
    let mut whole = Selection::default();
    whole.add(id);
    let c = cx(&d, &whole, &p);
    let moved = |v: &Value| Vec2::new(v["matrix"][4].as_f64().unwrap_or(f64::NAN), v["matrix"][5].as_f64().unwrap_or(f64::NAN));
    for group in [false, true] {
        let presses: &[(f64, f64)] = if group { &[(150.0, 197.0), (150.0, 200.0)] } else { &[(150.0, 197.0)] };
        for &(x, y) in presses {
            let mut t = DirectSelectionTool::new(group);
            // The held point (150, 200) is dropped half a point beside the line.
            let (v, labels) = drag(&mut t, &c, (x, y), (x + 280.0, y + 135.5), Mods::default());
            let edge = Point::new(150.0, 200.0) + moved(&v);
            assert!(off_line(edge) < 1e-9, "group {group}, press ({x}, {y}): the edge lands at {edge:?}, {} off the line", off_line(edge));
            assert_eq!(labels, vec!["path".to_string()], "group {group}, press ({x}, {y})");
        }
        if group {
            // In Outline view, Group Selection holds the path by its outline.
            let c = ToolContext { outline: true, ..cx(&d, &whole, &p) };
            let mut t = DirectSelectionTool::new(group);
            let (v, labels) = drag(&mut t, &c, (150.0, 200.0), (430.0, 335.5), Mods::default());
            let edge = Point::new(150.0, 200.0) + moved(&v);
            assert!(off_line(edge) < 1e-9 && labels == ["path"], "outline: the edge lands at {edge:?} {labels:?}");
        }
        let mut t = DirectSelectionTool::new(group);
        let (v, _) = drag(&mut t, &c, (150.0, 190.0), (430.0, 334.5), Mods::default());
        let pressed = Point::new(150.0, 190.0) + moved(&v);
        assert!(off_line(pressed) > 0.4, "group {group}: the pressed point lands at {pressed:?}");
    }
}

/// A dragged anchor lines up with a user slice's edge with Snap to Slices on.
#[test]
fn a_dragged_anchor_snaps_to_slices_with_snap_to_slices_on() {
    let (mut d, _, b) = two_squares();
    let id = d.alloc_id();
    d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(260.0, 20.0, 290.0, 60.0), options: Default::default() });
    let (p, one) = (paint(), anchors_of(b, &[(0, 0)]));
    for (on, dx) in [(false, -7.0), (true, -10.0)] {
        let c = ToolContext { snap_to_slices: on, ..cx(&d, &one, &p) };
        // B's top-left corner, taken to x = 293.
        let (v, _) = drag(&mut DirectSelectionTool::new(false), &c, (300.0, 300.0), (293.0, 340.0), Mods::default());
        assert_eq!(v, json!({"dx": dx, "dy": 40.0}));
    }
}

/// A dragged anchor lands on another path's anchor or segment, lines up with the other anchors
/// of its own path, and with several selected the one pressed on snaps, the others following.
#[test]
fn dragged_anchors_snap_to_points_segments_and_smart_guides() {
    let (d, _, b) = two_squares();
    let p = paint();
    let none = Mods::default();
    let one = anchors_of(b, &[(0, 0)]);
    let c = cx(&d, &one, &p);
    let mut t = DirectSelectionTool::new(false);
    // B's top-left corner, pressed 1 pt off, onto A's bottom-right one.
    let (v, labels) = drag(&mut t, &c, (301.0, 301.0), (203.0, 199.0), none);
    assert_eq!((v, labels), (json!({"dx": -100.0, "dy": -100.0}), vec!["anchor".to_string()]));
    // Onto A's right side, and onto the middle of that side.
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (203.0, 130.0), none);
    assert_eq!((v, labels), (json!({"dx": -100.0, "dy": -170.0}), vec!["path".to_string()]));
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (202.0, 152.0), none);
    assert_eq!((v, labels), (json!({"dx": -100.0, "dy": -150.0}), vec!["midpoint".to_string()]));
    // In line with B's own bottom-left corner, which stays put.
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (303.0, 330.0), none);
    assert_eq!((v, labels), (json!({"dx": 0.0, "dy": 30.0}), vec!["align".to_string()]));
    // Shift keeps the move at 45° steps and still snaps along that line (#886): on the
    // diagonal from B's corner, onto A's bottom-right corner…
    let shift = Mods { shift: true, ..none };
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (203.0, 199.0), shift);
    let near = |v: &serde_json::Value, (x, y): (f64, f64)| (v["dx"].as_f64().unwrap() - x).hypot(v["dy"].as_f64().unwrap() - y) < 1e-9;
    assert!(near(&v, (-100.0, -100.0)) && labels == ["anchor"], "{v} {labels:?}");
    // …and with nothing in reach, at the pointer's distance along its angle.
    let (v, labels) = drag(&mut t, &c, (300.0, 300.0), (380.0, 302.0), shift);
    let s = move_delta(Point::new(300.0, 300.0), Point::new(380.0, 302.0), true, 0.0);
    assert!(near(&v, (s.x, s.y)) && labels.is_empty(), "{v} {labels:?}");
    // Two anchors: the one pressed on (B's top-right) lands on A's corner.
    let two = anchors_of(b, &[(0, 0), (0, 1)]);
    let c = cx(&d, &two, &p);
    let (v, _) = drag(&mut t, &c, (400.0, 300.0), (202.0, 198.0), none);
    assert_eq!(v, json!({"dx": -200.0, "dy": -100.0}));
    // Smart Guides off: Snap to Point pulls within its distance (2 px) only.
    let c = ToolContext { smart_guides: false, ..cx(&d, &one, &p) };
    assert_eq!(drag(&mut t, &c, (300.0, 300.0), (201.0, 199.0), none).0, json!({"dx": -100.0, "dy": -100.0}));
    assert_eq!(drag(&mut t, &c, (300.0, 300.0), (203.0, 199.0), none).0, json!({"dx": -97.0, "dy": -101.0}));
    let c = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &one, &p) };
    assert_eq!(drag(&mut t, &c, (300.0, 300.0), (201.0, 199.0), none).0, json!({"dx": -99.0, "dy": -101.0}));
}

/// The end of an open path dragged to beside its own other end, or beside an end of another open
/// path, lands on that end and not on the path there, which passes nearer the pointer.
#[test]
fn a_dragged_path_end_lands_on_its_own_other_end_or_another_paths() {
    use craft_geom::{PathData, SubPath};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let mut add = |points: &[Point]| {
        let id = d.alloc_id();
        let path = PathData::single(SubPath::polyline(points, false));
        d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    let (first, last) = (Point::new(300.0, 400.0), Point::new(340.0, 450.0));
    let id = add(&[first, Point::new(380.0, 340.0), last]);
    let other = Point::new(260.0, 230.0);
    add(&[other, Point::new(340.0, 290.0)]);
    let p = paint();
    let end = anchors_of(id, &[(0, 2)]);
    let c = cx(&d, &end, &p);
    let off = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &end, &p) };
    let mut t = DirectSelectionTool::new(false);
    // Each pointer place is 2 pt along the path from the end and 2 pt off to its side.
    for (want, to) in [(first, first + Vec2::new(2.8, 0.4)), (other, other + Vec2::new(0.4, 2.8))] {
        let (v, labels) = drag(&mut t, &c, (last.x, last.y), (to.x, to.y), Mods::default());
        assert_eq!((v, labels), (json!({"dx": want.x - last.x, "dy": want.y - last.y}), vec!["anchor".to_string()]));
        let (v, labels) = drag(&mut t, &off, (last.x, last.y), (to.x, to.y), Mods::default());
        assert_eq!((v, labels), (json!({"dx": to.x - last.x, "dy": to.y - last.y}), vec![]), "nothing snaps");
    }
}

/// #2120: the end of a slanted straight line, dragged roughly along it, stays on its direction
/// (Line Extension) and the guide runs along it from the other end.
#[test]
fn dragged_end_of_a_slanted_line_stays_on_its_direction() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let line = craft_geom::shapes::line(Point::new(300.0, 400.0), Point::new(380.0, 340.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let end = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &end, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 380.0, 340.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 421.5, 312.0));
    let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
    let (dx, dy) = (v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap());
    assert!((dx - 40.0).abs() < 1e-9 && (dy + 30.0).abs() < 1e-9, "{v}");
    let guides: Vec<(Point, Point)> =
        t.overlays(&c).into_iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((a, b)) } else { None }).collect();
    assert!(matches!(guides[..], [(a, b)] if a == Point::new(300.0, 400.0) && (b - Point::new(420.0, 310.0)).hypot() < 1e-9), "{guides:?}");
}

/// Drawn lines snap square to a straight path and grazing a curve (Smart Guides › Geometric
/// Guides); so does an existing line whose end anchor is dragged with Direct Selection. Each
/// option switches its own snap off. Only a line's end snaps so: the middle anchor of a
/// polyline, an end of a curved segment, a closed path's anchor, several anchors dragged together,
/// a Shift drag and an end out of reach do not, nor does Group Selection, which moves the path whole.
#[test]
fn dragged_line_ends_snap_perpendicular_to_segments_and_tangent_to_curves() {
    use craft_geom::{BezPath, PathData, SubPath, shapes};
    let near = |v: &serde_json::Value, (x, y): (f64, f64), eps: f64| (v["dx"].as_f64().unwrap() - x).hypot(v["dy"].as_f64().unwrap() - y) < eps;
    // The rect's right side (x = 200) and a circle (centre (500, 500), radius 50), with one more
    // path: its id, and the document.
    let with = |path: PathData| {
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let (circle, id) = (d.alloc_id(), d.alloc_id());
        let ring =
            vectorcraft_doc::Node::path(circle, shapes::ellipse(Rect::new(450.0, 450.0, 550.0, 550.0)), vectorcraft_doc::Appearance::default_art());
        d.insert(Some(l), 1, ring).unwrap();
        d.insert(Some(l), 2, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        (d, id)
    };
    let p = paint();
    let none = Mods::default();
    let mut t = DirectSelectionTool::new(false);
    // A line (300, 160)–(260, 170), its end dragged to 3.6 pt from the foot of the perpendicular
    // from (300, 160) to the rect's right side: (200, 160).
    let (d, id) = with(shapes::line(Point::new(300.0, 160.0), Point::new(260.0, 170.0)));
    let end = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &end, &p);
    let (v, labels) = drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none);
    assert!(near(&v, (-60.0, -10.0), 1e-6) && labels == ["perpendicular"], "{v} {labels:?}");
    // The other end snaps the same way about this one: square to the side at (200, 170).
    let start = anchors_of(id, &[(0, 0)]);
    let c = cx(&d, &start, &p);
    let (v, labels) = drag(&mut t, &c, (300.0, 160.0), (202.0, 172.0), none);
    assert!(near(&v, (-100.0, 10.0), 1e-6) && labels == ["perpendicular"], "{v} {labels:?}");
    // Perpendicular off: the end only lands on the path, where the pointer is; tangent off does
    // not change that.
    let c = ToolContext { snap_perpendicular: false, ..cx(&d, &end, &p) };
    let (v, labels) = drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none);
    assert!(near(&v, (-60.0, -7.0), 1e-6) && labels == ["path"], "{v} {labels:?}");
    let c = ToolContext { snap_tangent: false, ..cx(&d, &end, &p) };
    assert_eq!(drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1, ["perpendicular"]);
    // With Smart Guides off, Snap to Point alone finds no contact.
    let c = ToolContext { smart_guides: false, ..cx(&d, &end, &p) };
    assert_eq!(drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1, Vec::<String>::new());
    // Out of reach: left alone.
    let c = cx(&d, &end, &p);
    let (v, labels) = drag(&mut t, &c, (260.0, 170.0), (240.0, 140.0), none);
    assert!(near(&v, (-20.0, -30.0), 1e-9) && labels.is_empty(), "{v} {labels:?}");
    // Shift holds the move to its 45° step: no contact.
    let shift = Mods { shift: true, ..none };
    assert!(!drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), shift).1.contains(&"perpendicular".to_string()));
    // Group Selection moves the path whole: no contact either.
    let mut group = DirectSelectionTool::new(true);
    assert!(!drag(&mut group, &c, (260.0, 170.0), (202.0, 163.0), none).1.contains(&"perpendicular".to_string()));

    // A line (400, 500)–(420, 470) toward the circle: its end lands where the line from (400, 500)
    // grazes it, at (475, 456.7).
    let (d, id) = with(shapes::line(Point::new(400.0, 500.0), Point::new(420.0, 470.0)));
    let end = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &end, &p);
    let (v, labels) = drag(&mut t, &c, (420.0, 470.0), (477.0, 459.0), none);
    assert!(near(&v, (55.0, 500.0 - 1875f64.sqrt() - 470.0), 0.1) && labels == ["tangent"], "{v} {labels:?}");
    let c = ToolContext { snap_tangent: false, ..cx(&d, &end, &p) };
    let (v, labels) = drag(&mut t, &c, (420.0, 470.0), (477.0, 459.0), none);
    assert!(near(&v, (55.53, -13.61), 0.01) && labels == ["path"], "the end only lands on the circle: {v} {labels:?}");
    let c = ToolContext { snap_perpendicular: false, ..cx(&d, &end, &p) };
    assert_eq!(drag(&mut t, &c, (420.0, 470.0), (477.0, 459.0), none).1, ["tangent"]);

    // Not a line's end: the middle anchor of a polyline, and an anchor of a closed path.
    let three = [Point::new(300.0, 160.0), Point::new(260.0, 170.0), Point::new(240.0, 230.0)];
    let (d, id) = with(PathData::single(SubPath::polyline(&three, false)));
    let mid = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &mid, &p);
    assert_eq!(drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1, ["path"]);
    let (d, id) = with(PathData::single(SubPath::polyline(&three, true)));
    let corner = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &corner, &p);
    assert_eq!(drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1, ["path"]);
    // The end of a curved segment: no contact either.
    let mut curve = BezPath::new();
    curve.move_to(Point::new(300.0, 160.0));
    curve.curve_to(Point::new(290.0, 150.0), Point::new(270.0, 160.0), Point::new(260.0, 170.0));
    let (d, id) = with(PathData::from_bezpath(&curve));
    let end = anchors_of(id, &[(0, 1)]);
    let c = cx(&d, &end, &p);
    assert_eq!(drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1, ["path"]);
    // A line end dragged with another anchor selected: the pair moves rigidly, no contact.
    let (d, id) = with(shapes::line(Point::new(300.0, 160.0), Point::new(260.0, 170.0)));
    let both = anchors_of(id, &[(0, 0), (0, 1)]);
    let c = cx(&d, &both, &p);
    assert!(!drag(&mut t, &c, (260.0, 170.0), (202.0, 163.0), none).1.contains(&"perpendicular".to_string()));
}

/// Group Selection (and Direct Selection on a whole path) moves objects snapping as the
/// Selection tool does: B's left side lines up with A's right one.
#[test]
fn moved_objects_snap_with_smart_guides() {
    let (d, _, b) = two_squares();
    let p = paint();
    let mut s = Selection::default();
    s.set([b]);
    let c = cx(&d, &s, &p);
    for group in [true, false] {
        let mut t = DirectSelectionTool::new(group);
        let (v, _) = drag(&mut t, &c, (350.0, 350.0), (253.0, 351.0), Mods::default());
        assert_eq!(v["matrix"], json!([1.0, 0.0, 0.0, 1.0, -100.0, 1.0]), "group: {group}");
    }
}

/// #1816: Group Selection and Direct Selection move a whole path with Snap to Grid as the
/// Selection tool does, landing an edge on the grid; the center does not snap. A 45 pt square at
/// 90–135 on the 9 pt grid, dragged right by 22 to 112–157, lands its left edge on the gridline
/// 108 and moves by 18. Its center, at 134.5 after the drag, is nearer the gridline 135 and
/// does not snap.
#[test]
fn a_move_of_objects_lands_an_edge_on_the_grid() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(90.0, 90.0, 135.0, 135.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    let p = paint();
    let mut s = Selection::default();
    s.set([id]);
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    for group in [true, false] {
        let mut t = DirectSelectionTool::new(group);
        let (v, _) = drag(&mut t, &c, (110.0, 110.0), (132.0, 110.0), Mods::default());
        assert_eq!(v["matrix"], json!([1.0, 0.0, 0.0, 1.0, 18.0, 0.0]), "group: {group}");
    }
}

/// #3835: with Snap to Grid on, a straight segment dragged by a point along it lands its anchors
/// on the grid, not that point. B's top edge, (300, 300)–(400, 300), pressed at (350, 300) and
/// dragged by (22, 23), moves its anchors to 322–422 across and 323 down: the right end is nearest
/// the gridline 423 and the edge nearest 324, so the move is (23, 24). Snapping the pressed point
/// instead would move it by (19, 24), onto the intersection (369, 324), leaving both anchors off
/// the grid. An anchor pressed on still lands on an intersection itself.
#[test]
fn a_dragged_segment_lands_its_anchors_on_the_grid() {
    let (d, _, b) = two_squares();
    let p = paint();
    let mut s = anchors_of(b, &[(0, 0), (0, 1)]);
    s.segments.insert(b, [(0, 0)].into_iter().collect());
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(drag(&mut t, &c, (350.0, 300.0), (372.0, 323.0), Mods::default()).0, json!({"dx": 23.0, "dy": 24.0}));
    let (v, _) = drag(&mut t, &c, (350.0, 300.0), (363.0, 301.0), Mods { shift: true, ..Mods::default() });
    let (x, y) = (v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap());
    assert!((x - 14.0).abs() < 1e-9 && y.abs() < 1e-9, "{v}");
    let one = anchors_of(b, &[(0, 0)]);
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &one, &p) };
    assert_eq!(drag(&mut t, &c, (300.0, 300.0), (322.0, 323.0), Mods::default()).0, json!({"dx": 24.0, "dy": 24.0}));
}

/// With Snap to Pixel on, a dragged straight segment lands its anchors on whole pixels, and Smart
/// Guides show the edge it lines up with there: B's top edge goes up onto the line of A's bottom
/// edge (y = 200).
#[test]
fn a_dragged_segment_on_whole_pixels_shows_the_guide_of_what_it_lines_up_with() {
    let (d, _, b) = two_squares();
    let p = paint();
    let mut s = anchors_of(b, &[(0, 0), (0, 1)]);
    s.segments.insert(b, [(0, 0)].into_iter().collect());
    for smart_guides in [true, false] {
        let c = ToolContext { snap_to_pixel: true, smart_guides, ..cx(&d, &s, &p) };
        for shift in [false, true] {
            let mods = Mods { shift, ..Mods::default() };
            let mut t = DirectSelectionTool::new(false);
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 300.0));
            let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 350.2, 200.3).with_mods(mods));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let (x, y) = (v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap());
            assert!(x.abs() < 1e-9 && (y + 100.0).abs() < 1e-9, "shift={shift}: {v}");
            let level = t.guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.y - 200.0).abs() < 1e-9 && (b.y - 200.0).abs() < 1e-9));
            assert_eq!(level, smart_guides, "shift={shift}: {:?}", t.guides);
        }
    }
}

/// With Snap to Pixel, Smart Guides and Snap to Point on, a dragged segment whose end comes to a ruler
/// guide on a whole pixel shows that it lines up with it: B's top edge ends at x = 420.
#[test]
fn a_dragged_segment_on_whole_pixels_shows_the_ruler_guide_it_lines_up_with() {
    let (mut d, _, b) = two_squares();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 420.0));
    let p = paint();
    let mut s = anchors_of(b, &[(0, 0), (0, 1)]);
    s.segments.insert(b, [(0, 0)].into_iter().collect());
    for (smart_guides, snap_to_point) in [(true, true), (true, false), (false, true)] {
        let c = ToolContext { snap_to_pixel: true, smart_guides, snap_to_point, ..cx(&d, &s, &p) };
        for (shift, down, dy) in [(false, 30.2, 30.0), (true, 0.0, 0.0)] {
            let mut t = DirectSelectionTool::new(false);
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 300.0));
            let mods = Mods { shift, ..Mods::default() };
            let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 370.2, 300.0 + down).with_mods(mods));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let moved = Vec2::new(v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap());
            assert!((moved - Vec2::new(20.0, dy)).hypot() < 1e-9, "shift={shift}: {v}");
            let on_guide = |p: &Point| (p.x - 420.0).abs() < 1e-9;
            let shown = t.guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if on_guide(a) && on_guide(b)));
            assert_eq!(shown, smart_guides && snap_to_point, "shift={shift} snap_to_point={snap_to_point}: {:?}", t.guides);
        }
    }
}

/// With Use Preview Bounds on, a drag that moves a 1 pt stroked square selected whole and an anchor
/// of another path inside it puts the square's drawn edge on a whole pixel. Smart Guides show the
/// geometric edge half a point beside it lining up, and nothing for the drawn edge.
#[test]
fn a_mixed_selection_on_whole_pixels_shows_the_guides_of_its_geometric_edges() {
    use vectorcraft_color::{Color, Paint};
    for (left, lines_up) in [(300.5, true), (301.0, false)] {
        // An artboard whose edges and center are out of reach.
        let mut d = vectorcraft_doc::Document::new(2000.0, 2000.0);
        let l = d.layers[0].id;
        let mut add = |r: Rect| {
            let id = d.alloc_id();
            let hairline = vectorcraft_doc::Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
            d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), hairline)).unwrap();
            id
        };
        let whole = add(Rect::new(100.5, 100.5, 200.5, 200.5));
        let inside = add(Rect::new(120.25, 120.25, 130.25, 130.25));
        add(Rect::new(left, 400.25, 370.25, 450.25));
        let mut s = anchors_of(inside, &[(0, 0)]);
        s.objects.insert(0, whole);
        let p = paint();
        let c = ToolContext { snap_to_pixel: true, preview_bounds: true, ..cx(&d, &s, &p) };
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 170.0, 150.5));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 269.8, 150.5));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(v, &json!({"dx": 100.0, "dy": 0.0}), "{left}");
        let shown = t.guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.x - left).abs() < 1e-6 && (b.x - left).abs() < 1e-6));
        assert_eq!(shown, lines_up, "{left}: {:?}", t.guides);
    }
}

/// With Measure Type by Glyph Bounds, point type selected whole and moved with an anchor inside it
/// lines up on whole pixels by the ink of its glyphs: Smart Guides show an edge the ink meets, and
/// nothing for one between pixels that the em box meets.
#[test]
fn a_mixed_selection_with_type_measured_by_glyph_bounds_lines_up_by_its_ink() {
    use vectorcraft_doc::{Appearance, CharStyle, TextObject};
    // An artboard whose edges and center are out of reach.
    let mut d = vectorcraft_doc::Document::new(2000.0, 2000.0);
    let (l, text) = (d.layers[0].id, d.alloc_id());
    let type_object = TextObject::point(Point::new(100.0, 300.0), "Hg", CharStyle { size: 60.0, ..Default::default() });
    d.insert(Some(l), 0, Node::new(text, NodeKind::Text(Box::new(type_object)))).unwrap();
    let p = paint();
    let whole = Selection { objects: vec![text], ..Default::default() };
    let measured = |glyph_bounds| selection_bounds(&ToolContext { glyph_bounds, ..cx(&d, &whole, &p) }).unwrap();
    let (em, ink) = (measured(false), measured(true));
    let on_pixel = (ink.x0 + 80.2).round();
    let between = em.x0 + (on_pixel - ink.x0);
    assert!((between - between.round()).abs() > 1e-3, "the em box lies between pixels: {between}");
    let inside = d.alloc_id();
    let small = craft_geom::shapes::rectangle(Rect::from_center_size(ink.center(), (4.0, 4.0)));
    d.insert(Some(l), 0, Node::path(inside, small, Appearance::default_art())).unwrap();
    let mut s = anchors_of(inside, &[(0, 0)]);
    s.objects.insert(0, text);
    for (edge, lines_up) in [(on_pixel, true), (between, false)] {
        let mut d = d.clone();
        let other = d.alloc_id();
        let square = craft_geom::shapes::rectangle(Rect::new(edge, 700.0, edge + 500.0, 760.0));
        d.insert(Some(l), 0, Node::path(other, square, Appearance::default_art())).unwrap();
        let c = ToolContext { snap_to_pixel: true, glyph_bounds: true, ..cx(&d, &s, &p) };
        let snap = PointSnap::moving(&c, || Targets::for_move(&c, &[text, inside]));
        for shift in [false, true] {
            let (moved, guides) = partial_grid(&c).snap_grid_only(&c, &snap, ink.center(), Vec2::new(80.2, 0.0), shift);
            assert!((ink.x0 + moved.x - on_pixel).abs() < 1e-9, "edge {edge}, shift {shift}: {moved:?}");
            let at = |p: &Point| (p.x - edge).abs() < 1e-6;
            let shown = guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if at(a) && at(b)));
            assert_eq!(shown, lines_up, "edge {edge}, shift {shift}: {guides:?}");
        }
    }
}

/// Group Selection and Direct Selection on a whole path keep a Shift-constrained move on its
/// line when it snaps, as the Selection tool does: level by 13.04 with Snap to Grid on, B's
/// right side (413.04) lands on the gridline 414, and its top stays at 300, between 297 and
/// 306.
#[test]
fn a_shift_move_of_objects_snaps_along_its_line() {
    let (d, _, b) = two_squares();
    let p = paint();
    let mut s = Selection::default();
    s.set([b]);
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let shift = Mods { shift: true, ..Mods::default() };
    for group in [true, false] {
        let mut t = DirectSelectionTool::new(group);
        let (v, _) = drag(&mut t, &c, (350.0, 350.0), (363.0, 351.0), shift);
        let (x, y) = (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap());
        assert!((x - 14.0).abs() < 1e-9 && y.abs() < 1e-9, "group: {group}: {v}");
    }
}

/// Direct Selection's double-click on type where a layer's clipping mask edge runs through it
/// edits the type, though a press there takes the mask's segment.
#[test]
fn a_double_click_on_type_at_a_layer_masks_edge_edits_it() {
    let (d, _, at) = doc_with_type_on_a_layer_masks_edge();
    let (s, p) = (Selection::default(), paint());
    let acts = DirectSelectionTool::new(false).pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
    assert_eq!(acts, vec![Action::SwitchTool("type".into())]);
}

#[test]
fn double_clicking_type_switches_to_type_tool() {
    use std::sync::Arc;
    let (mut d, id) = doc_with_area_type();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let b = d.node(id).unwrap().geometric_bounds().unwrap();
    let mid = b.center();
    // Direct Selection (shortcut A, group == false) switches to the Type tool on double click.
    let mut t = DirectSelectionTool::new(false);
    let acts = t.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, mid.x, mid.y));
    assert_eq!(acts, vec![Action::SwitchTool("type".into())]);

    // Group Selection (group == true) does not switch to Type tool.
    let mut gt = DirectSelectionTool::new(true);
    let acts_group = gt.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, mid.x, mid.y));
    assert!(acts_group.is_empty(), "group selection shouldn't switch: {acts_group:?}");

    // Text inside a group also switches to Type tool with Direct Selection.
    let gid = d.alloc_id();
    let text_id = d.alloc_id();
    let text_node = Node::new(
        text_id,
        vectorcraft_doc::NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::new(50.0, 50.0), "In group", Default::default()))),
    );
    d.insert(Some(d.layers[0].id), 2, Node::group(gid, vec![Arc::new(text_node)])).unwrap();
    let in_group_b = d.node(gid).unwrap().geometric_bounds().unwrap();
    let c2 = cx(&d, &s, &p);
    let acts_group_text = t.pointer(&c2, &PointerEvent::new(PointerKind::DoubleClick, in_group_b.center().x, in_group_b.center().y));
    assert_eq!(acts_group_text, vec![Action::SwitchTool("type".into())]);
}

#[test]
fn direct_selection_click_and_drag_member_of_compound_path() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, hole, compound) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let rect = |id, a: f64, b: f64| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(Rect::new(a, a, b, b)), Default::default()))
    };
    let mut c = vectorcraft_doc::Node::new(
        compound,
        vectorcraft_doc::NodeKind::Compound { children: vec![rect(outer, 0.0, 200.0), rect(hole, 50.0, 150.0)], rule: craft_geom::FillRule::EvenOdd },
    );
    c.appearance = vectorcraft_doc::Appearance::default_art().into();
    d.insert(Some(l), 0, c).unwrap();
    let p = paint();
    let none = Selection::default();
    let mut t = DirectSelectionTool::new(false);
    let ctx = cx(&d, &none, &p);
    let down = t.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 25.0, 100.0));
    assert_eq!(
        down,
        vec![Action::Exec("select.set".into(), json!({"ids": [outer.0]}))],
        "Direct Selection selects child member, not compound parent"
    );
    let mut s = Selection::default();
    s.set([outer]);
    let ctx_sel = cx(&d, &s, &p);
    let drag = t.pointer(&ctx_sel, &PointerEvent::new(PointerKind::Drag, 35.0, 110.0));
    assert!(drag.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "object.transform")), "drags the selected child member: {drag:?}");
    let up = t.pointer(&ctx_sel, &PointerEvent::new(PointerKind::Up, 35.0, 110.0));
    assert_eq!(up, vec![Action::Commit]);
}

#[test]
fn shift_clicking_anchor_after_segment_pick_toggles_or_adds() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let mut s = Selection::default();
    s.set([id]);
    s.segments.insert(id, [(0, 0)].into());
    s.anchors.insert(id, [(0, 0), (0, 1)].into());
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let shift = Mods { shift: true, ..Default::default() };
    // Shift-click on anchor (0, 0) (top-left at 100, 100) toggles it off
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "toggle"}))]);
    // Shift-click on anchor (0, 2) (bottom-right at 200, 200) toggles it on (adds it)
    let a2 = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(shift));
    assert_eq!(a2, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 2]], "mode": "toggle"}))]);
}

#[test]
fn shift_clicking_segment_toggles_segment() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let s = Selection::default();
    let cx = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    let shift = Mods { shift: true, ..Default::default() };
    // The rectangle is at 100..200. Segment 0 is the top edge (y=100, x between 100 and 200).
    // Shift-click at (150, 100) selects segment 0 with mode "toggle".
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 100.0).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[0, 0]], "mode": "toggle"}))]);
}

/// A press on a straight segment between two selected anchors changes the selection only when it is
/// released without a drag. With Shift, the press toggles the segment at once, and a plain press selects
/// a segment at once when its ends are those of picked segments.
#[test]
fn a_press_between_two_selected_anchors_selects_the_segment_on_release() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let segment = |seg: usize| Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[0, seg]]}));
    let mut s = anchors_of(id, &[(0, 0), (0, 1)]);
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0)).is_empty());
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 100.0)), vec![segment(0)]);
    // A change of the document before the release can number the segments anew.
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0));
    let later = ToolContext { revision: (0, 1), ..cx(&d, &s, &p) };
    assert!(t.pointer(&later, &PointerEvent::new(PointerKind::Up, 150.0, 100.0)).is_empty(), "the document changed");
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 150.0)), vec![segment(1)], "one end selected");
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 150.0));
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0).with_mods(shift)),
        vec![Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[0, 0]], "mode": "toggle"}))]
    );
    // The top and bottom edges are picked, so the ends of the right one are ends of picked segments.
    s.anchors.insert(id, [(0, 0), (0, 1), (0, 2), (0, 3)].into());
    s.segments.insert(id, [(0, 0), (0, 2)].into());
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 150.0)), vec![segment(1)]);
    // Only the bottom edge is picked, beside the two selected anchors of the top one, as by a marquee.
    s.segments.insert(id, [(0, 2)].into());
    let c = cx(&d, &s, &p);
    let mut t = DirectSelectionTool::new(false);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0)).is_empty(), "the edge between the selected anchors");
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 100.0)), vec![segment(0)]);
    assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)).is_empty(), "a selected anchor");
    let alone = |ai: usize| vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, ai]], "mode": "set"}))];
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)), alone(0));
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0)), alone(2), "an end of the picked edge");
    t.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 200.0));
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 150.0)), vec![segment(1)], "one end is the picked edge's");
}

/// In normal viewmode, clicking the fill of an open path in front selects the open path's shape
/// and anchors, and NEVER clicks through to select or grab a path behind it (even if the path
/// behind has an anchor directly under the click).
#[test]
fn clicking_fill_of_open_path_in_front_never_selects_path_behind() {
    use craft_geom::{Anchor, SubPath};
    let (mut d, _behind) = doc_with_rect();
    // `behind` has an anchor at (100.0, 100.0).
    // Create an open path in front (id `front`), with a fill, covering (100.0, 100.0).
    let front = d.alloc_id();
    let l = d.layers[0].id;
    // Triangle from (50, 50) to (150, 50) to (150, 150), open (implicit closing edge from (150, 150) to (50, 50)).
    // (100.0, 100.0) is inside this filled triangle, but `front` has NO anchor at (100.0, 100.0).
    let anchors = vec![Anchor::corner(Point::new(50.0, 50.0)), Anchor::corner(Point::new(150.0, 50.0)), Anchor::corner(Point::new(150.0, 150.0))];
    let open_path = PathData::single(SubPath::new(anchors, false));
    let ap = vectorcraft_doc::Appearance::default_art(); // has solid white fill
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(front, open_path, ap)).unwrap();

    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);

    // Hovering over (100.0, 100.0) does NOT hover the hidden anchor of `behind`.
    assert_eq!(hovered_anchor(&c, Point::new(100.0, 100.0)), None);

    // Clicking at (100.0, 100.0) selects `front` (the open path in front), NOT `behind`.
    let mut t = DirectSelectionTool::new(false);
    let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({"ids": [front.0]}))]);
}

/// A move-only subpath has no stroke segment to hit, but its anchor is a Direct Selection target.
#[test]
fn hovering_a_lone_anchor_on_blank_art_shows_the_anchor_cursor() {
    let mut doc = vectorcraft_doc::Document::new(500.0, 500.0);
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let at = Point::new(150.0, 150.0);
    let point = PathData::single(craft_geom::SubPath::polyline(&[at], false));
    doc.insert(Some(layer), 0, Node::path(id, point, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = cx(&doc, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);

    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::DirectAnchor);
    assert_eq!(hovered_anchor(&c, at), Some((id, at)));
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)),
        vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]
    );
}

#[test]
fn a_lone_anchor_can_be_clicked_over_a_fill_behind_it() {
    let (mut doc, background) = doc_with_rect();
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let at = Point::new(150.0, 150.0);
    let point = PathData::single(craft_geom::SubPath::polyline(&[at], false));
    doc.insert(Some(layer), 1, Node::path(id, point, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = cx(&doc, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)),
        vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"}))]
    );
    assert_eq!(DirectSelectionTool::new(false).cursor(&c, at, Mods::default()), Cursor::DirectAnchor);

    doc.move_node(background, Some(layer), 2).unwrap();
    let c = cx(&doc, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::ArrowHollow);
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)),
        vec![Action::Exec("select.set".into(), json!({"ids": [background.0]}))]
    );
}

#[test]
fn a_lone_anchor_stays_occluded_when_a_stroke_is_the_top_hit() {
    use vectorcraft_color::{Color, Paint};

    let (mut doc, fill) = doc_with_rect();
    let layer = doc.layers[0].id;
    let (lone, line) = (doc.alloc_id(), doc.alloc_id());
    let at = Point::new(150.0, 150.0);
    let lone_path = PathData::single(craft_geom::SubPath::polyline(&[at], false));
    doc.insert(Some(layer), 0, Node::path(lone, lone_path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let line_path = PathData::single(craft_geom::SubPath::polyline(&[Point::new(120.0, 150.0), Point::new(180.0, 150.0)], false));
    let stroke = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    doc.insert(Some(layer), 2, Node::path(line, line_path, stroke)).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = cx(&doc, &selection, &paint);

    let painted = hit_test(&doc, at, c.selection_hit_options()).unwrap();
    assert_eq!((painted.leaf, painted.kind), (line, HitKind::Stroke));
    assert_eq!(vectorcraft_doc::hit::hit_test_fill(&doc, at, c.selection_hit_options()).unwrap().leaf, fill);
    assert_eq!(hovered_anchor(&c, at), None);
    assert_eq!(hit_anchor(&c, at, c.point_tol()), None);
    assert_ne!(DirectSelectionTool::new(false).cursor(&c, at, Mods::default()), Cursor::DirectAnchor);

    let NodeKind::Path { guide, .. } = &mut doc.node_mut(fill).unwrap().kind else { panic!("the rectangle is a path") };
    *guide = true;
    for remove_stroke in [false, true] {
        if remove_stroke {
            doc.remove(line).unwrap();
        }
        let c = ToolContext { guides_pickable: true, ..cx(&doc, &selection, &paint) };
        assert!(vectorcraft_doc::hit::hit_test_fill(&doc, at, c.selection_hit_options()).is_none());
        assert_eq!(hovered_anchor(&c, at), Some((lone, at)));
        assert_eq!(DirectSelectionTool::new(false).cursor(&c, at, Mods::default()), Cursor::DirectAnchor);
        let click = PointerEvent::new(PointerKind::Down, at.x, at.y);
        let pick = Action::Exec("select.anchors".into(), json!({"id": lone.0, "anchors": [[0, 0]], "mode": "set"}));
        assert_eq!(DirectSelectionTool::new(false).pointer(&c, &click), vec![pick]);
        let rim = Point::new(100.0, 150.0);
        assert_eq!(hit_test(&doc, rim, c.selection_hit_options()).unwrap().leaf, fill, "the unlocked guide is still pickable");
    }
}

#[test]
fn a_guide_keeps_the_real_fill_below_it_in_the_anchor_occlusion_test() {
    let (mut doc, fill) = doc_with_rect();
    let layer = doc.layers[0].id;
    let (behind, guide) = (doc.alloc_id(), doc.alloc_id());
    let at = Point::new(150.0, 150.0);
    let path = PathData::single(craft_geom::SubPath::polyline(&[at, Point::new(160.0, 160.0)], false));
    doc.insert(Some(layer), 0, Node::path(behind, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut node = Node::path(guide, craft_geom::shapes::rectangle(Rect::new(80.0, 80.0, 220.0, 220.0)), vectorcraft_doc::Appearance::default_art());
    let NodeKind::Path { guide: is_guide, .. } = &mut node.kind else { panic!("the guide is a path") };
    *is_guide = true;
    doc.insert(Some(layer), 2, node).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = ToolContext { guides_pickable: true, ..cx(&doc, &selection, &paint) };
    let hit = hit_test(&doc, at, c.selection_hit_options()).unwrap();
    assert_eq!((hit.leaf, hit.kind), (guide, HitKind::Fill));
    assert_eq!(vectorcraft_doc::hit::hit_test_fill(&doc, at, c.selection_hit_options()).unwrap().leaf, fill);
    assert_eq!(hit_anchor(&c, at, c.point_tol()), None, "a real fill covers the anchor in the two-anchor path");
    doc.remove(fill).unwrap();
    let c = ToolContext { guides_pickable: true, ..cx(&doc, &selection, &paint) };
    assert_eq!(hit_anchor(&c, at, c.point_tol()), Some((behind, 0, 0, at)));
}

#[test]
fn a_nearby_front_anchor_wins_hover_and_click_over_a_lone_anchor() {
    let mut doc = vectorcraft_doc::Document::new(500.0, 500.0);
    let layer = doc.layers[0].id;
    let (lone, front) = (doc.alloc_id(), doc.alloc_id());
    let at = Point::new(150.0, 150.0);
    let front_anchor = Point::new(154.0, 150.0);
    let lone_path = PathData::single(craft_geom::SubPath::polyline(&[at], false));
    let front_path = PathData::single(craft_geom::SubPath::polyline(&[front_anchor, Point::new(220.0, 150.0)], false));
    doc.insert(Some(layer), 0, Node::path(lone, lone_path, vectorcraft_doc::Appearance::default_art())).unwrap();
    doc.insert(Some(layer), 1, Node::path(front, front_path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let click = PointerEvent::new(PointerKind::Down, at.x, at.y);
    let front_pick = vec![Action::Exec("select.anchors".into(), json!({"id": front.0, "anchors": [[0, 0]], "mode": "set"}))];
    let c = ToolContext { selection_tolerance: 1.0, ..cx(&doc, &selection, &paint) };

    assert!(hit_test(&doc, at, c.selection_hit_options()).is_none());
    assert_eq!(DirectSelectionTool::new(false).pointer(&c, &click), front_pick);
    assert_eq!(hovered_anchor(&c, at), Some((front, front_anchor)));

    let fill = doc.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    doc.insert(Some(layer), 0, Node::path(fill, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let c = ToolContext { selection_tolerance: 1.0, ..cx(&doc, &selection, &paint) };
    assert_eq!(DirectSelectionTool::new(false).pointer(&c, &click), front_pick);
    assert_eq!(hovered_anchor(&c, at), Some((front, front_anchor)));

    doc.remove(lone).unwrap();
    let c = ToolContext { selection_tolerance: 1.0, ..cx(&doc, &selection, &paint) };
    assert_eq!(hovered_anchor(&c, at), None);
    assert_eq!(DirectSelectionTool::new(false).pointer(&c, &click), vec![Action::Exec("select.set".into(), json!({"ids": [fill.0]}))]);
}

#[test]
fn a_locked_guide_anchor_does_not_intercept_a_click_on_the_fill_below_it() {
    let (mut doc, fill) = doc_with_rect();
    let layer = doc.layers[0].id;
    let guide = doc.alloc_id();
    let at = Point::new(150.0, 150.0);
    let path = PathData::single(craft_geom::SubPath::polyline(&[at, Point::new(300.0, 150.0)], false));
    let mut node = Node::path(guide, path, vectorcraft_doc::Appearance::default_art());
    let NodeKind::Path { guide: is_guide, .. } = &mut node.kind else { panic!("expected a path for the guide fixture") };
    *is_guide = true;
    doc.insert(Some(layer), 1, node).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let click = PointerEvent::new(PointerKind::Down, at.x, at.y);

    let locked = ToolContext { guides_pickable: false, ..cx(&doc, &selection, &paint) };
    assert_eq!(hovered_anchor(&locked, at), None);
    assert_eq!(DirectSelectionTool::new(false).pointer(&locked, &click), vec![Action::Exec("select.set".into(), json!({"ids": [fill.0]}))]);
    let unlocked = ToolContext { guides_pickable: true, ..cx(&doc, &selection, &paint) };
    assert_eq!(
        DirectSelectionTool::new(false).pointer(&unlocked, &click),
        vec![Action::Exec("select.anchors".into(), json!({"id": guide.0, "anchors": [[0, 0]], "mode": "set"}))]
    );

    let mut selection = selection;
    selection.add(guide);
    let locked = ToolContext { guides_pickable: false, ..cx(&doc, &selection, &paint) };
    assert_eq!(hovered_anchor(&locked, at), None);
}

#[test]
fn a_filled_intertwine_member_occludes_the_lone_anchor_where_it_is_raised() {
    use std::sync::Arc;

    let mut doc = vectorcraft_doc::Document::new(500.0, 500.0);
    let layer = doc.layers[0].id;
    let (group, fill, lone) = (doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
    let rect = |x0, y0, x1, y1| craft_geom::shapes::rectangle(Rect::new(x0, y0, x1, y1));
    let mut behind = Node::path(fill, rect(100.0, 100.0, 200.0, 200.0), vectorcraft_doc::Appearance::default_art());
    behind.extras_mut().intertwine = Some(Box::new(rect(130.0, 130.0, 160.0, 160.0)));
    let covered = Point::new(150.0, 150.0);
    let in_front = Point::new(180.0, 180.0);
    let path = PathData::new(vec![craft_geom::SubPath::polyline(&[covered], false), craft_geom::SubPath::polyline(&[in_front], false)]);
    let above = Node::path(lone, path, vectorcraft_doc::Appearance::default_art());
    let kind = NodeKind::Intertwine { children: vec![Arc::new(behind), Arc::new(above)] };
    doc.insert(Some(layer), 0, Node::new(group, kind)).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let c = cx(&doc, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);
    assert_eq!(hovered_anchor(&c, covered), None);
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, covered.x, covered.y)),
        vec![Action::Exec("select.set".into(), json!({"ids": [fill.0]}))]
    );
    assert_eq!(hovered_anchor(&c, in_front), Some((lone, in_front)));
    let mut tool = DirectSelectionTool::new(false);
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, in_front.x, in_front.y)),
        vec![Action::Exec("select.anchors".into(), json!({"id": lone.0, "anchors": [[1, 0]], "mode": "set"}))]
    );
}

/// A selected path's Bézier direction handle positioned over a background filled rectangle
/// can be hit and dragged without being occluded by the background fill.
#[test]
fn selected_path_handle_over_background_rect_is_draggable() {
    use craft_geom::{Anchor, SubPath};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    // Background rectangle covering 0..300 with default white fill
    let bg = d.alloc_id();
    let bg_rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(bg, bg_rect, vectorcraft_doc::Appearance::default_art())).unwrap();

    // Selected path with a Bézier curve whose out-handle is at (150, 150)
    let fg = d.alloc_id();
    let mut a0 = Anchor::corner(Point::new(100.0, 150.0));
    a0.h_out = Point::new(150.0, 150.0); // handle over the background rect
    let a1 = Anchor::corner(Point::new(200.0, 150.0));
    let curve = PathData::single(SubPath::new(vec![a0, a1], false));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(fg, curve, vectorcraft_doc::Appearance::default_art())).unwrap();

    let mut s = Selection::default();
    s.set([fg]);
    s.anchors.insert(fg, [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &s, &p);

    // hit_handle on the handle at (150, 150) must find the handle of `fg`
    assert_eq!(hit_handle(&c, Point::new(150.0, 150.0), c.point_tol()), Some((fg, 0, 0, true)));

    // Direct Selection tool clicking on the handle initiates Reshape
    let mut t = DirectSelectionTool::new(false);
    let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert_eq!(acts, vec![Action::Begin("Reshape".into())]);
}

/// The canvas paints the selected path's anchors over its handle ends. A press on an anchor that
/// lies over a shown handle's end takes the anchor; a press nearer to the end than to the anchor
/// still takes the handle.
#[test]
fn an_anchor_painted_over_a_handle_end_takes_the_press_on_it() {
    use craft_geom::{Anchor, SubPath};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut a0 = Anchor::corner(Point::new(100.0, 150.0));
    a0.h_out = Point::new(150.0, 150.0);
    // The next anchor sits 2 pt past the handle's end, under its mark.
    let curve = PathData::single(SubPath::new(vec![a0, Anchor::corner(Point::new(152.0, 150.0)), Anchor::corner(Point::new(200.0, 200.0))], false));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, curve, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    s.anchors.insert(id, [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let on_anchor = Point::new(151.5, 150.0);
    assert!(on_anchor.distance(Point::new(150.0, 150.0)) <= c.point_tol(), "the press is within reach of the handle's end");
    assert_eq!(hit_handle(&c, on_anchor, c.point_tol()), None);
    assert_eq!(hit_anchor(&c, on_anchor, c.point_tol()).map(|(id, si, ai, _)| (id, si, ai)), Some((id, 0, 1)));
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, on_anchor.x, on_anchor.y));
    assert!(!matches!(t.state, State::Handle { .. } | State::Handles { .. }), "the press on the anchor does not take the handle");
    // A press nearer to the handle's end than to the anchor takes the handle.
    assert_eq!(hit_handle(&c, Point::new(150.0, 150.0), c.point_tol()), Some((id, 0, 0, true)));
}

/// Path `id`: a curve from (100, 150) whose out-handle ends at (150, 150), to (200, 200).
fn curve_with_handle_at_150(id: NodeId) -> vectorcraft_doc::Node {
    use craft_geom::{Anchor, SubPath};
    let mut a0 = Anchor::corner(Point::new(100.0, 150.0));
    a0.h_out = Point::new(150.0, 150.0);
    let curve = PathData::single(SubPath::new(vec![a0, Anchor::corner(Point::new(200.0, 200.0))], false));
    vectorcraft_doc::Node::path(id, curve, vectorcraft_doc::Appearance::default_art())
}

/// A selected area type frame's corner over a selected curve's handle end takes the press from
/// Direct Selection, which reshapes the frame.
#[test]
fn an_area_frame_corner_over_a_handle_end_takes_the_press_on_it() {
    use vectorcraft_doc::{TextKind, TextObject};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, curve_with_handle_at_150(id)).unwrap();
    let text = d.alloc_id();
    let mut area = TextObject::point(Point::new(0.0, 0.0), "Area", Default::default());
    area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(151.0, 150.0, 250.0, 250.0)) };
    d.insert(Some(l), 1, vectorcraft_doc::Node::new(text, NodeKind::Text(Box::new(area)))).unwrap();
    let mut s = Selection::default();
    s.set([id, text]);
    s.anchors.insert(id, [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let press = Point::new(150.6, 150.0);
    assert_eq!(hit_anchor(&c, press, c.point_tol()).map(|(id, ..)| id), Some(text), "the frame corner is within reach");
    assert_eq!(hit_handle(&c, press, c.point_tol()), None, "Direct Selection leaves the handle end to the frame corner");
}

/// A hidden path inside a selected group is not edited, so its anchor over a shown handle's end
/// does not take the press from the handle.
#[test]
fn a_hidden_anchor_over_a_handle_end_leaves_the_handle_its_press() {
    use craft_geom::{Anchor, SubPath};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let hidden = d.alloc_id();
    let line = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(151.0, 150.0)), Anchor::corner(Point::new(300.0, 300.0))], false));
    let mut under = vectorcraft_doc::Node::path(hidden, line, vectorcraft_doc::Appearance::default_art());
    under.visible = false;
    let g = d.alloc_id();
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(g, vec![std::sync::Arc::new(curve_with_handle_at_150(id)), std::sync::Arc::new(under)]))
        .unwrap();
    let mut s = Selection::default();
    s.set([g, id]);
    s.anchors.insert(id, [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let press = Point::new(150.6, 150.0);
    assert_eq!(hit_anchor(&c, press, c.point_tol()), None, "the hidden path's anchor does not take the press");
    assert_eq!(hit_handle(&c, press, c.point_tol()), Some((id, 0, 0, true)));
}

/// In isolation mode a selected path outside the isolated group is not picked, so its anchor over
/// a shown handle's end inside the group does not take the press from the handle.
#[test]
fn an_anchor_outside_isolation_over_a_handle_end_leaves_the_handle_its_press() {
    use craft_geom::{Anchor, SubPath};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let g = d.alloc_id();
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(g, vec![std::sync::Arc::new(curve_with_handle_at_150(id))])).unwrap();
    let outside = d.alloc_id();
    let line = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(151.0, 150.0)), Anchor::corner(Point::new(300.0, 300.0))], false));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(outside, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id, outside]);
    s.anchors.insert(id, [(0, 0)].into());
    let p = paint();
    let c = ToolContext { isolation: Some(g), ..cx(&d, &s, &p) };
    let press = Point::new(150.6, 150.0);
    assert_eq!(hit_anchor(&c, press, c.point_tol()), None, "the anchor outside isolation does not take the press");
    assert_eq!(hit_handle(&c, press, c.point_tol()), Some((id, 0, 0, true)));
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, press.x, press.y));
    assert!(matches!(t.state, State::Handle { .. }), "the press takes the handle");
}

/// On an instance of a dynamic symbol, a Direct Selection click picks the object of the symbol's
/// art under the pointer, which is then outlined; Alt and Shift, a static symbol and Group
/// Selection pick the instance whole, as before.
#[test]
fn a_click_on_a_dynamic_instance_picks_the_object_under_the_pointer() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, Symbol};
    let square =
        |id, x: f64| Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
    let art = Node::group(NodeId(0), vec![square(0, 0.0), square(0, 20.0)]);
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.symbols.push(Symbol { dynamic: true, name: "Pair".into(), art: Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let xf = craft_geom::Affine::translate((300.0, 300.0)) * craft_geom::Affine::scale(2.0);
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Pair".into(), xf })).unwrap();
    let (none, p) = (Selection::default(), paint());
    let down = |d: &vectorcraft_doc::Document, sel: &Selection, group: bool, x: f64, y: f64, m: Mods| {
        DirectSelectionTool::new(group).pointer(&cx(d, sel, &p), &PointerEvent::new(PointerKind::Down, x, y).with_mods(m))
    };
    let part = |path: Value| vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": path}))];
    // The second square is drawn at 340..360.
    assert_eq!(down(&d, &none, false, 350.0, 310.0, Mods::default()), part(json!([1])));
    assert_eq!(down(&d, &none, false, 310.0, 310.0, Mods::default()), part(json!([0])));
    let whole = vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
    assert_eq!(down(&d, &none, false, 350.0, 310.0, Mods { alt: true, ..Mods::default() }), whole, "Alt picks the instance");
    let shift = down(&d, &none, false, 350.0, 310.0, Mods { shift: true, ..Mods::default() });
    assert_eq!(shift, vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))]);
    assert_eq!(down(&d, &none, true, 350.0, 310.0, Mods::default()), whole, "Group Selection picks the instance");
    // The part selected: a click on it again keeps it, and it is outlined.
    let mut sel = Selection::default();
    sel.set_symbol_part(id, vec![1]);
    assert_eq!(down(&d, &sel, false, 350.0, 310.0, Mods::default()), vec![]);
    let outline = DirectSelectionTool::new(false).overlays(&cx(&d, &sel, &p));
    let drawn =
        outline.iter().find_map(|o| if let Overlay::Path { path, .. } = o { Some(craft_geom::kurbo::Shape::bounding_box(path)) } else { None });
    assert_eq!(drawn, Some(Rect::new(340.0, 300.0, 360.0, 320.0)));
    // With the part selected, an Alt-click on the instance, or a press on its center point, picks
    // the instance whole again.
    assert_eq!(down(&d, &sel, false, 350.0, 310.0, Mods { alt: true, ..Mods::default() }), whole, "Alt with the part selected");
    d.node_mut(id).unwrap().edit_attrs(|a| a.show_center = Some(true));
    assert_eq!(down(&d, &sel, false, 330.0, 310.0, Mods::default()), whole, "the center point with the part selected");
    // A static symbol: the instance is picked whole.
    d.symbols[0].dynamic = false;
    assert_eq!(down(&d, &none, false, 350.0, 310.0, Mods::default()), whole);
}

/// In a dynamic symbol's art, a Direct Selection press passes over a locked object: it picks the
/// unlocked object beneath it, and where only a locked object is under the pointer it picks the
/// instance whole.
#[test]
fn a_press_on_a_dynamic_instance_passes_over_locked_objects() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, Symbol};
    let square = |x: f64, locked: bool| {
        let mut n = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art());
        n.locked = locked;
        Arc::new(n)
    };
    // The unlocked square at 0..10 has a locked square over it; the square at 20..30 is locked.
    let art = Node::group(NodeId(0), vec![square(0.0, false), square(0.0, true), square(20.0, true)]);
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.symbols.push(Symbol { dynamic: true, name: "Locked".into(), art: Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let xf = craft_geom::Affine::translate((300.0, 300.0));
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Locked".into(), xf })).unwrap();
    let (none, p) = (Selection::default(), paint());
    let down = |x: f64, y: f64| DirectSelectionTool::new(false).pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::Down, x, y));
    assert_eq!(down(305.0, 305.0), vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": [0]}))]);
    assert_eq!(down(325.0, 305.0), vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    // A locked clipping path still clips, but a press on its outline picks the art it clips.
    let mut clip = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    clip.locked = true;
    let art = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(-10.0, -10.0, 30.0, 30.0)), Appearance::default_art());
    let masked = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut d = d.clone();
    d.symbols[0].art = Arc::new(masked);
    let down = |x: f64, y: f64| DirectSelectionTool::new(false).pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::Down, x, y));
    assert_eq!(down(319.0, 310.0), vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": [1]}))]);
}

/// In a dynamic symbol's art, a Direct Selection press passes over a guide path while guides are
/// hidden or locked and picks the square beneath it; with guides shown and unlocked it picks the
/// guide path. The same goes for a press on the edge of a guide used as a clipping path.
#[test]
fn a_press_on_a_dynamic_instance_passes_over_guides_while_they_cannot_be_picked() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, Symbol};
    let square = |r: Rect, is_guide: bool| {
        let mut n = Node::path(NodeId(0), craft_geom::shapes::rectangle(r), Appearance::default_art());
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("Node::path makes a path") };
        *guide = is_guide;
        Arc::new(n)
    };
    let small = Rect::new(0.0, 0.0, 10.0, 10.0);
    let art = Node::group(NodeId(0), vec![square(small, false), square(small, true)]);
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.symbols.push(Symbol { dynamic: true, name: "Guided".into(), art: Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let xf = craft_geom::Affine::translate((300.0, 300.0));
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Guided".into(), xf })).unwrap();
    let (none, p) = (Selection::default(), paint());
    let part = |path: Value| vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": path}))];
    let down = |d: &vectorcraft_doc::Document, guides: bool, x: f64, y: f64| {
        let c = ToolContext { guides_pickable: guides, ..cx(d, &none, &p) };
        DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::Down, x, y))
    };
    assert_eq!(down(&d, false, 305.0, 305.0), part(json!([0])), "guides off: the square beneath");
    assert_eq!(down(&d, true, 305.0, 305.0), part(json!([1])), "guides on: the guide");
    // A guide gives a clip group no clip region, so nothing in the group is hit away from its edge,
    // as outside symbols. With guides off the instance shows nothing, so a press on its edge misses.
    let clip = Rect::new(0.0, 0.0, 20.0, 20.0);
    let masked =
        Node::new(NodeId(0), NodeKind::Group { children: vec![square(clip, true), square(Rect::new(-10.0, -10.0, 30.0, 30.0), false)], clip: true });
    d.symbols[0].art = Arc::new(masked);
    assert_eq!(down(&d, false, 319.0, 310.0), vec![], "guides off: the clipping path's edge");
    assert_eq!(down(&d, true, 319.0, 310.0), part(json!([0])), "guides on: the clipping path's edge");
    // Outside symbols the same press picks the guide, also when its layer holds other art.
    let group = |d: &mut vectorcraft_doc::Document| {
        let mut path = |r: Rect, is_guide: bool| {
            let mut n = Arc::unwrap_or_clone(square(r, is_guide));
            n.id = d.alloc_id();
            Arc::new(n)
        };
        let (clip, under) = (path(Rect::new(100.0, 100.0, 120.0, 120.0), true), path(Rect::new(90.0, 90.0, 130.0, 130.0), false));
        let picked = clip.id;
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Group { children: vec![clip, under], clip: true })).unwrap();
        picked
    };
    let guide = group(&mut d);
    assert_eq!(down(&d, false, 120.0, 107.0), vec![], "guides off: the guide that clips a group");
    assert!(format!("{:?}", down(&d, true, 120.0, 107.0)).contains(&format!("Number({})", guide.0)), "guides on: the guide that clips a group");
}

/// In a dynamic symbol's art, a Direct Selection press on the outline of a clip group's clipping
/// path picks the clipping path, also where the art it clips covers the path's edge; inside the
/// mask away from the edge the art is picked.
#[test]
fn a_press_on_a_clipping_path_in_a_dynamic_instance_picks_it() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, Symbol};
    let rect = |r: Rect| Arc::new(Node::path(NodeId(0), craft_geom::shapes::rectangle(r), Appearance::default_art()));
    let art = Node::new(
        NodeId(0),
        NodeKind::Group { children: vec![rect(Rect::new(0.0, 0.0, 20.0, 20.0)), rect(Rect::new(-10.0, -10.0, 30.0, 30.0))], clip: true },
    );
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.symbols.push(Symbol { dynamic: true, name: "Masked".into(), art: Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let xf = craft_geom::Affine::translate((300.0, 300.0));
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Masked".into(), xf })).unwrap();
    let (none, p) = (Selection::default(), paint());
    let down = |x: f64, y: f64| DirectSelectionTool::new(false).pointer(&cx(&d, &none, &p), &PointerEvent::new(PointerKind::Down, x, y));
    let part = |path: Value| vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": id.0, "path": path}))];
    // The clipping path's right edge is at x = 320; the art covers it.
    assert_eq!(down(321.0, 310.0), part(json!([0])), "just outside the mask, on its edge");
    assert_eq!(down(319.0, 310.0), part(json!([0])), "just inside the mask, on its edge");
    assert_eq!(down(310.0, 310.0), part(json!([1])), "inside the mask, the art");
    // Clipped art from 10 to 30 picked: its outline is cut to the clipping path's bounds (0 to 20),
    // where it is picked.
    let art = Node::new(
        NodeId(0),
        NodeKind::Group { children: vec![rect(Rect::new(0.0, 0.0, 20.0, 20.0)), rect(Rect::new(10.0, 10.0, 30.0, 30.0))], clip: true },
    );
    d.symbols[0].art = Arc::new(art);
    let mut sel = Selection::default();
    sel.set_symbol_part(id, vec![1]);
    let outline = DirectSelectionTool::new(false).overlays(&cx(&d, &sel, &p));
    let drawn =
        outline.iter().find_map(|o| if let Overlay::Path { path, .. } = o { Some(craft_geom::kurbo::Shape::bounding_box(path)) } else { None });
    assert_eq!(drawn, Some(Rect::new(310.0, 310.0, 320.0, 320.0)));
}

/// #3565: selected type on a path shows its path's direction handles, as a path selected whole
/// shows its own, and a press on one drags it with `text.setPathHandle` (Shift: 45° steps round
/// its anchor; Alt: that side only). With Show handles when multiple anchors are selected off they
/// show while the type is selected on its own, as its anchors can't be picked one by one.
#[test]
fn type_on_a_path_shows_and_drags_its_paths_handles() {
    let (mut d, text) = doc_with_path_type();
    let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) else { panic!("type") };
    let vectorcraft_doc::TextKind::OnPath { path, .. } = &mut t.kind else { panic!("on a path") };
    path.subpaths[0].anchors[0].h_out = Point::new(100.0, 200.0);
    path.subpaths[0].anchors[1].h_in = Point::new(400.0, 200.0);
    let p = paint();
    let mut s = Selection::default();
    s.add(text);
    let c = cx(&d, &s, &p);
    let handles = |c: &ToolContext| -> Vec<Point> {
        DirectSelectionTool::new(false).overlays(c).iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(*p) } else { None }).collect()
    };
    assert_eq!(handles(&c), vec![Point::new(100.0, 200.0), Point::new(400.0, 200.0)]);
    let mut t = DirectSelectionTool::new(false);
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 201.0)), vec![Action::Begin("Reshape".into())]);
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 210.0).with_mods(Mods { alt: true, ..Mods::default() }));
    assert!(
        matches!(&a[..], [Action::Preview(n, v)] if n == "text.setPathHandle" && v["id"] == text.0 && v["subpath"] == 0 && v["anchor"] == 0 && v["which"] == "out" && v["independent"] == true),
        "{a:?}"
    );
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 130.0, 210.0)), vec![Action::Commit]);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 399.0, 201.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 390.0, 120.0).with_mods(Mods { shift: true, ..Mods::default() }));
    let Some(Action::Preview(n, v)) = a.first() else { panic!("{a:?}") };
    assert_eq!((n.as_str(), &v["anchor"], &v["which"]), ("text.setPathHandle", &json!(1), &json!("in")));
    assert!((v["x"].as_f64().unwrap() - 400.0).abs() < 1e-9, "Shift keeps it straight above its anchor: {v}");
    assert_eq!(handles(&ToolContext { handles_multiple: false, ..cx(&d, &s, &p) }).len(), 2, "on its own");
    let layer = d.layers[0].id;
    let line = d.alloc_id();
    let path = PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(50.0, 0.0)], false));
    d.insert(Some(layer), 0, vectorcraft_doc::Node::path(line, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    s.add(line);
    assert!(handles(&ToolContext { handles_multiple: false, ..cx(&d, &s, &p) }).is_empty(), "beside a path");
    assert_eq!(handles(&cx(&d, &s, &p)).len(), 2, "beside a path with the setting on");
}

/// An Alt-marquee across clipped art where the clipping path's own shape, but not the region a
/// live effect moved it to, lets it show selects the art in Outline view only, which draws the
/// clipping path without its effects.
#[test]
fn outline_view_marquees_measure_clipped_art_by_the_plain_clipping_path() {
    let (d, _, art) = doc_with_moved_clip_region();
    let s = Selection::default();
    let p = paint();
    let alt = Mods { alt: true, ..Mods::default() };
    let marquee = |outline: bool| {
        let c = ToolContext { outline, ..cx(&d, &s, &p) };
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 440.0, 410.0).with_mods(alt));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 460.0, 430.0).with_mods(alt));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 460.0, 430.0).with_mods(alt))
    };
    let selects = |a: &[Action]| a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([art.0])));
    let a = marquee(true);
    assert!(selects(&a), "outline: {a:?}");
    let a = marquee(false);
    assert!(!selects(&a), "preview: {a:?}");
}

/// #8538: while guides are locked or hidden (`guides` off), a Direct Selection marquee takes
/// neither the anchors nor the crossed segments of a guide path; while guides can be picked, it
/// takes them as on any path.
#[test]
fn a_marquee_skips_the_anchors_and_segments_of_guides_that_cannot_be_picked() {
    let (mut d, id) = doc_with_rect();
    if let Some(NodeKind::Path { guide, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
        *guide = true;
    }
    let (s, p) = (Selection::default(), paint());
    let marquee = |guides: bool, from: (f64, f64), to: (f64, f64)| {
        let cx = ToolContext { guides_pickable: guides, ..cx(&d, &s, &p) };
        let mut t = DirectSelectionTool::new(false);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, to.0, to.1))
    };
    let anchors = |items: Value| vec![Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"}))];
    // Over the corner at (200, 100).
    assert_eq!(marquee(false, (150.0, 50.0), (250.0, 150.0)), anchors(json!([])), "locked or hidden: no anchor");
    assert_eq!(marquee(true, (150.0, 50.0), (250.0, 150.0)), anchors(json!([{"id": id.0, "anchors": [[0, 1]]}])), "shown and unlocked");
    // Across the middle of the top edge.
    let crossed = |a: &[Action]| a.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.segments"));
    assert!(!crossed(&marquee(false, (140.0, 80.0), (160.0, 120.0))), "locked or hidden: no segment");
    assert!(crossed(&marquee(true, (140.0, 80.0), (160.0, 120.0))), "shown and unlocked");
}

/// A hover over a large selected group measures only the paths near the pointer when it asks
/// whether a Cmd press there lands on a part Direct Selection edits.
#[test]
fn over_selected_part_measures_only_the_paths_near_the_pointer() {
    use vectorcraft_doc::{Appearance, Node};
    let mut d = vectorcraft_doc::Document::new(2000.0, 2000.0);
    let l = d.layers[0].id;
    let squares: Vec<std::sync::Arc<Node>> = (0..400)
        .map(|i| {
            let (x, y) = (f64::from(i % 20) * 50.0, f64::from(i / 20) * 50.0);
            let r = craft_geom::shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0));
            std::sync::Arc::new(Node::path(d.alloc_id(), r, Appearance::default_art()))
        })
        .collect();
    let g = d.alloc_id();
    d.insert(Some(l), 0, Node::group(g, squares)).unwrap();
    let p = paint();
    let mut picked = Selection::default();
    picked.add(g);
    let c = cx(&d, &picked, &p);
    let before = MEASURED_PARTS.get();
    assert!(over_selected_part(&c, Point::new(520.0, 520.0)), "on a square's corner");
    assert!(!over_selected_part(&c, Point::new(535.0, 535.0)), "between the squares");
    let measured = MEASURED_PARTS.get() - before;
    assert!(measured < 10, "{measured} of 400 paths measured");
}

/// The cursor, the canvas marks and a press each ask whether a Cmd press at the pointer selects
/// behind: while the document and the selection stay as they are, the selection's paths are
/// measured once for a point.
#[test]
fn select_behind_is_measured_once_for_a_point() {
    use vectorcraft_doc::{Appearance, Node};
    let _held = hold_outside_inputs();
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    d.insert(Some(l), 0, Node::path(id, square, Appearance::default_art())).unwrap();
    // Below it, an object to select behind.
    let back = craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 250.0, 250.0));
    let back_id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(back_id, back, Appearance::default_art())).unwrap();
    let p = paint();
    let mut picked = Selection::default();
    picked.add(id);
    let memo = crate::select::PreviewMemo::default();
    let c = ToolContext { preview_memo: Some(&memo), select_behind: true, behind_armed: true, ..cx(&d, &picked, &p) };
    let at = Point::new(150.0, 150.0);
    let before = MEASURED_PARTS.get();
    assert!(crate::select::selects_behind_at(&c, at), "inside the selected square, away from its anchors");
    assert!(crate::select::selects_behind_at(&c, at));
    assert_eq!(MEASURED_PARTS.get() - before, 1, "measured for the first ask only");
}

/// On a clipped path, only the segments near the pointer are searched for a shown part. In Outline
/// view, where the mask does not count, none is, also when the masks are asked for again.
#[test]
fn only_segments_near_the_pointer_are_searched_for_a_shown_part() {
    let (d, _, _, art) = doc_with_masked_square();
    let away = (0..300).map(|i| Point::new(600.0 + f64::from(i % 2) * 40.0, 100.0 + f64::from(i)));
    // The first segment runs out of the mask at (500, 450); the others lie outside it, away from there.
    let points: Vec<Point> = [Point::new(420.0, 450.0), Point::new(510.0, 450.0)].into_iter().chain(away).collect();
    let path = PathData::single(craft_geom::SubPath::polyline(&points, false));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let outline = ToolContext { outline: true, ..c };
    for (c, looked_at) in [(c, 1), (outline, 0)] {
        let masks = Masks::new(&c);
        for _ in 0..2 {
            let before = MEASURED_SEGMENTS.get();
            let hit = masks.nearest_segment(art, &path, Point::new(502.0, 450.0), c.pick_tol());
            assert!(matches!(hit, Some((0, 0, ..))), "{hit:?}, outline: {}", c.outline);
            assert_eq!(MEASURED_SEGMENTS.get() - before, looked_at, "outline: {}", c.outline);
        }
    }
}

/// A curve on a clipped path is taken where it bulges to, far from both of its anchors.
#[test]
fn a_clipped_curve_is_taken_far_from_its_anchors() {
    let (d, _, _, art) = doc_with_masked_square();
    let (from, to) = (Point::new(410.0, 420.0), Point::new(490.0, 420.0));
    let start = Anchor::with_handles(from, from, Point::new(410.0, 480.0));
    let end = Anchor::with_handles(to, Point::new(490.0, 480.0), to);
    let path = PathData::single(craft_geom::SubPath::new(vec![start, end], false));
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let bulge = path.subpaths[0].segment(0).eval(0.5);
    let (si, seg, t, ..) = Masks::new(&c).nearest_segment(art, &path, bulge + Vec2::new(0.0, 1.0), c.pick_tol()).unwrap();
    assert_eq!((si, seg), (0, 0));
    assert!((t - 0.5).abs() < 1e-3, "{t}");
}

#[test]
fn select_behind_updates_after_handle_geometry_changes() {
    use vectorcraft_doc::{Appearance, Node};
    let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    d.insert(Some(layer), 0, Node::path(id, square, Appearance::default_art())).unwrap();
    let back_id = d.alloc_id();
    let back = craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 250.0, 250.0));
    d.insert(Some(layer), 0, Node::path(back_id, back, Appearance::default_art())).unwrap();
    let paint = paint();
    let mut picked = Selection::default();
    picked.add(id);
    let memo = crate::select::PreviewMemo::default();
    let mut c =
        ToolContext { preview_memo: Some(&memo), select_behind: true, behind_armed: true, theme_handle_side: 12.0, ..cx(&d, &picked, &paint) };
    let at = Point::new(194.5, 194.5);
    assert!(!crate::select::selects_behind_at(&c, at));
    c.theme_handle_side = 8.0;
    assert!(crate::select::selects_behind_at(&c, at));
    assert!(crate::select::selects_behind_at(&c, at));
    c.theme_handle_side = 12.0;
    assert!(!crate::select::selects_behind_at(&c, at));
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    c.screen = Some(crate::ScreenFrame {
        origin: Point::ORIGIN,
        right: Vec2::new(diagonal, diagonal),
        down: Vec2::new(-diagonal, diagonal),
        size: (400.0, 400.0),
        bars: (0.0, 0.0),
    });
    assert!(crate::select::selects_behind_at(&c, at));
    assert!(crate::select::selects_behind_at(&c, at));
    c.screen = None;
    assert!(!crate::select::selects_behind_at(&c, at));
}

/// With two selected groups whose anchors sit on the same point, the highlighted anchor is the one
/// a press takes: the front group's, whatever order the groups were selected in.
#[test]
fn the_highlighted_anchor_of_two_selected_groups_is_the_one_a_press_takes() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (back_path, back, front_path, front) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id, x| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::rectangle(Rect::new(x, x, x + 100.0, x + 100.0)),
            vectorcraft_doc::Appearance::default_art(),
        ))
    };
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(back, vec![path(back_path, 100.0)])).unwrap();
    d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::group(front, vec![path(front_path, 100.0)])).unwrap();
    let p = paint();
    let corner = Point::new(100.0, 100.0);
    for order in [[back, front], [front, back]] {
        let mut s = Selection::default();
        s.set(order);
        let c = cx(&d, &s, &p);
        let pressed = hit_anchor(&c, corner, c.point_tol()).map(|(id, ..)| id);
        assert_eq!(pressed, Some(front_path), "a press takes the front anchor (selected {order:?})");
        assert_eq!(hovered_anchor(&c, corner), Some((front_path, corner)), "the front anchor is highlighted (selected {order:?})");
    }
}

/// Retained spine picks do not hide a notice for this gesture's page-only hits.
#[test]
fn linked_page_notice_uses_current_spine_hits() {
    let (mut d, blend) = blend_doc_with_three_spine_points();
    add_linked_page(&mut d, Rect::new(300.0, 100.0, 400.0, 200.0), "/art/page.pdf");
    let mut selection = Selection::default();
    selection.set([blend]);
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let mut tool = DirectSelectionTool::new(false);
    let shift = Mods { shift: true, ..Mods::default() };
    tool.spine = Some((blend, 1));
    let actions = spine_marquee(&mut tool, &cx, (280.0, 80.0), (350.0, 150.0), shift);
    assert!(actions.contains(&Action::Status(crate::xform::LINKED_PAGE.into())));
    assert_eq!(tool.spine, Some((blend, 1)));
    let actions = spine_marquee(&mut tool, &cx, (280.0, 80.0), (150.0, 320.0), shift);
    assert!(!actions.iter().any(|a| matches!(a, Action::Status(_))));
    let actions = spine_marquee(&mut tool, &cx, (450.0, 80.0), (480.0, 150.0), shift);
    assert!(!actions.iter().any(|a| matches!(a, Action::Status(_))));
}

/// A smart connector is one object to Direct Selection, as to the Selection tool: a press on its end, on its line
/// or a marquee over it selects it whole and never picks an anchor or a segment of its generated path, and a
/// double-click gives it its label.
#[test]
fn direct_selection_takes_a_smart_connector_whole() {
    use vectorcraft_doc::connector::{Connector, Route};
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut wire = Node::path(d.alloc_id(), craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(500.0, 300.0)), Appearance::default_art());
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
    let wire = d.insert(Some(layer), usize::MAX, wire).unwrap();
    let (none, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(wire);
    let whole = vec![Action::Exec("select.set".into(), json!({"ids": [wire.0]}))];
    let parts = |out: &[Action]| out.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.anchors" || c == "select.segments"));
    // On the end, then on the line.
    for x in [300.0, 400.0] {
        let c = cx(&d, &none, &p);
        let mut t = DirectSelectionTool::new(false);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, x, 300.0)), whole, "unselected, at {x}");
        let c = cx(&d, &picked, &p);
        let mut t = DirectSelectionTool::new(false);
        let down = t.pointer(&c, &PointerEvent::new(PointerKind::Down, x, 300.0));
        assert!(!parts(&down), "selected, at {x}: {down:?}");
        let moved = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, x + 30.0, 330.0));
        assert!(moved.iter().any(|a| matches!(a, Action::Begin(n) if n == "Move")), "the drag moves it whole, at {x}: {moved:?}");
    }
    // A marquee over one end.
    let c = cx(&d, &none, &p);
    let mut t = DirectSelectionTool::new(false);
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 280.0, 280.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 320.0, 320.0));
    let up = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 320.0, 320.0));
    assert!(!parts(&up), "{up:?}");
    let items = up.iter().find_map(|a| {
        matches!(a, Action::Exec(c, _) if c == "select.anchorsMany").then(|| match a {
            Action::Exec(_, v) => v["items"].clone(),
            _ => Value::Null,
        })
    });
    assert_eq!(items, Some(json!([{"id": wire.0, "anchors": []}])), "{up:?}");
    // A double-click.
    let double = DirectSelectionTool::new(false).pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 400.0, 300.0));
    assert_eq!(double, vec![Action::Exec("connector.label".into(), json!({"id": wire.0, "at": [400.0, 300.0]})), Action::SwitchTool("type".into())]);
}

/// A connector's label belongs to its connector as a member to its group: a press or a marquee on the label selects
/// the connector, a double-click selects the label, and the selected label is an object like any other.
#[test]
fn direct_selection_reaches_a_connectors_label_through_its_connector() {
    use vectorcraft_doc::connector::{Connector, Label, Route};
    use vectorcraft_doc::{Appearance, Node, NodeKind, TextObject};
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut wire = Node::path(d.alloc_id(), craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(500.0, 300.0)), Appearance::default_art());
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
    let wire = d.insert(Some(layer), usize::MAX, wire).unwrap();
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(400.0, 500.0), "yes", Default::default()))));
    text.extras_mut().connector_label = Some(Label { connector: wire, at: 0.5, offset: Vec2::ZERO, placed: Point::ZERO });
    let text = d.insert(Some(layer), usize::MAX, text).unwrap();
    let at = d.node(text).unwrap().geometric_bounds().unwrap().center();
    let (none, p) = (Selection::default(), paint());
    let mut entered = Selection::default();
    entered.add(text);
    let set = |id: NodeId| Action::Exec("select.set".into(), json!({"ids": [id.0]}));
    let enter = vec![Action::Exec("connector.label".into(), json!({"id": wire.0}))];
    let around = (Point::new(at.x - 60.0, at.y - 60.0), Point::new(at.x + 60.0, at.y + 60.0));
    let ev = |kind, q: Point| PointerEvent::new(kind, q.x, q.y);
    for group in [false, true] {
        let c = cx(&d, &none, &p);
        assert_eq!(DirectSelectionTool::new(group).pointer(&c, &ev(PointerKind::Down, at)), vec![set(wire)], "group: {group}");
        let mut t = DirectSelectionTool::new(group);
        t.pointer(&c, &ev(PointerKind::Down, around.0));
        t.pointer(&c, &ev(PointerKind::Drag, around.1));
        let up = t.pointer(&c, &ev(PointerKind::Up, around.1));
        let ids = |v: &Value| v["items"].as_array().map_or_else(|| v["ids"].clone(), |items| items.iter().map(|i| i["id"].clone()).collect());
        let picked: Vec<Value> = up
            .iter()
            .filter_map(|a| match a {
                Action::Exec(c, v) if c.starts_with("select.") => Some(ids(v)),
                _ => None,
            })
            .collect();
        assert_eq!(picked, vec![json!([wire.0])], "group: {group}: {up:?}");
        let c = cx(&d, &entered, &p);
        assert_eq!(DirectSelectionTool::new(group).pointer(&c, &ev(PointerKind::Down, at)), vec![], "selected, group: {group}");
    }
    let c = cx(&d, &none, &p);
    assert_eq!(DirectSelectionTool::new(false).pointer(&c, &ev(PointerKind::DoubleClick, at)), enter);
}
