use super::*;
use crate::testutil::*;
use vectorcraft_doc::{MAX_COORD, Selection};

mod values;

/// The value box's cells, when the tool shows it: the size, then the angle.
fn cells(o: &[Overlay]) -> Option<&[crate::value_box::ValueCell]> {
    o.iter().find_map(|o| match o {
        Overlay::ValueBox { cells, .. } => Some(cells.as_slice()),
        _ => None,
    })
}

/// The size the tool shows, in the value box or in the label by the pointer.
fn size_shown(o: &[Overlay]) -> Option<String> {
    let label = o.iter().find_map(|o| match o {
        Overlay::Measure { text, .. } => Some(text.clone()),
        _ => None,
    });
    cells(o).map(|cells| format!("{}: {}", cells[0].name, cells[0].text)).or(label)
}

fn ev(kind: PointerKind, (x, y): (f64, f64), mods: Mods) -> PointerEvent {
    PointerEvent::new(kind, x, y).with_mods(mods)
}

fn click(t: &mut CircleTool, cx: &ToolContext, p: (f64, f64)) -> Vec<Action> {
    let mut acts = t.pointer(cx, &ev(PointerKind::Down, p, Mods::default()));
    acts.extend(t.pointer(cx, &ev(PointerKind::Up, p, Mods::default())));
    acts
}

/// A press at `from`, dragged through `path` and let go at its last point.
fn drag(t: &mut CircleTool, cx: &ToolContext, from: (f64, f64), path: &[(f64, f64)], mods: Mods) -> Vec<Action> {
    let mut acts = t.pointer(cx, &ev(PointerKind::Down, from, mods));
    for p in path {
        acts.extend(t.pointer(cx, &ev(PointerKind::Drag, *p, mods)));
    }
    let end = path.last().copied().unwrap_or(from);
    acts.extend(t.pointer(cx, &ev(PointerKind::Up, end, mods)));
    acts
}

fn circle(points: &[(f64, f64)]) -> Vec<Action> {
    let pairs: Vec<Value> = points.iter().map(|(x, y)| json!([x, y])).collect();
    vec![Action::Exec("shape.circleThroughPoints".into(), json!({ "points": pairs }))]
}

/// The dashed circle the tool shows: its bounding box.
fn preview(o: &[Overlay]) -> Option<Rect> {
    o.iter().find_map(|o| match o {
        Overlay::Path { path, dashed: true, .. } => Some(craft_geom::Shape::bounding_box(path)),
        _ => None,
    })
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() < 1e-9)
}

#[test]
fn only_the_first_circle_point_names_its_snap_target() {
    let (d, id) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = CircleTool::default();
    let mods = Mods::default();
    let (first, second) = ((100.0, 100.0), (200.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Move, first, mods));
    assert_eq!(t.hover_object(&cx, first.into(), mods).map(|h| h.id), Some(id));
    assert!(click(&mut t, &cx, first).is_empty());

    t.pointer(&cx, &ev(PointerKind::Move, second, mods));
    assert_eq!(t.snap.hover_object(&cx, second.into()).map(|h| h.id), Some(id));
    assert!(t.hover_object(&cx, second.into(), mods).is_none());
}

/// With Tangent to Start Path a press moves the first point onto the path near it, so the object whose
/// center it snapped to is not outlined. A path the point already lies on is.
#[test]
fn a_first_point_moved_onto_a_path_names_only_the_path_it_lies_on() {
    let (mut d, rect) = doc_with_rect();
    let (layer, line) = (d.layers[0].id, d.alloc_id());
    let path = craft_geom::shapes::line((130.0, 152.0).into(), (170.0, 152.0).into());
    d.insert(Some(layer), usize::MAX, vectorcraft_doc::Node::path(line, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let (center, edge, end) = ((150.0, 150.0), (130.0, 101.0), (170.0, 152.0));
    let mods = Mods::default();
    for (tangent, from_center, at, want) in [
        (false, false, center, Some(rect)),
        (true, true, center, Some(rect)),
        (true, false, center, None),
        (true, false, edge, Some(rect)),
        (true, false, end, Some(line)),
    ] {
        let mut t = CircleTool::default();
        (t.options.tangent_to_start_path, t.options.from_center) = (tangent, from_center);
        t.pointer(&cx, &ev(PointerKind::Move, at, mods));
        assert_eq!(t.hover_object(&cx, at.into(), mods).map(|h| h.id), want, "{tangent} {from_center} at {at:?}");
        t.pointer(&cx, &ev(PointerKind::Down, at, mods));
        let first = t.first.unwrap();
        let lands = if want.is_none() { Point::new(150.0, 152.0) } else { t.snap.landed(&cx, at.into()).unwrap() };
        assert!(first.distance(lands) < 1e-9, "{first:?}, not {lands:?}");
    }
    // With no path near its center, or a locked one, the press leaves the point there.
    let mut locked = d.clone();
    locked.node_mut(line).unwrap().locked = true;
    let (alone, _) = doc_with_rect();
    for d in [&locked, &alone] {
        let cx = ToolContext { doc: d, ..cx };
        let mut t = CircleTool::default();
        t.options.tangent_to_start_path = true;
        t.pointer(&cx, &ev(PointerKind::Move, center, mods));
        assert_eq!(t.hover_object(&cx, center.into(), mods).map(|h| h.id), Some(rect));
        t.pointer(&cx, &ev(PointerKind::Down, center, mods));
        assert_eq!(t.first, Some(center.into()));
    }
}

/// A drag from one point to another draws the circle with those two as the ends of a diameter.
#[test]
fn a_drag_draws_the_circle_on_its_diameter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(340.0, 330.0), (380.0, 360.0)], Mods::default()), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    assert!(!t.ends_on_escape(&cx) && t.overlays(&cx).is_empty());
}

/// A click places the first point and a second click the other end of the diameter. In between,
/// the tool shows the circle through the first point and the pointer, its center cross, its radii
/// and its diameter.
#[test]
fn two_clicks_draw_the_circle_on_their_diameter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    assert_eq!(click(&mut t, &cx, (300.0, 300.0)), vec![]);
    assert!(t.ends_on_escape(&cx) && t.claims_key(&cx, ToolKey::Escape));
    t.pointer(&cx, &ev(PointerKind::Move, (380.0, 360.0), Mods::default()));
    let o = t.overlays(&cx);
    // Center (340, 330), radius 50.
    assert!(near(preview(&o).expect("the circle is shown"), Rect::new(290.0, 280.0, 390.0, 380.0)), "{o:?}");
    let center = Point::new(340.0, 330.0);
    let lines = o.iter().filter(|o| matches!(o, Overlay::Line { a, .. } if *a == center)).count();
    assert_eq!(lines, 2, "a radius to each point: {o:?}");
    assert_eq!(size_shown(&o).as_deref(), Some("Diameter: 100.00 pt"));
    let without_labels = ToolContext { measurement_labels: false, ..cx };
    assert_eq!(size_shown(&t.overlays(&without_labels)), None);
    assert_eq!(click(&mut t, &cx, (380.0, 360.0)), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    assert!(!t.ends_on_escape(&cx));
}

