use super::*;
use crate::testutil::*;
use vectorcraft_doc::Selection;

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

/// [`doc_with_rect`] (artboard 1 at 0–500, a rectangle at 100–200) plus Artboard 2 at x 600–800,
/// y 0–200.
fn two_boards() -> vectorcraft_doc::Document {
    let (mut d, _) = doc_with_rect();
    let mut ab = d.artboards[0].clone();
    ab.rect = Rect::new(600.0, 0.0, 800.0, 200.0);
    ab.name = "Artboard 2".into();
    d.artboards.push(ab);
    d
}

fn preview_params(a: &[Action]) -> Value {
    a.iter()
        .find_map(|a| match a {
            Action::Preview(_, p) => Some(p.clone()),
            _ => None,
        })
        .unwrap()
}

/// Drag artboard 2 from (700, 100) by (dx, dy) and return the preview's params.
fn drag_board2(cx: &ToolContext, t: &mut ArtboardTool, dx: f64, dy: f64) -> Value {
    t.pointer(cx, &ev(PointerKind::Down, 700.0, 100.0));
    preview_params(&t.pointer(cx, &ev(PointerKind::Drag, 700.0 + dx, 100.0 + dy)))
}

#[test]
fn proportional_corner_resize_snaps_the_projected_handle_to_pixels() {
    let mut d = two_boards();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    for snap_to_pixel in [false, true] {
        let mut c = cx(&d, &s, &p);
        c.smart_guides = false;
        c.snap_to_pixel = snap_to_pixel;
        c.pixel_snap.scaling = true;
        let mut t = ArtboardTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
        let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 200.0, 151.0).with_mods(shift)));
        let width = v["width"].as_f64().unwrap();
        let height = v["height"].as_f64().unwrap();
        assert!((width - height).abs() < 1e-9, "{v}");
        if snap_to_pixel {
            assert!((width - width.round()).abs() < 1e-9 && (width - 175.5).abs() <= 0.5 + 1e-9, "{v}");
        } else {
            assert!((width - 175.5).abs() < 1e-9, "{v}");
        }
    }
}

/// A proportional resize whose corner is on a target stays there, whichever Smart Guides show, though an
/// edge runs 3 pt beside the bleed.
#[test]
fn a_corner_on_a_target_keeps_the_bleed_from_snapping_with_the_guides_off() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    d.setup.bleed = [10.0; 4];
    let l = d.layers[0].id;
    // The first is centered on the corner, and the left edge of the second is at x = 413.
    for r in [Rect::new(380.0, 380.0, 420.0, 420.0), Rect::new(413.0, 0.0, 430.0, 20.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let bounds = OrientedBox::aligned(Rect::new(300.0, 300.0, 400.0, 400.0));
    for (alignment_guides, anchor_path_labels) in [(true, true), (true, false), (false, true), (false, false)] {
        let c = ToolContext { alignment_guides, anchor_path_labels, ..cx(&d, &s, &p) };
        let t = Targets::collect(&d, &[], None).styled(&c);
        let (a, _) = snap_resize(&c, (&t, 4.0), &bounds, Handle::BottomRight, Affine::IDENTITY, true, false);
        let corner = a * Point::new(400.0, 400.0);
        assert!(corner.distance(Point::new(400.0, 400.0)) < 1e-9, "lines {alignment_guides}, labels {anchor_path_labels}: {corner:?}");
    }
}

#[test]
fn proportional_corner_resize_aligns_the_artboard_and_bleed_with_smart_guides() {
    let (mut d, object) = doc_with_rect();
    d.remove(object).unwrap();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut target = d.artboards[0].clone();
    target.rect = Rect::new(200.0, 300.0, 300.0, 400.0);
    d.artboards.push(target);
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    for (bleed, x, y, expected) in [(0.0, 240.0, 156.0, 200.0), (10.0, 225.0, 131.0, 180.0)] {
        d.setup.bleed = [bleed; 4];
        let c = cx(&d, &s, &p);
        let mut t = ArtboardTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
        let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, x, y).with_mods(shift)));
        assert_eq!((v["width"].as_f64(), v["height"].as_f64()), (Some(expected), Some(expected)), "{v}");
    }
}

#[test]
fn artboard_resize_readout_honors_transform_tools_guides() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let measures = |t: &ArtboardTool, c: &ToolContext| t.overlays(c).iter().filter(|o| matches!(o, Overlay::Measure { .. })).count();
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    for on in [true, false] {
        let c = ToolContext { transform_tools_guides: on, ..cx(&d, &s, &p) };
        t.pointer(&c, &ev(PointerKind::Down, 800.0, 100.0));
        t.pointer(&c, &ev(PointerKind::Drag, 820.0, 100.0));
        assert_eq!(measures(&t, &c), usize::from(on), "transform tools {on}");
        t.pointer(&c, &ev(PointerKind::Up, 820.0, 100.0));
    }
    let mut t = ArtboardTool::default();
    let create = ToolContext { measurement_labels: true, transform_tools_guides: false, ..cx(&d, &s, &p) };
    t.pointer(&create, &ev(PointerKind::Down, 900.0, 300.0));
    t.pointer(&create, &ev(PointerKind::Drag, 1000.0, 400.0));
    assert_eq!(measures(&t, &create), 1, "new artboard drag still uses measurement labels");
}

#[test]
fn bounds_follow_the_artboard_while_the_document_shows_the_preview() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut t = ArtboardTool::default();
    assert_eq!(drag_board2(&cx(&d, &s, &p), &mut t, 10.0, 0.0)["dx"], 10.0);
    // The engine applies the preview to the document, as it does during a drag.
    d.artboards[1].rect = Rect::new(610.0, 0.0, 810.0, 200.0);
    let cx = cx(&d, &s, &p);
    assert_eq!(preview_params(&t.pointer(&cx, &ev(PointerKind::Drag, 720.0, 100.0)))["dx"], 20.0);
    let corners: Vec<Point> = t
        .overlays(&cx)
        .iter()
        .filter_map(|o| match o {
            Overlay::Anchor { p, .. } => Some(*p),
            _ => None,
        })
        .collect();
    assert_eq!(corners[0], Point::new(620.0, 0.0), "the handles sit on the moved artboard, not 10 pt past it");
}

#[test]
fn drag_large_distance_within_drawing_area_is_not_throttled() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut t = ArtboardTool::default();
    // Drag artboard 2 across 1500 points in one go:
    let r1 = drag_board2(&cx(&d, &s, &p), &mut t, 500.0, 0.0);
    assert_eq!(r1["dx"], 500.0);
    // Simulating preview update mid-drag:
    d.artboards[1].rect = Rect::new(1100.0, 0.0, 1300.0, 200.0);
    let c = cx(&d, &s, &p);
    // Continue dragging further to 1500 pt:
    let r2 = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 2200.0, 100.0)));
    assert_eq!(r2["dx"], 1500.0);
}

#[test]
fn moving_snaps_to_other_artboards_with_smart_guides() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut t = ArtboardTool::default();
    let mut c = cx(&d, &s, &p);
    // Left edge 3 pt right of artboard 1's right edge (500) → lands on it.
    assert_eq!(drag_board2(&c, &mut t, -97.0, 0.0)["dx"], -100.0);
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { color, .. } if *color == crate::guides::MAGENTA)));
    let drag = ev(PointerKind::Drag, 603.0, 100.0);
    c.smart_guides = false;
    assert_eq!(preview_params(&t.pointer(&c, &drag))["dx"], -97.0);
    let shift_drag = ev(PointerKind::Drag, 603.0, 100.0).with_mods(Mods { shift: true, ..Default::default() });
    assert_eq!(preview_params(&t.pointer(&c, &shift_drag))["dx"], -97.0);
    assert!(t.guides.is_empty());
    c.smart_guides = true;
    assert_eq!(preview_params(&t.pointer(&c, &drag))["dx"], -100.0);
    t.pointer(&c, &ev(PointerKind::Up, 603.0, 100.0));
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { .. })), "guides go away on release");
    c.smart_guides = false;
    assert_eq!(drag_board2(&c, &mut t, -97.0, 0.0)["dx"], -97.0);
}

/// An artboard moved, copied or resized lines up with a user slice with Snap to Slices on.
#[test]
fn moving_snaps_to_slices_with_snap_to_slices_on() {
    let mut d = two_boards();
    let id = d.alloc_id();
    d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(520.0, 300.0, 560.0, 340.0), options: Default::default() });
    let (s, p) = (Selection::default(), paint());
    for (on, dx) in [(false, -37.0), (true, -40.0)] {
        let c = ToolContext { snap_to_slices: on, ..cx(&d, &s, &p) };
        // The left edge, dragged to 563, is 3 pt right of the slice's right edge.
        let mut t = ArtboardTool::default();
        assert_eq!(drag_board2(&c, &mut t, -37.0, 0.0)["dx"], dx);
        let copy = ev(PointerKind::Drag, 663.0, 100.0).with_mods(Mods { alt: true, ..Default::default() });
        assert_eq!(preview_params(&t.pointer(&c, &copy))["dx"], dx, "copied");
        // The left handle, dragged as far.
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
        assert_eq!(preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 563.0, 100.0)))["x"], 600.0 + dx, "resized");
    }
}

/// The Snapping Scope preferences do not limit a moved, copied or resized artboard: it lines up with
/// a slice that touches no artboard and lies outside the isolated layer.
#[test]
fn the_snapping_scope_leaves_a_dragged_artboard_its_slices() {
    use crate::guides::SnapScope;
    let mut d = two_boards();
    let id = d.alloc_id();
    d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(520.0, 300.0, 560.0, 340.0), options: Default::default() });
    let layer = d.layers[0].id;
    let (s, p) = (Selection::default(), paint());
    for scope in [SnapScope { artboard: Some(1), isolated: None }, SnapScope { artboard: None, isolated: Some(layer) }] {
        let c = ToolContext { snap_to_slices: true, snap_scope: scope, ..cx(&d, &s, &p) };
        // The left edge, dragged to 563, is 3 pt right of the slice's right edge.
        let mut t = ArtboardTool::default();
        assert_eq!(drag_board2(&c, &mut t, -37.0, 0.0)["dx"], -40.0, "moved: {scope:?}");
        let copy = ev(PointerKind::Drag, 663.0, 100.0).with_mods(Mods { alt: true, ..Default::default() });
        assert_eq!(preview_params(&t.pointer(&c, &copy))["dx"], -40.0, "copied: {scope:?}");
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
        assert_eq!(preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 563.0, 100.0)))["x"], 560.0, "resized: {scope:?}");
    }
}

/// With Snap to Grid on, an artboard resized in proportion goes to the grid and not to a slice, also
/// with snap targets taking priority over the grid.
#[test]
fn a_proportional_resize_on_the_grid_leaves_the_slices_alone() {
    let mut d = two_boards();
    let id = d.alloc_id();
    d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(760.0, 300.0, 822.0, 340.0), options: Default::default() });
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    // The width after the bottom right corner is dragged to x 820, 2 pt left of the slice's right edge.
    let width = |snap_to_grid: bool, snap_to_slices: bool| {
        let c = ToolContext { snap_to_grid, snap_to_slices, prefer_snap_targets_over_grid: true, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 800.0, 200.0));
        preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 820.0, 220.0).with_mods(shift)))["width"].as_f64().unwrap()
    };
    assert!((width(false, true) - 222.0).abs() < 1e-9, "without the grid, the slice is in reach");
    let grid = width(true, false);
    assert!((grid - 222.0).abs() > 1.0, "{grid}");
    assert_eq!(width(true, true), grid, "the grid");
}

/// A slice clipped at the dragged artboard's own edge does not hold the artboard there: the
/// artboard lines up with the whole slice, while a copy of it lines up with the slice as drawn.
#[test]
fn a_slice_past_the_artboard_does_not_hold_it_in_place() {
    let mut d = two_boards();
    let id = d.alloc_id();
    // Drawn at x 710–800, with its center at 755; the whole slice's center is at 820.
    d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(710.0, 20.0, 930.0, 60.0), options: Default::default() });
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_slices: true, ..cx(&d, &s, &p) };
    let mut t = ArtboardTool::default();
    assert_eq!(drag_board2(&c, &mut t, 3.0, 0.0)["dx"], 3.0);
    assert_eq!(drag_board2(&c, &mut t, 127.0, 0.0)["dx"], 130.0, "the whole slice's right edge");
    let copy = ev(PointerKind::Drag, 752.0, 100.0).with_mods(Mods { alt: true, ..Default::default() });
    assert_eq!(preview_params(&t.pointer(&c, &copy))["dx"], 55.0, "the drawn slice's center");
}

/// An artboard moved, copied or resized lines up with a guide object only while the guides show,
/// also when they are hidden and shown again during the drag.
#[test]
fn dragging_leaves_hidden_guide_objects_alone() {
    let mut d = two_boards();
    add_guide_object(&mut d, craft_geom::shapes::rectangle(Rect::new(530.0, 320.0, 560.0, 370.0)));
    let (s, p) = (Selection::default(), paint());
    let shown = cx(&d, &s, &p);
    let hidden = guides_hidden(&shown);
    let (none, shift, alt) = (Mods::default(), Mods { shift: true, ..Default::default() }, Mods { alt: true, ..Default::default() });
    // Each takes artboard 2's left edge to 2 pt right of the guide object's.
    let (middle, left, corner) = (Point::new(700.0, 100.0), Point::new(600.0, 100.0), Point::new(600.0, 200.0));
    let to_left = Vec2::new(-68.0, 0.0);
    for (name, grab, by, m, key, snapped, raw) in [
        ("move", middle, to_left, none, "dx", -70.0, -68.0),
        ("move along Shift's line", middle, to_left, shift, "dx", -70.0, -68.0),
        ("copy", middle, to_left, alt, "dx", -70.0, -68.0),
        ("side", left, to_left, none, "x", 530.0, 532.0),
        ("proportional corner", corner, Vec2::new(-68.0, 68.0), shift, "x", 530.0, 532.0),
    ] {
        for press in [&shown, &hidden] {
            let mut t = ArtboardTool { active: 1, ..Default::default() };
            t.pointer(press, &ev(PointerKind::Down, grab.x, grab.y));
            for (c, expected) in [(press, if press.guides_visible { snapped } else { raw }), (&hidden, raw), (&shown, snapped)] {
                let at = grab + by;
                let v = preview_params(&t.pointer(c, &ev(PointerKind::Drag, at.x, at.y).with_mods(m)));
                assert!((v[key].as_f64().unwrap() - expected).abs() < 1e-9, "{name}: {v}, not {expected}");
            }
        }
    }
}

