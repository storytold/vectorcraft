//! The value box, the position readout and Round Sizes.

use super::*;
use vectorcraft_doc::Unit;

fn step(t: &mut CircleTool, cx: &ToolContext, p: (f64, f64)) {
    t.pointer(cx, &ev(PointerKind::Move, p, Mods::default()));
}

/// Presses the keys of `keys` in order: a name of a key, else text.
fn keys(t: &mut CircleTool, cx: &ToolContext, keys: &[&str]) -> Vec<Action> {
    let mut acts = vec![];
    for key in keys {
        let key = match *key {
            "Tab" => ToolKey::Tab,
            "Enter" => ToolKey::Enter,
            "Escape" => ToolKey::Escape,
            "Backspace" => ToolKey::Backspace,
            text => {
                acts.extend(t.text_input(cx, text));
                continue;
            }
        };
        assert!(t.claims_key(cx, key), "{key:?}");
        acts.extend(t.key(cx, key, Mods::default()));
    }
    acts
}

/// The points of the circle `acts` draws in one command: the first point or the center, then the other one.
fn ends(acts: &[Action]) -> (Point, Point) {
    let [Action::Exec(command, p)] = acts else { panic!("one circle is drawn: {acts:?}") };
    assert_eq!(command, "shape.circleThroughPoints");
    assert_eq!(p["points"].as_array().unwrap().len(), if p.get("center").is_some() { 1 } else { 2 });
    let at = |v: &Value| Point::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
    match p.get("center") {
        Some(c) => (at(c), at(&p["points"][0])),
        None => (at(&p["points"][0]), at(&p["points"][1])),
    }
}

fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-9
}

/// A typed diameter, in the document's unit or its own, holds the circle at that size: the pointer only turns it, and
/// Enter or a click draws it toward the pointer. It wins over Alt's rounding and over a snapped point's distance.
#[test]
fn a_typed_diameter_holds_while_the_pointer_turns_the_circle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, ..cx(&d, &s, &p) };
    let a = Point::new(300.0, 300.0);
    let mm30 = Unit::Millimeters.to_pt(30.0);
    for typed in [&["30"][..], &["3", "0 ", "mm"], &["3cm"], &["31", "Backspace", "0"], &["10+20"]] {
        let mut t = CircleTool::default();
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (400.0, 300.0));
        assert_eq!(keys(&mut t, &cx, typed), vec![]);
        step(&mut t, &cx, (300.0, 450.0));
        let o = t.overlays(&cx);
        assert!((preview(&o).unwrap().height() - mm30).abs() < 1e-9, "{typed:?}: {o:?}");
        let (from, to) = ends(&keys(&mut t, &cx, &["Enter"]));
        assert!(from == a && close(to, Point::new(300.0, 300.0 + mm30)), "{typed:?}: {to:?}");
        assert!(!t.value_box_open() && !t.busy());
    }
    // The click, with Alt held and on the anchor of the rectangle at (200, 200).
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    keys(&mut t, &cx, &["30"]);
    let alt = Mods { alt: true, ..Mods::default() };
    t.pointer(&cx, &ev(PointerKind::Down, (201.0, 201.0), alt));
    let (_, to) = ends(&t.pointer(&cx, &ev(PointerKind::Up, (201.0, 201.0), alt)));
    let toward = a + (Point::new(200.0, 200.0) - a).normalize() * mm30;
    assert!(close(to, toward), "{to:?}, toward the anchor: {toward:?}");
}

/// A typed angle holds the direction while the pointer's distance gives the size; with the size typed too, the circle
/// is the same wherever the pointer is.
#[test]
fn a_typed_angle_holds_the_direction() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    keys(&mut t, &cx, &["Tab", "90"]);
    step(&mut t, &cx, (340.0, 330.0));
    assert!(close(t.points()[1], Point::new(300.0, 250.0)), "50 pt up: {:?}", t.points());
    keys(&mut t, &cx, &["Tab", "20"]);
    for p in [(10.0, 20.0), (300.0, 300.0)] {
        step(&mut t, &cx, p);
        assert!(close(t.points()[1], Point::new(300.0, 280.0)), "{:?}", t.points());
    }
    // The pointer leaves the canvas: Enter still draws what shows.
    t.hover_ended(&cx);
    assert!(preview(&t.overlays(&cx)).is_some());
    assert_eq!(ends(&keys(&mut t, &cx, &["Enter"])), (Point::new(300.0, 300.0), Point::new(300.0, 280.0)));
}

/// An angle alone is invalid when the pointer's distance puts the circle past the canvas, and valid when it fits.
#[test]
fn an_angle_alone_is_invalid_when_the_circle_cannot_be_drawn() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    keys(&mut t, &cx, &["Tab", "90"]);
    for (at, invalid) in [((MAX_COORD, MAX_COORD), true), ((340.0, 330.0), false)] {
        step(&mut t, &cx, at);
        let o = t.overlays(&cx);
        let cells = cells(&o).unwrap();
        assert!(!cells[SIZE].typed && cells[ANGLE].typed);
        assert_eq!(cells[ANGLE].invalid, invalid);
        assert_eq!(preview(&o).is_none(), invalid);
        if invalid {
            assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
        }
    }
    assert!(!keys(&mut t, &cx, &["Enter"]).is_empty());
}

/// With both values typed before the pointer moves, Enter draws the circle; with the size alone, it goes to the right.
#[test]
fn both_values_need_no_pointer() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    for (typed, to) in [(&["40", "Tab", "180", "Enter"][..], (260.0, 300.0)), (&["40", "Enter"], (340.0, 300.0))] {
        let mut t = CircleTool::default();
        click(&mut t, &cx, (300.0, 300.0));
        assert_eq!(ends(&keys(&mut t, &cx, typed)).1, Point::new(to.0, to.1));
    }
}