/// A click, then a press on a second point dragged to a third, draws the circle through the three.
#[test]
fn a_click_and_a_drag_draw_the_circle_through_three_points() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (380.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 360.0), Mods::default()));
    // (300, 300), (380, 300) and (300, 360): the right angle stands on the diameter, center
    // (340, 330), radius 50.
    let o = t.overlays(&cx);
    assert!(near(preview(&o).expect("the circle is shown"), Rect::new(290.0, 280.0, 390.0, 380.0)), "{o:?}");
    assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Anchor { .. })).count(), 2, "{o:?}");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (300.0, 360.0), Mods::default())), circle(&[(300.0, 300.0), (380.0, 300.0), (300.0, 360.0)]));
}

/// The lines the tool shows from the center `c`: (radius lines, arms of the center cross), each
/// with its color.
fn annotations(o: &[Overlay], c: Point) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
    let (mut radii, mut cross) = (vec![], vec![]);
    for o in o {
        if let Overlay::Line { a, b, color, .. } = o {
            if *a == c {
                radii.push(*color);
            } else if a.midpoint(*b).distance(c) < 1e-9 {
                cross.push(*color);
            }
        }
    }
    (radii, cross)
}

/// `center`, `radii` and `diameter` show or hide the center cross, the radius lines and the
/// diameter label, each on its own, and `color` is the color of the cross and the lines; the
/// outline stays in the feedback color. Each option lasts in [`Tool::options`].
#[test]
fn the_options_show_or_hide_the_center_radii_and_diameter_in_their_color() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Move, (380.0, 360.0), Mods::default()));
    let c = Point::new(340.0, 330.0);
    let blue = crate::draw2::FEEDBACK;
    assert_eq!(annotations(&t.overlays(&cx), c), (vec![blue; 2], vec![blue; 2]));
    let diameter = |t: &CircleTool| size_shown(&t.overlays(&cx)).is_some();
    assert!(diameter(&t));
    t.set_option("center", &json!(false));
    assert_eq!(annotations(&t.overlays(&cx), c), (vec![blue; 2], vec![]));
    t.set_option("radii", &json!(false));
    assert_eq!(annotations(&t.overlays(&cx), c), (vec![], vec![]));
    assert!(diameter(&t));
    t.set_option("diameter", &json!(false));
    assert!(!diameter(&t));
    t.set_option("center", &json!(true));
    t.set_option("radii", &json!(true));
    t.set_option("color", &json!("red"));
    let red = [0xe5, 0x2d, 0x27];
    let o = t.overlays(&cx);
    assert_eq!(annotations(&o, c), (vec![red; 2], vec![red; 2]));
    assert!(o.iter().any(|o| matches!(o, Overlay::Path { color, .. } if *color == blue)), "{o:?}");
    assert_eq!(
        t.options(),
        json!({"center": true, "radii": true, "diameter": false, "color": "red", "standardAnchors": true, "dragThird": true, "fromCenter": false,
            "centerSize": "radius", "roundSizes": false, "tangentToStartPath": false})
    );
    // A value an option does not take leaves it as it was.
    for (key, value) in [("color", json!("orange")), ("center", json!("no")), ("radii", json!(0))] {
        t.set_option(key, &value);
    }
    assert_eq!(t.options()["color"], json!("red"));
    assert_eq!((&t.options()["center"], &t.options()["radii"]), (&json!(true), &json!(true)));
}

/// With `standardAnchors` off, the circle's anchors go at the points it was drawn through.
#[test]
fn anchors_at_the_points_asks_for_them() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("standardAnchors", &json!(false));
    let acts = drag(&mut t, &cx, (300.0, 300.0), &[(380.0, 360.0)], Mods::default());
    let points = json!([[300.0, 300.0], [380.0, 360.0]]);
    assert_eq!(acts, vec![Action::Exec("shape.circleThroughPoints".into(), json!({"points": points, "anchors": "points"}))]);
}

/// With `standardAnchors` off, the tool shows the path with an anchor at each point, the one its
/// release draws.
#[test]
fn anchors_at_the_points_show_the_path_they_draw() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("standardAnchors", &json!(false));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (380.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (310.0, 340.0), Mods::default()));
    let points = [Point::new(300.0, 300.0), Point::new(380.0, 300.0), Point::new(310.0, 340.0)];
    let (c, r) = circle_of(&points).expect("a circle");
    let want = shapes::circle_with_anchors_at(c, r, &points).to_bezpath();
    let o = t.overlays(&cx);
    assert!(o.iter().any(|o| matches!(o, Overlay::Path { path, .. } if *path == want)), "{o:?}");
}

/// With `standardAnchors` off, a circle within 1 pt of the canvas edge whose path with anchors at
/// the points curves past that edge is not shown and not drawn; with standard anchors it is.
#[test]
fn anchors_at_the_points_keep_the_path_on_the_canvas() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let r = MAX_COORD - 1.0;
    let at = |deg: f64| (r * deg.to_radians().cos(), r * deg.to_radians().sin());
    let points = [at(0.0), at(70.0), at(180.0)];
    let geom: Vec<Point> = points.iter().map(|(x, y)| Point::new(*x, *y)).collect();
    assert!(drawn_circle(&geom, false, true).is_some());
    assert_eq!(drawn_circle(&geom, false, false), None);
    let mut t = CircleTool::default();
    t.set_option("standardAnchors", &json!(false));
    click(&mut t, &cx, points[0]);
    t.pointer(&cx, &ev(PointerKind::Down, points[1], Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, points[2], Mods::default()));
    // No outline at all: at this size the tool would draw it solid, not dashed.
    let o = t.overlays(&cx);
    assert!(!o.iter().any(|o| matches!(o, Overlay::Path { .. })), "{o:?}");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, points[2], Mods::default())), vec![]);
}

/// The canvas edge is the coordinate limit of the document the tool works on: a circle past a
/// standard canvas is drawn on an infinite one.
#[test]
fn a_circle_past_the_standard_canvas_fits_an_infinite_one() {
    let x = 3.0 * MAX_COORD;
    let points = [Point::new(x, 0.0), Point::new(x + 100.0, 0.0)];
    assert_eq!(circle_of(&points), None);
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(vectorcraft_doc::MAX_COORD_INFINITE);
    assert_eq!(circle_of(&points), Some((Point::new(x + 50.0, 0.0), 50.0)));
}