#[test]
fn moving_never_snaps_to_itself_or_the_art_it_carries() {
    let mut d = two_boards();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let art = craft_geom::shapes::rectangle(Rect::new(650.0, 50.0, 660.0, 60.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, art, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    // Its own old left edge (600) isn't a target.
    assert_eq!(drag_board2(&c, &mut t, 4.0, 0.0)["dx"], 4.0);
    t.pointer(&c, &ev(PointerKind::Up, 704.0, 100.0));
    // The rectangle moves along: its left edge (650) isn't a target either…
    assert_eq!(drag_board2(&c, &mut t, 52.0, 0.0)["dx"], 52.0);
    t.pointer(&c, &ev(PointerKind::Up, 752.0, 100.0));
    // …unless it stays behind.
    t.move_art = false;
    assert_eq!(drag_board2(&c, &mut t, 52.0, 0.0)["dx"], 50.0);
}

#[test]
fn multi_artboard_move_snaps_only_to_art_that_stays_in_place() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    // The dragged board's left edge approaches the rectangle's right edge at x = 200.
    // No artboard edge or center is near any of the dragged board's three x positions.
    let aligned_x = 700.0 + (200.0 - d.artboards[1].rect.x0);
    let pointer_x = aligned_x + 2.0;
    for (locked, copy, expected_x, moving) in
        [(false, false, pointer_x, json!([0, 1])), (false, true, aligned_x, json!([0, 1])), (true, false, aligned_x, json!([1]))]
    {
        d.artboards[0].locked = locked;
        let c = ToolContext { move_locked_with_artboard: true, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(shift));
        t.pointer(&c, &ev(PointerKind::Up, 700.0, 100.0).with_mods(shift));
        let mods = Mods { alt: copy, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(mods));
        let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, pointer_x, 100.0).with_mods(mods)));
        assert_eq!(v["indices"], moving);
        assert_eq!(v["dx"].as_f64(), Some(expected_x - 700.0), "locked={locked}, copy={copy}");
    }
}

/// Art that is also on a locked artboard stays behind when its artboard moves, so the move
/// snaps to it, as to any art that stays.
#[test]
fn moving_snaps_to_the_art_a_locked_artboard_keeps() {
    let mut d = two_boards();
    let mut locked = d.artboards[0].clone();
    locked.rect = Rect::new(640.0, 40.0, 700.0, 70.0);
    locked.locked = true;
    d.artboards.push(locked);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let art = craft_geom::shapes::rectangle(Rect::new(650.0, 50.0, 660.0, 60.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, art, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    // Artboard 2's left edge, 600 + 52, snaps to the rectangle's at 650.
    assert_eq!(drag_board2(&c, &mut t, 52.0, 0.0)["dx"], 50.0);
}

#[test]
fn moving_snaps_to_grid_and_pixels() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut t = ArtboardTool::default();
    let mut c = cx(&d, &s, &p);
    c.snap_to_grid = true;
    // Grid step 72 / 8 = 9: x 610 → 612, y 4 → 0.
    let v = drag_board2(&c, &mut t, 10.0, 4.0);
    assert_eq!((v["dx"].as_f64(), v["dy"].as_f64()), (Some(12.0), Some(0.0)));
    t.pointer(&c, &ev(PointerKind::Up, 710.0, 104.0));
    c.snap_to_grid = false;
    c.snap_to_pixel = true;
    let v = drag_board2(&c, &mut t, 10.4, 3.6);
    assert_eq!((v["dx"].as_f64(), v["dy"].as_f64()), (Some(10.0), Some(4.0)));
}

/// With Snap to Pixel on, an artboard moved, copied or resized to whole pixels shows the Smart Guide
/// of the other artboard's edge it lines up with, but not of an edge between pixels.
#[test]
fn an_artboard_on_whole_pixels_shows_the_guides_of_what_it_lines_up_with() {
    let (s, p) = (Selection::default(), paint());
    for edge in [500.0, 500.4] {
        let mut d = two_boards();
        d.artboards[0].rect.x1 = edge;
        for smart_guides in [true, false] {
            let c = ToolContext { snap_to_pixel: true, smart_guides, ..cx(&d, &s, &p) };
            let check = |t: &ArtboardTool, what: &str| {
                let at = |x: f64| (x - 500.0).abs() < 0.5;
                let upright = t.guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if at(a.x) && at(b.x)));
                assert_eq!(upright, smart_guides && edge == 500.0, "{what} edge={edge} smart_guides={smart_guides}: {:?}", t.guides);
            };
            let moved = |v: Value| assert!((v["dx"].as_f64().unwrap() + 100.0).abs() < 1e-9, "{v}");
            let mut t = ArtboardTool::default();
            moved(drag_board2(&c, &mut t, -99.8, 0.0));
            check(&t, "moved");
            for (what, mods) in [("Shift", Mods { shift: true, ..Default::default() }), ("Alt", Mods { alt: true, ..Default::default() })] {
                moved(preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 600.2, 100.0).with_mods(mods))));
                check(&t, what);
            }
            // The left handle, dragged as far.
            let mut t = ArtboardTool { active: 1, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
            let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 500.2, 100.0)));
            assert!((v["x"].as_f64().unwrap() - 500.0).abs() < 1e-9, "{v}");
            check(&t, "resized");
        }
    }
}

/// An artboard resized to less than 1 pt is 1 pt wide from its left edge, so its right edge does not
/// lie where the resize put it: a guide shows for the left edge dragged to another artboard's edge,
/// but not for the right one, with Snap to Pixel on or off.
#[test]
fn an_artboard_at_its_smallest_size_shows_the_guides_of_edges_that_stay_put() {
    let (s, p) = (Selection::default(), paint());
    for snap_to_pixel in [true, false] {
        for (rect, from, x, shown) in
            [(Rect::new(600.4, 0.0, 800.4, 100.0), 800.4, 600.4, false), (Rect::new(400.0, 0.0, 601.4, 100.0), 400.0, 601.0, true)]
        {
            let mut d = two_boards();
            d.artboards[0].rect = Rect::new(0.0, 300.0, 601.0, 500.0);
            d.artboards[1].rect = rect;
            let c = ToolContext { snap_to_pixel, smart_guides: true, ..cx(&d, &s, &p) };
            let mut t = ArtboardTool { active: 1, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, from, 50.0));
            let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 601.2, 50.0)));
            let there = |o: &Overlay| match o {
                Overlay::Line { a, b, .. } => a.x == b.x && (a.x - 601.0).abs() < 1e-6,
                Overlay::Label { p, .. } => (p.x - 601.0).abs() < 1e-6,
                _ => false,
            };
            assert_eq!(t.guides.iter().any(there), shown, "snap_to_pixel={snap_to_pixel} {rect:?}: {:?}", t.guides);
            let is = |key: &str, want: f64| (v[key].as_f64().unwrap() - want).abs() < 1e-9;
            assert!(is("x", x) && is("width", 1.0), "snap_to_pixel={snap_to_pixel}: {v}");
        }
        // The bottom right corner: 1 pt high, its right edge still on the other artboard's edge.
        let mut d = two_boards();
        d.artboards[0].rect = Rect::new(0.0, 300.0, 700.0, 500.0);
        d.artboards[1].rect = Rect::new(600.0, 0.4, 800.0, 100.4);
        let c = ToolContext { snap_to_pixel, smart_guides: true, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 800.0, 100.4));
        let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 700.2, 1.0)));
        assert!((v["height"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{v}");
        let upright = t.guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if (a.x - 700.0).abs() < 1e-6 && (b.x - 700.0).abs() < 1e-6));
        let label = t.guides.iter().any(|o| matches!(o, Overlay::Label { p, .. } if p.distance(Point::new(700.0, 1.4)) < 1e-6));
        assert!(upright && label, "snap_to_pixel={snap_to_pixel}: {:?}", t.guides);
    }
}

/// Artboards moved together leave each other's old places out of the Smart Guides targets, with Snap
/// to Pixel on or off: the first one dragged to where the second one was neither snaps there nor shows
/// its guides. A copy leaves both originals, so it does.
#[test]
fn artboards_moved_together_do_not_line_up_with_their_old_places() {
    let mut d = two_boards();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    d.artboards[1].rect = Rect::new(300.0, 300.0, 400.0, 400.0);
    let (s, p) = (Selection::default(), paint());
    for (snap_to_pixel, by) in [(true, 300.2), (false, 302.0)] {
        let c = ToolContext { snap_to_pixel, smart_guides: true, ..cx(&d, &s, &p) };
        for copy in [false, true] {
            let mods = Mods { alt: copy, ..Default::default() };
            let mut t = ArtboardTool { active: 0, others: vec![1], ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, 50.0, 50.0));
            let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 50.0 + by, 50.0 + by).with_mods(mods)));
            assert_eq!(v["indices"], json!([0, 1]), "{v}");
            let to = if copy || snap_to_pixel { 300.0 } else { by };
            let landed = |axis: &str| (v[axis].as_f64().unwrap() - to).abs() < 1e-9;
            assert!(landed("dx") && landed("dy"), "snap_to_pixel={snap_to_pixel} copy={copy}: {v}");
            assert_eq!(!t.guides.is_empty(), copy, "snap_to_pixel={snap_to_pixel} copy={copy}: {:?}", t.guides);
        }
    }
}

/// With snap targets taking priority over the grid, a drawn artboard still goes to the grid, inside
/// an artboard (with Shift) and outside every one.
#[test]
fn a_drawn_artboard_goes_to_the_grid_when_snap_targets_take_priority() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, prefer_snap_targets_over_grid: true, ..cx(&d, &s, &p) };
    let shift = Mods { shift: true, ..Default::default() };
    // Grid step 72 / 8 = 9. The first press is beside the rectangle's corner and its release beside
    // artboard 1's; the second press is beside artboard 2's corner.
    for (mods, from, to, want) in [
        (shift, (201.0, 199.0), (499.0, 499.0), Rect::new(198.0, 198.0, 495.0, 495.0)),
        (Mods::default(), (802.0, 202.0), (998.0, 398.0), Rect::new(801.0, 198.0, 999.0, 396.0)),
    ] {
        let mut t = ArtboardTool::default();
        t.pointer(&c, &ev(PointerKind::Down, from.0, from.1).with_mods(mods));
        t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(mods));
        let Some(Drag::Create { start, cur, .. }) = t.drag else { panic!("a new artboard is being drawn") };
        assert_eq!(Rect::from_points(start, cur), want);
    }
}

#[test]
fn resizing_snaps_the_dragged_handle() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    let c = cx(&d, &s, &p);
    // Left handle to 3 pt off artboard 1's right edge.
    t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 503.0, 100.0)));
    assert_eq!((v["x"].as_f64(), v["width"].as_f64()), (Some(500.0), Some(300.0)));
    t.pointer(&c, &ev(PointerKind::Up, 503.0, 100.0));
    // The handle, not the pointer, follows: grabbed 2 pt left of it, dragged 10 pt.
    t.pointer(&c, &ev(PointerKind::Down, 798.0, 100.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 808.0, 100.0)));
    assert_eq!(v["width"].as_f64(), Some(210.0));
}

/// In a view turned 90° the handles' cursors turn with the view.
#[test]
fn handle_cursors_turn_with_the_view() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let t = ArtboardTool { active: 1, ..Default::default() };
    let mut c = cx(&d, &s, &p);
    let (top, right) = (Point::new(700.0, 0.0), Point::new(800.0, 100.0));
    assert_eq!(t.cursor(&c, top, Mods::default()), Cursor::ResizeV);
    c.screen = turned_view(90.0);
    assert_eq!(t.cursor(&c, top, Mods::default()), Cursor::ResizeH);
    assert_eq!(t.cursor(&c, right, Mods::default()), Cursor::ResizeV);
}