/// Typing during a press on the first point shows and draws the typed diameter to the right.
#[test]
fn typing_during_a_press_on_the_first_point_draws_on_release() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    let first = Point::new(300.0, 300.0);
    click(&mut t, &cx, (first.x, first.y));
    t.pointer(&cx, &ev(PointerKind::Down, (first.x, first.y), Mods::default()));
    assert!(keys(&mut t, &cx, &["4", "0"]).is_empty());
    let points = t.points();
    assert_eq!(points.len(), 2);
    let second = first + direction(0.0) * Unit::Millimeters.to_pt(40.0);
    assert!(close(points[1], second));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, (first.x, first.y), Mods::default()));
    let (from, to) = ends(&acts);
    assert_eq!(from, first);
    assert!(close(to, second));
    assert!(!t.busy());
}

/// Typing during a drag keeps the press's direction for a release back at the press.
#[test]
fn a_typed_radius_released_back_at_the_press_uses_its_direction() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for drag_third in [false, true] {
        let mut t = from_center();
        t.set_option("dragThird", &json!(drag_third));
        click(&mut t, &cx, (300.0, 300.0));
        t.pointer(&cx, &ev(PointerKind::Down, (350.0, 300.0), Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 360.0), Mods::default()));
        keys(&mut t, &cx, &["40"]);
        let acts = t.pointer(&cx, &ev(PointerKind::Up, (350.0, 300.0), Mods::default()));
        let (center, on) = ends(&acts);
        assert!(close(center, Point::new(300.0, 300.0)));
        assert!(on.x > center.x && (on.y - center.y).abs() < 1e-9);
        assert!((center.distance(on) - 40.0).abs() < 1e-9);
    }
}

/// Clearing a held press's typed radius shows and draws the pointer's distance.
#[test]
fn changing_the_center_size_during_a_press_updates_preview_enter_and_release() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for enter in [true, false] {
        let mut t = from_center();
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (350.0, 300.0));
        keys(&mut t, &cx, &["40"]);
        t.pointer(&cx, &ev(PointerKind::Down, (350.0, 300.0), Mods::default()));
        let before = preview(&t.overlays(&cx)).unwrap();
        t.set_option("centerSize", &json!("diameter"));
        let overlays = t.overlays(&cx);
        let cells = cells(&overlays).unwrap();
        assert_eq!(cells.len(), 2);
        assert!(!cells[SIZE].typed);
        let shown = preview(&overlays).unwrap();
        assert!(shown.width() > before.width());
        assert!((shown.width() / 2.0 - 50.0).abs() < 1e-9);
        let to = overlays
            .iter()
            .find_map(|o| match o {
                Overlay::ValueBox { to, .. } => Some(*to),
                _ => None,
            })
            .unwrap();
        assert!((shown.center().distance(to) - 50.0).abs() < 1e-9);
        let acts = if enter { keys(&mut t, &cx, &["Enter"]) } else { t.pointer(&cx, &ev(PointerKind::Up, (350.0, 300.0), Mods::default())) };
        let (center, on) = ends(&acts);
        assert!(close(shown.center(), center) && close(to, on));
        assert!((center.distance(on) - 50.0).abs() < 1e-9);
    }
}

/// Once the pointer leaves the canvas with nothing typed no circle shows, and Enter draws none. A size typed then shows
/// the circle in the pointer's last direction.
#[test]
fn enter_draws_only_the_circle_shown() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    step(&mut t, &cx, (300.0, 400.0));
    t.hover_ended(&cx);
    assert_eq!((preview(&t.overlays(&cx)), keys(&mut t, &cx, &["Enter"])), (None, vec![]));
    keys(&mut t, &cx, &["40"]);
    assert!(preview(&t.overlays(&cx)).is_some());
    assert_eq!(ends(&keys(&mut t, &cx, &["Enter"])).1, Point::new(300.0, 340.0));
}

/// Enter keeps the preview's pressed point when a move is too small to count as a drag.
#[test]
fn enter_after_a_small_move_draws_the_preview() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for centered in [false, true] {
        let mut t = if centered { from_center() } else { CircleTool::default() };
        assert!(click(&mut t, &cx, (100.0, 100.0)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Down, (150.0, 100.0), Mods::default())).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, (150.0, 101.0), Mods::default())).is_empty());
        let shown = preview(&t.overlays(&cx)).unwrap();
        let (from, to) = ends(&keys(&mut t, &cx, &["Enter"]));
        let (center, radius) = drawn_circle(&[from, to], centered, true).unwrap();
        assert!(close(shown.center(), center) && (shown.width() - 2.0 * radius).abs() < 1e-9, "{centered}");
    }
}

/// Enter during a held press near the first point draws nothing and keeps the first point.
#[test]
fn enter_during_a_press_on_the_first_point_draws_nothing() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    let first = Point::new(100.0, 100.0);
    assert!(click(&mut t, &cx, (first.x, first.y)).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Down, (102.0, 100.0), Mods::default())).is_empty());
    assert_eq!(t.points(), vec![first]);
    assert!(preview(&t.overlays(&cx)).is_none());
    assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
    assert!(preview(&t.overlays(&cx)).is_none());
    assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, (102.0, 100.0), Mods::default())).is_empty());
    assert!(preview(&t.overlays(&cx)).is_none());
    assert!(t.second.is_none());
    assert_eq!(t.first, Some(first));
    assert!(t.busy() && t.value_box_open());
}

/// A drag released back on the first point restores both the preview and the point Enter uses.
#[test]
fn enter_after_a_drag_back_to_the_first_point_draws_nothing() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    let first = (300.0, 300.0);
    assert!(click(&mut t, &cx, first).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Down, first, Mods::default())).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Drag, (380.0, 360.0), Mods::default())).is_empty());
    assert!(preview(&t.overlays(&cx)).is_some());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, first, Mods::default())).is_empty());
    assert!(preview(&t.overlays(&cx)).is_none());
    assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
}