/// With `dragThird` off, a click in reach of both placed points is on the nearer one: nearer the
/// first point it places nothing, nearer the second it draws the circle on the two.
#[test]
fn with_third_point_by_dragging_off_a_click_near_both_points_takes_the_nearer() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (100.0, 100.0));
    assert_eq!(click(&mut t, &cx, (104.0, 100.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (101.0, 100.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (103.0, 100.0)), circle(&[(100.0, 100.0), (104.0, 100.0)]));
}

/// With `dragThird` off, a press on the second point shows the circle on the two points, which its
/// release draws, and a press on the first point shows none.
#[test]
fn with_third_point_by_dragging_off_a_press_shows_the_circle_its_release_draws() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (100.0, 100.0));
    click(&mut t, &cx, (200.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, (101.0, 101.0), Mods::default()));
    assert_eq!(preview(&t.overlays(&cx)), None);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (101.0, 101.0), Mods::default())), vec![]);
    t.pointer(&cx, &ev(PointerKind::Down, (202.0, 101.0), Mods::default()));
    let o = t.overlays(&cx);
    assert!(near(preview(&o).expect("the circle is shown"), Rect::new(100.0, 50.0, 200.0, 150.0)), "{o:?}");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (202.0, 101.0), Mods::default())), circle(&[(100.0, 100.0), (200.0, 100.0)]));
}

/// With `dragThird` off, a press that moves less than 2 screen points keeps the point where it was
/// pressed, for the second point and for the third.
#[test]
fn with_third_point_by_dragging_off_a_short_move_keeps_the_pressed_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let (down, drag, up) = (PointerKind::Down, PointerKind::Drag, PointerKind::Up);
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (100.0, 100.0));
    t.pointer(&cx, &ev(down, (200.0, 100.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (201.0, 100.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (200.0, 100.0), Mods::default())), vec![]);
    t.pointer(&cx, &ev(down, (150.0, 200.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (151.0, 200.0), Mods::default()));
    let three = circle(&[(100.0, 100.0), (200.0, 100.0), (150.0, 200.0)]);
    assert_eq!(t.pointer(&cx, &ev(up, (150.0, 200.0), Mods::default())), three);
}

/// With `dragThird` off, a second click places the second point and a third click draws the circle
/// through the three; a click on the second point again (as a double-click there does) draws the
/// circle on the two; a second point let go on the first places nothing; a drag from the first
/// point still draws the circle on its diameter.
#[test]
fn with_third_point_by_dragging_off_three_clicks_draw_the_circle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(click(&mut t, &cx, (380.0, 300.0)), vec![]);
    t.pointer(&cx, &ev(PointerKind::Move, (300.0, 360.0), Mods::default()));
    let o = t.overlays(&cx);
    assert!(near(preview(&o).expect("the circle through the three is shown"), Rect::new(290.0, 280.0, 390.0, 380.0)), "{o:?}");
    assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Anchor { .. })).count(), 2, "{o:?}");
    // A click on the first point places nothing and keeps both points.
    assert_eq!(click(&mut t, &cx, (300.0, 300.0)), vec![]);
    assert!(t.busy());
    assert_eq!(click(&mut t, &cx, (300.0, 360.0)), circle(&[(300.0, 300.0), (380.0, 300.0), (300.0, 360.0)]));
    assert!(!t.busy());
    // The events of a double-click on the second point: its first click places it, the second
    // draws the circle on the two points, and the double-click event that follows adds nothing.
    click(&mut t, &cx, (100.0, 100.0));
    assert_eq!(click(&mut t, &cx, (200.0, 100.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (200.0, 100.0)), circle(&[(100.0, 100.0), (200.0, 100.0)]));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::DoubleClick, (200.0, 100.0), Mods::default())), vec![]);
    assert!(!t.busy());
    // A drag that moves the second point places it where it is let go.
    click(&mut t, &cx, (100.0, 100.0));
    assert_eq!(drag(&mut t, &cx, (150.0, 100.0), &[(180.0, 100.0), (200.0, 100.0)], Mods::default()), vec![]);
    assert_eq!(click(&mut t, &cx, (100.0, 200.0)), circle(&[(100.0, 100.0), (200.0, 100.0), (100.0, 200.0)]));
    // Three points on one line keep the two placed: the next click elsewhere draws.
    click(&mut t, &cx, (100.0, 100.0));
    click(&mut t, &cx, (200.0, 100.0));
    assert_eq!(click(&mut t, &cx, (300.0, 100.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (100.0, 200.0)), circle(&[(100.0, 100.0), (200.0, 100.0), (100.0, 200.0)]));
    // A second press elsewhere, dragged back and let go on the first point, places nothing: the
    // next click places the second point.
    click(&mut t, &cx, (100.0, 100.0));
    assert_eq!(drag(&mut t, &cx, (200.0, 100.0), &[(150.0, 100.0), (100.0, 100.0)], Mods::default()), vec![]);
    assert!(t.busy());
    assert_eq!(click(&mut t, &cx, (200.0, 100.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (100.0, 200.0)), circle(&[(100.0, 100.0), (200.0, 100.0), (100.0, 200.0)]));
    // A drag from the first point.
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(380.0, 360.0)], Mods::default()), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    // Switching the option drops the points placed so far.
    click(&mut t, &cx, (100.0, 100.0));
    t.set_option("dragThird", &json!(true));
    assert!(!t.busy());
}

/// With `dragThird` off, a drag of the second or third point ends where it is let go, also when the
/// release is away from the last drag.
#[test]
fn with_third_point_by_dragging_off_a_drag_ends_where_it_is_let_go() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let (down, drag, up) = (PointerKind::Down, PointerKind::Drag, PointerKind::Up);
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(down, (350.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (380.0, 300.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (400.0, 300.0), Mods::default())), vec![]);
    t.pointer(&cx, &ev(down, (350.0, 350.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (320.0, 380.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (300.0, 400.0), Mods::default())), circle(&[(300.0, 300.0), (400.0, 300.0), (300.0, 400.0)]));
}