/// Shift-click selects several artboards (#1139): a drag moves them all, Shift-click takes one
/// out again, a plain click on an unselected one selects just it, and Delete removes all the
/// selected ones (one artboard is always left).
#[test]
fn shift_click_selects_several_artboards_that_move_and_delete_together() {
    let mut d = two_boards();
    let mut third = d.artboards[0].clone();
    third.rect = Rect::new(0.0, 600.0, 200.0, 800.0);
    d.artboards.push(third);
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let click = |t: &mut ArtboardTool, x: f64, y: f64, m: Mods| {
        t.pointer(&c, &ev(PointerKind::Down, x, y).with_mods(m));
        t.pointer(&c, &ev(PointerKind::Up, x, y).with_mods(m));
    };
    let mut t = ArtboardTool::default();
    click(&mut t, 450.0, 450.0, Mods::default());
    click(&mut t, 700.0, 100.0, shift);
    assert_eq!(t.options()["selected"], json!([1, 0]), "the Shift-clicked one is active");
    // A drag from either moves both.
    t.pointer(&c, &ev(PointerKind::Down, 450.0, 450.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 470.0, 450.0)));
    assert_eq!((v["indices"].clone(), v["dx"].as_f64()), (json!([0, 1]), Some(20.0)));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 470.0, 450.0)), vec![Action::Commit]);
    // Delete removes both; with all three selected the keys retain the original first board.
    assert_eq!(t.key(&c, ToolKey::Delete, Mods::default()), vec![Action::Exec("artboard.delete".into(), json!({"indices": [0, 1]}))]);
    for key in [ToolKey::Delete, ToolKey::Backspace] {
        t.set_option("selected", &json!([2, 0, 1]));
        assert!(t.claims_key(&c, key));
        assert_eq!(t.key(&c, key, Mods::default()), vec![Action::Exec("artboard.delete".into(), json!({"indices": [1, 2]}))]);
        assert_eq!(t.options()["selected"], json!([0]));
    }
    t.set_option("selected", &json!([0, 1, 2]));
    // Shift-click takes one out; a plain click on an unselected one selects just it.
    click(&mut t, 100.0, 700.0, shift);
    assert_eq!(t.options()["selected"], json!([0, 1]));
    click(&mut t, 100.0, 700.0, Mods::default());
    assert_eq!(t.options()["selected"], json!([2]));
}

/// The arrow keys move the selected artboards by the keyboard increment, Shift ten times as far,
/// with their art when Move Artwork with Artboard is on (#2103): the tool claims them, so they
/// no longer fall through to object.nudge and move only the selected art. A locked artboard
/// stays, and during a drag the arrows do nothing.
#[test]
fn arrow_keys_nudge_the_selected_artboards() {
    let mut d = two_boards();
    let mut third = d.artboards[0].clone();
    third.rect = Rect::new(0.0, 600.0, 200.0, 800.0);
    third.locked = true;
    d.artboards.push(third);
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.keyboard_increment = 2.0;
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    let moved = |p: Value| vec![Action::Exec("artboard.move".into(), p)];
    for key in [ToolKey::Left, ToolKey::Right, ToolKey::Up, ToolKey::Down] {
        assert!(t.claims_key(&c, key), "{key:?}");
    }
    assert_eq!(t.key(&c, ToolKey::Right, Mods::default()), moved(json!({"index": 1, "dx": 2.0, "dy": 0.0, "moveArt": true})));
    assert_eq!(t.key(&c, ToolKey::Up, shift), moved(json!({"index": 1, "dx": 0.0, "dy": -20.0, "moveArt": true})));
    t.move_art = false;
    t.set_option("selected", &json!([0, 1, 2]));
    assert_eq!(
        t.key(&c, ToolKey::Left, Mods::default()),
        moved(json!({"indices": [0, 1], "dx": -2.0, "dy": 0.0, "moveArt": false})),
        "the locked artboard stays"
    );
    t.set_option("selected", &json!([2]));
    assert_eq!(t.key(&c, ToolKey::Down, Mods::default()), vec![], "only a locked artboard selected");
    t.set_option("selected", &json!([1]));
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0));
    assert_eq!(t.key(&c, ToolKey::Down, Mods::default()), vec![], "not during a drag");
}

/// A click selects a locked artboard, but a drag neither moves it nor copies it (Alt), a press
/// on its edge doesn't resize it, it shows no handles, the pointer over it is the arrow, and
/// Delete leaves it. With an unlocked artboard selected too, a drag and Delete act on that one.
/// With Shift the pointer over it is the crosshair, a Shift-click toggles it, and a Shift-drag
/// inside it draws a new artboard, as over any artboard.
#[test]
fn a_locked_artboard_is_not_moved_resized_or_deleted() {
    let mut d = two_boards();
    d.artboards[1].locked = true;
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let mut t = ArtboardTool::default();
    for m in [Mods::default(), Mods { alt: true, ..Default::default() }] {
        t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(m));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 750.0, 100.0).with_mods(m)).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 750.0, 100.0).with_mods(m)).is_empty());
    }
    assert_eq!(t.options()["selected"], json!([1]), "the click selects it");
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Anchor { .. })), "no handles");
    // A press on its left edge, where a handle would be.
    t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
    assert!(t.pointer(&c, &ev(PointerKind::Drag, 550.0, 100.0)).is_empty());
    t.pointer(&c, &ev(PointerKind::Up, 550.0, 100.0));
    for x in [600.0, 700.0] {
        assert_eq!(t.cursor(&c, Point::new(x, 100.0), Mods::default()), Cursor::Arrow);
    }
    assert!(t.key(&c, ToolKey::Delete, Mods::default()).is_empty());
    t.set_option("selected", &json!([0, 1]));
    t.pointer(&c, &ev(PointerKind::Down, 450.0, 450.0));
    assert_eq!(preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 470.0, 450.0)))["indices"], json!([0]));
    t.pointer(&c, &ev(PointerKind::Up, 470.0, 450.0));
    t.set_option("selected", &json!([0, 1]));
    assert_eq!(t.key(&c, ToolKey::Delete, Mods::default()), vec![Action::Exec("artboard.delete".into(), json!({"index": 0}))]);
    let shift = Mods { shift: true, ..Default::default() };
    assert_eq!(t.cursor(&c, Point::new(700.0, 100.0), shift), Cursor::Crosshair);
    t.set_option("selected", &json!([0, 1]));
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(shift));
    assert!(t.pointer(&c, &ev(PointerKind::Up, 700.0, 100.0).with_mods(shift)).is_empty());
    assert_eq!(t.options()["selected"], json!([0]), "the Shift-click takes it out");
    t.pointer(&c, &ev(PointerKind::Down, 650.0, 50.0).with_mods(shift));
    assert!(t.pointer(&c, &ev(PointerKind::Drag, 690.0, 80.0).with_mods(shift)).is_empty(), "no move preview");
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 690.0, 80.0).with_mods(shift)), create_artboard(Rect::new(650.0, 50.0, 690.0, 80.0)));
}

/// A Shift-click toggles its artboard when the button comes up, so the press alone leaves the
/// selection as it was.
#[test]
fn a_shift_click_toggles_its_artboard_on_release() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(shift)), vec![]);
    assert_eq!(t.options()["selected"], json!([0]), "the press alone selects nothing");
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 701.0, 100.0).with_mods(shift)), vec![]);
    assert_eq!(t.options()["selected"], json!([1, 0]));
    for kind in [PointerKind::Down, PointerKind::Up] {
        t.pointer(&c, &ev(kind, 700.0, 100.0).with_mods(shift));
    }
    assert_eq!(t.options()["selected"], json!([0]), "a second Shift-click takes it out");
}

/// Shift-drag inside an artboard draws a new artboard there, neither square nor moving the
/// artboard it starts in, and the cursor shows a crosshair while Shift is held.
#[test]
fn a_shift_drag_inside_an_artboard_draws_a_new_one() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    assert_eq!(t.cursor(&c, Point::new(300.0, 300.0), Mods::default()), Cursor::Move);
    assert_eq!(t.cursor(&c, Point::new(300.0, 300.0), shift), Cursor::Crosshair);
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0).with_mods(shift)), vec![]);
    assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, 420.0, 380.0).with_mods(shift)), vec![], "no move preview");
    assert!(matches!(t.overlays(&c)[0], Overlay::Marquee(_)));
    let a = t.pointer(&c, &ev(PointerKind::Up, 420.0, 380.0).with_mods(shift));
    assert_eq!(a, create_artboard(Rect::new(300.0, 300.0, 420.0, 380.0)));
    assert_eq!(t.options()["selected"], json!([0]), "the artboard drawn in is not toggled");
}

/// Shift-drag on the pasteboard is a marquee: the artboards it touches leave the selection
/// or join it, the last one joining becoming active, and no artboard is drawn.
#[test]
fn a_shift_drag_on_the_pasteboard_selects_the_artboards_it_touches() {
    let mut d = two_boards();
    let mut third = d.artboards[0].clone();
    third.rect = Rect::new(0.0, 600.0, 200.0, 800.0);
    d.artboards.push(third);
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    let marquee = |t: &mut ArtboardTool, from: (f64, f64), to: (f64, f64)| {
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, from.0, from.1).with_mods(shift)), vec![]);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(shift)), vec![]);
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))));
        t.pointer(&c, &ev(PointerKind::Up, to.0, to.1).with_mods(shift))
    };
    // From between the artboards across Artboard 1 (selected) and Artboard 3: 1 leaves, 3 joins.
    assert_eq!(marquee(&mut t, (550.0, 150.0), (150.0, 650.0)), vec![]);
    assert_eq!(t.options()["selected"], json!([2]));
    // Right of Artboard 2 across its corner: it joins and becomes active.
    assert_eq!(marquee(&mut t, (850.0, -50.0), (700.0, 100.0)), vec![]);
    assert_eq!(t.options()["selected"], json!([1, 2]));
    // A Shift-click on the pasteboard changes nothing.
    assert_eq!(marquee(&mut t, (550.0, 150.0), (551.0, 150.0)), vec![]);
    assert_eq!(t.options()["selected"], json!([1, 2]));
}

/// The `(dx, dy)` of an `artboard.move` preview.
fn moved_by(v: &Value) -> (f64, f64) {
    (v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap())
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

/// Shift held once a move is under way keeps it to the level, upright or 45° line, at the length
/// dragged (#8580); without Shift it follows the pointer again. (A Shift-press draws or
/// selects rather than moving: `a_shift_drag_inside_an_artboard_draws_a_new_one`.)
#[test]
fn shift_held_during_a_move_keeps_it_to_its_line() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0));
    let mut drag = |dx: f64, dy: f64, m: Mods| moved_by(&preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 700.0 + dx, 100.0 + dy).with_mods(m))));
    assert!(near(drag(30.0, 10.0, shift), (1000f64.sqrt(), 0.0)), "level");
    assert!(near(drag(12.0, 40.0, shift), (0.0, 1744f64.sqrt())), "upright");
    let (dx, dy) = drag(30.0, 28.0, shift);
    assert!(dx > 0.0 && (dx - dy).abs() < 1e-9, "45°: {dx} {dy}");
    // Shift released: the move follows the pointer.
    assert_eq!(drag(30.0, 10.0, Mods::default()), (30.0, 10.0));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 730.0, 110.0)), vec![Action::Commit]);
    // A new artboard drawn on the pasteboard isn't kept square by Shift held during the drag.
    t.pointer(&c, &ev(PointerKind::Down, 1000.0, 1000.0));
    t.pointer(&c, &ev(PointerKind::Drag, 1100.0, 1050.0).with_mods(shift));
    let a = t.pointer(&c, &ev(PointerKind::Up, 1100.0, 1050.0).with_mods(shift));
    assert_eq!(a, create_artboard(Rect::new(1000.0, 1000.0, 1100.0, 1050.0)));
}

/// An Alt-drag copy keeps to its line with Shift too, and the line turns with General › Constrain
/// Angle.
#[test]
fn shift_keeps_an_alt_drag_copy_to_its_line_from_the_constrain_angle() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let alt = Mods { alt: true, ..Default::default() };
    let both = Mods { alt: true, shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(alt));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 730.0, 110.0).with_mods(both)));
    assert!(near(moved_by(&v), (1000f64.sqrt(), 0.0)) && v["copy"] == true, "{v}");
    // Alt released and pressed again mid-drag: a constrained move, then a constrained copy again.
    let a = t.pointer(&c, &ev(PointerKind::Drag, 730.0, 110.0).with_mods(Mods { shift: true, ..Default::default() }));
    assert_eq!(a[..2], [Action::Cancel, Action::Begin("Move Artboard".into())]);
    let v = preview_params(&a);
    assert!(near(moved_by(&v), (1000f64.sqrt(), 0.0)) && v["copy"] == false, "{v}");
    let a = t.pointer(&c, &ev(PointerKind::Drag, 730.0, 110.0).with_mods(both));
    assert_eq!(a[..2], [Action::Cancel, Action::Begin("Duplicate Artboard".into())]);
    assert!(near(moved_by(&preview_params(&a)), (1000f64.sqrt(), 0.0)));
    t.pointer(&c, &ev(PointerKind::Up, 730.0, 110.0).with_mods(both));
    // Constrain Angle 30°: the lines run in 45° steps from 30° up the page (30° up, 15° down, …),
    // and a drag 18.4° below level keeps to the one 15° below level (down the page is positive y).
    c.constrain_angle = 30.0;
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0));
    let (dx, dy) =
        moved_by(&preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 730.0, 110.0).with_mods(Mods { shift: true, ..Default::default() }))));
    assert!((dy.atan2(dx).to_degrees() - 15.0).abs() < 1e-9, "{dx} {dy}");
}

/// Snaps slide a move Shift keeps to its line along that line: Smart Guides, the grid and whole
/// pixels never take it off the line.
#[test]
fn snaps_keep_a_shift_move_on_its_line() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    let mut c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    let mut drag = |c: &ToolContext, dx: f64, dy: f64| {
        t.pointer(c, &ev(PointerKind::Down, 700.0, 100.0));
        let v = moved_by(&preview_params(&t.pointer(c, &ev(PointerKind::Drag, 700.0 + dx, 100.0 + dy).with_mods(shift))));
        t.pointer(c, &ev(PointerKind::Up, 700.0 + dx, 100.0 + dy).with_mods(shift));
        v
    };
    // Level, 101.5 pt left: the left edge, 1.5 pt past artboard 1's right edge (500), slides back
    // onto it, and the move stays level.
    assert!(near(drag(&c, -97.0, 30.0), (-100.0, 0.0)));
    c.smart_guides = false;
    c.snap_to_grid = true;
    // Grid step 72 / 8 = 9: x 620.9 → 621, y stays 0 (not 9, where it would snap off the line).
    assert!(near(drag(&c, 20.0, 6.0), (21.0, 0.0)));
    c.snap_to_grid = false;
    c.snap_to_pixel = true;
    assert!(near(drag(&c, 10.0, 3.0), (10.0, 0.0)));
}