/// Escape empties the box and the circle follows the pointer again; the next Escape drops the first point. During a
/// press one Escape drops both, and the release after it draws nothing.
#[test]
fn escape_empties_the_box_before_it_drops_the_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    step(&mut t, &cx, (380.0, 360.0));
    keys(&mut t, &cx, &["7", "Tab", "15", "Escape"]);
    assert!(t.busy() && !t.values.is_typed());
    let o = t.overlays(&cx);
    assert_eq!(size_shown(&o).as_deref(), Some("Diameter: 100.00 pt"));
    assert!(cells(&o).unwrap()[0].active, "the next number typed is the size");
    keys(&mut t, &cx, &["Escape"]);
    assert!(!t.busy() && cells(&t.overlays(&cx)).is_none());
    click(&mut t, &cx, (300.0, 300.0));
    keys(&mut t, &cx, &["7"]);
    t.pointer(&cx, &ev(PointerKind::Down, (380.0, 360.0), Mods::default()));
    keys(&mut t, &cx, &["Escape"]);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, (380.0, 360.0), Mods::default())), vec![]);
    assert!(!t.busy());
}

/// Text that gives no circle shows none, marks its value and draws nothing: Enter and a click keep the first point and
/// the text, which can be corrected.
#[test]
fn text_that_gives_no_circle_draws_nothing_and_stays() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = cx(&d, &s, &p);
    for (typed, cell) in [(&["5+"][..], 0), (&["0"], 0), (&["-5"], 0), (&["9999999"], 0), (&["5", "Tab", "1+"], 1)] {
        let mut t = CircleTool::default();
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (350.0, 300.0));
        keys(&mut t, &cx, typed);
        let o = t.overlays(&cx);
        let invalid: Vec<bool> = cells(&o).unwrap().iter().map(|c| c.invalid).collect();
        assert_eq!((preview(&o), invalid), (None, vec![cell == 0, cell == 1]), "{typed:?}");
        assert_eq!(keys(&mut t, &cx, &["Enter"]), vec![]);
        assert_eq!(click(&mut t, &cx, (350.0, 300.0)), vec![]);
        assert!(t.value_box_open() && t.values.is_typed(), "{typed:?}");
    }
}

/// From a center the box is the radius, or the diameter with `centerSize`; changing it empties a typed size.
#[test]
fn from_a_center_the_box_is_the_radius_or_the_diameter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = from_center();
    for (size, radius, shown) in [("radius", 40.0, "Radius: 50.00 pt"), ("diameter", 20.0, "Diameter: 100.00 pt")] {
        t.set_option("centerSize", &json!(size));
        assert_eq!(t.options()["centerSize"], json!(size));
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (350.0, 300.0));
        assert_eq!(size_shown(&t.overlays(&cx)).as_deref(), Some(shown));
        let (center, on) = ends(&keys(&mut t, &cx, &["40", "Enter"]));
        assert!(center == Point::new(300.0, 300.0) && close(on, Point::new(300.0 + radius, 300.0)), "{size}: {on:?}");
    }
    click(&mut t, &cx, (300.0, 300.0));
    step(&mut t, &cx, (350.0, 300.0));
    keys(&mut t, &cx, &["40"]);
    t.set_option("centerSize", &json!("radius"));
    assert!(!t.values.is_typed() && t.busy());
    // With the size emptied, the pointer gives the circle again, also before it moves.
    let (center, on) = ends(&keys(&mut t, &cx, &["Enter"]));
    assert!(center == Point::new(300.0, 300.0) && close(on, Point::new(350.0, 300.0)), "{on:?}");
}

/// Changing the center size keeps a typed angle and the active cell, clearing only a typed size.
#[test]
fn changing_the_center_size_keeps_the_angle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for size_typed in [false, true] {
        let mut t = from_center();
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (340.0, 330.0));
        if size_typed {
            keys(&mut t, &cx, &["20"]);
        }
        keys(&mut t, &cx, &["Tab", "90"]);
        t.set_option("centerSize", &json!("diameter"));
        let o = t.overlays(&cx);
        let cells = cells(&o).unwrap();
        assert_eq!(cells.len(), 2);
        assert!(!cells[SIZE].typed && cells[ANGLE].typed && cells[ANGLE].active);
        assert_eq!(cells[ANGLE].text, "90");
        step(&mut t, &cx, (340.0, 330.0));
        let (center, on) = ends(&keys(&mut t, &cx, &["Enter"]));
        assert!(close(center, Point::new(300.0, 300.0)) && close(on, Point::new(300.0, 250.0)), "{size_typed}: {on:?}");
    }
}

/// With a value typed, a press dragged on moves the second point, and with `dragThird` off a click draws the circle at
/// once: there is no third point. Once a drag goes to a third point, the box is closed and takes no text.
#[test]
fn a_typed_value_leaves_no_third_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for drag_third in [true, false] {
        let mut t = CircleTool::default();
        t.set_option("dragThird", &json!(drag_third));
        click(&mut t, &cx, (300.0, 300.0));
        keys(&mut t, &cx, &["40"]);
        let acts = drag(&mut t, &cx, (400.0, 300.0), &[(300.0, 400.0)], Mods::default());
        assert!(close(ends(&acts).1, Point::new(300.0, 340.0)), "{drag_third}: {acts:?}");
        click(&mut t, &cx, (300.0, 300.0));
        keys(&mut t, &cx, &["40"]);
        assert!(close(ends(&click(&mut t, &cx, (200.0, 300.0))).1, Point::new(260.0, 300.0)), "{drag_third}");
    }
    let mut t = CircleTool::default();
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (380.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 360.0), Mods::default()));
    assert!(!t.value_box_open() && !t.value_box_takes("4") && !t.claims_key(&cx, ToolKey::Tab));
    t.text_input(&cx, "4");
    assert!(!t.values.is_typed());
    assert_eq!(size_shown(&t.overlays(&cx)).as_deref(), Some("D: 100.00 pt"), "the label by the pointer");
}

/// Select All and Cut's emptying act on the open box only: with the box closed they change nothing. Select All makes the
/// next digit replace the typed diameter; emptying it lets the pointer size the circle again.
#[test]
fn select_all_and_clear_edit_only_the_open_box() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    assert!(!t.value_box_edit(&cx, ValueEdit::SelectAll) && !t.value_box_edit(&cx, ValueEdit::Clear), "no box");
    click(&mut t, &cx, (300.0, 300.0));
    step(&mut t, &cx, (400.0, 300.0));
    keys(&mut t, &cx, &["40"]);
    assert!(t.value_box_edit(&cx, ValueEdit::SelectAll));
    keys(&mut t, &cx, &["6"]);
    assert!((preview(&t.overlays(&cx)).unwrap().width() - 6.0).abs() < 1e-9);
    assert!(t.value_box_edit(&cx, ValueEdit::Clear));
    assert!(!t.values.is_typed() && t.value_box_open());
    assert!((preview(&t.overlays(&cx)).unwrap().width() - 100.0).abs() < 1e-9, "the pointer sizes it again");
    assert!(!t.value_box_edit(&cx, ValueEdit::Clear), "nothing left to empty");
}