/// With `dragThird` off, an Alt-click places the second point where Alt's rounding of the diameter
/// puts it (88 pt rounds to 90 pt at 100%), and the tool shows it there: the marker, the preview,
/// the circle on the two points and the circle through three all use it.
#[test]
fn an_alt_click_places_the_second_point_where_it_is_shown() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = CircleTool::default();
    t.set_option("dragThird", &json!(false));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (388.0, 300.0), alt));
    t.pointer(&cx, &ev(PointerKind::Up, (388.0, 300.0), alt));
    t.pointer(&cx, &ev(PointerKind::Move, (300.0, 390.0), Mods::default()));
    let o = t.overlays(&cx);
    let second = Point::new(390.0, 300.0);
    assert!(o.iter().any(|o| matches!(o, Overlay::Anchor { p, .. } if p.distance(second) < 1e-9)), "{o:?}");
    // (300, 300), (390, 300) and (300, 390): center (345, 345), radius 45·√2.
    let r = 45.0 * 2f64.sqrt();
    assert!(near(preview(&o).unwrap(), Rect::new(345.0 - r, 345.0 - r, 345.0 + r, 345.0 + r)), "{o:?}");
    assert_eq!(click(&mut t, &cx, (300.0, 390.0)), circle(&[(300.0, 300.0), (390.0, 300.0), (300.0, 390.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (388.0, 300.0), alt));
    t.pointer(&cx, &ev(PointerKind::Up, (388.0, 300.0), alt));
    assert_eq!(click(&mut t, &cx, (390.0, 300.0)), circle(&[(300.0, 300.0), (390.0, 300.0)]));
    // In inches the ticks are farther apart, and the rounding can move the point more than the
    // 3 screen points a click reaches: the second click of a double-click, where the first let go,
    // still draws the circle on the two points, at the rounded point.
    let inches = ToolContext { unit: vectorcraft_doc::Unit::Inches, ..cx };
    let d = 94.4;
    let rounded = vectorcraft_doc::Unit::Inches.snap_to_ruler_tick(d, 1.0);
    assert!((rounded - d).abs() > 3.0, "{rounded}");
    click(&mut t, &inches, (300.0, 300.0));
    t.pointer(&inches, &ev(PointerKind::Down, (300.0 + d, 300.0), alt));
    t.pointer(&inches, &ev(PointerKind::Up, (300.0 + d, 300.0), alt));
    assert_eq!(click(&mut t, &inches, (300.0 + d, 300.0)), circle(&[(300.0, 300.0), (300.0 + rounded, 300.0)]));
}

/// `tool.setOption`'s check takes the values the options take and nothing else.
#[test]
fn check_options_takes_only_the_values_the_options_take() {
    let ok = json!({"center": false, "radii": true, "diameter": false, "color": "gray", "standardAnchors": false, "dragThird": false});
    assert_eq!(check_options(ok.as_object().unwrap()), Ok(()));
    // The tool's own check, which `tool.setOption` also runs, takes the same values.
    let tool = CircleTool::default();
    assert_eq!(tool.check_options(ok.as_object().unwrap()), Ok(()));
    for (bad, error) in [
        (json!({"center": 1}), "`center` must be true or false"),
        (json!({"dragThird": null}), "`dragThird` must be true or false"),
        (json!({"color": "orange"}), "`color` must be one of red, blue, magenta, green, black, gray"),
        (json!({"colour": "red"}), "unknown Circle tool option `colour`"),
        (json!({"centerSize": "area"}), "`centerSize` must be one of radius, diameter"),
        (json!({"roundSizes": "on"}), "`roundSizes` must be true or false"),
    ] {
        assert_eq!(check_options(bad.as_object().unwrap()), Err(error.to_string()), "{bad}");
        assert_eq!(tool.check_options(bad.as_object().unwrap()), Err(error.to_string()), "{bad}");
    }
}

/// A drag ends where it is let go, also when the release is away from the last drag: from a first
/// press, from a second press, and from a press on the first point. A release within 2 screen
/// points of a second press is still a click and keeps the point of the press.
#[test]
fn a_drag_ends_where_it_is_let_go() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let (down, drag, up) = (PointerKind::Down, PointerKind::Drag, PointerKind::Up);
    let mut t = CircleTool::default();
    t.pointer(&cx, &ev(down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (380.0, 300.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (400.0, 300.0), Mods::default())), circle(&[(300.0, 300.0), (400.0, 300.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(down, (380.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (300.0, 340.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (300.0, 360.0), Mods::default())), circle(&[(300.0, 300.0), (380.0, 300.0), (300.0, 360.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(drag, (300.0, 380.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (300.0, 400.0), Mods::default())), circle(&[(300.0, 300.0), (300.0, 400.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(down, (380.0, 360.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(up, (381.0, 360.0), Mods::default())), circle(&[(300.0, 300.0), (380.0, 360.0)]));
}

/// A release within 2 screen points of the press is a click also after a drag that came back to
/// it: a second press draws the circle on the diameter to the press, a press on the first point
/// places nothing, and a first press places the first point.
#[test]
fn a_release_near_the_press_is_a_click_after_a_drag() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(drag(&mut t, &cx, (380.0, 300.0), &[(300.0, 360.0), (381.0, 300.0)], Mods::default()), circle(&[(300.0, 300.0), (380.0, 300.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(300.0, 380.0), (301.0, 300.0)], Mods::default()), vec![]);
    assert!(t.ends_on_escape(&cx), "the first point stays");
    assert_eq!(click(&mut t, &cx, (380.0, 360.0)), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(380.0, 300.0), (301.0, 300.0)], Mods::default()), vec![]);
    assert!(t.ends_on_escape(&cx), "the press placed the first point");
    assert_eq!(click(&mut t, &cx, (380.0, 360.0)), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    // Let go near the press straight from far away, the tool shows no circle to the last drag.
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (380.0, 300.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (301.0, 300.0), Mods::default())), vec![]);
    assert_eq!(preview(&t.overlays(&cx)), None);
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 380.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (301.0, 300.0), Mods::default())), vec![]);
    assert_eq!(preview(&t.overlays(&cx)), None);
    assert!(t.ends_on_escape(&cx));
}

/// A click within 3 screen points of the first point, also one dragged away and let go where it
/// was pressed, places nothing and leaves no circle shown.
#[test]
fn a_click_near_the_first_point_shows_no_circle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(drag(&mut t, &cx, (302.0, 300.0), &[(302.0, 380.0), (302.0, 300.0)], Mods::default()), vec![]);
    assert_eq!(preview(&t.overlays(&cx)), None);
    assert_eq!(click(&mut t, &cx, (302.0, 300.0)), vec![]);
    assert_eq!(preview(&t.overlays(&cx)), None);
    assert!(t.ends_on_escape(&cx), "the first point stays");
    assert_eq!(click(&mut t, &cx, (380.0, 360.0)), circle(&[(300.0, 300.0), (380.0, 360.0)]));
}

/// A press on the first point, dragged to snap to the rectangle's corner anchor and let go near
/// the press, leaves no guides of the drag.
#[test]
fn a_release_near_the_press_hides_the_guides_of_the_drag() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let labels = |t: &CircleTool| -> Vec<(String, Point)> {
        let label = |o| if let Overlay::Label { p, text, .. } = o { Some((text, p)) } else { None };
        t.overlays(&cx).into_iter().filter_map(label).collect()
    };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (201.0, 201.0), Mods::default()));
    assert_eq!(labels(&t), [("anchor".to_owned(), Point::new(200.0, 200.0))], "the drag snapped to the corner anchor");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (301.0, 300.0), Mods::default())), vec![]);
    assert_eq!(labels(&t), []);
    assert!(t.snap.guides().is_empty(), "{:?}", t.snap.guides());
}