/// While Shift keeps a move to its line the cursor stays the move cursor, also where the pointer
/// has left the moved artboard; before a press, Shift shows the crosshair of a drag that draws or
/// selects.
#[test]
fn shift_during_a_move_keeps_the_move_cursor() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    let over = Point::new(1100.0, 250.0);
    assert_eq!(t.cursor(&cx(&d, &s, &p), Point::new(700.0, 100.0), shift), Cursor::Crosshair);
    t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 700.0, 100.0));
    let (dx, dy) = moved_by(&preview_params(&t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Drag, over.x, over.y).with_mods(shift))));
    // The engine shows the preview: the level move leaves the pointer 50 pt below the artboard.
    d.artboards[1].rect = d.artboards[1].rect + Vec2::new(dx, dy);
    assert!(!d.artboards[1].rect.contains(over));
    assert_eq!(t.cursor(&cx(&d, &s, &p), over, shift), Cursor::Move);
}

/// Escape during a marquee or while a new artboard is being drawn ends the gesture without
/// selecting or drawing anything and keeps the tool; the next Escape leaves it.
#[test]
fn escape_cancels_a_marquee_or_a_new_artboard_and_keeps_the_tool() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let shift = Mods { shift: true, ..Default::default() };
    let mut t = ArtboardTool::default();
    // A Shift-drag marquee on the pasteboard, a Shift-drag inside Artboard 1 and a plain drag on
    // the pasteboard.
    let drags =
        [((850.0, -50.0), (700.0, 100.0), shift), ((300.0, 300.0), (420.0, 380.0), shift), ((1000.0, 1000.0), (1100.0, 1050.0), Mods::default())];
    for (from, to, mods) in drags {
        t.pointer(&c, &ev(PointerKind::Down, from.0, from.1).with_mods(mods));
        t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(mods));
        assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![], "Escape from {from:?} only ends the gesture");
        assert!(!t.busy());
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, to.0, to.1).with_mods(mods)), vec![], "the release draws nothing");
        assert_eq!(t.options()["selected"], json!([0]), "the release selects nothing");
    }
    assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("selection".into())]);
}

/// Scale Artwork with Artboard (#602): the resize asks for the art to scale, keeps the artboard's
/// proportions, and never snaps to the art scaling with it.
#[test]
fn scale_art_resizes_proportionally_without_snapping_to_its_art() {
    let mut d = two_boards();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let art = craft_geom::shapes::rectangle(Rect::new(700.0, 50.0, 710.0, 60.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, art, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    // Off: the right handle 3 pt past the art's right edge (710) lands on it; the height stays.
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    t.pointer(&c, &ev(PointerKind::Down, 800.0, 100.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 713.0, 100.0)));
    assert_eq!((v["width"].as_f64(), v["height"].as_f64(), v.get("scaleArt")), (Some(110.0), Some(200.0), None));
    t.pointer(&c, &ev(PointerKind::Up, 713.0, 100.0));
    // On: the art scales along, so it's no target, and the height follows the width.
    t.set_option("scaleArt", &json!(true));
    assert_eq!(t.options()["scaleArt"], true);
    t.pointer(&c, &ev(PointerKind::Down, 800.0, 100.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 713.0, 100.0)));
    assert_eq!((v["width"].as_f64(), v["scaleArt"].as_bool()), (Some(113.0), Some(true)));
    assert!((v["height"].as_f64().unwrap() - 113.0).abs() < 1e-9);
}

#[test]
fn resize_snap_targets_follow_geometry_instead_of_managed_marks_ownership() {
    for inside in [true, false] {
        let mut widths = Vec::new();
        for managed in [false, true] {
            let mut d = two_boards();
            d.artboards[1].id = d.artboards[0].id + 1;
            let owner = d.artboards[usize::from(!inside)].id.to_string();
            let layer = d.layers[0].id;
            let id = d.alloc_id();
            let x = if inside { 700.0 } else { 900.0 };
            let art = craft_geom::shapes::rectangle(Rect::new(x, 50.0, x + 10.0, 60.0));
            d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, art, vectorcraft_doc::Appearance::default_art())).unwrap();
            if managed {
                d.node_mut(layer).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), "layer".into())));
                d.node_mut(id).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), owner)));
            }
            let (s, p) = (Selection::default(), paint());
            let c = ToolContext { smart_guides: true, ..cx(&d, &s, &p) };
            let mut t = ArtboardTool { active: 1, scale_art: true, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, 800.0, 100.0));
            let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, x + 13.0, 100.0)));
            let width = params["width"].as_f64().unwrap();
            if inside {
                assert!(width > x + 10.0 - 600.0, "art scaling with the board must not attract its handle: {params}");
            } else {
                assert!(width < x + 13.0 - 600.0, "stationary art outside the board must attract its handle: {params}");
            }
            widths.push(width);
        }
        assert_eq!(widths.len(), 2);
        assert_eq!(widths[0], widths[1], "marks ownership must not change resize collection");
    }
}

/// Over the right or bottom edge of an artboard that is not active the cursor shows Move and a
/// click selects that artboard, as on its left or top edge.
#[test]
fn a_click_on_an_artboards_right_or_bottom_edge_selects_it() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    for at in [Point::new(800.0, 100.0), Point::new(700.0, 200.0)] {
        let mut t = ArtboardTool::default();
        assert_eq!(t.cursor(&c, at, Mods::default()), Cursor::Move, "{at:?}");
        t.pointer(&c, &ev(PointerKind::Down, at.x, at.y));
        t.pointer(&c, &ev(PointerKind::Up, at.x, at.y));
        assert_eq!(t.options()["selected"], json!([1]), "{at:?}");
    }
}

/// The artboard a resize preview `a` asks for.
fn preview_rect(a: &[Action]) -> Rect {
    let v = preview_params(a);
    let [x, y, w, h] = ["x", "y", "width", "height"].map(|k| v[k].as_f64().unwrap());
    Rect::new(x, y, x + w, y + h)
}

/// Is `a` a preview that moves artboard `index`?
fn moves_board(a: &[Action], index: usize) -> bool {
    matches!(a.last(), Some(Action::Preview(id, v)) if id == "artboard.move" && v["index"] == json!(index))
}

/// Away from its middle a side drags as its handle does (#11623), from both sides of the edge and
/// at any zoom: the side follows the pointer and the other three stay. The cursor announces it
/// before the press and stays while the pointer is off the edge.
#[test]
fn an_edge_resizes_the_active_artboard_away_from_its_handle() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let board = d.artboards[1].rect;
    for zoom in [1.0, 4.0] {
        let c = ToolContext { zoom, smart_guides: false, ..cx(&d, &s, &p) };
        for off in [c.tol(-3.0), 0.0, c.tol(3.0)] {
            let cases = [
                (Point::new(640.0, board.y0 - off), Vec2::new(7.0, -30.0), Cursor::ResizeV),
                (Point::new(board.x1 + off, 40.0), Vec2::new(30.0, 7.0), Cursor::ResizeH),
                (Point::new(640.0, board.y1 + off), Vec2::new(7.0, 30.0), Cursor::ResizeV),
                (Point::new(board.x0 - off, 40.0), Vec2::new(-30.0, 7.0), Cursor::ResizeH),
            ];
            for (at, by, cursor) in cases {
                let mut t = ArtboardTool { active: 1, ..Default::default() };
                assert_eq!(t.cursor(&c, at, Mods::default()), cursor, "{at:?} at zoom {zoom}");
                assert!(t.pointer(&c, &ev(PointerKind::Down, at.x, at.y)).is_empty());
                let to = at + by;
                let a = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y));
                assert_eq!(a[0], Action::Begin("Resize Artboard".into()));
                let (got, mut want) = (preview_rect(&a), board);
                match (cursor, by.x + by.y > 0.0) {
                    (Cursor::ResizeV, false) => want.y0 += by.y,
                    (Cursor::ResizeV, true) => want.y1 += by.y,
                    (_, false) => want.x0 += by.x,
                    (_, true) => want.x1 += by.x,
                }
                let apart = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(apart.iter().all(|d| d.abs() < 1e-9), "{at:?} at zoom {zoom}: {got:?}, not {want:?}");
                assert_eq!(t.cursor(&c, to, Mods::default()), cursor, "during the drag");
                assert_eq!(t.pointer(&c, &ev(PointerKind::Up, to.x, to.y)), vec![Action::Commit]);
            }
        }
    }
}

/// A drag from the edge takes the modifiers held during it and snaps, as one from the side's
/// handle does.
#[test]
fn an_edge_drag_takes_modifiers_and_snaps_as_its_handle_does() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let drag = |y: f64, x: f64, m: Mods| {
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 600.0, y));
        preview_rect(&t.pointer(&c, &ev(PointerKind::Drag, x, y).with_mods(m)))
    };
    let (shift, alt) = (Mods { shift: true, ..Default::default() }, Mods { alt: true, ..Default::default() });
    for m in [Mods::default(), shift, alt] {
        assert_eq!(drag(40.0, 540.0, m), drag(100.0, 540.0, m), "{m:?}");
    }
    assert!(drag(40.0, 540.0, shift).height() > d.artboards[1].rect.height(), "Shift keeps the proportions");
    assert!(drag(40.0, 540.0, alt).x1 > d.artboards[1].rect.x1, "Alt resizes from the center");
    assert_eq!(drag(40.0, 503.0, Mods::default()).x0, d.artboards[0].rect.x1, "snaps to artboard 1");
}

/// In a view turned 90° the cursor over an edge turns with it.
#[test]
fn an_edges_cursor_turns_with_the_view() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { screen: turned_view(90.0), ..cx(&d, &s, &p) };
    let t = ArtboardTool { active: 1, ..Default::default() };
    assert_eq!(t.cursor(&c, Point::new(640.0, 0.0), Mods::default()), Cursor::ResizeH);
    assert_eq!(t.cursor(&c, Point::new(800.0, 40.0), Mods::default()), Cursor::ResizeV);
}

/// The edge leaves a press to another artboard under the pointer, one that touches the active
/// artboard or overlaps it, and the cursor says so.
#[test]
fn an_edge_leaves_a_press_on_another_artboard_to_that_artboard() {
    let mut d = two_boards();
    for x0 in [500.0, 503.0, 480.0] {
        d.artboards[1].rect = Rect::new(x0, 0.0, 700.0, 200.0);
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool::default();
        let on_neighbor = Point::new(504.0, 70.0);
        assert_eq!(t.cursor(&c, on_neighbor, Mods::default()), Cursor::Move, "neighbor from {x0}");
        t.pointer(&c, &ev(PointerKind::Down, on_neighbor.x, on_neighbor.y));
        assert!(moves_board(&t.pointer(&c, &ev(PointerKind::Drag, 530.0, 70.0)), 1), "neighbor from {x0}");
        // Below the neighbor the same edge resizes.
        let t = ArtboardTool::default();
        assert_eq!(t.cursor(&c, Point::new(504.0, 350.0), Mods::default()), Cursor::ResizeH);
    }
}

/// An artboard on top of a larger one resizes from just outside its edge too, on every side, also
/// when art fills the larger one. A click there selects the larger one, and a canceled press keeps
/// the active artboard. An artboard above the active one takes the press.
#[test]
fn an_edge_over_a_larger_artboard_beneath_resizes() {
    for filled in [false, true] {
        check_edge_over_a_larger_artboard(filled);
    }
}

fn check_edge_over_a_larger_artboard(filled: bool) {
    let mut d = two_boards();
    let inner = Rect::new(200.0, 200.0, 400.0, 400.0);
    d.artboards[1].rect = inner;
    if filled {
        let (id, layer) = (d.alloc_id(), d.layers[0].id);
        let page = craft_geom::shapes::rectangle(d.artboards[0].rect);
        let mut art = vectorcraft_doc::Node::path(id, page, vectorcraft_doc::Appearance::default_art());
        art.locked = true;
        d.insert(Some(layer), 0, art).unwrap();
        d.artboards[0].rect = d.bounds_of(&[id], true).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let at = Point::new(240.0, 240.0);
    for (from, out) in [
        (Point::new(at.x, inner.y0), Vec2::new(0.0, -1.0)),
        (Point::new(inner.x1, at.y), Vec2::new(1.0, 0.0)),
        (Point::new(at.x, inner.y1), Vec2::new(0.0, 1.0)),
        (Point::new(inner.x0, at.y), Vec2::new(-1.0, 0.0)),
    ] {
        for from in [from, from + out * 2.0] {
            let mut t = ArtboardTool { active: 1, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, from.x, from.y));
            let to = from + out * 30.0;
            let a = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(preview_params(&a)["index"], json!(1), "from {from:?}");
            assert!(preview_rect(&a).area() > inner.area(), "from {from:?}");
        }
        let from = from + out * 2.0;
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, from.x, from.y));
        t.pointer(&c, &ev(PointerKind::Up, from.x, from.y));
        assert_eq!(t.options()["selected"], json!([0]), "clicked at {from:?}");
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, from.x, from.y));
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!(t.options()["selected"], json!([1]), "canceled at {from:?}");
    }
    let beside = Point::new(inner.x1 + 2.0, at.y);
    // Flush with the larger artboard's top edge, it still lies on top of it.
    let page = d.artboards[0].rect;
    d.artboards[1].rect = Rect { x1: 250.0, ..page };
    let t = ArtboardTool { active: 1, ..Default::default() };
    assert_eq!(t.cursor(&cx(&d, &s, &p), Point::new(60.0, page.y0 + 2.0), Mods::default()), Cursor::ResizeV);
    // A third artboard over the edge takes the press.
    d.artboards[1].rect = inner;
    let mut above = d.artboards[1].clone();
    above.rect = Rect::new(390.0, 0.0, 600.0, 500.0);
    d.artboards.push(above);
    assert_eq!(t.cursor(&cx(&d, &s, &p), beside, Mods::default()), Cursor::Move);
    d.artboards.pop();
    d.artboards.swap(0, 1);
    assert_eq!(ArtboardTool::default().cursor(&cx(&d, &s, &p), beside, Mods::default()), Cursor::Move);
}