/// Emptying a typed diameter during a held second drag keeps the dragged point with dragThird off.
#[test]
fn emptying_a_value_during_a_second_drag_keeps_the_dragged_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let first = Point::new(300.0, 300.0);
    let to = Point::new(350.0, 400.0);
    for enter in [true, false] {
        let mut t = CircleTool::default();
        t.set_option("dragThird", &json!(false));
        assert!(click(&mut t, &cx, (first.x, first.y)).is_empty());
        keys(&mut t, &cx, &["40"]);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, (400.0, 300.0), Mods::default())).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, (to.x, to.y), Mods::default())).is_empty());
        keys(&mut t, &cx, &["Backspace", "Backspace"]);
        assert!(!t.values.is_typed() && t.value_box_open());
        assert_eq!(t.points(), vec![first, to]);
        let shown = preview(&t.overlays(&cx)).unwrap();
        let (center, radius) = circle_of(&[first, to]).unwrap();
        assert!(close(shown.center(), center) && (shown.width() - 2.0 * radius).abs() < 1e-9);
        let acts = if enter {
            keys(&mut t, &cx, &["Enter"])
        } else {
            assert!(t.pointer(&cx, &ev(PointerKind::Up, (to.x, to.y), Mods::default())).is_empty());
            assert_eq!(t.second.map(|(at, _)| at), Some(to));
            click(&mut t, &cx, (to.x, to.y))
        };
        assert_eq!(acts, circle(&[(first.x, first.y), (to.x, to.y)]));
    }
}

/// Emptying a size during a press on the first point restores the dragged-out diameter.
#[test]
fn emptying_a_value_during_a_press_on_the_first_point_restores_the_diameter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let first = Point::new(300.0, 300.0);
    let to = Point::new(380.0, 360.0);
    for drag_third in [true, false] {
        for enter in [true, false] {
            let mut t = CircleTool::default();
            t.set_option("dragThird", &json!(drag_third));
            assert!(click(&mut t, &cx, (first.x, first.y)).is_empty());
            assert!(t.pointer(&cx, &ev(PointerKind::Down, (first.x, first.y), Mods::default())).is_empty());
            keys(&mut t, &cx, &["40"]);
            assert!(preview(&t.overlays(&cx)).is_some());
            keys(&mut t, &cx, &["Backspace", "Backspace"]);
            assert!(!t.values.is_typed() && t.value_box_open());
            assert_eq!(t.first, Some(first));
            assert_eq!(t.points(), vec![first]);
            assert!(preview(&t.overlays(&cx)).is_none());
            assert!(t.pointer(&cx, &ev(PointerKind::Drag, (to.x, to.y), Mods::default())).is_empty());
            assert_eq!(t.first, Some(first));
            assert_eq!(t.points(), vec![first, to]);
            assert!(t.value_box_open());
            let shown = preview(&t.overlays(&cx)).unwrap();
            let (center, radius) = circle_of(&[first, to]).unwrap();
            assert!(close(shown.center(), center) && (shown.width() - 2.0 * radius).abs() < 1e-9);
            let acts = if enter { keys(&mut t, &cx, &["Enter"]) } else { t.pointer(&cx, &ev(PointerKind::Up, (to.x, to.y), Mods::default())) };
            assert_eq!(acts, circle(&[(first.x, first.y), (to.x, to.y)]));
        }
    }
}

/// A value typed while the first drag is held is the circle its release draws.
#[test]
fn a_value_typed_during_the_drag_holds_at_the_release() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    t.pointer(&cx, &ev(PointerKind::Drag, (330.0, 300.0), Mods::default()));
    keys(&mut t, &cx, &["40"]);
    let acts = t.pointer(&cx, &ev(PointerKind::Up, (300.0, 360.0), Mods::default()));
    assert!(close(ends(&acts).1, Point::new(300.0, 340.0)), "{acts:?}");
}

/// Before the first point the pointer shows its position from the rulers' zero point in the document's unit, with
/// Measurement Labels on; after it, the box takes its place.
#[test]
fn the_pointer_shows_its_position_until_the_first_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, ruler_origin: Point::new(100.0, 100.0), smart_guides: false, ..cx(&d, &s, &p) };
    let mut t = CircleTool::default();
    let mm = |v: f64| 100.0 + Unit::Millimeters.to_pt(v);
    step(&mut t, &cx, (mm(4.0), mm(-3.2)));
    assert_eq!(size_shown(&t.overlays(&cx)).as_deref(), Some("4.00 mm, -3.20 mm"));
    assert_eq!(size_shown(&t.overlays(&ToolContext { measurement_labels: false, ..cx })), None);
    click(&mut t, &cx, (300.0, 300.0));
    assert_eq!(size_shown(&t.overlays(&cx)).as_deref(), Some("Diameter: 0.00 mm"));
}