/// Three points on one line show no circle, and the release draws nothing and starts afresh. A
/// circle past the canvas is not shown either.
#[test]
fn points_on_one_line_show_no_circle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (100.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, (200.0, 200.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 300.0), Mods::default()));
    assert_eq!(preview(&t.overlays(&cx)), None);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (300.0, 300.0), Mods::default())), vec![]);
    assert!(!t.ends_on_escape(&cx) && t.overlays(&cx).is_empty());
    assert_eq!(circle_of(&[Point::new(0.0, 0.0), Point::new(4.1e6, 0.0)]), None);
    assert_eq!(circle_of(&[Point::new(0.0, 0.0), Point::new(200.0, 0.0), Point::new(100.0, 0.001)]), None);
}

/// Shift keeps the second point at 45° steps from the first.
#[test]
fn shift_keeps_the_diameter_at_45_degree_steps() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let shift = Mods { shift: true, ..Mods::default() };
    let mut t = CircleTool::default();
    let acts = drag(&mut t, &cx, (300.0, 300.0), &[(400.0, 310.0)], shift);
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("one circle: {acts:?}") };
    let end = &v["points"][1];
    assert!((end[1].as_f64().unwrap() - 300.0).abs() < 1e-9, "level with the first point: {v}");
}

/// Alt rounds the diameter to the nearest ruler tick at the current zoom: every 5 pt at 100% and
/// every 2.5 pt at 200% in points, keeping the direction from the first point; for a drag, for a
/// second click and in the preview.
#[test]
fn alt_rounds_the_diameter_to_ruler_ticks() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    // The second point of the one circle `acts` draws.
    let second = |acts: Vec<Action>| {
        let [Action::Exec(_, v)] = acts.as_slice() else { panic!("one circle: {acts:?}") };
        Point::new(v["points"][1][0].as_f64().unwrap(), v["points"][1][1].as_f64().unwrap())
    };
    let mut t = CircleTool::default();
    let end = second(drag(&mut t, &cx, (300.0, 300.0), &[(373.0, 300.0)], alt));
    assert!(end.distance(Point::new(375.0, 300.0)) < 1e-9, "{end:?}");
    // (31.2, 41.6) is 52 from the origin, and Alt makes it 50: (30, 40).
    click(&mut t, &cx, (0.0, 0.0));
    t.pointer(&cx, &ev(PointerKind::Move, (31.2, 41.6), alt));
    assert!(near(preview(&t.overlays(&cx)).expect("the circle is shown"), Rect::new(-10.0, -5.0, 40.0, 45.0)), "{:?}", t.overlays(&cx));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, (31.2, 41.6), alt)), vec![]);
    let end = second(t.pointer(&cx, &ev(PointerKind::Up, (31.2, 41.6), alt)));
    assert!(end.distance(Point::new(30.0, 40.0)) < 1e-9, "{end:?}");
    let zoomed = ToolContext { zoom: 2.0, ..cx };
    for (to, want) in [(51.0, 50.0), (51.5, 52.5)] {
        let end = second(drag(&mut t, &zoomed, (0.0, 0.0), &[(0.0, to)], alt));
        assert!(end.distance(Point::new(0.0, want)) < 1e-9, "{to}: {end:?}");
    }
    // Without Alt the pointer is used as it is.
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(373.0, 300.0)], Mods::default()), circle(&[(300.0, 300.0), (373.0, 300.0)]));
}

/// Alt rounds only a diameter: a second press dragged to a third point keeps the second point
/// where it was pressed, and a second press 2.6 pt from the first point, which Alt's rounding
/// would move to 5 pt, is still a press on the first point and places nothing.
#[test]
fn alt_leaves_three_points_and_presses_on_the_first_point_alone() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (0.0, 0.0));
    assert_eq!(drag(&mut t, &cx, (31.2, 41.6), &[(45.0, 20.0), (60.0, 0.0)], alt), circle(&[(0.0, 0.0), (31.2, 41.6), (60.0, 0.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, (302.6, 300.0), alt)), vec![]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (302.6, 300.0), alt)), vec![]);
    assert!(t.ends_on_escape(&cx), "the first point stays");
}

/// Three different points on one line show "Circle too large" by the pointer instead of a circle;
/// a pointer back on the first point does not.
#[test]
fn points_on_one_line_say_the_circle_is_too_large() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let label = |t: &CircleTool| {
        t.overlays(&cx).iter().find_map(|o| match o {
            Overlay::Label { p, text, .. } => Some((*p, text.clone())),
            _ => None,
        })
    };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (100.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, (200.0, 200.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 300.0), Mods::default()));
    assert_eq!(label(&t), Some((Point::new(300.0, 300.0), "Circle too large".to_string())));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 290.0), Mods::default()));
    assert_eq!(label(&t), None, "a circle is shown");
    t.pointer(&cx, &ev(PointerKind::Drag, (200.0, 200.0), Mods::default()));
    assert_eq!(label(&t), None, "the third point is on the second");
    assert!(too_large(&[Point::new(0.0, 0.0), Point::new(4.1e6, 0.0)], false, true));
    assert!(!too_large(&[Point::new(0.0, 0.0)], false, true) && !too_large(&[Point::new(1.0, 0.0), Point::new(1.0, 0.0)], false, true));
}

/// Escape drops the first point; so do a dropped press and an edit made outside the tool. A
/// second click on the first point places nothing.
#[test]
fn escape_and_outside_edits_drop_the_first_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(click(&mut t, &cx, (300.5, 300.0)), vec![], "a double-click places one point");
    assert!(t.ends_on_escape(&cx));
    t.key(&cx, ToolKey::Escape, Mods::default());
    assert!(!t.ends_on_escape(&cx) && t.overlays(&cx).is_empty());
    click(&mut t, &cx, (300.0, 300.0));
    t.history_moved();
    assert!(!t.ends_on_escape(&cx));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (380.0, 300.0), Mods::default()));
    t.drop_press(&cx);
    assert!(!t.ends_on_escape(&cx));
    // After all of that, two clicks start a new circle.
    click(&mut t, &cx, (10.0, 10.0));
    assert_eq!(click(&mut t, &cx, (30.0, 10.0)), circle(&[(10.0, 10.0), (30.0, 10.0)]));
}

/// The points snap to Smart Guides: a press near the rectangle's corner anchor at (100, 100) places
/// the point on it.
#[test]
fn points_snap_to_smart_guides() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = CircleTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, (101.0, 101.5), Mods::default()));
    click(&mut t, &cx, (101.0, 101.5));
    assert_eq!(click(&mut t, &cx, (300.0, 100.0)), circle(&[(100.0, 100.0), (300.0, 100.0)]));
}