/// Zoomed out, the edge's reach covers the gap to a neighbor. A press there on art that has the
/// neighbor's bounds is on the neighbor ([`art_press`]), selects it and moves it.
#[test]
fn an_edge_leaves_a_press_on_art_that_fills_a_neighbor_to_that_neighbor() {
    let (mut d, id) = doc_with_rect();
    let fill = d.bounds_of(&[id], true).unwrap();
    let mut neighbor = d.artboards[0].clone();
    neighbor.rect = fill;
    d.artboards[0].rect = Rect::new(fill.x1 + 10.0, -200.0, fill.x1 + 510.0, 600.0);
    d.artboards.push(neighbor);
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { zoom: 0.14, smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = ArtboardTool::default();
    let gap = Point::new(fill.x1 + 5.0, 150.0);
    assert_eq!(d.artboard_at(gap), None, "the press is between the artboards");
    assert!(hit_edge(d.artboards[0].rect, gap, c.tol(5.0)).is_some(), "within the active edge's reach");
    assert_eq!(t.cursor(&c, gap, Mods::default()), Cursor::Move);
    t.pointer(&c, &ev(PointerKind::Down, gap.x, gap.y));
    assert_eq!(t.active, 1);
    assert!(moves_board(&t.pointer(&c, &ev(PointerKind::Drag, gap.x - 100.0, gap.y)), 1));
}

/// A locked artboard has no edge to drag, and a press with a modifier keeps its own meaning there.
#[test]
fn an_edge_leaves_locked_artboards_and_modified_presses_alone() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let edge = Point::new(798.0, 40.0);
    let alt = Mods { alt: true, ..Default::default() };
    let shift = Mods { shift: true, ..Default::default() };
    {
        let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        assert_eq!(t.cursor(&c, edge, alt), Cursor::Move);
        t.pointer(&c, &ev(PointerKind::Down, edge.x, edge.y).with_mods(alt));
        let a = t.pointer(&c, &ev(PointerKind::Drag, edge.x + 50.0, edge.y).with_mods(alt));
        assert_eq!(preview_params(&a)["copy"], json!(true), "Alt copies the artboard");
        let mut t = ArtboardTool { active: 1, others: vec![0], ..Default::default() };
        assert_eq!(t.cursor(&c, edge, shift), Cursor::Crosshair);
        t.pointer(&c, &ev(PointerKind::Down, edge.x, edge.y).with_mods(shift));
        t.pointer(&c, &ev(PointerKind::Up, edge.x, edge.y).with_mods(shift));
        assert_eq!(t.options()["selected"], json!([0]), "a Shift-click takes it out");
    }
    d.artboards[1].locked = true;
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    assert_eq!(t.cursor(&c, edge, Mods::default()), Cursor::Arrow);
    t.pointer(&c, &ev(PointerKind::Down, edge.x, edge.y));
    assert!(t.pointer(&c, &ev(PointerKind::Drag, edge.x + 50.0, edge.y)).is_empty());
}

/// An artboard only a few screen pixels wide still moves from its middle, off the handles.
#[test]
fn a_narrow_artboard_still_moves_from_its_middle() {
    let mut d = two_boards();
    d.artboards[1].rect = Rect::new(600.0, 0.0, 609.0, 200.0);
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    assert_eq!(t.cursor(&c, Point::new(608.0, 40.0), Mods::default()), Cursor::ResizeH);
    assert_eq!(t.cursor(&c, Point::new(604.5, 40.0), Mods::default()), Cursor::Move);
    t.pointer(&c, &ev(PointerKind::Down, 604.5, 40.0));
    assert!(moves_board(&t.pointer(&c, &ev(PointerKind::Drag, 640.0, 40.0)), 1));
}

/// A press on the edge that never resizes the artboard changes nothing in the document, also when
/// the pointer slides along the edge. As anywhere else, on the artboard it keeps the selected
/// artboards and on the pasteboard it leaves only the active one, however the press ends.
#[test]
fn an_edge_press_that_never_resizes_is_a_click() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Default::default() };
    let press = |x: f64| {
        let mut t = ArtboardTool::default();
        t.set_option("selected", &json!([0, 1]));
        assert!(t.pointer(&c, &ev(PointerKind::Down, x, 70.0)).is_empty());
        t
    };
    for (x, left) in [(498.0, json!([0, 1])), (502.0, json!([0]))] {
        for m in [Mods::default(), shift] {
            let mut t = press(x);
            assert!(t.pointer(&c, &ev(PointerKind::Up, x, 70.0).with_mods(m)).is_empty());
            assert_eq!(t.options()["selected"], left, "clicked at {x} with {m:?}");
        }
        let mut t = press(x);
        assert!(t.pointer(&c, &ev(PointerKind::Drag, x + 1.0, 180.0)).is_empty(), "along the edge");
        assert!(t.pointer(&c, &ev(PointerKind::Up, x + 1.0, 180.0)).is_empty());
        assert_eq!(t.options()["selected"], left, "slid along the edge from {x}");
        let mut t = press(x);
        assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty());
        assert_eq!(t.options()["selected"], left, "Escape after a press at {x}");
        // A resize keeps the selection and changes the active artboard alone.
        let mut t = press(x);
        assert_eq!(preview_params(&t.pointer(&c, &ev(PointerKind::Drag, x + 40.0, 70.0)))["index"], json!(0));
        t.pointer(&c, &ev(PointerKind::Up, x + 40.0, 70.0));
        assert_eq!(t.options()["selected"], json!([0, 1]), "resized from {x}");
    }
}

/// A proportional resize never asks for a side under 1 pt, which the command would lengthen
/// alone (scaling the art unevenly): both sides grow by one factor instead.
#[test]
fn a_proportional_resize_keeps_its_proportions_at_the_smallest_size() {
    let mut d = two_boards();
    d.artboards[1].rect = Rect::new(600.0, 0.0, 800.0, 20.0);
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.smart_guides = false;
    let mut t = ArtboardTool { active: 1, scale_art: true, ..Default::default() };
    // The right handle to 2.5 % of the width: 5 × 0.5, grown to 10 × 1 about the left middle.
    t.pointer(&c, &ev(PointerKind::Down, 800.0, 10.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 605.0, 10.0)));
    let got = ["x", "y", "width", "height"].map(|k| v[k].as_f64().unwrap());
    // test-lint: allow all-unguarded got is [f64; 4]
    assert!(got.iter().zip([600.0, 9.5, 10.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-9), "{got:?}");
}

#[test]
fn bleed_edges_snap_to_bleed_edges() {
    let mut d = two_boards();
    d.setup.bleed = [10.0; 4];
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    // Artboard 2's bleed (left edge 590) lands on artboard 1's bleed (right edge 510): dragged
    // 77 pt left it's 3 pt off, nothing else is within reach.
    assert_eq!(drag_board2(&c, &mut t, -77.0, 0.0)["dx"], -80.0);
    t.pointer(&c, &ev(PointerKind::Up, 623.0, 100.0));
    // Resizing: the left handle's bleed edge snaps the same way.
    t.pointer(&c, &ev(PointerKind::Down, 600.0, 100.0));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 523.0, 100.0)));
    assert_eq!((v["x"].as_f64(), v["width"].as_f64()), (Some(520.0), Some(280.0)));
}

#[test]
fn move_resize_create_delete() {
    let (mut d, _) = doc_with_rect();
    let mut ab = d.artboards[0].clone();
    ab.rect = Rect::new(600.0, 0.0, 800.0, 200.0);
    ab.name = "Artboard 2".into();
    d.artboards.push(ab);
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    // Click the second artboard → active; drag moves it.
    t.pointer(&cx, &ev(PointerKind::Down, 700.0, 100.0));
    assert_eq!(t.active, 1);
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 710.0, 120.0));
    assert_eq!(a[0], Action::Begin("Move Artboard".into()));
    assert_eq!(a[1], Action::Preview("artboard.move".into(), json!({"index": 1, "dx": 10.0, "dy": 20.0, "moveArt": true, "copy": false})));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 710.0, 120.0)), vec![Action::Commit]);
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "02 - Artboard 2")));
    // Handle drag resizes.
    t.pointer(&cx, &ev(PointerKind::Down, 800.0, 100.0));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 900.0, 100.0));
    assert_eq!(a[1], Action::Preview("artboard.setProps".into(), json!({"index": 1, "x": 600.0, "y": 0.0, "width": 300.0, "height": 200.0})));
    t.pointer(&cx, &ev(PointerKind::Up, 900.0, 100.0));
    // Drag on the pasteboard creates one.
    t.pointer(&cx, &ev(PointerKind::Down, 1000.0, 1000.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 1100.0, 1050.0));
    assert!(matches!(t.overlays(&cx)[0], Overlay::Marquee(_)));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 1100.0, 1050.0));
    assert_eq!(a[0], Action::Exec("artboard.new".into(), json!({"x": 1000.0, "y": 1000.0, "width": 100.0, "height": 50.0})));
    assert_eq!(a[1], Action::Notify("created".into()));
    // Delete removes the active artboard, ahead of the Clear shortcut.
    assert!(t.claims_key(&cx, ToolKey::Delete) && t.claims_key(&cx, ToolKey::Backspace));
    assert_eq!(t.key(&cx, ToolKey::Delete, Mods::default()), vec![Action::Exec("artboard.delete".into(), json!({"index": 1}))]);
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("selection".into())]);
}

#[test]
fn an_alt_drag_copy_snaps_to_the_artboard_it_leaves_behind() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = ArtboardTool::default();
    // A copy of artboard 2 dragged 203 pt right: its left edge 3 pt off the original's right
    // edge (800), which stays put and is a target.
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0).with_mods(alt));
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 903.0, 100.0).with_mods(alt)));
    assert_eq!((v["dx"].as_f64(), v["copy"].as_bool()), (Some(200.0), Some(true)));
    // Released Alt: a plain move, and the artboard's own old edge is no target.
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 903.0, 100.0)));
    assert_eq!((v["dx"].as_f64(), v["copy"].as_bool()), (Some(203.0), Some(false)));
}

#[test]
fn alt_drag_moves_a_copy_of_the_artboard() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let moved =
        |dx: f64, copy: bool| Action::Preview("artboard.move".into(), json!({"index": 0, "dx": dx, "dy": 0.0, "moveArt": true, "copy": copy}));
    let mut t = ArtboardTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 100.0, 100.0).with_mods(alt));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 100.0).with_mods(alt));
    assert_eq!(a, vec![Action::Begin("Duplicate Artboard".into()), moved(50.0, true)]);
    // Alt released mid-drag: a plain move after all, and back.
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 100.0));
    assert_eq!(a, vec![Action::Cancel, Action::Begin("Move Artboard".into()), moved(60.0, false)]);
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0).with_mods(alt));
    assert_eq!(a, vec![Action::Cancel, Action::Begin("Duplicate Artboard".into()), moved(70.0, true)]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 100.0).with_mods(alt)), vec![Action::Commit]);
}

/// With [`ToolContext::alt_drag_keeps_copy`] on, an artboard's drag that has shown a copy goes on
/// copying once Alt is let go, in the same undo step; the next drag without Alt moves it.
#[test]
fn an_artboard_keeps_its_copy_with_the_preference_on() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = ToolContext { alt_drag_keeps_copy: true, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    let moved =
        |dx: f64, copy: bool| Action::Preview("artboard.move".into(), json!({"index": 0, "dx": dx, "dy": 0.0, "moveArt": true, "copy": copy}));
    let mut t = ArtboardTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 100.0, 100.0));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 100.0));
    assert_eq!(a, vec![Action::Begin("Move Artboard".into()), moved(50.0, false)]);
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 100.0).with_mods(alt));
    assert_eq!(a, vec![Action::Cancel, Action::Begin("Duplicate Artboard".into()), moved(60.0, true)]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0)), vec![moved(70.0, true)]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 100.0)), vec![Action::Commit]);
    t.pointer(&cx, &ev(PointerKind::Down, 100.0, 100.0));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 100.0));
    assert_eq!(a, vec![Action::Begin("Move Artboard".into()), moved(50.0, false)]);
}

/// The sides of the active artboard that show an add button.
fn button_sides(t: &ArtboardTool, c: &ToolContext) -> Vec<ArtboardSide> {
    t.edge_buttons(c).into_iter().map(|(side, _)| side).collect()
}

/// The rings the add buttons draw.
fn button_rings(t: &ArtboardTool, c: &ToolContext) -> usize {
    t.overlays(c).iter().filter(|o| matches!(o, Overlay::Path { dashed: false, .. })).count()
}