/// With Round Sizes on, the diameter lies on the ruler's ticks without Alt, in the document's unit and from a center
/// too, but a point that snaps to an anchor stays on it.
#[test]
fn round_sizes_steps_the_diameter_except_at_a_snapped_point() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, ..cx(&d, &s, &p) };
    for centered in [false, true] {
        let mut t = if centered { from_center() } else { CircleTool::default() };
        let mut to = |on: bool, p: (f64, f64)| {
            t.set_option("roundSizes", &json!(on));
            click(&mut t, &cx, (300.0, 350.0));
            step(&mut t, &cx, p);
            let p = t.points()[1];
            t.clear();
            p
        };
        let from = Point::new(300.0, 350.0);
        // The second way runs along the horizontal construction guide, which sets only the direction.
        for way in [(391.0, 377.0), (391.0, 350.0)] {
            let free = to(false, way);
            assert_eq!(free, Point::new(way.0, way.1));
            let stepped = to(true, way);
            let diameter = from.distance(stepped) * if centered { 2.0 } else { 1.0 };
            assert!((diameter - Unit::Millimeters.snap_to_ruler_tick(diameter, 1.0)).abs() < 1e-9 && stepped != free, "{diameter}");
            assert!((stepped - from).cross(free - from).abs() < 1e-6, "in the pointer's direction");
        }
        assert_eq!(to(true, (201.0, 101.0)), Point::new(200.0, 100.0), "the rectangle's corner wins over the step");
        // Set after the pointer moved, it counts for the circle Enter draws.
        t.set_option("roundSizes", &json!(false));
        click(&mut t, &cx, (300.0, 350.0));
        step(&mut t, &cx, (391.0, 377.0));
        t.set_option("roundSizes", &json!(true));
        let (from, on) = ends(&keys(&mut t, &cx, &["Enter"]));
        let diameter = from.distance(on) * if centered { 2.0 } else { 1.0 };
        assert!((diameter - Unit::Millimeters.snap_to_ruler_tick(diameter, 1.0)).abs() < 1e-9, "{diameter}");
    }
}

/// Changing Round Sizes during a held press updates the preview and both ways of drawing it.
#[test]
fn changing_round_sizes_during_a_press_updates_preview_enter_and_release() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for rounded in [true, false] {
        for enter in [true, false] {
            let mut t = from_center();
            t.set_option("roundSizes", &json!(!rounded));
            click(&mut t, &cx, (300.0, 350.0));
            t.pointer(&cx, &ev(PointerKind::Down, (391.0, 377.0), Mods::default()));
            let before = preview(&t.overlays(&cx)).unwrap();
            t.set_option("roundSizes", &json!(rounded));
            let shown = preview(&t.overlays(&cx)).unwrap();
            assert!((shown.width() - before.width()).abs() > 1e-6);
            let acts = if enter { keys(&mut t, &cx, &["Enter"]) } else { t.pointer(&cx, &ev(PointerKind::Up, (391.0, 377.0), Mods::default())) };
            let (center, on) = ends(&acts);
            let radius = center.distance(on);
            let distance = Point::new(300.0, 350.0).distance(Point::new(391.0, 377.0));
            let expected = if rounded { cx.unit.snap_to_ruler_tick(2.0 * distance, cx.zoom) / 2.0 } else { distance };
            assert!((radius - expected).abs() < 1e-9);
            assert!(close(shown.center(), center) && (shown.width() - 2.0 * radius).abs() < 1e-9);
        }
    }
}

/// Round Sizes rounds outside the grid's reach and keeps a point on a gridline, even on just one axis.
#[test]
fn round_sizes_rounds_only_when_the_grid_does_not_catch_the_point() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, snap_to_grid: true, force_snap_to_grid: false, ..cx(&d, &s, &p) };
    let first = Point::new(300.0, 300.0);
    for (pointer, snapped) in [
        (Point::new(391.0, 377.0), None),
        (Point::new(400.0, 377.0), Some(Point::new(400.0, 377.0))),
        (Point::new(401.0, 377.0), Some(Point::new(400.0, 377.0))),
    ] {
        let mut t = CircleTool::default();
        t.set_option("roundSizes", &json!(true));
        click(&mut t, &cx, (first.x, first.y));
        step(&mut t, &cx, (pointer.x, pointer.y));
        let points = t.points();
        assert_eq!(points.len(), 2);
        if let Some(snapped) = snapped {
            let distance = first.distance(snapped);
            assert!((distance - cx.unit.snap_to_ruler_tick(distance, cx.zoom)).abs() > 1e-6);
            assert_eq!(points[1], snapped);
        } else {
            let distance = first.distance(points[1]);
            assert!((distance - cx.unit.snap_to_ruler_tick(distance, cx.zoom)).abs() < 1e-9);
            assert!(!close(points[1], pointer));
            assert!((points[1] - first).cross(pointer - first).abs() < 1e-6);
        }
        assert_eq!(ends(&keys(&mut t, &cx, &["Enter"])), (first, points[1]));
    }
}

/// An exact Snap to Point anchor hit keeps its distance with Round Sizes on and Smart Guides off.
#[test]
fn round_sizes_keeps_an_exact_anchor_hit_without_smart_guides() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Millimeters, smart_guides: false, snap_to_point: true, ..cx(&d, &s, &p) };
    let first = Point::new(300.0, 350.0);
    let anchor = Point::new(200.0, 100.0);
    let diameter = first.distance(anchor);
    assert!((diameter - cx.unit.snap_to_ruler_tick(diameter, cx.zoom)).abs() > 1e-6);
    for dragged in [false, true] {
        let mut t = CircleTool::default();
        t.set_option("roundSizes", &json!(true));
        if dragged {
            t.pointer(&cx, &ev(PointerKind::Down, (first.x, first.y), Mods::default()));
            t.pointer(&cx, &ev(PointerKind::Drag, (anchor.x, anchor.y), Mods::default()));
        } else {
            click(&mut t, &cx, (first.x, first.y));
            step(&mut t, &cx, (anchor.x, anchor.y));
        }
        assert_eq!(t.points(), vec![first, anchor]);
        if !dragged {
            t.pointer(&cx, &ev(PointerKind::Down, (anchor.x, anchor.y), Mods::default()));
            assert_eq!(t.points(), vec![first, anchor]);
        }
        let acts = t.pointer(&cx, &ev(PointerKind::Up, (anchor.x, anchor.y), Mods::default()));
        assert_eq!(ends(&acts), (first, anchor));
    }
}