/// A click is measured from where the pointer was pressed, not from the point it snapped to: a
/// second press pulled 1.8 pt onto the corner anchor at (100, 100) and moved 0.5 pt before the
/// release still draws the circle on that diameter.
#[test]
fn a_snapped_second_click_is_not_a_drag() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, (101.0, 101.5), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (101.5, 101.5), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (101.5, 101.5), Mods::default())), circle(&[(300.0, 100.0), (100.0, 100.0)]));
}

/// A second press within 3 screen points of the first point is a press on it: dragged out, it
/// draws the circle on the diameter it drags out, whether it landed on the first point or next to
/// it; a press farther away and dragged places the second and third points.
#[test]
fn a_drag_from_the_first_point_draws_the_circle_on_its_diameter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    let acts = drag(&mut t, &cx, (301.0, 300.0), &[(300.0, 350.0), (300.0, 400.0)], Mods::default());
    assert_eq!(acts, circle(&[(300.0, 300.0), (300.0, 400.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    let acts = drag(&mut t, &cx, (304.0, 300.0), &[(300.0, 350.0), (300.0, 400.0)], Mods::default());
    assert_eq!(acts, circle(&[(300.0, 300.0), (304.0, 300.0), (300.0, 400.0)]));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 400.0), Mods::default()));
    assert!(near(preview(&t.overlays(&cx)).expect("the circle is shown"), Rect::new(250.0, 300.0, 350.0, 400.0)), "{:?}", t.overlays(&cx));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (300.0, 400.0), Mods::default())), circle(&[(300.0, 300.0), (300.0, 400.0)]));
}

/// A second press farther than 3 screen points from the first point that snaps to it is a press on
/// it too: the first point is the rectangle's corner anchor at (100, 100), and a press 3.2 pt away
/// snaps back to that anchor.
#[test]
fn a_second_press_that_snaps_to_the_first_point_is_a_press_on_it() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = CircleTool::default();
    click(&mut t, &cx, (100.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, (103.2, 100.0), Mods::default()));
    assert_eq!(t.second(), None, "the press snapped to the first point: {:?}", t.press);
    t.pointer(&cx, &ev(PointerKind::Drag, (100.0, 150.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (100.0, 150.0), Mods::default())), circle(&[(100.0, 100.0), (100.0, 150.0)]));
}

/// A circle more than 50,000 screen points around is previewed solid, not dashed: three points
/// nearly on one line give a radius of about 1,250,000 pt.
#[test]
fn a_huge_circle_is_previewed_solid() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (0.0, 0.0));
    t.pointer(&cx, &ev(PointerKind::Down, (1000.0, 0.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (500.0, 0.1), Mods::default()));
    let o = t.overlays(&cx);
    assert_eq!(preview(&o), None, "{o:?}");
    assert!(o.iter().any(|o| matches!(o, Overlay::Path { dashed: false, .. })), "{o:?}");
    // At 100% a circle 100 pt across is dashed.
    t.pointer(&cx, &ev(PointerKind::Drag, (500.0, 300.0), Mods::default()));
    assert!(preview(&t.overlays(&cx)).is_some());
}

/// The command the tool runs for a circle at `c` whose outline passes through `p`.
fn centered(c: (f64, f64), p: (f64, f64)) -> Vec<Action> {
    vec![Action::Exec("shape.circleThroughPoints".into(), json!({ "center": [c.0, c.1], "points": [[p.0, p.1]] }))]
}

fn from_center() -> CircleTool {
    let mut t = CircleTool::default();
    t.set_option("fromCenter", &json!(true));
    t
}

/// With From Center, a drag from the corner anchor of the rectangle at (200, 200) to next to the
/// opposite corner at (100, 100) snaps both ends to the anchors: the circle is centered on one
/// corner, its outline passes through the other, and its radius is the diagonal. Until the release
/// the outline passes through the pointer, with one radius drawn to it.
#[test]
fn from_center_the_outline_passes_through_the_opposite_corner() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    let mut t = from_center();
    assert_eq!(t.options()["fromCenter"], json!(true));
    t.pointer(&cx, &ev(PointerKind::Move, (201.0, 199.5), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Down, (201.0, 199.5), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (150.0, 150.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (101.0, 101.5), Mods::default()));
    let r = 100.0 * std::f64::consts::SQRT_2;
    let o = t.overlays(&cx);
    let shown = o
        .iter()
        .find_map(|o| match o {
            Overlay::Path { path, .. } => Some(craft_geom::Shape::bounding_box(path)),
            _ => None,
        })
        .expect("the circle is shown");
    assert!(near(shown, Rect::new(200.0 - r, 200.0 - r, 200.0 + r, 200.0 + r)), "{o:?}");
    let center = Point::new(200.0, 200.0);
    let radii: Vec<Point> = o
        .iter()
        .filter_map(|o| match o {
            Overlay::Line { a, b, .. } if *a == center => Some(*b),
            _ => None,
        })
        .collect();
    assert_eq!(radii, vec![Point::new(100.0, 100.0)], "one radius, to the pointer: {o:?}");
    assert_eq!(size_shown(&o).as_deref(), Some("Radius: 141.42 pt"));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (101.0, 101.5), Mods::default())), centered((200.0, 200.0), (100.0, 100.0)));
    assert_eq!(circle_for(&[center, Point::new(100.0, 100.0)], true), Some((center, r)));
}

/// With From Center, a click places the center and a second click the point the outline passes
/// through; a second click on the center places nothing, and the center stays.
#[test]
fn from_center_two_clicks_draw_the_circle_through_the_second() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    assert_eq!(click(&mut t, &cx, (300.0, 300.0)), vec![]);
    assert_eq!(click(&mut t, &cx, (300.5, 300.0)), vec![], "a double-click places the center alone");
    assert!(t.ends_on_escape(&cx));
    t.pointer(&cx, &ev(PointerKind::Move, (330.0, 340.0), Mods::default()));
    // Center (300, 300), radius 50.
    assert!(near(preview(&t.overlays(&cx)).expect("the circle is shown"), Rect::new(250.0, 250.0, 350.0, 350.0)), "{:?}", t.overlays(&cx));
    assert_eq!(click(&mut t, &cx, (330.0, 340.0)), centered((300.0, 300.0), (330.0, 340.0)));
    // A second press dragged from elsewhere moves the point the outline passes through.
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(drag(&mut t, &cx, (330.0, 340.0), &[(360.0, 300.0)], Mods::default()), centered((300.0, 300.0), (360.0, 300.0)));
}