#[test]
fn add_buttons_show_only_on_sides_with_room_for_an_artboard_of_the_same_size() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let t = ArtboardTool::default();
    // Artboard 1 (0–500): a copy on its right (520–1020) would overlap artboard 2 (600–800).
    let c = cx(&d, &s, &p);
    assert_eq!(button_sides(&t, &c), vec![ArtboardSide::Top, ArtboardSide::Bottom, ArtboardSide::Left]);
    assert_eq!(button_rings(&t, &c), 3);
    // Artboard 2 (600–800 × 0–200): its left would overlap artboard 1, the rest has room.
    let t2 = ArtboardTool { active: 1, ..Default::default() };
    assert_eq!(button_sides(&t2, &c), vec![ArtboardSide::Top, ArtboardSide::Right, ArtboardSide::Bottom]);
    // At the canvas's edge there is no room past it.
    let m = vectorcraft_doc::MAX_COORD;
    d.artboards[1].rect = Rect::new(m - 200.0, 0.0, m, 200.0);
    let c = cx(&d, &s, &p);
    assert_eq!(button_sides(&t2, &c), vec![ArtboardSide::Top, ArtboardSide::Bottom, ArtboardSide::Left]);
    // The buttons sit just outside the middle of each edge.
    let off = c.tol(EDGE_BUTTON_OFFSET);
    assert_eq!(t.edge_buttons(&c)[0].1, Point::new(250.0, -off));
}

#[test]
fn add_buttons_hide_with_several_artboards_selected_or_during_a_drag() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let t = ArtboardTool { active: 1, others: vec![0], ..Default::default() };
    assert!(button_sides(&t, &c).is_empty());
    assert_eq!(button_rings(&t, &c), 0);
    let off = c.tol(EDGE_BUTTON_OFFSET);
    assert_eq!(t.edge_button_at(&c, Point::new(700.0, 200.0 + off)), None, "no button takes a press");
    let mut t = ArtboardTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0));
    t.pointer(&c, &ev(PointerKind::Drag, 720.0, 100.0));
    assert!(button_sides(&t, &c).is_empty(), "none while an artboard is dragged");
}

/// The tooltips the add buttons carry: each one's center, radius and text.
fn button_tips(t: &ArtboardTool, c: &ToolContext) -> Vec<(Point, f64, &'static str)> {
    t.overlays(c)
        .into_iter()
        .filter_map(|o| if let Overlay::HoverText { center, radius, text } = o { Some((center, radius, text)) } else { None })
        .collect()
}

#[test]
fn each_add_button_has_a_tooltip_over_the_area_a_press_takes() {
    let mut d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let t = ArtboardTool::default();
    let radius = c.tol(EDGE_BUTTON_RADIUS);
    let want: Vec<_> = t.edge_buttons(&c).into_iter().map(|(_, at)| (at, radius, EDGE_BUTTON_TIP)).collect();
    assert_eq!(want.len(), 3, "no button and no tooltip on the side without room");
    assert_eq!(button_tips(&t, &c), want);
    // The tooltip's disc is the one a press takes.
    for (at, r, _) in &want {
        assert!(t.edge_button_at(&c, *at + Vec2::new(r * 0.99, 0.0)).is_some());
        assert!(t.edge_button_at(&c, *at + Vec2::new(r * 1.01, 0.0)).is_none());
    }
    // None with several artboards selected or during a drag.
    let several = ArtboardTool { active: 1, others: vec![0], ..Default::default() };
    assert!(button_tips(&several, &c).is_empty());
    let mut dragging = ArtboardTool::default();
    dragging.pointer(&c, &ev(PointerKind::Down, 700.0, 100.0));
    dragging.pointer(&c, &ev(PointerKind::Drag, 720.0, 100.0));
    assert!(button_tips(&dragging, &c).is_empty(), "none while an artboard is dragged");
    // A locked artboard's buttons tell only what a click does: an Alt-click does nothing there.
    d.artboards[0].locked = true;
    let c = cx(&d, &s, &p);
    let tips = button_tips(&t, &c);
    assert_eq!(tips.len(), 3);
    assert!(tips.iter().all(|(_, _, text)| *text == EDGE_BUTTON_TIP_LOCKED), "{tips:?}");
}

#[test]
fn an_add_button_adds_an_empty_artboard_and_alt_duplicates_on_that_side() {
    let d = two_boards();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let off = c.tol(EDGE_BUTTON_OFFSET);
    let below = Point::new(250.0, 500.0 + off);
    let mut t = ArtboardTool::default();
    assert_eq!(t.cursor(&c, below, Mods::default()), Cursor::Arrow);
    let a = t.pointer(&c, &ev(PointerKind::Down, below.x, below.y));
    assert_eq!(a, vec![Action::Exec("artboard.new".into(), json!({"beside": 0, "side": "bottom"})), Action::Notify("created".into())]);
    // The release that follows adds nothing more.
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, below.x, below.y)), vec![]);
    let alt = Mods { alt: true, ..Mods::default() };
    let left = Point::new(-off, 250.0);
    let a = t.pointer(&c, &ev(PointerKind::Down, left.x, left.y).with_mods(alt));
    assert_eq!(
        a,
        vec![Action::Exec("artboard.duplicate".into(), json!({"index": 0, "side": "left", "art": true})), Action::Notify("created".into())]
    );
    // The new artboard, last in the document, becomes the active one.
    let mut d3 = d.clone();
    d3.artboards.push(d.artboards[0].clone());
    t.notify(&cx(&d3, &s, &p), "created");
    assert_eq!((t.active, t.others.clone()), (2, vec![]));
}

/// On a locked artboard, a click on an add button still adds an empty artboard beside it, but an
/// Alt-click does nothing: the tool doesn't copy a locked artboard.
#[test]
fn an_alt_click_on_a_locked_artboards_add_button_does_not_duplicate_it() {
    let mut d = two_boards();
    d.artboards[0].locked = true;
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let off = c.tol(EDGE_BUTTON_OFFSET);
    let left = Point::new(-off, 250.0);
    let mut t = ArtboardTool::default();
    let alt = Mods { alt: true, ..Mods::default() };
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, left.x, left.y).with_mods(alt)), vec![]);
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, left.x, left.y).with_mods(alt)), vec![]);
    assert_eq!((t.active, t.others.clone()), (0, vec![]));
    let a = t.pointer(&c, &ev(PointerKind::Down, left.x, left.y));
    assert_eq!(a, vec![Action::Exec("artboard.new".into(), json!({"beside": 0, "side": "left"})), Action::Notify("created".into())]);
}

/// Just outside an artboard whose bounds the art under the pointer has (within the pick
/// tolerance of its edge), a press moves that artboard, and the cursor says so; with Alt the
/// press is on the pasteboard and draws a new artboard.
#[test]
fn a_press_just_outside_art_that_fills_an_artboard_moves_that_artboard() {
    let (mut d, id) = doc_with_rect();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 50.0, 50.0);
    let fill = d.bounds_of(&[id], true).unwrap();
    let mut ab = d.artboards[0].clone();
    ab.rect = fill;
    ab.name = "Artboard 2".into();
    d.artboards.push(ab);
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = ArtboardTool::default();
    let near = Point::new(fill.x1 + 1.0, 150.0);
    assert_eq!(d.artboard_at(near), None, "the pointer is outside every artboard");
    assert_eq!(art_press(&c, near), Some(ArtPress::Board(1, id)));
    assert_eq!(t.cursor(&c, near, Mods::default()), Cursor::Move);
    let alt = Mods { alt: true, ..Default::default() };
    assert_eq!(t.cursor(&c, near, alt), Cursor::Crosshair);
    t.pointer(&c, &ev(PointerKind::Down, near.x, near.y));
    assert_eq!(t.active, 1);
    let v = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, near.x + 50.0, near.y)));
    assert_eq!((v["index"].clone(), v["dx"].clone()), (json!(1), json!(50.0)), "{v}");
    let mut t = ArtboardTool::default();
    t.pointer(&c, &ev(PointerKind::Down, near.x, near.y).with_mods(alt));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, near.x + 50.0, near.y + 50.0).with_mods(alt)), vec![], "no move or copy preview");
    let a = t.pointer(&c, &ev(PointerKind::Up, near.x + 50.0, near.y + 50.0).with_mods(alt));
    assert!(matches!(a.first(), Some(Action::Exec(id, _)) if id == "artboard.new"), "{a:?}");
}

/// Existing-board targeting can read locked art, but fitting still requires editable art.
#[test]
fn matching_locked_art_is_targeted_without_making_it_fittable() {
    for zoom in [1.0, 0.14] {
        let (mut d, id) = doc_with_rect();
        let fill = d.bounds_of(&[id], true).unwrap();
        let mut board = d.artboards[0].clone();
        board.rect = fill;
        board.locked = true;
        d.artboards.push(board);
        let mut overlap = d.artboards[0].clone();
        overlap.rect = Rect::new(120.0, 120.0, 180.0, 180.0);
        d.artboards.push(overlap);
        let (s, p) = (Selection::default(), paint());
        let at = Point::new(150.0, 150.0);
        let c = ToolContext { zoom, smart_guides: false, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool::default();
        assert_eq!(art_press(&c, at), Some(ArtPress::Board(1, id)), "zoom {zoom}");
        assert_eq!(t.cursor(&c, at, Mods::default()), Cursor::Arrow);
        assert!(t.pointer(&c, &ev(PointerKind::Down, at.x, at.y)).is_empty());
        assert_eq!(t.active, 1);
        assert!(t.pointer(&c, &ev(PointerKind::Up, at.x, at.y)).is_empty(), "no fitted duplicate");
        t.pointer(&c, &ev(PointerKind::Down, at.x, at.y));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, at.x + 100.0, at.y)).is_empty(), "no move preview");
        assert!(t.pointer(&c, &ev(PointerKind::Up, at.x + 100.0, at.y)).is_empty());
        // Locked art without matching bounds must not become eligible for fitting.
        d.artboards[1].rect = Rect::new(90.0, 90.0, 210.0, 210.0);
        let c = ToolContext { zoom, ..cx(&d, &s, &p) };
        assert_eq!(art_press(&c, at), None);
        let mut t = ArtboardTool::default();
        t.pointer(&c, &ev(PointerKind::Down, at.x, at.y));
        assert!(t.pointer(&c, &ev(PointerKind::Up, at.x, at.y)).is_empty());
        // Hidden artwork never supplies a target, even when its bounds match.
        d.artboards[1].rect = fill;
        d.node_mut(id).unwrap().visible = false;
        let c = ToolContext { zoom, ..cx(&d, &s, &p) };
        assert_eq!(art_press(&c, at), None);
    }
}

#[test]
fn unmatched_locked_art_preserves_editable_art_targeting_beneath_it() {
    let (mut d, id) = doc_with_rect();
    let fill = d.bounds_of(&[id], true).unwrap();
    let layer = d.layers[0].id;
    let overlay = d.alloc_id();
    let path = craft_geom::shapes::rectangle(Rect::new(130.0, 130.0, 170.0, 170.0));
    let mut node = vectorcraft_doc::Node::path(overlay, path, vectorcraft_doc::Appearance::default_art());
    node.locked = true;
    d.insert(Some(layer), 1, node).unwrap();
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(150.0, 150.0);
    let c = cx(&d, &s, &p);
    assert_eq!(art_press(&c, at), Some(ArtPress::Fit(fill)), "fit the editable art, not the locked overlay");
    d.artboards[0].rect = fill;
    let c = cx(&d, &s, &p);
    assert_eq!(art_press(&c, at), Some(ArtPress::Board(0, id)), "retain the editable art's matching board");
    d.node_mut(id).unwrap().visible = false;
    let c = cx(&d, &s, &p);
    assert_eq!(art_press(&c, at), None, "no editable art remains to fit");
}

/// An artboard counts as having the art's bounds when each edge is within one screen pixel of
/// them, so the reach in points grows as the view zooms out; of several such artboards, the press
/// takes the topmost.
#[test]
fn an_artboard_has_the_arts_bounds_within_one_screen_pixel() {
    let (mut d, id) = doc_with_rect();
    let fill = d.bounds_of(&[id], true).unwrap();
    d.artboards.push(d.artboards[0].clone());
    let (s, p) = (Selection::default(), paint());
    let on_art = Point::new(150.0, 150.0);
    for (off, zoom, board) in [(0.5, 1.0, true), (3.0, 1.0, false), (3.0, 0.25, true), (5.0, 0.25, false)] {
        for edge in 0..4 {
            let mut r = fill;
            match edge {
                0 => r.x0 -= off,
                1 => r.y0 -= off,
                2 => r.x1 += off,
                _ => r.y1 += off,
            }
            d.artboards[1].rect = r;
            let c = ToolContext { zoom, ..cx(&d, &s, &p) };
            let want = if board { ArtPress::Board(1, id) } else { ArtPress::Fit(fill) };
            assert_eq!(art_press(&c, on_art), Some(want), "edge {edge} {off} pt out at zoom {zoom}");
        }
    }
    d.artboards[1].rect = fill;
    d.artboards.push(d.artboards[1].clone());
    let c = cx(&d, &s, &p);
    assert_eq!(art_press(&c, on_art), Some(ArtPress::Board(2, id)), "the topmost of two");
}

/// Artboards share the axis-distance grid reach with selection moves, including copies.
#[test]
fn a_proximity_grid_shift_artboard_move_uses_axis_distance() {
    let mut d = two_boards();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_grid: true, force_snap_to_grid: false, ..cx(&d, &s, &p) };
    for copy in [false, true] {
        let mut t = ArtboardTool::default();
        let r = d.artboards[1].rect;
        for (delta, want) in [
            (Vec2::new(18.5, 18.5), (20.0, 20.0)),
            (Vec2::new(-18.5, 18.5), (-20.0, 20.0)),
            (Vec2::new(18.0, 18.0), (20.0, 20.0)),
            (Vec2::new(17.9, 17.9), (17.9, 17.9)),
            (Vec2::new(8.0, 8.0), (8.0, 8.0)),
            (Vec2::new(0.0, 18.5), (0.0, 20.0)),
            (Vec2::ZERO, (0.0, 0.0)),
        ] {
            let m = t.snap_move_along(&c, r, delta, copy);
            assert!(near((m.x, m.y), want), "{delta:?}, copy {copy}: {m:?}, expected {want:?}");
        }
        // A nearer intersection along the drag is ineligible when its axis is out of reach.
        let delta = Vec2::new(197.9, 18.5);
        let m = t.snap_move_along(&c, r, delta, copy);
        assert!((m.y - 20.0).abs() < 1e-9, "the eligible y gridline wins: {m:?}");
        assert!((m.x * delta.y - m.y * delta.x).abs() < 1e-9, "the move stays on its line: {m:?}");
        let zoomed = ToolContext { zoom: 2.0, ..c };
        let m = t.snap_move_along(&zoomed, r, Vec2::new(18.5, 18.5), copy);
        assert!(near((m.x, m.y), (18.5, 18.5)), "outside the zoomed reach: {m:?}");
        let forced = ToolContext { force_snap_to_grid: true, ..zoomed };
        let m = t.snap_move_along(&forced, r, Vec2::new(8.0, 8.0), copy);
        assert!(near((m.x, m.y), (0.0, 0.0)), "forced mode keeps reaching across the cell: {m:?}");
    }
}