/// Changing Round Sizes without a pointer move updates both the preview and the box to the circle Enter draws.
#[test]
fn changing_round_sizes_updates_the_circle_shown_before_enter() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for centered in [false, true] {
        for rounded in [true, false] {
            let mut t = if centered { from_center() } else { CircleTool::default() };
            t.set_option("roundSizes", &json!(!rounded));
            click(&mut t, &cx, (300.0, 350.0));
            step(&mut t, &cx, (391.0, 377.0));
            let before = preview(&t.overlays(&cx)).unwrap();
            t.set_option("roundSizes", &json!(rounded));
            let overlays = t.overlays(&cx);
            let shown = preview(&overlays).unwrap();
            assert!((shown.width() - before.width()).abs() > 1e-6);
            let (from, on) = ends(&keys(&mut t, &cx, &["Enter"]));
            let (center, radius) = drawn_circle(&[from, on], centered, true).unwrap();
            assert!(close(shown.center(), center) && (shown.width() - 2.0 * radius).abs() < 1e-9);
            let to = overlays
                .iter()
                .find_map(|o| match o {
                    Overlay::ValueBox { to, .. } => Some(*to),
                    _ => None,
                })
                .unwrap();
            assert!(close(to, on));
        }
    }
}

/// Clearing an undragged first press uses the live pointer rather than the typed endpoint.
#[test]
fn changing_center_size_during_the_first_press_discards_the_typed_endpoint() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for angle in [None, Some("90"), Some("90+")] {
        for moved in [false, true] {
            let mut t = from_center();
            t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
            if moved {
                t.pointer(&cx, &ev(PointerKind::Drag, (301.0, 300.0), Mods::default()));
            }
            keys(&mut t, &cx, &["40"]);
            assert!(preview(&t.overlays(&cx)).is_some());
            if let Some(angle) = angle {
                keys(&mut t, &cx, &["Tab", angle]);
            }
            // Reapplying the same option keeps a typed size.
            t.set_option("centerSize", &json!("radius"));
            assert_eq!(t.values.typed(&cx, SIZE), Typed::Value(40.0));
            t.set_option("centerSize", &json!("diameter"));
            assert_eq!(t.values.typed(&cx, SIZE), Typed::Nothing);
            let overlays = t.overlays(&cx);
            if moved && angle != Some("90+") {
                let shown = preview(&overlays).unwrap();
                assert!((shown.width() - 2.0).abs() < 1e-9);
                let (center, on) = ends(&keys(&mut t, &cx, &["Enter"]));
                assert!((center.distance(on) - 1.0).abs() < 1e-9);
            } else {
                assert!(preview(&overlays).is_none());
                assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
                assert!(t.busy());
                // A later valid size can still complete the circle.
                keys(&mut t, &cx, &["Tab"]);
                if angle.is_none() {
                    keys(&mut t, &cx, &["Tab"]);
                }
                keys(&mut t, &cx, &["20"]);
                if angle == Some("90+") {
                    keys(&mut t, &cx, &["Tab", "90"]);
                }
                assert!(!keys(&mut t, &cx, &["Enter"]).is_empty());
            }
        }
    }
    // A second press on the center also has no endpoint once the size is cleared.
    let mut t = from_center();
    click(&mut t, &cx, (300.0, 300.0));
    t.pointer(&cx, &ev(PointerKind::Down, (300.0, 300.0), Mods::default()));
    keys(&mut t, &cx, &["40"]);
    t.set_option("centerSize", &json!("diameter"));
    let overlays = t.overlays(&cx);
    assert!(preview(&overlays).is_none());
    assert!(overlays.iter().any(|o| matches!(o, Overlay::ValueBox { from, to, .. } if from == to)));
    assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
}

/// A typed angle preserves a snap only while it still reaches the snapped endpoint; Alt rounds explicitly.
#[test]
fn round_sizes_keeps_a_snap_when_the_typed_angle_keeps_its_endpoint() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Points, snap_to_pixel: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for centered in [false, true] {
        for (angle, pointer, alt, preserved) in [
            ("270", (300.0, 401.0), false, true),
            ("-90", (300.0, 401.0), false, true),
            ("315", (401.0, 401.0), false, true),
            ("270.000001", (300.0, 401.0), false, false),
            ("45", (300.0, 401.0), false, false),
            ("270", (300.0, 401.0), true, false),
        ] {
            let mut t = if centered { from_center() } else { CircleTool::default() };
            t.set_option("roundSizes", &json!(true));
            click(&mut t, &cx, (300.0, 300.0));
            t.pointer(&cx, &ev(PointerKind::Move, pointer, Mods { alt, ..Mods::default() }));
            keys(&mut t, &cx, &["Tab", angle]);
            let (from, on) = ends(&keys(&mut t, &cx, &["Enter"]));
            let diameter = from.distance(on) * if centered { 2.0 } else { 1.0 };
            if preserved {
                assert!(close(on, Point::new(pointer.0, pointer.1)), "{centered}, {angle}: {on:?}");
            } else {
                assert!((diameter - cx.unit.snap_to_ruler_tick(diameter, cx.zoom)).abs() < 1e-9);
                assert!(!close(on, Point::new(pointer.0, pointer.1)));
            }
        }
        let mut t = if centered { from_center() } else { CircleTool::default() };
        t.set_option("roundSizes", &json!(true));
        click(&mut t, &cx, (300.0, 300.0));
        step(&mut t, &cx, (300.0, 401.0));
        keys(&mut t, &cx, &["Tab", "270+"]);
        assert!(preview(&t.overlays(&cx)).is_none());
        assert!(keys(&mut t, &cx, &["Enter"]).is_empty());
    }
}

/// A construction line alone rounds, but sliding along it to artwork preserves the target.
#[test]
fn circle_construction_slide_keeps_the_target_distance() {
    let (mut d, id) = doc_with_rect();
    d.artboards.clear();
    d.node_mut(id).unwrap().transform(craft_geom::Affine::translate((2.0, 0.0)), vectorcraft_doc::Scaling::default());
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Points, snapping_tolerance: 4.0, ..cx(&d, &s, &p) };
    for (pointer, expected, alt) in [((197.0, 3.0), 202.0, false), ((177.0, 3.0), 175.0, false), ((197.0, 3.0), 200.0, true)] {
        let mut t = CircleTool::default();
        t.set_option("roundSizes", &json!(true));
        click(&mut t, &cx, (0.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Move, pointer, Mods { alt, ..Mods::default() }));
        assert!(close(t.points()[1], Point::new(expected, 0.0)), "{:?}", t.points());
    }
}