/// With From Center, the release draws the circle the tool shows: a drag from the center ends
/// where it is let go, and a second press moved less than 2 screen points shows and draws the
/// outline through the point of the press.
#[test]
fn from_center_the_release_draws_the_circle_shown() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (380.0, 300.0), Mods::default()));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (400.0, 300.0), Mods::default())), centered((300.0, 300.0), (400.0, 300.0)));
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (330.0, 340.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (331.0, 340.0), Mods::default()));
    let shown = preview(&t.overlays(&cx)).expect("the circle is shown");
    let r = Point::new(300.0, 300.0).distance(Point::new(330.0, 340.0));
    assert!(near(shown, Rect::new(300.0 - r, 300.0 - r, 300.0 + r, 300.0 + r)), "{:?}", t.overlays(&cx));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (331.0, 340.0), Mods::default())), centered((300.0, 300.0), (330.0, 340.0)));
}

/// A first press let go within 2 screen points of where it was pressed is a click also after a
/// drag that came back to it, from a center and on a diameter: it places the first point.
#[test]
fn a_first_press_dragged_back_near_its_press_places_the_first_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(320.0, 300.0), (301.0, 300.0)], Mods::default()), vec![]);
    assert!(t.ends_on_escape(&cx), "the center is placed");
    assert_eq!(click(&mut t, &cx, (380.0, 300.0)), centered((300.0, 300.0), (380.0, 300.0)));
    let mut t = CircleTool::default();
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(320.0, 300.0), (301.0, 300.0)], Mods::default()), vec![]);
    assert!(t.ends_on_escape(&cx), "the first point is placed");
    t.key(&cx, ToolKey::Escape, Mods::default());
    // A drag to a circle past the canvas draws nothing and leaves no point behind.
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(4.1e6, 300.0)], Mods::default()), vec![]);
    assert!(!t.ends_on_escape(&cx), "nothing is left pending");
}

/// With From Center, Shift keeps the point at 45° steps from the center, and Alt rounds the
/// diameter, twice the radius, to the rulers' ticks (every 5 pt at 100% in points).
#[test]
fn from_center_shift_and_alt_keep_to_the_center() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    let shift = Mods { shift: true, ..Mods::default() };
    let acts = drag(&mut t, &cx, (300.0, 300.0), &[(400.0, 310.0)], shift);
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("one circle: {acts:?}") };
    assert!((v["points"][0][1].as_f64().unwrap() - 300.0).abs() < 1e-9, "level with the center: {v}");
    // Near the diagonal, the point keeps to the 45° line through the center.
    let acts = drag(&mut t, &cx, (300.0, 300.0), &[(380.0, 372.0)], shift);
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("one circle: {acts:?}") };
    let (x, y) = (v["points"][0][0].as_f64().unwrap(), v["points"][0][1].as_f64().unwrap());
    assert!(((x - 300.0) - (y - 300.0)).abs() < 1e-9 && x > 300.0, "on the 45° line from the center: {v}");
    let alt = Mods { alt: true, ..Mods::default() };
    // A radius of 26 is a diameter of 52, which Alt makes 50.
    assert_eq!(drag(&mut t, &cx, (0.0, 0.0), &[(0.0, 26.0)], alt), centered((0.0, 0.0), (0.0, 25.0)));
}

/// The option in force when the first point is placed applies to that circle: turning From Center
/// off part way keeps the circle being drawn centered, and the next circle is drawn on a diameter.
/// A point on the center draws nothing.
#[test]
fn from_center_holds_for_the_circle_being_drawn() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    click(&mut t, &cx, (100.0, 100.0));
    t.set_option("fromCenter", &json!(false));
    assert_eq!(click(&mut t, &cx, (100.0, 150.0)), centered((100.0, 100.0), (100.0, 150.0)));
    assert_eq!(drag(&mut t, &cx, (300.0, 300.0), &[(380.0, 360.0)], Mods::default()), circle(&[(300.0, 300.0), (380.0, 360.0)]));
    assert_eq!(circle_for(&[Point::new(1.0, 1.0), Point::new(1.0, 1.0)], true), None);
    assert!(too_large(&[Point::new(0.0, 0.0), Point::new(4.1e6, 0.0)], true, true));
    // Edges that round to one number at document precision, as `shape.circleThroughPoints` refuses.
    let x = 1_048_576.0;
    assert_eq!(circle_for(&[Point::new(x, 0.0), Point::new(x, 1e-11)], true), None);
    assert_eq!(circle_of(&[Point::new(x, 0.0), Point::new(x, 2e-11)]), None);
    t.set_option("fromCenter", &json!("yes"));
    assert_eq!(t.options()["fromCenter"], json!(false), "a value that is not true or false is ignored");
}

/// Switching `dragThird` while a center is placed keeps the center: the circle from it is still
/// drawn. Without From Center, the switch drops the point placed.
#[test]
fn switching_third_point_by_dragging_keeps_a_placed_center() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    click(&mut t, &cx, (100.0, 100.0));
    t.set_option("dragThird", &json!(false));
    assert!(t.ends_on_escape(&cx), "the center is still placed");
    assert_eq!(click(&mut t, &cx, (100.0, 150.0)), centered((100.0, 100.0), (100.0, 150.0)));
    let mut t = CircleTool::default();
    click(&mut t, &cx, (100.0, 100.0));
    t.set_option("dragThird", &json!(false));
    assert!(!t.ends_on_escape(&cx), "the first point is dropped");
}

/// `tool.setOption` takes `fromCenter` as true or false, and no other key.
#[test]
fn the_options_are_checked() {
    let map = |v: Value| v.as_object().cloned().unwrap();
    assert_eq!(check_options(&map(json!({ "fromCenter": true }))), Ok(()));
    assert_eq!(check_options(&map(json!({ "fromCenter": 1 }))), Err("`fromCenter` must be true or false".into()));
    assert_eq!(check_options(&map(json!({ "radius": 5 }))), Err("unknown Circle tool option `radius`".into()));
    let t = CircleTool::default();
    assert_eq!(t.check_option("fromCenter", &json!(false)), Ok(()));
    assert_eq!(t.check_option("fromCenter", &json!(1)), Err("`fromCenter` must be true or false".into()));
    assert_eq!(t.check_option("radius", &json!(5)), Err("unknown Circle tool option `radius`".into()));
}

/// The tool heads a toolbar group of its own, right after the group holding the Ellipse tool, so
/// its button shows without opening the Ellipse tool's flyout.
#[test]
fn the_circle_tool_has_a_group_of_its_own_after_the_ellipse_tool() {
    let tool = crate::create(ID);
    assert_eq!(tool.id(), ID);
    let group = crate::catalog::group_of(ID).unwrap();
    assert_eq!(crate::TOOL_GROUPS[group][0].id, ID);
    assert_eq!(crate::catalog::group_of("ellipse").map(|g| g + 1), Some(group));
}