#[test]
fn matched_art_is_excluded_from_move_snapping_but_remains_a_copy_target() {
    for (locked, move_art, all, other_locked) in [
        (false, true, false, false),
        (false, false, false, false),
        (true, true, false, false),
        (true, true, true, false),
        (false, true, false, true),
        (false, true, true, true),
    ] {
        let (mut d, id) = doc_with_rect();
        let fill = d.bounds_of(&[id], true).unwrap();
        let mut board = d.artboards[0].clone();
        board.rect = fill.inflate(-0.5, -0.5);
        d.artboards.push(board);
        d.node_mut(id).unwrap().locked = locked;
        d.artboards[0].locked = other_locked;
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: true, move_locked_with_artboard: all, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { move_art, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0)));
        if move_art && (all || (!locked && !other_locked)) {
            assert_eq!(params["dx"], json!(4.0), "moving art must not snap to itself: {params}");
        } else {
            assert_ne!(params["dx"], json!(4.0), "stationary art remains a snap target: {params}");
        }
        let alt = Mods { alt: true, ..Default::default() };
        let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0).with_mods(alt)));
        assert_ne!(params["dx"], json!(4.0), "a copy can snap to the stationary original: {params}");
        assert!(params.get("matchedArt").is_none(), "Alt keeps the ordinary copy collection");
    }
}

#[test]
fn managed_marks_snap_only_when_their_owner_leaves_them_stationary() {
    for (tag, managed, selected, locked, all, move_art) in [
        ("1", true, false, false, false, true),
        ("1", true, true, false, false, true),
        ("1", true, true, true, false, true),
        ("1", true, true, true, true, true),
        ("1", true, true, false, false, false),
        ("missing", true, false, false, false, true),
        ("99999", true, false, false, false, true),
        ("1", false, false, false, false, true),
    ] {
        let (mut d, id) = doc_with_rect();
        let fill = d.bounds_of(&[id], true).unwrap();
        let mut board = d.artboards[0].clone();
        board.id = d.artboards[0].id + 1;
        board.rect = fill.inflate(-0.75, -0.75);
        d.artboards.push(board);
        // The owner is far away: only the marks can pull this drag back.
        d.artboards[0].rect = Rect::new(1000.0, 1000.0, 1500.0, 1500.0);
        let owner = d.artboards[0].id.to_string();
        let tag = if tag == "1" { &owner } else { tag };
        let node = d.node_mut(id).unwrap();
        node.edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), tag.into())));
        let layer = d.layers[0].id;
        if managed {
            d.node_mut(layer).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), "layer".into())));
        }
        d.node_mut(layer).unwrap().locked = locked;
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: true, move_locked_with_artboard: all, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { active: 1, others: if selected { vec![0] } else { vec![] }, move_art, ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0)));
        let has_owner = managed && tag == owner;
        let carried = move_art && (!locked || all) && (!has_owner || selected);
        assert_eq!(
            params["dx"] == json!(4.0),
            carried,
            "managed={managed}, tag={tag}, selected={selected}, locked={locked}, all={all}, move_art={move_art}: {params}"
        );
        // Geometric ownership must follow the same owner rules without a matched-art override.
        t.matched_art = None;
        let moving = t.movable(&c, 1, selected);
        t.begin_snapping(&c, 1, &moving, move_art, true);
        let delta = t.snap_move(&c, d.artboards[1].rect, Vec2::new(4.0, 0.0), false);
        assert_eq!(delta.x == 4.0, carried, "ordinary ownership: managed={managed}, tag={tag}, selected={selected}");
        let alt = Mods { alt: true, ..Default::default() };
        let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0).with_mods(alt)));
        assert_ne!(params["dx"], json!(4.0), "copies can snap to original marks");
    }
}

#[test]
fn a_locked_board_keeps_managed_marks_as_snap_targets_when_their_owner_moves() {
    for all in [false, true] {
        let (mut d, id) = doc_with_rect();
        let fill = d.bounds_of(&[id], true).unwrap();
        let mut board = d.artboards[0].clone();
        board.id += 1;
        board.rect = fill.inflate(-0.75, -0.75);
        d.artboards.push(board.clone());
        board.id += 1;
        board.rect = Rect::new(125.0, 125.0, 135.0, 135.0);
        board.locked = true;
        d.artboards.push(board);
        d.artboards[0].rect = Rect::new(1000.0, 1000.0, 1500.0, 1500.0);
        let owner = d.artboards[0].id.to_string();
        d.node_mut(id).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), owner)));
        let layer = d.layers[0].id;
        d.node_mut(layer).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), "layer".into())));
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: true, move_locked_with_artboard: all, ..cx(&d, &s, &p) };
        let mut t = ArtboardTool { active: 1, others: vec![0], ..Default::default() };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0)));
        assert_eq!(params["dx"] == json!(4.0), all, "only including protected artwork removes the stationary target: {params}");
    }
}

#[test]
fn isolated_mark_descendants_preserve_move_ownership_and_snap_targets() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;
    for depth in [1, 2] {
        for (managed, owner_exists, owner_moves, locked, all) in [
            (true, true, false, false, false),
            (true, true, false, false, true),
            (true, true, true, false, false),
            (true, true, true, true, false),
            (true, true, true, true, true),
            (false, true, false, false, false),
            (true, false, false, false, false),
        ] {
            let (mut d, id) = doc_with_rect();
            let bounds = d.bounds_of(&[id], true).unwrap();
            let layer = d.layers[0].id;
            let mut node = (*d.remove(id).unwrap()).clone();
            let mut isolation = id;
            for _ in 0..depth {
                isolation = d.alloc_id();
                node = Node::group(isolation, vec![Arc::new(node)]);
            }
            let owner = if owner_exists { d.artboards[0].id.to_string() } else { "99999".into() };
            node.edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), owner)));
            d.insert(Some(layer), 0, node).unwrap();
            if managed {
                d.node_mut(layer).unwrap().edit_attrs(|a| a.data.push(("vc-screen-print-marks".into(), "layer".into())));
            }
            d.node_mut(layer).unwrap().locked = locked;
            let mut board = d.artboards[0].clone();
            board.id += 1;
            board.rect = bounds.inflate(-0.75, -0.75);
            d.artboards.push(board);
            d.artboards[0].rect = Rect::new(1000.0, 1000.0, 1500.0, 1500.0);
            let (s, p) = (Selection::default(), paint());
            let c = ToolContext { isolation: Some(isolation), smart_guides: true, move_locked_with_artboard: all, ..cx(&d, &s, &p) };
            let mut t = ArtboardTool { active: 1, others: if owner_moves { vec![0] } else { vec![] }, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
            let params = preview_params(&t.pointer(&c, &ev(PointerKind::Drag, 154.0, 150.0)));
            let carried = (!managed || !owner_exists || owner_moves) && (!locked || all);
            assert_eq!(
                params["dx"] == json!(4.0),
                carried,
                "depth={depth}, managed={managed}, owner_moves={owner_moves}, locked={locked}, all={all}: {params}"
            );
            assert_eq!(params.get("matchedArt").is_some(), !(managed && owner_exists), "managed members must move only through their group");
            // The snap collector also guards an explicit matched member.
            t.matched_art = Some(id);
            let moving = t.movable(&c, 1, owner_moves);
            t.begin_snapping(&c, 1, &moving, true, true);
            assert_eq!(t.snap_move(&c, d.artboards[1].rect, Vec2::new(4.0, 0.0), false).x == 4.0, carried);
        }
    }
}

#[test]
fn double_click_on_unmatched_thin_art_opens_artboard_options() {
    for bounds in [Rect::new(100.0, 100.0, 100.5, 200.0), Rect::new(100.0, 100.0, 200.0, 100.5)] {
        let (mut d, id) = doc_with_rect();
        let mut appearance = vectorcraft_doc::Appearance::default_art();
        appearance.stroke_mut().unwrap().paint = vectorcraft_color::Paint::None;
        *d.node_mut(id).unwrap() = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(bounds), appearance);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let at = bounds.center();
        let mut t = ArtboardTool::default();
        assert!(object_art(&c, at, false).is_some(), "the thin art is editable and hit");
        assert_eq!(art_press(&c, at), None, "no board matches and the art cannot fit");
        assert!(t.pointer(&c, &ev(PointerKind::Down, at.x, at.y)).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, at.x, at.y)).is_empty(), "the first click fits no board");
        let actions = t.pointer(&c, &ev(PointerKind::DoubleClick, at.x, at.y));
        assert!(matches!(actions.as_slice(), [Action::Dialog(id, _)] if id == "artboardOptions"), "{bounds:?}: {actions:?}");
    }
}

#[test]
fn double_click_suppression_follows_art_press_for_locks_and_isolation() {
    for matched in [false, true] {
        for locked in [false, true] {
            for scoped in [None, Some(true), Some(false)] {
                let (mut d, id) = doc_with_rect();
                let layer = d.layers[0].id;
                let outside = d.alloc_id();
                d.insert(Some(layer), 1, vectorcraft_doc::Node::group(outside, vec![])).unwrap();
                if matched {
                    d.artboards[0].rect = d.bounds_of(&[id], true).unwrap();
                }
                d.node_mut(id).unwrap().locked = locked;
                let (s, p) = (Selection::default(), paint());
                let isolation = scoped.map(|inside| if inside { layer } else { outside });
                let c = ToolContext { isolation, ..cx(&d, &s, &p) };
                let mut t = ArtboardTool::default();
                let at = Point::new(150.0, 150.0);
                let suppress = scoped != Some(false) && (matched || !locked);
                let press = art_press(&c, at);
                assert_eq!(press.is_some(), suppress, "matched={matched}, locked={locked}, scoped={scoped:?}");
                t.pointer(&c, &ev(PointerKind::Down, at.x, at.y));
                let first = t.pointer(&c, &ev(PointerKind::Up, at.x, at.y));
                assert_eq!(first.iter().any(|a| matches!(a, Action::Exec(id, _) if id == "artboard.new")), matches!(press, Some(ArtPress::Fit(_))));
                let actions = t.pointer(&c, &ev(PointerKind::DoubleClick, at.x, at.y));
                assert_eq!(actions.is_empty(), suppress, "matched={matched}, locked={locked}, scoped={scoped:?}: {actions:?}");
                if !suppress {
                    assert!(matches!(actions.as_slice(), [Action::Dialog(id, _)] if id == "artboardOptions"), "{actions:?}");
                }
            }
        }
    }
}

#[test]
fn thin_art_matches_existing_boards_but_cannot_fit_a_new_board() {
    let (mut d, id) = doc_with_rect();
    let bounds = Rect::new(100.0, 100.0, 100.5, 200.0);
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    appearance.stroke_mut().unwrap().paint = vectorcraft_color::Paint::None;
    *d.node_mut(id).unwrap() = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(bounds), appearance);
    d.artboards[0].rect = bounds;
    let mut overlap = d.artboards[0].clone();
    overlap.rect = Rect::new(90.0, 90.0, 150.0, 210.0);
    d.artboards.push(overlap);
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(100.25, 150.0);
    assert_eq!(art_press(&cx(&d, &s, &p), at), Some(ArtPress::Board(0, id)));
    d.artboards[0].rect = Rect::new(0.0, 0.0, 50.0, 50.0);
    assert_eq!(art_press(&cx(&d, &s, &p), at), None, "thin art cannot fit a new board");
}

#[test]
fn visible_art_matching_respects_isolation_and_keeps_locked_inside_art() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, inside) = doc_with_rect();
    let layer = d.layers[0].id;
    let node = d.remove(inside).unwrap();
    let group = d.alloc_id();
    d.insert(Some(layer), 0, Node::group(group, vec![node])).unwrap();
    let outside = d.alloc_id();
    let bounds = Rect::new(130.0, 130.0, 170.0, 170.0);
    d.insert(Some(layer), 1, Node::path(outside, craft_geom::shapes::rectangle(bounds), Appearance::default_art())).unwrap();
    d.artboards[0].rect = bounds;
    let (s, p) = (Selection::default(), paint());
    let at = Point::new(150.0, 150.0);
    let c = ToolContext { isolation: Some(group), ..cx(&d, &s, &p) };
    assert_eq!(
        art_press(&c, at),
        Some(ArtPress::Fit(d.bounds_of(&[inside], true).unwrap())),
        "outside overlay must fall through to scoped editable art"
    );
    // A locked visible object inside isolation remains eligible for board matching.
    d.remove(outside).unwrap();
    d.artboards[0].rect = d.bounds_of(&[inside], true).unwrap();
    d.node_mut(inside).unwrap().locked = true;
    for scope in [group, inside] {
        let c = ToolContext { isolation: Some(scope), ..cx(&d, &s, &p) };
        assert_eq!(art_press(&c, at), Some(ArtPress::Board(0, inside)));
    }
    d.node_mut(inside).unwrap().visible = false;
    d.insert(Some(layer), 1, Node::path(outside, craft_geom::shapes::rectangle(bounds), Appearance::default_art())).unwrap();
    d.artboards[0].rect = bounds;
    let c = ToolContext { isolation: Some(group), ..cx(&d, &s, &p) };
    assert_eq!(art_press(&c, at), None, "outside art cannot supply a match when the scope has no visible art");
}