/// Clearing the last value refreshes the release guard even without a final Drag event.
#[test]
fn circle_cleared_drag_refreshes_the_saved_snap() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for x in [399.0, 300.0] {
        let mut t = CircleTool::default();
        t.set_option("dragThird", &json!(false));
        click(&mut t, &cx, (300.0, 300.0));
        t.pointer(&cx, &ev(PointerKind::Down, (400.0, 300.0), Mods::default()));
        t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 300.0), Mods::default()));
        keys(&mut t, &cx, &["40"]);
        t.pointer(&cx, &ev(PointerKind::Drag, (x, 300.0), Mods::default()));
        keys(&mut t, &cx, &["Backspace", "Backspace"]);
        assert!(t.pointer(&cx, &ev(PointerKind::Up, (x, 300.0), Mods::default())).is_empty());
        assert_eq!(t.second.map(|(at, _)| at), (x != 300.0).then_some(Point::new(x, 300.0)));
    }
}

/// Grid feedback follows the active third point, including a collinear preview that cannot draw.
#[test]
fn circle_grid_feedback_follows_the_active_third_point() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { snap_to_grid: true, force_snap_to_grid: false, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for drag_third in [true, false] {
        let mut t = CircleTool::default();
        t.set_option("dragThird", &json!(drag_third));
        click(&mut t, &cx, (300.0, 300.0));
        t.pointer(&cx, &ev(PointerKind::Down, (380.0, 300.0), Mods::default()));
        if !drag_third {
            t.pointer(&cx, &ev(PointerKind::Up, (380.0, 300.0), Mods::default()));
        }
        for (at, snapped) in [((301.0, 361.0), true), ((309.0, 369.0), false), ((421.0, 301.0), true)] {
            let kind = if drag_third { PointerKind::Drag } else { PointerKind::Move };
            t.pointer(&cx, &ev(kind, at, Mods::default()));
            let points = t.shown_points(&cx);
            assert_eq!(points.len(), 3);
            let overlays = t.overlays(&cx);
            let markers: Vec<_> = overlays
                .iter()
                .filter_map(|o| match o {
                    Overlay::GridSnapGuide { a, b, .. } => Some(a.midpoint(*b)),
                    _ => None,
                })
                .collect();
            assert_eq!(!markers.is_empty(), snapped, "{drag_third}, {at:?}: {markers:?}");
            assert!(markers.iter().all(|p| close(*p, points[2])), "{drag_third}, {at:?}: {markers:?}, {points:?}");
            let hidden = ToolContext { alignment_guides: false, ..cx };
            t.pointer(&hidden, &ev(kind, at, Mods::default()));
            assert!(!t.overlays(&hidden).iter().any(|o| matches!(o, Overlay::GridSnapGuide { .. })));
            if at == (421.0, 301.0) {
                assert!(preview(&overlays).is_none(), "collinear points cannot draw a circle");
            }
        }
    }
}

/// The preview and both commit paths read bare lengths in the current unit context.
#[test]
fn circle_unit_changes_refresh_preview_and_commit_together() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext {
        unit: Unit::Picas,
        bare_numbers_are_points: true,
        snap_to_grid: true,
        smart_guides: false,
        snap_to_point: false,
        ..cx(&d, &s, &p)
    };
    let changed = ToolContext { bare_numbers_are_points: false, ..cx };
    for (text, size) in [("40", 480.0), ("40pt", 40.0), ("40+", 0.0)] {
        for (held, release) in [(false, false), (true, false), (true, true)] {
            let mut t = CircleTool::default();
            click(&mut t, &cx, (300.0, 300.0));
            if held {
                t.pointer(&cx, &ev(PointerKind::Down, (400.0, 300.0), Mods::default()));
            } else {
                step(&mut t, &cx, (400.0, 300.0));
            }
            keys(&mut t, &cx, &[text]);
            let overlays = t.overlays(&changed);
            let shown = preview(&overlays);
            if size > 0.0 {
                let endpoint = Point::new(300.0 + size, 300.0);
                let markers: Vec<_> = overlays
                    .iter()
                    .filter_map(|o| match o {
                        Overlay::GridSnapGuide { a, b, .. } => Some(a.midpoint(*b)),
                        _ => None,
                    })
                    .collect();
                assert!(!markers.is_empty() && markers.iter().all(|p| close(*p, endpoint)), "{markers:?}");
            }
            if size > 0.0 {
                assert!((shown.unwrap().width() - size).abs() < 1e-9);
            } else {
                assert!(shown.is_none());
            }
            let acts =
                if release { t.pointer(&changed, &ev(PointerKind::Up, (400.0, 300.0), Mods::default())) } else { keys(&mut t, &changed, &["Enter"]) };
            if size > 0.0 {
                let (a, b) = ends(&acts);
                assert!((a.distance(b) - size).abs() < 1e-9);
            } else {
                assert!(acts.is_empty() && t.busy());
            }
        }
    }
}

/// A stationary second marker follows option changes, while a placed marker stays put.
#[test]
fn circle_second_marker_follows_the_resolved_endpoint() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Points, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for drag_third in [false, true] {
        for rounded in [false, true] {
            let mut t = CircleTool::default();
            t.set_option("dragThird", &json!(drag_third));
            click(&mut t, &cx, (300.0, 300.0));
            t.pointer(&cx, &ev(PointerKind::Down, (401.0, 300.0), Mods::default()));
            t.set_option("roundSizes", &json!(rounded));
            let endpoint = t.shown_points(&cx)[1];
            let overlays = t.overlays(&cx);
            assert!(overlays.iter().any(|o| matches!(o, Overlay::Anchor { p, .. } if close(*p, endpoint))));
            if drag_third {
                t.pointer(&cx, &ev(PointerKind::Drag, (300.0, 360.0), Mods::default()));
                let overlays = t.overlays(&cx);
                assert!(overlays.iter().any(|o| matches!(o, Overlay::Anchor { p, .. } if *p == Point::new(401.0,300.0))));
                assert_eq!(t.shown_points(&cx).len(), 3);
            } else {
                assert_eq!(ends(&keys(&mut t, &cx, &["Enter"])).1, endpoint);
            }
        }
    }
}