/// A start on a straight path constrains the diameter to its normal. Off, or away from the
/// path, the same drag remains unconstrained.
#[test]
fn tangent_to_start_path_constrains_only_a_path_start() {
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 100 L250 100").unwrap());
    d.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    assert_eq!(t.options()["tangentToStartPath"], json!(false));
    assert_eq!(drag(&mut t, &cx, (100.0, 100.0), &[(130.0, 180.0)], Mods::default()), circle(&[(100.0, 100.0), (130.0, 180.0)]));
    t.set_option("tangentToStartPath", &json!(true));
    let acts = drag(&mut t, &cx, (100.0, 100.0), &[(130.0, 180.0)], Mods::default());
    let [Action::Exec(command, params)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(command, "shape.circleThroughPoints");
    for (point, expected) in params["points"].as_array().unwrap().iter().zip([Point::new(100.0, 100.0), Point::new(100.0, 180.0)]) {
        let actual = Point::new(point[0].as_f64().unwrap(), point[1].as_f64().unwrap());
        assert!(actual.distance(expected) < 1e-9, "{actual:?} != {expected:?}");
    }
    assert_eq!(params["points"].as_array().unwrap().len(), 2);
    assert_eq!(drag(&mut t, &cx, (100.0, 300.0), &[(130.0, 380.0)], Mods::default()), circle(&[(100.0, 300.0), (130.0, 380.0)]));
    t.set_option("fromCenter", &json!(true));
    let centered = drag(&mut t, &cx, (100.0, 100.0), &[(130.0, 180.0)], Mods::default());
    assert_eq!(centered, vec![Action::Exec("shape.circleThroughPoints".into(), json!({"center": [100.0, 100.0], "points": [[130.0, 180.0]]}))]);
}

/// The points of the circle that a drag from `from` to `to` draws with Tangent to Start Path on.
fn tangent_drag(cx: &ToolContext, from: (f64, f64), to: (f64, f64)) -> Vec<Point> {
    let mut t = CircleTool::default();
    t.set_option("tangentToStartPath", &json!(true));
    let acts = drag(&mut t, cx, from, &[to], Mods::default());
    let [Action::Exec(command, params)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(command, "shape.circleThroughPoints");
    params["points"].as_array().unwrap().iter().map(|p| Point::new(p[0].as_f64().unwrap(), p[1].as_f64().unwrap())).collect()
}

/// Asserts that `points` are `want`, within rounding.
#[track_caller]
fn assert_points(points: &[Point], want: &[(f64, f64)], why: &str) {
    assert!(
        points.len() == want.len() && points.iter().zip(want).all(|(p, w)| p.distance(Point::from(*w)) < 1e-6),
        "{why}: {points:?}, not {want:?}"
    );
}

/// The part of a path that a clipping mask hides starts no tangent circle, except in Outline view,
/// which shows it; the part that shows does.
#[test]
fn tangent_to_start_path_passes_over_what_a_mask_hides() {
    // The mask, (400, 400)–(500, 500), hides the line from x = 500 on.
    let (mut d, _, _, art) = doc_with_masked_square();
    *d.node_mut(art).unwrap().path_data_mut().unwrap() = craft_geom::shapes::line(Point::new(420.0, 450.0), Point::new(560.0, 450.0));
    let (s, p) = (Selection::default(), paint());
    let masked = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let outline = ToolContext { outline: true, ..masked };
    let (hidden, to) = ((530.0, 450.0), (545.0, 480.0));
    assert_points(&tangent_drag(&masked, hidden, to), &[hidden, to], "hidden");
    assert_points(&tangent_drag(&outline, hidden, to), &[hidden, (530.0, 480.0)], "outline");
    assert_points(&tangent_drag(&masked, (450.0, 450.0), (465.0, 480.0)), &[(450.0, 450.0), (450.0, 480.0)], "shown");
}

/// A path that a blend turns starts a tangent circle where the blend draws it.
#[test]
fn tangent_to_start_path_starts_where_a_blend_draws_the_path() {
    use vectorcraft_doc::{Appearance, Document, Node};
    // The line (70, 100)–(130, 100) is drawn from (100, 70) to (100, 130).
    let mut d = Document::new(500.0, 500.0);
    let key = d.alloc_id();
    let line = craft_geom::shapes::line(Point::new(70.0, 100.0), Point::new(130.0, 100.0));
    add_turned_blend_key(&mut d, Node::path(key, line, Appearance::default_art()));
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    assert_points(&tangent_drag(&cx, (100.0, 115.0), (140.0, 125.0)), &[(100.0, 115.0), (140.0, 115.0)], "where it is drawn");
    let (stored, to) = ((115.0, 100.0), (125.0, 140.0));
    assert_points(&tangent_drag(&cx, stored, to), &[stored, to], "where it is stored");
}

/// A Shaper Group's original shape starts a tangent circle only while it is selected.
#[test]
fn tangent_to_start_path_takes_a_selected_shaper_source() {
    // Only the second original square has a side at x = 150.
    let (d, _, sources, _) = doc_with_shaper_group();
    let (none, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(d.node(sources).and_then(|n| n.children()).unwrap()[1].id);
    let plain = ToolContext { smart_guides: false, ..cx(&d, &none, &p) };
    let selected = ToolContext { selection: &picked, ..plain };
    let (from, to) = ((150.0, 340.0), (175.0, 360.0));
    assert_points(&tangent_drag(&plain, from, to), &[from, to], "not selected");
    assert_points(&tangent_drag(&selected, from, to), &[from, (175.0, 340.0)], "selected");
}

/// A path with no direction under the pointer leaves the press to the path below it.
#[test]
fn tangent_to_start_path_passes_over_a_path_without_a_direction() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let at = Point::new(100.0, 150.0);
    let dot = PathData::single(SubPath::polyline(&[at, at], false));
    for path in [craft_geom::shapes::line(Point::new(100.0, 50.0), Point::new(100.0, 250.0)), dot] {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::default_art())).unwrap();
    }
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    assert_points(&tangent_drag(&cx, (100.0, 150.0), (140.0, 160.0)), &[(100.0, 150.0), (140.0, 150.0)], "along the line's normal");
}

/// A curved path uses its local tangent, and a click followed by a second click uses the same
/// constrained diameter as a drag.
#[test]
fn tangent_to_start_path_uses_the_curve_at_the_pressed_point() {
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M100 200 C100 100 300 100 300 200").unwrap());
    d.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.set_option("tangentToStartPath", &json!(true));
    click(&mut t, &cx, (200.0, 125.0));
    let acts = click(&mut t, &cx, (230.0, 185.0));
    let [Action::Exec(_, v)] = acts.as_slice() else { panic!("{acts:?}") };
    let points = v["points"].as_array().unwrap();
    for (p, want) in points.iter().zip([[200.0, 125.0], [200.0, 185.0]]) {
        assert!((p[0].as_f64().unwrap() - want[0]).abs() < 1e-6 && (p[1].as_f64().unwrap() - want[1]).abs() < 1e-6, "{v}");
    }
}