#[test]
fn resizing_outside_or_straddling_artboard_keeps_fixed_edge_and_never_collapses() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    // 1. Legacy/imported artboard wholly outside the drawing area on the right.
    let outside = Rect::new(da.x1 + 3000.0, 0.0, da.x1 + 3500.0, 500.0);
    d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), name: "Outside".into(), rect: outside, ..d.artboards[0].clone() });
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    let right_handle = Handle::Right.pos(outside);
    t.pointer(&c, &ev(PointerKind::Down, right_handle.x, right_handle.y));
    let actions = t.pointer(&c, &ev(PointerKind::Drag, right_handle.x + 300.0, right_handle.y));
    let preview = actions
        .iter()
        .find_map(|a| match a {
            Action::Preview(cmd, v) if cmd == "artboard.setProps" => Some(v),
            _ => None,
        })
        .expect("expected artboard.setProps preview");
    assert!((preview["x"].as_f64().unwrap() - outside.x0).abs() < 1e-6, "fixed left edge must not move: {preview}");
    assert!((preview["width"].as_f64().unwrap() - 800.0).abs() < 1e-6, "outside artboard must not collapse to zero: {preview}");

    // 2. Normal artboard inside drawing area: dragging right handle far past da.x1 clamps x1 to da.x1 and keeps x0 fixed.
    let inside = d.artboards[0].rect;
    let mut t = ArtboardTool { active: 0, ..Default::default() };
    let rh = Handle::Right.pos(inside);
    t.pointer(&c, &ev(PointerKind::Down, rh.x, rh.y));
    let actions = t.pointer(&c, &ev(PointerKind::Drag, da.x1 + 5000.0, rh.y));
    let preview = actions
        .iter()
        .find_map(|a| match a {
            Action::Preview(cmd, v) if cmd == "artboard.setProps" => Some(v),
            _ => None,
        })
        .expect("expected artboard.setProps preview");
    assert!((preview["x"].as_f64().unwrap() - inside.x0).abs() < 1e-6, "fixed left edge stays at x0: {preview}");
    let x1 = preview["x"].as_f64().unwrap() + preview["width"].as_f64().unwrap();
    assert!((x1 - da.x1).abs() < 1e-4, "moving right edge clamps to da.x1: {x1} vs {}", da.x1);
}

/// A resize that Shift keeps in proportion stops at the edge of the drawing area with its proportions. One that
/// Alt makes from the center stops on both sides once either side reaches the edge.
#[test]
fn a_proportional_or_centered_resize_stops_whole_at_the_edge_of_the_drawing_area() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let right = d.drawing_area().x1;
    // 300 × 200 pt, its right side 100 pt from the edge.
    let board = Rect::new(right - 400.0, 0.0, right - 100.0, 200.0);
    d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), rect: board, ..d.artboards[0].clone() });
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { allow_snapping: false, ..cx(&d, &s, &p) };
    let keys = |shift, alt| Mods { shift, alt, ..Default::default() };
    let wide = Rect::new(right - 500.0, 0.0, right, 200.0);
    for (handle, mods, by, want) in [
        (Handle::BottomRight, keys(true, false), Vec2::new(600.0, 400.0), Rect::new(right - 400.0, 0.0, right, 800.0 / 3.0)),
        (Handle::Right, keys(false, true), Vec2::new(600.0, 0.0), wide),
        (Handle::Left, keys(false, true), Vec2::new(-600.0, 0.0), wide),
        (Handle::BottomRight, keys(true, true), Vec2::new(600.0, 400.0), Rect::from_center_size(wide.center(), (500.0, 1000.0 / 3.0))),
    ] {
        let mut t = ArtboardTool { active: 1, ..Default::default() };
        let from = handle.pos(board);
        t.pointer(&c, &ev(PointerKind::Down, from.x, from.y));
        let to = from + by;
        let got = preview_rect(&t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods)));
        let apart = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(apart.iter().all(|d| d.abs() < 1e-6), "{handle:?} with {mods:?}: {got:?}, not {want:?}");
    }
}

#[test]
fn moving_wide_artboards_clamps_fitting_axis_independently() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    // Add two extra artboards spanning wider than the drawing area on X, while fitting easily on Y.
    d.artboards.push(vectorcraft_doc::Artboard {
        id: d.next_artboard_id(),
        name: "FarLeft".into(),
        rect: Rect::new(da.x0 - 1000.0, 0.0, da.x0 - 500.0, 500.0),
        ..d.artboards[0].clone()
    });
    d.artboards.push(vectorcraft_doc::Artboard {
        id: d.next_artboard_id(),
        name: "FarRight".into(),
        rect: Rect::new(da.x1 + 500.0, 0.0, da.x1 + 1000.0, 500.0),
        ..d.artboards[0].clone()
    });
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool { active: 1, others: vec![2], ..Default::default() };
    let start = d.artboards[1].rect.center();
    t.pointer(&c, &ev(PointerKind::Down, start.x, start.y));
    let actions = t.pointer(&c, &ev(PointerKind::Drag, start.x + 200.0, start.y + 50_000.0));
    let preview = actions
        .iter()
        .find_map(|a| match a {
            Action::Preview(cmd, v) if cmd == "artboard.move" => Some(v),
            _ => None,
        })
        .expect("expected artboard.move preview");
    let dy = preview["dy"].as_f64().unwrap();
    assert!((dy - (da.y1 - 500.0)).abs() < 1e-4, "Y axis must still clamp to da.y1 even when X exceeds da: dy={dy}, want={}", da.y1 - 500.0);
}

#[test]
fn creating_artboard_outside_drawing_area_does_not_produce_degenerate_rect() {
    let d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();

    // 1. Pressing outside the drawing area and dragging further outside creates nothing and shows no marquee.
    t.pointer(&c, &ev(PointerKind::Down, da.x1 + 400.0, 100.0));
    t.pointer(&c, &ev(PointerKind::Drag, da.x1 + 900.0, 400.0));
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))), "no zero-width degenerate marquee when dragging outside drawing area");
    let up = t.pointer(&c, &ev(PointerKind::Up, da.x1 + 900.0, 400.0));
    assert!(up.is_empty(), "no artboard created when starting outside drawing area: {up:?}");

    // 2. Pressing inside near da.x1 and dragging diagonally outside clamps cleanly along the ray inside da.
    let start = Point::new(da.x1 - 100.0, 100.0);
    t.pointer(&c, &ev(PointerKind::Down, start.x, start.y));
    t.pointer(&c, &ev(PointerKind::Drag, start.x + 400.0, start.y + 400.0));
    let marquee = t.overlays(&c).into_iter().find_map(|o| match o {
        Overlay::Marquee(r) => Some(r),
        _ => None,
    });
    let r = marquee.expect("expected valid preview marquee when starting inside drawing area");
    assert!(r.x1 <= da.x1 + 1e-6 && r.y1 <= da.y1 + 1e-6, "marquee must stay inside drawing area: {r:?}");
    assert!((r.width() - 100.0).abs() < 1e-4 && (r.height() - 100.0).abs() < 1e-4, "ray clamp preserves diagonal 1:1 shape: {r:?}");
}

/// In an artboard outside the drawing area a Shift-drag draws no artboard, and a Shift-click still toggles it.
#[test]
fn shift_drag_in_an_artboard_outside_the_drawing_area_draws_nothing() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    let outside = Rect::new(da.x1 + 2000.0, 0.0, da.x1 + 2500.0, 500.0);
    d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), name: "Outside".into(), rect: outside, ..d.artboards[0].clone() });
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool::default();
    let shift = Mods { shift: true, ..Default::default() };
    let at = outside.center();
    let mut send = |kind, by: f64| {
        let actions = t.pointer(&c, &ev(kind, at.x + by, at.y + by).with_mods(shift));
        (actions, t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))), t.selected(&c))
    };
    send(PointerKind::Down, 0.0);
    let (_, drawn, _) = send(PointerKind::Drag, 100.0);
    assert!(!drawn, "nothing is drawn");
    let (actions, _, selected) = send(PointerKind::Up, 100.0);
    assert!(actions.is_empty(), "{actions:?}");
    assert_eq!(selected, [0], "a drag does not toggle the artboard");
    send(PointerKind::Down, 0.0);
    let (_, _, selected) = send(PointerKind::Up, 0.0);
    assert!(selected.contains(&1), "a click selects it: {selected:?}");
}

/// Plain and Shift-drags use the pointer position to decide whether creation can start.
#[test]
fn create_drag_at_the_drawing_area_edge_uses_the_unsnapped_press() {
    let (s, p) = (Selection::default(), paint());
    let shift = Mods { shift: true, ..Default::default() };
    for (edge, press_x, draws) in [(10_001.0, 10_002.0, false), (9_999.0, 9_998.0, true)] {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        d.canvas_center = Some(Point::new(edge - vectorcraft_doc::DRAWING_AREA_HALF, 250.0));
        d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
        let from = Point::new(press_x, 100.0);
        let to = Point::new(9_900.0, 200.0);
        let da = d.drawing_area();
        assert_eq!(rect_contains_inclusive(da, from), draws);

        for mods in [Mods::default(), shift] {
            if mods.shift {
                let straddling = Rect::new(edge - 200.0, 0.0, edge + 200.0, 500.0);
                d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), rect: straddling, ..d.artboards[0].clone() });
            }
            let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
            assert_eq!(rect_contains_inclusive(da, c.snap_grid_point(from)), !draws);

            let mut t = ArtboardTool::default();
            t.pointer(&c, &ev(PointerKind::Down, from.x, from.y).with_mods(mods));
            t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods));
            assert_eq!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(_))), draws);
            let actions = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y).with_mods(mods));
            if draws {
                let want = Rect::new(to.x, from.y, da.x1, to.y);
                assert_eq!(actions.first(), Some(&Action::Exec("artboard.new".into(), rect_params(want))));
            } else {
                assert!(actions.is_empty(), "{actions:?}");
            }
        }
    }
}

/// On an infinite canvas a Shift-drag draws an artboard anywhere.
#[test]
fn shift_drag_in_a_distant_artboard_creates_on_an_infinite_canvas() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let outside = Rect::new(100_000.0, 0.0, 100_500.0, 500.0);
    assert!(d.falls_off_drawing_area(outside));
    d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), rect: outside, ..d.artboards[0].clone() });
    d.canvas = vectorcraft_doc::CanvasKind::Infinite;
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { allow_snapping: false, ..cx(&d, &s, &p) };
    let mut t = ArtboardTool::default();
    let shift = Mods { shift: true, ..Default::default() };
    let from = outside.center();
    let to = from + Vec2::new(100.0, 100.0);
    let want = Rect::from_points(from, to);
    t.pointer(&c, &ev(PointerKind::Down, from.x, from.y).with_mods(shift));
    t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(shift));
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Marquee(r) if *r == want)));
    let actions = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y).with_mods(shift));
    assert_eq!(actions.first(), Some(&Action::Exec("artboard.new".into(), rect_params(want))));
}

#[test]
fn dragging_outside_artboard_does_not_jump_and_shift_drag_preserves_angle() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    // Artboard wholly outside the drawing area on X, inside on Y.
    let outside = Rect::new(da.x1 + 2000.0, 0.0, da.x1 + 2500.0, 500.0);
    d.artboards.push(vectorcraft_doc::Artboard { id: d.next_artboard_id(), name: "Outside".into(), rect: outside, ..d.artboards[0].clone() });
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = ArtboardTool { active: 1, ..Default::default() };
    let start = outside.center();
    t.pointer(&c, &ev(PointerKind::Down, start.x, start.y));
    let actions = t.pointer(&c, &ev(PointerKind::Drag, start.x + 25.0, start.y));
    let preview = actions.iter().find_map(|a| match a {
        Action::Preview(cmd, v) if cmd == "artboard.move" => Some(v),
        _ => None,
    });
    let dx = preview.expect("expected artboard.move preview")["dx"].as_f64().unwrap();
    assert!((dx - 25.0).abs() < 1e-4, "outside artboard must move by drag delta instead of jumping: dx={dx}");

    // Shift-constrained 45° drag from inside toward da.x1 shortens both axes equally.
    let inside = Rect::new(da.x1 - 100.0, 0.0, da.x1 - 50.0, 50.0);
    let d_shift = clamp_move_delta(inside, Vec2::new(200.0, 200.0), da, true);
    assert!((d_shift.x - 50.0).abs() < 1e-6 && (d_shift.y - 50.0).abs() < 1e-6, "Shift clamp must preserve 45° direction: {d_shift:?}");
}

#[test]
fn start_create_drag_clamps_the_snapped_press_point() {
    let d = vectorcraft_doc::Document::new(500.0, 500.0);
    let da = d.drawing_area();
    let (s, p) = (Selection::default(), paint());
    let mut c = cx(&d, &s, &p);
    c.snap_to_grid = true;
    let mut t = ArtboardTool::default();
    let edge = Point::new(da.x1 - 0.1, 100.0);
    assert!(c.snap_grid_point(edge).x > da.x1);
    t.start_create_drag(&c, edge);
    let on_edge = |start: Point| (start.x - da.x1).abs() < 1e-6 && rect_contains_inclusive(da, start);
    assert!(matches!(t.drag, Some(Drag::Create { start, .. }) if on_edge(start)), "{:?}", t.drag);
}