/// Typed angles keep grid marks only on grid axes reached by the resolved endpoint.
#[test]
fn circle_typed_angle_grid_markers_follow_the_final_endpoint() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { snap_to_grid: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    for angle in ["0", "90", "45", "0+"] {
        for alignment in [false, true] {
            let cx = ToolContext { alignment_guides: alignment, ..cx };
            let mut t = CircleTool::default();
            click(&mut t, &cx, (300.0, 300.0));
            step(&mut t, &cx, (400.0, 300.0));
            keys(&mut t, &cx, &["Tab", angle]);
            let overlays = t.overlays(&cx);
            let marks: Vec<_> = overlays
                .iter()
                .filter_map(|o| match o {
                    Overlay::GridSnapGuide { a, b, .. } => Some(a.midpoint(*b)),
                    _ => None,
                })
                .collect();
            assert_eq!(!marks.is_empty(), alignment && matches!(angle, "0" | "90"), "{angle}, {alignment}: {marks:?}");
            assert!(marks.iter().all(|p| close(*p, t.shown_points(&cx)[1])));
        }
    }
}

/// Shift must leave a real pixel or grid hit to suppress automatic size rounding; Alt still rounds.
#[test]
fn circle_shift_snap_hits_describe_the_constrained_endpoint() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let (s, p) = (Selection::default(), paint());
    for pixel in [false, true] {
        let cx = ToolContext {
            unit: Unit::Points,
            constrain_angle: 15.0,
            snap_to_grid: !pixel,
            force_snap_to_grid: true,
            snap_to_pixel: pixel,
            smart_guides: false,
            snap_to_point: false,
            ..cx(&d, &s, &p)
        };
        for (pointer, angle, expected_hit) in [((399.0, 321.0), 15.0, false), ((400.0, 400.0), 0.0, true)] {
            let cx = ToolContext { constrain_angle: angle, ..cx };
            for alt in [false, true] {
                let mut t = CircleTool::default();
                t.set_option("roundSizes", &json!(true));
                click(&mut t, &cx, (300.0, 300.0));
                t.pointer(&cx, &ev(PointerKind::Move, pointer, Mods { shift: true, alt, ..Mods::default() }));
                let aim = t.aim.unwrap();
                assert_eq!(aim.snapped, expected_hit, "pixel={pixel}, {pointer:?}: {aim:?}");
                let endpoint = t.shown_points(&cx)[1];
                let diameter = Point::new(300.0, 300.0).distance(endpoint);
                if alt || !expected_hit {
                    assert!((diameter - cx.unit.snap_to_ruler_tick(diameter, cx.zoom)).abs() < 1e-9);
                } else {
                    assert!(close(endpoint, aim.at));
                }
            }
        }
    }
}

/// A typed diameter remains exact when the path fixes the direction. A parallel angle falls
/// back to the pointer's side; an angle pointing across the path selects its side.
#[test]
fn tangent_diameter_keeps_its_size_with_a_conflicting_angle() {
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let a = Point::new(150.0, 100.0);
    for (angle, pointer, expected) in [
        ("0", (150.0, 170.0), Point::new(150.0, 140.0)),
        ("90", (150.0, 170.0), Point::new(150.0, 60.0)),
        ("270", (150.0, 70.0), Point::new(150.0, 140.0)),
    ] {
        let mut t = CircleTool::default();
        t.set_option("tangentToStartPath", &json!(true));
        click(&mut t, &cx, (a.x, a.y));
        step(&mut t, &cx, pointer);
        keys(&mut t, &cx, &["40", "Tab", angle]);
        let o = t.overlays(&cx);
        assert!(preview(&o).is_some(), "{angle}: {o:?}");
        assert_eq!(cells(&o).unwrap()[ANGLE].name, "Angle (side)");
        let (from, to) = ends(&keys(&mut t, &cx, &["Enter"]));
        assert!(close(from, a) && close(to, expected), "{angle}: {from:?} {to:?}");
        assert!(!t.busy());
    }
    // With the option off, the same angle still gives the ordinary horizontal diameter.
    let mut t = CircleTool::default();
    click(&mut t, &cx, (a.x, a.y));
    step(&mut t, &cx, (150.0, 170.0));
    keys(&mut t, &cx, &["40", "Tab", "0"]);
    let (from, to) = ends(&keys(&mut t, &cx, &["Enter"]));
    assert!(close(from, a) && close(to, Point::new(190.0, 100.0)));
    // Canceling a typed tangent circle emits no drawing action.
    t.set_option("tangentToStartPath", &json!(true));
    click(&mut t, &cx, (a.x, a.y));
    keys(&mut t, &cx, &["40", "Tab", "0"]);
    assert!(keys(&mut t, &cx, &["Escape", "Escape"]).is_empty());
    assert!(!t.busy());
}

/// Pixel snaps survive only when the tangent projection leaves the endpoint in place.
#[test]
fn tangent_round_sizes_only_keeps_a_retained_pixel_snap() {
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M100 100 L200 200").unwrap());
    d.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = ToolContext { unit: Unit::Points, snap_to_pixel: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let first = Point::new(150.0, 150.0);
    for (pointer, rounded, alt, expected) in [
        ((181.0, 148.0), false, false, 33.0 / 2.0_f64.sqrt()),
        ((181.0, 148.0), true, false, 25.0),
        ((175.0, 125.0), true, false, 1250.0_f64.sqrt()),
        ((175.0, 125.0), true, true, cx.unit.snap_to_ruler_tick(1250.0_f64.sqrt(), cx.zoom)),
    ] {
        let mut t = CircleTool::default();
        t.set_option("tangentToStartPath", &json!(true));
        t.set_option("roundSizes", &json!(rounded));
        click(&mut t, &cx, (first.x, first.y));
        t.pointer(&cx, &ev(PointerKind::Move, pointer, Mods { alt, ..Mods::default() }));
        assert!(t.aim.unwrap().snapped);
        let (from, to) = ends(&keys(&mut t, &cx, &["Enter"]));
        assert!(close(from, first) && (from.distance(to) - expected).abs() < 1e-6, "{pointer:?}: {from:?} {to:?}, expected {expected}");
    }
}
