use super::*;
use crate::testutil::*;
use vectorcraft_color::gradient::MIDPOINT_RANGE;
use vectorcraft_color::{GradientPaint, Paint};
use vectorcraft_doc::{Document, Selection};

fn ev(kind: PointerKind, p: Point) -> PointerEvent {
    PointerEvent::new(kind, p.x, p.y)
}

fn with(m: Mods, e: PointerEvent) -> PointerEvent {
    e.with_mods(m)
}

const SHIFT: Mods = Mods { shift: true, alt: false, cmd: false, ctrl: false, space: false };
const ALT: Mods = Mods { shift: false, alt: true, cmd: false, ctrl: false, space: false };

/// The test rectangle (100..200) with a horizontal gradient of `stops` from (100,150) to (200,150).
fn graded(stops: Vec<GradientStop>) -> (Document, Selection) {
    let (mut d, id) = doc_with_rect();
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(GradientGeom { start: Point::new(100.0, 150.0), end: Point::new(200.0, 150.0), aspect: 1.0, focal: None });
    d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
    let mut s = Selection::default();
    s.add(id);
    (d, s)
}

fn two() -> Vec<GradientStop> {
    Gradient::default().stops
}

fn three() -> Vec<GradientStop> {
    insert_stop(&Gradient::default(), 0.5, None, false).0
}

#[test]
fn vector_annotator_skips_a_contour_fill_before_a_linear_fill() {
    let (mut d, mut s) = graded(two());
    let linear = s.objects[0];
    let contour = d.alloc_id();
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Contour, two()));
    gradient.contour = Some(Default::default());
    appearance.set_fill(Paint::Gradient(Box::new(gradient)));
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    d.insert(Some(d.layers[0].id), 1, Node::path(contour, shape, appearance)).unwrap();
    s.set([contour, linear]);

    let paint = paint();
    let annotator = Annotator::of(&cx(&d, &s, &paint)).unwrap();
    let (_, geom) = d.node(linear).unwrap().proxy_gradient(false, None).unwrap();
    assert_eq!(annotator.geom, geom);
    assert_eq!(gradient_source(&d, &s, false, None, false).unwrap().0.id, contour);
}

#[test]
fn freeform_annotator_follows_a_linear_fill_selected_before_a_freeform_fill() {
    use vectorcraft_color::{Color, Freeform, FreeformPoint};

    let (mut d, mut s) = graded(two());
    let linear = s.objects[0];
    let freeform = d.alloc_id();
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Freeform, two()));
    gradient.freeform = Some(Freeform {
        points: vec![FreeformPoint::new(Point::new(250.0, 130.0), Color::BLACK), FreeformPoint::new(Point::new(290.0, 170.0), Color::BLACK)],
        ..Default::default()
    });
    appearance.set_fill(Paint::Gradient(Box::new(gradient)));
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    d.insert(Some(d.layers[0].id), 1, Node::path(freeform, shape, appearance)).unwrap();
    s.set([linear, freeform]);

    let paint = paint();
    let context = cx(&d, &s, &paint);
    assert!(FreeformAnnotator::of(&context).is_none());
    let (_, geom) = d.node(linear).unwrap().proxy_gradient(false, None).unwrap();
    assert_eq!(Annotator::of(&context).unwrap().geom, geom);

    s.set([freeform, linear]);
    assert_eq!(FreeformAnnotator::of(&cx(&d, &s, &paint)).unwrap().id, freeform);
}

#[test]
fn vector_stop_edits_skip_a_freeform_fill_selected_after_a_linear_fill() {
    use vectorcraft_color::{Color, Freeform, FreeformPoint};

    let (mut d, mut s) = graded(two());
    let linear = s.objects[0];
    let freeform = d.alloc_id();
    let mut appearance = vectorcraft_doc::Appearance::default_art();
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Freeform, two()));
    gradient.freeform = Some(Freeform {
        points: vec![FreeformPoint::new(Point::new(250.0, 130.0), Color::BLACK), FreeformPoint::new(Point::new(290.0, 170.0), Color::BLACK)],
        ..Default::default()
    });
    appearance.set_fill(Paint::Gradient(Box::new(gradient)));
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    d.insert(Some(d.layers[0].id), 1, Node::path(freeform, shape, appearance)).unwrap();
    s.set([linear, freeform]);

    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let skips = |v: &Value| v["skipFreeform"] == json!(true) || v["stop"]["skipFreeform"] == json!(true);
    let mut t = GradientTool::default();
    // A stop drag.
    let chip = Annotator::of(&cx).unwrap().stop_point(&cx, 0).unwrap();
    t.pointer(&cx, &ev(PointerKind::Down, chip));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(140.0, chip.y)))).clone();
    assert!(skips(&v), "{v}");
    t.pointer(&cx, &ev(PointerKind::Up, Point::new(140.0, chip.y)));
    // A midpoint drag.
    let diamond = Annotator::of(&cx).unwrap().mid_point(&cx, 0).unwrap();
    t.pointer(&cx, &ev(PointerKind::Down, diamond));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(130.0, diamond.y)))).clone();
    assert!(skips(&v), "{v}");
    t.pointer(&cx, &ev(PointerKind::Up, Point::new(130.0, diamond.y)));
    // A click on the bar that adds a stop.
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(130.0, 150.0)));
    let a = t.pointer(&cx, &ev(PointerKind::Up, Point::new(130.0, 150.0)));
    let (c, v) = exec(&a[0]);
    assert!(c == "paint.editGradient" && skips(v), "{a:?}");
    // An arrow key on the selected stop.
    cx.gradient_stop = Some(1);
    let a = t.key(&cx, ToolKey::Left, Mods::default());
    let (c, v) = exec(&a[0]);
    assert!(c == "paint.editGradient" && skips(v), "{a:?}");
}

#[test]
fn gradient_tool_hides_handles_on_generated_graph_design_art() {
    let (mut d, mut s) = graded(two());
    let layer = d.layers[0].id;
    let art_id = s.objects[0];
    let art = d.remove(art_id).unwrap();
    let mark_id = d.alloc_id();
    let mut mark = (*art).clone();
    mark.id = mark_id;
    let design_id = d.alloc_id();
    let series_id = d.alloc_id();
    let graph_id = d.alloc_id();
    let design = Node::group(design_id, vec![art]);
    let mut series = Node::group(series_id, vec![std::sync::Arc::new(mark), std::sync::Arc::new(design)]);
    series.extras_mut().series_index = Some(0);
    let mut graph = Node::group(graph_id, vec![std::sync::Arc::new(series)]);
    graph.extras_mut().graph = Some(Box::default());
    d.insert(Some(layer), 0, graph).unwrap();

    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut tool = GradientTool::default();
    assert!(tool.overlays(&cx).is_empty(), "generated art does not offer editable gradient handles");
    let corner = Point::new(100.0, 100.0);
    tool.pointer(&cx, &ev(PointerKind::Move, corner));
    assert!(tool.snap.hover_object(&cx, corner).is_some());
    assert!(tool.hover_object(&cx, corner, Mods::default()).is_none());
    tool.pointer(&cx, &ev(PointerKind::Down, Point::new(100.0, 150.0)));
    assert!(tool.pointer(&cx, &ev(PointerKind::Drag, Point::new(140.0, 150.0))).is_empty(), "generated art does not start a gradient edit");
    s.set([mark_id]);
    assert!(Annotator::of(&crate::testutil::cx(&d, &s, &p)).is_some(), "an editable series path still has an annotator");

    s.clear();
    let cx = crate::testutil::cx(&d, &s, &p);
    let pos = Point::new(140.0, 150.0);
    assert_eq!(hit_test(cx.doc, pos, cx.hit_options()).map(|h| h.leaf), Some(art_id));
    assert!(tool.pointer(&cx, &ev(PointerKind::Down, pos)).is_empty(), "clicking unselected generated art starts no edit");

    d.node_mut(series_id).unwrap().extras_mut().series_index = Some(vectorcraft_doc::MAX_GRAPH_SERIES as u32);
    s.set([art_id]);
    assert!(Annotator::of(&crate::testutil::cx(&d, &s, &p)).is_some(), "an out-of-range series index does not mark artwork as generated");
}

/// With generated art first in the selection, the active row stands for nothing, so a click on the
/// editable series path applies its topmost fill's vector to that fill, as the annotator shows.
#[test]
fn a_click_after_generated_art_uses_the_resolved_row() {
    let (mut d, s) = graded(two());
    let layer = d.layers[0].id;
    let art_id = s.objects[0];
    let art = d.remove(art_id).unwrap();
    let mark_id = d.alloc_id();
    let mut mark = (*art).clone();
    mark.id = mark_id;
    let mut lower = GradientPaint::new(Gradient::new(GradientKind::Linear, two()));
    lower.geom = Some(GradientGeom { start: Point::new(120.0, 100.0), end: Point::new(120.0, 200.0), aspect: 1.0, focal: None });
    mark.appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(lower)))));
    let design = Node::group(d.alloc_id(), vec![art]);
    let mut series = Node::group(d.alloc_id(), vec![std::sync::Arc::new(design), std::sync::Arc::new(mark)]);
    series.extras_mut().series_index = Some(0);
    let mut graph = Node::group(d.alloc_id(), vec![std::sync::Arc::new(series)]);
    graph.extras_mut().graph = Some(Box::default());
    d.insert(Some(layer), 0, graph).unwrap();
    let mut s = Selection::default();
    s.add(art_id);
    s.add(mark_id);

    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.appearance_item = Some(0);
    assert_eq!(paint_item(&cx), None);
    let mut t = GradientTool::default();
    let at = Point::new(170.0, 180.0);
    t.pointer(&cx, &ev(PointerKind::Down, at));
    let a = t.pointer(&cx, &ev(PointerKind::Up, at));
    let (cmd, params) = exec(&a[0]);
    assert_eq!(cmd, "paint.setGradientGeom");
    assert_eq!(params["ids"], json!([mark_id.0]));
    assert!(params.get("item").is_none(), "the topmost fill is edited: {params}");
    let (start, end) = (point(&params["start"]), point(&params["end"]));
    assert!((end.y - start.y).abs() < 1e-9 && end.x > start.x, "the topmost fill's horizontal vector: {params}");
}

fn preview(a: &[Action]) -> &Value {
    a.iter().find_map(|a| if let Action::Preview(_, v) = a { Some(v) } else { None }).unwrap_or_else(|| panic!("no preview in {a:?}"))
}

fn exec(a: &Action) -> (&str, &Value) {
    match a {
        Action::Exec(c, v) => (c.as_str(), v),
        a => panic!("not an Exec: {a:?}"),
    }
}

fn point(v: &Value) -> Point {
    Point::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
}

/// The stop that a `paint.editGradient` call edits alone, and the `field` it sets there.
fn one_stop(v: &Value, field: &str) -> (Option<u64>, f64) {
    assert_eq!(v.get("stops"), None, "the other stops stay out of the call: {v}");
    assert_eq!(v["stop"]["matching"], json!(true), "each gradient edits the stop that goes with this one: {v}");
    (v["stop"]["index"].as_u64(), v["stop"][field].as_f64().unwrap())
}

/// What a `paint.editGradient` call does besides changing a stop: the action, the stop and the offset in percent (rounded:
/// offsets travel as f32).
fn stop_action(v: &Value) -> (&str, Option<u64>, Option<f64>) {
    assert_eq!(v.get("stops"), None, "the other stops stay out of the call: {v}");
    let stop = &v["stop"];
    assert_eq!(stop["matching"], json!(true), "each gradient edits the stop that goes with this one: {v}");
    (stop["action"].as_str().unwrap(), stop["index"].as_u64(), stop["offset"].as_f64().map(|t| (t * 100.0).round()))
}

#[test]
fn drag_sets_gradient_vector_and_constrains() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 150.0)).is_empty());
    let a = t.pointer(&cx, &with(SHIFT, PointerEvent::new(PointerKind::Drag, 190.0, 152.0)));
    assert_eq!(a[0], Action::Begin("Gradient".into()));
    let Action::Preview(c, v) = &a[1] else { panic!() };
    assert_eq!(c, "paint.setGradientGeom");
    assert_eq!(v["start"], json!([110.0, 150.0]));
    assert!((v["end"][1].as_f64().unwrap() - 150.0).abs() < 1e-9);
    // While dragging a solid-filled object the annotator follows the drag.
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Handle { p, .. } if p.x == 110.0)));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 190.0, 150.0)), vec![Action::Commit]);
}

#[test]
fn stroke_proxy_drags_and_annotates_the_stroke() {
    let (mut d, id) = doc_with_rect();
    d.node_mut(id).unwrap().appearance.set_stroke(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    // The fill is solid: with the Fill proxy in front there is no annotator.
    assert!(GradientTool::default().overlays(&cx).is_empty());
    cx.fill_active = false;
    // The stroke's annotator spans the stroke-inflated box (1 pt stroke: 99.5..200.5).
    let a = Annotator::of(&cx).unwrap();
    assert_eq!((a.geom.start, a.geom.end, a.gradient.stops.len()), (Point::new(99.5, 150.0), Point::new(200.5, 150.0), 2));
    let mut t = GradientTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 120.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 190.0, 120.0));
    assert_eq!(preview(&a)["stroke"], json!(true));
}

#[test]
fn empty_selection_targets_hit_object() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 450.0, 450.0)).is_empty());
}

#[test]
fn the_end_handle_changes_only_the_end_and_the_start_moves_both() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    // Alt-drag moves the end freely: the length and the angle change together.
    t.pointer(&cx, &with(ALT, ev(PointerKind::Down, Point::new(200.0, 150.0))));
    let v = preview(&t.pointer(&cx, &with(ALT, ev(PointerKind::Drag, Point::new(220.0, 170.0))))).clone();
    assert_eq!((point(&v["start"]), point(&v["end"])), (Point::new(100.0, 150.0), Point::new(220.0, 170.0)));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, Point::new(220.0, 170.0))), vec![Action::Commit]);
    // The start handle moves the whole vector.
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(100.0, 150.0)));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(110.0, 140.0)))).clone();
    assert_eq!((point(&v["start"]), point(&v["end"])), (Point::new(110.0, 140.0), Point::new(210.0, 140.0)));
}

/// A plain drag of the end handle changes only the length: the end stays on the bar's line, with
/// Shift too, never nearer the start than `MIN_LENGTH`, and it does not snap to a target off
/// that line.
#[test]
fn a_plain_drag_of_the_end_handle_changes_only_the_length() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    let drag = |t: &mut GradientTool, m: Mods, to: Point| {
        t.pointer(&cx, &with(m, ev(PointerKind::Down, Point::new(200.0, 150.0))));
        let v = preview(&t.pointer(&cx, &with(m, ev(PointerKind::Drag, to)))).clone();
        let guides = t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { .. }));
        t.pointer(&cx, &with(m, ev(PointerKind::Up, to)));
        (point(&v["start"]), point(&v["end"]), guides)
    };
    let start = Point::new(100.0, 150.0);
    assert_eq!(drag(&mut t, Mods::default(), Point::new(220.0, 170.0)), (start, Point::new(220.0, 150.0), false));
    assert_eq!(drag(&mut t, SHIFT, Point::new(230.0, 100.0)), (start, Point::new(230.0, 150.0), false));
    // Near the rectangle's corner, off the line: no snap.
    assert_eq!(drag(&mut t, Mods::default(), Point::new(202.0, 197.0)), (start, Point::new(202.0, 150.0), false));
    // Dragged back past the start, the end stops short of it.
    let (_, end, _) = drag(&mut t, Mods::default(), Point::new(60.0, 160.0));
    assert!(end.distance(Point::new(100.0 + cx.tol(MIN_LENGTH), 150.0)) < 1e-9, "{end:?}");
}

#[test]
fn past_the_end_rotates_and_shift_snaps() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    assert_eq!(t.cursor(&cx, Point::new(210.0, 151.0), Mods::default()), Cursor::Rotate);
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(210.0, 151.0)));
    let end = point(&preview(&t.pointer(&cx, &with(SHIFT, ev(PointerKind::Drag, Point::new(103.0, 60.0)))))["end"]);
    // Snapped to straight up, keeping the 100 pt length.
    assert!(end.distance(Point::new(100.0, 50.0)) < 1e-9, "{end:?}");
}

#[test]
fn handles_snap_to_anchors_and_shift_uses_the_constrain_angle() {
    let (d, s) = graded(two());
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    // The end handle Alt-dragged near the rectangle's corner lands on it, with a guide label.
    t.pointer(&cx, &with(ALT, ev(PointerKind::Down, Point::new(200.0, 150.0))));
    let v = preview(&t.pointer(&cx, &with(ALT, ev(PointerKind::Drag, Point::new(202.0, 197.0))))).clone();
    assert_eq!(point(&v["end"]), Point::new(200.0, 200.0));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "anchor")));
    t.pointer(&cx, &ev(PointerKind::Up, Point::new(202.0, 197.0)));
    assert!(!t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { .. })), "the guides go with the drag");
    // A vector drawn from near a corner starts on it.
    let (d2, id) = doc_with_rect();
    let mut s2 = Selection::default();
    s2.add(id);
    let cx2 = crate::testutil::cx(&d2, &s2, &p);
    t.pointer(&cx2, &ev(PointerKind::Down, Point::new(101.0, 102.0)));
    let v = preview(&t.pointer(&cx2, &ev(PointerKind::Drag, Point::new(150.0, 130.0)))).clone();
    assert_eq!(point(&v["start"]), Point::new(100.0, 100.0));
    t.pointer(&cx2, &ev(PointerKind::Up, Point::new(150.0, 130.0)));
    // Constrain Angle 30: Shift with Alt gives 30 and 75 degrees (and no snapping).
    cx.constrain_angle = 30.0;
    let angle = |v: &Value| GradientGeom { start: point(&v["start"]), end: point(&v["end"]), aspect: 1.0, focal: None }.angle_deg();
    let shift_alt = Mods { alt: true, ..SHIFT };
    for (to, want) in [(Point::new(190.0, 100.0), 30.0), (Point::new(125.0, 60.0), 75.0)] {
        t.pointer(&cx, &with(shift_alt, ev(PointerKind::Down, Point::new(200.0, 150.0))));
        let v = preview(&t.pointer(&cx, &with(shift_alt, ev(PointerKind::Drag, to)))).clone();
        assert!((angle(&v) - want).abs() < 1e-9, "{want}: {v}");
        t.pointer(&cx, &ev(PointerKind::Up, to));
    }
}

#[test]
fn a_bar_click_adds_a_stop_and_selects_it() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    assert_eq!(t.cursor(&cx, Point::new(130.0, 150.0), Mods::default()), Cursor::AddStop);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, Point::new(130.0, 150.0))).is_empty());
    let a = t.pointer(&cx, &ev(PointerKind::Up, Point::new(130.0, 150.0)));
    let (c, v) = exec(&a[0]);
    assert_eq!((c, stop_action(v)), ("paint.editGradient", ("add", None, Some(30.0))));
    assert_eq!(v["stop"].get("color"), None, "each gradient takes the color it has there");
    assert_eq!(v["keepModel"], json!(true), "that color keeps its model");
    assert_eq!(a[1], GradientTool::select_stop(1));
}

#[test]
fn stops_drag_along_the_bar_off_it_to_delete_and_alt_copies() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let chip = Annotator::of(&cx).unwrap().stop_point(&cx, 0).unwrap();
    let mut t = GradientTool::default();
    // Pressing a stop selects it; dragging moves it.
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, chip)), vec![GradientTool::select_stop(0)]);
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(140.0, chip.y)))).clone();
    let (index, offset) = one_stop(&v, "offset");
    assert_eq!((index, (offset * 100.0).round()), (Some(0), 40.0));
    assert_eq!(t.cursor(&cx, chip, Mods::default()), Cursor::Move);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, Point::new(140.0, chip.y))), vec![Action::Commit, GradientTool::select_stop(0)]);
    // Two stops never lose one: off the bar, the stop moves as it does on it.
    t.pointer(&cx, &ev(PointerKind::Down, chip));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(120.0, 260.0)))).clone();
    let (index, offset) = one_stop(&v, "offset");
    assert_eq!((index, (offset * 100.0).round()), (Some(0), 20.0));
    t.pointer(&cx, &ev(PointerKind::Up, Point::new(120.0, 260.0)));
    // Alt-drag leaves the original and drags a copy.
    t.pointer(&cx, &with(ALT, ev(PointerKind::Down, chip)));
    let v = preview(&t.pointer(&cx, &with(ALT, ev(PointerKind::Drag, Point::new(150.0, chip.y))))).clone();
    assert_eq!(stop_action(&v), ("copy", Some(0), Some(50.0)));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, Point::new(150.0, chip.y))), vec![Action::Commit, GradientTool::select_stop(1)]);

    // With three stops, dragging the middle one off the bar deletes it.
    let (d, s) = graded(three());
    let cx = crate::testutil::cx(&d, &s, &p);
    let chip = Annotator::of(&cx).unwrap().stop_point(&cx, 1).unwrap();
    t.pointer(&cx, &ev(PointerKind::Down, chip));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(150.0, 200.0)))).clone();
    assert_eq!(stop_action(&v), ("remove", Some(1), None));
    assert_eq!(t.cursor(&cx, Point::new(150.0, 200.0), Mods::default()), Cursor::RemoveStop);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, Point::new(150.0, 200.0))), vec![Action::Commit, GradientTool::select_stop(1)]);
}

#[test]
fn diamonds_move_midpoints() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let diamond = Annotator::of(&cx).unwrap().mid_point(&cx, 0).unwrap();
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, diamond));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(130.0, diamond.y)))).clone();
    let (index, midpoint) = one_stop(&v, "midpoint");
    assert!(index == Some(0) && (midpoint - 0.3).abs() < 1e-6, "{v}");
}

#[test]
fn delete_and_arrows_act_on_the_selected_stop() {
    let (d, s) = graded(two());
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    assert!(!t.claims_key(&cx, ToolKey::Delete), "no stop selected");
    cx.gradient_stop = Some(1);
    assert!(t.claims_key(&cx, ToolKey::Delete) && t.claims_key(&cx, ToolKey::Backspace) && !t.claims_key(&cx, ToolKey::Enter));
    // Two stops: Delete is claimed but does nothing.
    assert!(t.key(&cx, ToolKey::Delete, Mods::default()).is_empty());
    let a = t.key(&cx, ToolKey::Left, SHIFT);
    let (c, v) = exec(&a[0]);
    let (index, offset) = one_stop(v, "offset");
    assert_eq!((c, index, (offset * 100.0).round()), ("paint.editGradient", Some(1), 90.0));
    assert_eq!(a[1], GradientTool::select_stop(1));
    // With three stops Delete removes the selected one and selects its successor.
    let (d, s) = graded(three());
    let mut cx = crate::testutil::cx(&d, &s, &p);
    cx.gradient_stop = Some(1);
    let a = t.key(&cx, ToolKey::Backspace, Mods::default());
    assert_eq!(stop_action(exec(&a[0]).1), ("remove", Some(1), None));
    assert_eq!(a[1], GradientTool::select_stop(1));
}

/// An edit that puts a stop where it already is would move the matching stop of another gradient there.
#[test]
fn an_arrow_key_toward_the_end_of_the_bar_that_a_stop_is_at_edits_no_gradient() {
    let (d, s) = graded(three());
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    for (stop, outward, inward) in [(0, ToolKey::Left, ToolKey::Right), (2, ToolKey::Right, ToolKey::Left)] {
        cx.gradient_stop = Some(stop);
        for mods in [Mods::default(), SHIFT] {
            assert!(t.claims_key(&cx, outward), "the key does nothing else: stop {stop}, {mods:?}");
            assert_eq!(t.key(&cx, outward, mods), vec![], "stop {stop}, {mods:?}");
            let a = t.key(&cx, inward, mods);
            assert_eq!(one_stop(exec(&a[0]).1, "offset").0, Some(stop as u64), "the other arrow moves the stop: {mods:?}");
        }
    }
}

/// An edit that puts a stop or a midpoint where it already is would move the matching one of another gradient there.
#[test]
fn a_drag_that_leaves_a_stop_or_a_diamond_at_its_place_edits_no_gradient() {
    let mut stops = two();
    stops[0].midpoint = *MIDPOINT_RANGE.start();
    let (d, s) = graded(stops);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let a = Annotator::of(&cx).unwrap();
    let (first, last, diamond) = (a.stop_point(&cx, 0).unwrap(), a.stop_point(&cx, 1).unwrap(), a.mid_point(&cx, 0).unwrap());
    let no_edit = Action::Preview("command.batch".into(), json!({"commands": []}));
    for (part, grabbed, outward, field, selected) in [
        ("the first stop", first, Point::new(85.0, first.y), "offset", Some(0)),
        ("the last stop", last, Point::new(200.0, last.y + 10.0), "offset", Some(1)),
        ("a diamond at its limit", diamond, Point::new(105.0, diamond.y), "midpoint", None),
    ] {
        let mut t = GradientTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, grabbed));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, outward)), [Action::Begin("Gradient".into()), no_edit.clone()], "{part}");
        let inward = t.pointer(&cx, &ev(PointerKind::Drag, Point::new(150.0, grabbed.y)));
        assert!((one_stop(preview(&inward), field).1 - 0.5).abs() < 1e-6, "{part} moves away from its place: {inward:?}");
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, outward)), std::slice::from_ref(&no_edit), "{part}: back at its place");
        let end: Vec<Action> = [Action::Cancel].into_iter().chain(selected.map(GradientTool::select_stop)).collect();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, outward)), end, "{part}");
    }
}

/// The same for a drag back to where the button went down. That can be beside the middle of the stop or of the
/// diamond, and the place of a diamond between two stops is rounded.
#[test]
fn a_drag_back_to_its_start_edits_no_gradient() {
    let mut stops = two();
    (stops[0].offset, stops[0].midpoint, stops[1].offset) = (0.4, 0.3, 0.6);
    let (d, s) = graded(stops);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let a = Annotator::of(&cx).unwrap();
    let (stop, diamond) = (a.stop_point(&cx, 0).unwrap(), a.mid_point(&cx, 0).unwrap());
    let no_edit = Action::Preview("command.batch".into(), json!({"commands": []}));
    for (part, middle, field, away, selected) in [("the stop", stop, "offset", 0.55, Some(0)), ("the diamond", diamond, "midpoint", 0.75, None)] {
        for beside in [0.0, 1.0] {
            let pressed = middle + Vec2::new(beside, 0.0);
            let mut t = GradientTool::default();
            t.pointer(&cx, &ev(PointerKind::Down, pressed));
            let moved = t.pointer(&cx, &ev(PointerKind::Drag, Point::new(155.0, pressed.y)));
            assert!((one_stop(preview(&moved), field).1 - away).abs() < 1e-6, "{part} follows the pointer: {moved:?}");
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, pressed)), std::slice::from_ref(&no_edit), "{part}, pressed {beside} beside its middle");
            let end: Vec<Action> = [Action::Cancel].into_iter().chain(selected.map(GradientTool::select_stop)).collect();
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, pressed)), end, "{part}, pressed {beside} beside its middle");
        }
    }
}

/// Of two stops that lie close together, the upper one is pressed on the far side of the other one. The drag back to
/// that place leaves the pressed stop selected.
#[test]
fn a_drag_back_to_its_start_leaves_the_pressed_stop_selected() {
    let mut stops = three();
    (stops[0].offset, stops[1].offset) = (0.4, 0.405);
    let (d, s) = graded(stops);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let row = Annotator::of(&cx).unwrap().stop_point(&cx, 0).unwrap().y;
    let (pressed, away) = (Point::new(139.0, row), Point::new(155.0, row));
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, pressed));
    let moved = t.pointer(&cx, &ev(PointerKind::Drag, away));
    assert_eq!(one_stop(preview(&moved), "offset").0, Some(1), "the pressed stop moves: {moved:?}");
    t.pointer(&cx, &ev(PointerKind::Drag, pressed));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, pressed)), [Action::Cancel, GradientTool::select_stop(1)]);
}

#[test]
fn a_click_inside_the_art_applies_the_gradient_from_there() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(150.0, 120.0)));
    let a = t.pointer(&cx, &ev(PointerKind::Up, Point::new(150.0, 120.0)));
    let (c, v) = exec(&a[0]);
    assert_eq!(c, "paint.setGradientGeom");
    // The default fit's 100 pt horizontal vector, starting at the click.
    assert_eq!((point(&v["start"]), point(&v["end"]), &v["ids"]), (Point::new(150.0, 120.0), Point::new(250.0, 120.0), &json!([id.0])));
    // Outside the art a click does nothing.
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(400.0, 400.0)));
    assert!(t.pointer(&cx, &ev(PointerKind::Up, Point::new(400.0, 400.0))).is_empty());
}

/// On a blend key drawn a quarter turn from where it is stored, a click and a drag place the
/// gradient in the key's stored coordinates, so it starts under the pointer.
#[test]
fn a_click_or_a_drag_on_a_turned_blend_key_starts_the_gradient_where_it_is_drawn() {
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let bar = craft_geom::shapes::rectangle(craft_geom::Rect::new(70.0, 90.0, 130.0, 110.0));
    let m = add_turned_blend_key(&mut d, Node::path(id, bar, vectorcraft_doc::Appearance::default_art()));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let near = |v: &Value, q: Point| point(v).distance(q) < 1e-6;
    let stored = Point::new(120.0, 100.0);
    let at = m * stored;
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, at));
    let a = t.pointer(&cx, &ev(PointerKind::Up, at));
    let (_, v) = exec(&a[0]);
    // The default fit's 60 pt vector along the bar, as stored.
    assert!(near(&v["start"], stored) && near(&v["end"], stored + Vec2::new(60.0, 0.0)), "{v}");
    let to = m * Point::new(80.0, 100.0);
    t.pointer(&cx, &ev(PointerKind::Down, at));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, to));
    let v = preview(&a);
    assert!(near(&v["start"], stored) && near(&v["end"], Point::new(80.0, 100.0)), "{v}");
}

/// With an object of a dynamic symbol instance selected with Direct Selection, a click on the
/// instance sends the gradient without `ids`, which the engine refuses.
#[test]
fn a_click_on_a_dynamic_instance_with_a_picked_object_names_no_object() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind, Symbol};
    let square = Node::path(NodeId(0), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let art = Node::group(NodeId(0), vec![Arc::new(square)]);
    let (mut d, _) = doc_with_rect();
    d.symbols.push(Symbol { dynamic: true, name: "One".into(), art: Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "One".into(), xf: Affine::translate((300.0, 300.0)) })).unwrap();
    let mut s = Selection::default();
    s.set_symbol_part(id, vec![0]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(305.0, 305.0)));
    let a = t.pointer(&cx, &ev(PointerKind::Up, Point::new(305.0, 305.0)));
    let (c, v) = exec(&a[0]);
    assert_eq!(c, "paint.setGradientGeom");
    assert!(v.get("ids").is_none() && v.get("item").is_none(), "{v}");
}

#[test]
fn double_click_on_a_stop_opens_its_popover() {
    let (d, s) = graded(two());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let chip = Annotator::of(&cx).unwrap().stop_point(&cx, 1).unwrap();
    let a = GradientTool::default().pointer(&cx, &ev(PointerKind::DoubleClick, chip));
    assert_eq!(a[0], GradientTool::select_stop(1));
    assert_eq!(a[1], Action::Dialog("gradientStop".into(), json!({"index": 1, "x": chip.x, "y": chip.y})));
}

#[test]
fn overlays_draw_a_chip_per_stop_marking_the_selected_one() {
    let (d, s) = graded(two());
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    cx.gradient_stop = Some(1);
    let o = GradientTool::default().overlays(&cx);
    let chips: Vec<bool> = o.iter().filter_map(|o| if let Overlay::Swatch { selected, .. } = o { Some(*selected) } else { None }).collect();
    assert_eq!(chips, vec![false, true]);
    assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { .. })).count(), 1, "one midpoint diamond");
}

#[test]
fn annotator_follows_the_active_appearance_item() {
    let (mut d, id) = doc_with_rect();
    let geom = GradientGeom { start: Point::new(100.0, 120.0), end: Point::new(200.0, 120.0), aspect: 1.0, focal: None };
    let mut gp = GradientPaint::new(Default::default());
    gp.geom = Some(geom);
    d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().paint = Paint::Gradient(Box::new(gp));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let mut cx = cx(&d, &s, &p);
    // The fill is solid: no annotator until the stroke row (item 1) is the active item, which
    // brings the Stroke proxy forward.
    assert!(Annotator::of(&cx).is_none());
    cx.appearance_item = Some(1);
    assert!(Annotator::of(&cx).is_none(), "a stroke row does not stand in for the fill");
    cx.fill_active = false;
    assert_eq!(Annotator::of(&cx).unwrap().geom, geom);
    // A click inside the art edits that item.
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(150.0, 180.0)));
    let a = t.pointer(&cx, &ev(PointerKind::Up, Point::new(150.0, 180.0)));
    assert_eq!(exec(&a[0]).1["item"], 1);
}

#[test]
fn active_row_resolves_only_the_first_object_with_a_matching_gradient() {
    let (mut d, mut s) = graded(two());
    let layer = d.layers[0].id;
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    let p = paint();
    let lookups = |d: &Document, s: &Selection| {
        let mut context = cx(d, s, &p);
        context.appearance_item = Some(0);
        let before = vectorcraft_doc::path_lookups();
        assert!(Annotator::of(&context).is_some());
        vectorcraft_doc::path_lookups() - before
    };
    let single = lookups(&d, &s);
    for _ in 0..64 {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, path.clone(), vectorcraft_doc::Appearance::default_art())).unwrap();
        s.add(id);
    }
    // With other objects selected, the first paint owner can need one additional ancestry lookup.
    assert!(lookups(&d, &s) <= single + 1);
}

fn select_parent(d: &mut Document, s: &mut Selection) -> NodeId {
    let child = d.remove(s.objects[0]).unwrap();
    let group = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::group(group, vec![child])).unwrap();
    s.add(group);
    group
}

#[test]
fn active_row_uses_the_selected_groups_index_when_the_child_is_selected_first() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let (mut d, mut s) = graded(two());
    let group = select_parent(&mut d, &mut s);
    let red = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(255, 0, 0))));
    d.node_mut(s.objects[0]).unwrap().appearance.items = vec![red.clone()];
    let gradient = Gradient::new(GradientKind::Linear, three());
    let fill = FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient.clone()))));
    d.node_mut(group).unwrap().appearance.items = vec![AppearanceItem::Fill(fill), red.clone()];

    let p = paint();
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(0);
    assert_eq!(Annotator::of(&context).unwrap().gradient, gradient);

    let front = d.alloc_id();
    let mut other = Node::path(front, craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0)), Default::default());
    other.appearance.items = vec![red];
    d.insert(Some(d.layers[0].id), 1, other).unwrap();
    s.set([s.objects[0], front, group]);
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(0);
    assert_eq!(Annotator::of(&context).unwrap().gradient, gradient);
}

#[test]
fn click_uses_the_selected_childs_index_when_its_group_is_also_selected() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let (mut d, child) = doc_with_rect();
    let mut s = Selection::default();
    s.add(child);
    let group = select_parent(&mut d, &mut s);
    let red = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(255, 0, 0))));
    let black = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    d.node_mut(child).unwrap().appearance.items = vec![black, red.clone()];
    d.node_mut(group).unwrap().appearance.items = vec![red];

    let p = paint();
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(0);
    let mut t = GradientTool::default();
    let at = Point::new(150.0, 120.0);
    t.pointer(&context, &ev(PointerKind::Down, at));
    let actions = t.pointer(&context, &ev(PointerKind::Up, at));
    let (cmd, params) = exec(&actions[0]);
    assert_eq!(cmd, "paint.setGradientGeom");
    assert_eq!((&params["ids"], &params["item"]), (&json!([child.0]), &json!(0)));
}

#[test]
fn active_row_leaves_out_a_child_whose_selected_group_has_a_solid_fill() {
    for kind in [GradientKind::Linear, GradientKind::Freeform] {
        let (mut d, mut s) = graded(two());
        let group = select_parent(&mut d, &mut s);
        let gradient = GradientPaint::new(Gradient::new(kind, two()));
        d.node_mut(s.objects[0]).unwrap().appearance.set_fill(Paint::Gradient(Box::new(gradient)));
        d.node_mut(group).unwrap().appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));

        let p = paint();
        let mut context = cx(&d, &s, &p);
        assert_eq!(Annotator::of(&context).is_some(), kind == GradientKind::Linear);
        assert_eq!(FreeformAnnotator::of(&context).is_some(), kind == GradientKind::Freeform);
        context.appearance_item = Some(0);
        assert!(Annotator::of(&context).is_none());
        assert!(FreeformAnnotator::of(&context).is_none());
    }
}

fn compound_with_gradient_member() -> (Document, Selection, NodeId, NodeId) {
    use std::sync::Arc;
    use vectorcraft_doc::Appearance;

    let (mut d, s) = graded(two());
    let member = d.remove(s.objects[0]).unwrap();
    let sibling = d.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    let children = vec![member, Arc::new(Node::path(sibling, path, Appearance::default_art()))];
    let owner = d.alloc_id();
    let mut compound = Node::new(owner, NodeKind::Compound { children, rule: Default::default() });
    *compound.appearance = Appearance::default_art();
    d.insert(Some(d.layers[0].id), 0, compound).unwrap();
    (d, s, owner, sibling)
}

#[test]
fn a_compound_members_annotator_and_click_use_the_compounds_fill_row() {
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let (mut d, mut s, owner, sibling) = compound_with_gradient_member();
    let geom = GradientGeom { start: Point::new(120.0, 110.0), end: Point::new(120.0, 190.0), aspect: 1.0, focal: None };
    let mut gp = GradientPaint::new(Gradient::new(GradientKind::Linear, three()));
    gp.geom = Some(geom);
    let ap = &mut d.node_mut(owner).unwrap().appearance;
    let item = ap.items.len();
    ap.items.push(AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(gp.clone())))));

    let p = paint();
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(item);
    let a = Annotator::of(&context).unwrap();
    assert_eq!(a.geom, geom);
    assert_eq!(a.gradient, gp.gradient);

    let mut t = GradientTool::default();
    let at = Point::new(155.0, 120.0);
    t.pointer(&context, &ev(PointerKind::Down, at));
    let actions = t.pointer(&context, &ev(PointerKind::Up, at));
    let (cmd, params) = exec(&actions[0]);
    assert_eq!(cmd, "paint.setGradientGeom");
    assert_eq!(params["ids"], json!([owner.0]));
    assert_eq!(params["item"], json!(item));
    assert_eq!(point(&params["end"]) - point(&params["start"]), geom.end - geom.start);

    s.add(sibling);
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(item);
    let overlays = t.overlays(&context);
    assert_eq!(overlays.iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count(), gp.gradient.stops.len());
}

/// The active row of the first object is the row equal to it in another object, wherever it is in that stack.
#[test]
fn a_click_on_another_object_names_the_row_equal_to_the_active_one() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer};

    let (mut d, mut s) = graded(two());
    let fill = |paint: Paint| AppearanceItem::Fill(FillLayer::new(paint));
    let red = || fill(Paint::solid(Color::rgb8(255, 0, 0)));
    let gradient = || fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, two())))));
    d.node_mut(s.objects[0]).unwrap().appearance.items = vec![red()];
    let other = d.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0));
    let mut n = Node::path(other, path, Appearance::default());
    n.appearance.items = vec![gradient(), red()];
    d.insert(Some(d.layers[0].id), 1, n).unwrap();
    s.add(other);
    let p = paint();
    let mut context = cx(&d, &s, &p);
    context.appearance_item = Some(0);
    // The edits change the red fills, so the other object's gradient has no annotator.
    assert!(Annotator::of(&context).is_none());
    let mut t = GradientTool::default();
    let at = Point::new(270.0, 120.0);
    t.pointer(&context, &ev(PointerKind::Down, at));
    let actions = t.pointer(&context, &ev(PointerKind::Up, at));
    let (_, params) = exec(&actions[0]);
    assert_eq!((&params["ids"], &params["item"]), (&json!([other.0]), &json!(1)));
}

#[test]
fn a_solid_compound_hides_its_selected_members_gradient_annotator() {
    let (d, mut s, _, _) = compound_with_gradient_member();
    let p = paint();
    assert!(Annotator::of(&cx(&d, &s, &p)).is_none());
    s.target = Some(s.objects[0]);
    assert!(Annotator::of(&cx(&d, &s, &p)).is_some());
}

/// A targeted layer shows the gradient of the art selected in it until one of its own rows is active.
#[test]
fn a_targeted_layer_shows_its_arts_gradient_until_its_own_row_is_active() {
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let (mut d, mut s) = graded(two());
    let layer = d.layers[0].id;
    d.node_mut(layer).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
    s.target = Some(layer);
    let p = paint();
    let mut context = cx(&d, &s, &p);
    assert!(Annotator::of(&context).is_some());
    context.appearance_item = Some(0);
    assert!(Annotator::of(&context).is_none());
    // A click on the art then changes the layer's row.
    let mut t = GradientTool::default();
    let at = Point::new(150.0, 120.0);
    t.pointer(&context, &ev(PointerKind::Down, at));
    let actions = t.pointer(&context, &ev(PointerKind::Up, at));
    let (cmd, params) = exec(&actions[0]);
    assert_eq!(cmd, "paint.setGradientGeom");
    assert_eq!((&params["ids"], &params["item"]), (&json!([layer.0]), &json!(0)));
}

#[test]
fn freeform_points_drag_within_the_whole_compound() {
    use vectorcraft_color::{Color, Freeform, FreeformPoint};

    let (mut d, s, owner, _) = compound_with_gradient_member();
    let from = Point::new(130.0, 130.0);
    let to = Point::new(250.0, 130.0);
    let mut gp = GradientPaint::new(Gradient::new(GradientKind::Freeform, two()));
    gp.freeform = Some(Freeform {
        points: vec![FreeformPoint::new(from, Color::BLACK), FreeformPoint::new(Point::new(170.0, 170.0), Color::BLACK)],
        ..Default::default()
    });
    let p = paint();
    let member = GradientPaint::new(Gradient::new(GradientKind::Freeform, two()));
    d.node_mut(s.objects[0]).unwrap().appearance.set_fill(Paint::Gradient(Box::new(member)));
    assert!(FreeformAnnotator::of(&cx(&d, &s, &p)).is_none());

    d.node_mut(owner).unwrap().appearance.set_fill(Paint::Gradient(Box::new(gp)));
    let context = cx(&d, &s, &p);
    let a = FreeformAnnotator::of(&context).unwrap();
    assert_eq!((a.id, a.freeform.points[0].at), (owner, from));
    let mut t = GradientTool::default();
    t.pointer(&context, &ev(PointerKind::Down, from));
    let actions = t.pointer(&context, &ev(PointerKind::Drag, to));
    assert!(matches!(&actions[1], Action::Preview(cmd, params) if cmd == "paint.freeform.setPoint" && point(&params["at"]) == to));
}

#[test]
fn a_radial_shows_its_extent_ellipse_aspect_handle_and_focal_dot() {
    let (mut d, s) = graded(two());
    let n = d.node_mut(s.objects[0]).unwrap();
    let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
    g.gradient.kind = GradientKind::Radial;
    let geom = g.geom.as_mut().unwrap();
    geom.aspect = 0.5;
    geom.set_focal(Some(Point::new(120.0, 145.0)));
    n.appearance.set_fill(Paint::Gradient(g));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let o = GradientTool::default().overlays(&cx);
    assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count(), 1, "the extent ellipse");
    // The aspect handle 50 pt above the centre, the focal dot where the focal point is.
    assert!(
        o.contains(&Overlay::Handle { p: Point::new(100.0, 100.0), color: BAR })
            && o.contains(&Overlay::Handle { p: Point::new(120.0, 145.0), color: BAR })
    );
    let a = Annotator::of(&cx).unwrap();
    let hit = |x: f64, y: f64| a.hit(&cx, Point::new(x, y));
    assert_eq!((hit(120.0, 145.0), hit(104.0, 150.0), hit(100.0, 100.0)), (Some(Part::Focal), Some(Part::Start), Some(Part::Aspect)));
    assert_eq!((hit(100.0, 200.0), hit(0.0, 150.0), hit(100.0, 220.0)), (Some(Part::Rotate), Some(Part::Rotate), None));
    assert_eq!(GradientTool::default().cursor(&cx, Point::new(100.0, 200.0), Mods::default()), Cursor::Rotate);
}

/// A conic shows the extent ellipse, aspect handle and center ring of a radial without a focal
/// dot; mirrored (a negative aspect), its aspect handle is still across the bar from the stops,
/// and dragging it keeps the mirror.
#[test]
fn a_conic_shows_its_extent_ellipse_and_aspect_handle_without_a_focal_dot() {
    for aspect in [0.5, -0.5] {
        let (mut d, s) = graded(two());
        let n = d.node_mut(s.objects[0]).unwrap();
        let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        g.gradient.kind = GradientKind::Conic;
        g.geom.as_mut().unwrap().aspect = aspect;
        n.appearance.set_fill(Paint::Gradient(g));
        let p = paint();
        let cx = cx(&d, &s, &p);
        let o = GradientTool::default().overlays(&cx);
        assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count(), 1, "the extent ellipse");
        // The aspect handle 50 pt above the center, the start handle on the center.
        assert!(o.contains(&Overlay::Handle { p: Point::new(100.0, 100.0), color: BAR }), "{aspect}: {o:?}");
        assert!(o.contains(&Overlay::Handle { p: Point::new(100.0, 150.0), color: BAR }), "{aspect}: {o:?}");
        let a = Annotator::of(&cx).unwrap();
        let hit = |x: f64, y: f64| a.hit(&cx, Point::new(x, y));
        assert_eq!((hit(100.0, 150.0), hit(100.0, 100.0), hit(0.0, 150.0)), (Some(Part::Start), Some(Part::Aspect), Some(Part::Rotate)));
        // Dragged 20 pt further out, the aspect grows to 70% and keeps its sign.
        let mut t = GradientTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, Point::new(100.0, 100.0)));
        let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(100.0, 80.0)))).clone();
        let want = 70.0f64.copysign(aspect);
        assert!((v["aspect"].as_f64().unwrap() - want).abs() < 1e-9, "{aspect}: {v}");
    }
}

/// A diamond shows its square (a corner at the end of the vector) with the aspect handle and
/// center ring of a radial, without a focal dot. Dragging the aspect handle of one a file gave a
/// negative aspect sets a positive one.
#[test]
fn a_diamond_shows_its_square_and_aspect_handle() {
    for aspect in [0.5, -0.5] {
        let (mut d, s) = graded(two());
        let n = d.node_mut(s.objects[0]).unwrap();
        let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        g.gradient.kind = GradientKind::Diamond;
        g.geom.as_mut().unwrap().aspect = aspect;
        let geom = g.geom.unwrap();
        n.appearance.set_fill(Paint::Gradient(g));
        let p = paint();
        let cx = cx(&d, &s, &p);
        let o = GradientTool::default().overlays(&cx);
        let squares: Vec<_> = o.iter().filter_map(|o| if let Overlay::Path { path, dashed: true, .. } = o { Some(path) } else { None }).collect();
        assert_eq!(squares.len(), 1, "the square");
        // Four straight sides through the corners: the end of the vector, the aspect handle and
        // their mirrors about the center.
        let corners: Vec<Point> = squares[0].elements().iter().filter_map(|e| e.end_point()).collect();
        let u = geom.end - geom.start;
        let w = Vec2::new(u.y, -u.x) * 0.5;
        for want in [geom.end, geom.start - w, geom.start - u, geom.start + w] {
            assert!(corners.iter().any(|c| c.distance(want) < 1e-9), "{aspect}: {want:?} in {corners:?}");
        }
        assert!(!squares[0].elements().iter().any(|e| matches!(e, craft_geom::kurbo::PathEl::CurveTo(..))), "straight sides");
        assert!(o.contains(&Overlay::Handle { p: Point::new(100.0, 100.0), color: BAR }), "{aspect}: {o:?}");
        let a = Annotator::of(&cx).unwrap();
        assert_eq!(a.hit(&cx, Point::new(100.0, 100.0)), Some(Part::Aspect));
        let mut t = GradientTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, Point::new(100.0, 100.0)));
        let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(100.0, 80.0)))).clone();
        assert!((v["aspect"].as_f64().unwrap() - 70.0).abs() < 1e-9, "{aspect}: {v}");
    }
}

/// Dragging the aspect handle of a radial a file gave a negative aspect (which the commands
/// refuse) sets a positive one, as for a diamond: only a conic's sign mirrors it.
#[test]
fn a_radial_with_a_negative_aspect_drags_to_a_positive_one() {
    let (mut d, s) = graded(two());
    let n = d.node_mut(s.objects[0]).unwrap();
    let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
    g.gradient.kind = GradientKind::Radial;
    g.geom.as_mut().unwrap().aspect = -0.5;
    n.appearance.set_fill(Paint::Gradient(g));
    let p = paint();
    let cx = cx(&d, &s, &p);
    assert_eq!(Annotator::of(&cx).unwrap().hit(&cx, Point::new(100.0, 100.0)), Some(Part::Aspect));
    let mut t = GradientTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, Point::new(100.0, 100.0)));
    let v = preview(&t.pointer(&cx, &ev(PointerKind::Drag, Point::new(100.0, 80.0)))).clone();
    assert!((v["aspect"].as_f64().unwrap() - 70.0).abs() < 1e-9, "{v}");
}

/// A gradient that repeats `n` times shows a tick across the bar where each run meets the next
/// (`n` - 1 of them), and a conic one across its extent at each such turn; one that pads shows
/// none.
#[test]
fn the_annotator_marks_where_the_runs_meet() {
    use vectorcraft_color::GradientSpread;
    let ticks = |kind: GradientKind, spread: GradientSpread| {
        let (mut d, s) = graded(two());
        let n = d.node_mut(s.objects[0]).unwrap();
        let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        (g.gradient.kind, g.gradient.spread, g.gradient.repeats) = (kind, spread, 4);
        let geom = g.geom.unwrap();
        n.appearance.set_fill(Paint::Gradient(g));
        let p = paint();
        let o = GradientTool::default().overlays(&cx(&d, &s, &p));
        let lines: Vec<(Point, Point)> =
            o.iter().filter_map(|o| if let Overlay::Line { a, b, dashed: true, .. } = o { Some((*a, *b)) } else { None }).collect();
        (lines, geom)
    };
    let (lines, geom) = ticks(GradientKind::Linear, GradientSpread::Repeat);
    assert_eq!(lines.len(), 3, "{lines:?}");
    for (k, (a, b)) in lines.iter().enumerate() {
        let at = geom.start + (geom.end - geom.start) * ((k + 1) as f64 / 4.0);
        assert!(a.midpoint(*b).distance(at) < 1e-9, "tick {k} at {at:?}: {a:?} {b:?}");
    }
    let (lines, geom) = ticks(GradientKind::Conic, GradientSpread::Reflect);
    assert_eq!(lines.len(), 3);
    let frame = geom.conic_frame();
    let quarter = frame * Point::new(0.0, 1.0);
    assert!(lines[0].0.midpoint(lines[0].1).distance(quarter) < 1e-9, "{lines:?} {quarter:?}");
    assert!(ticks(GradientKind::Radial, GradientSpread::Pad).0.is_empty());
}

/// The annotator uses the selected frame's gradient rather than the character gradient, and
/// switches back to the characters when the whole type object is selected.
#[test]
fn selected_type_paths_annotate_the_frame_paint() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let (mut d, id) = doc_with_rect();
    let mut frame = GradientPaint::new(Gradient::default());
    let geom = GradientGeom { start: Point::new(110.0, 120.0), end: Point::new(180.0, 170.0), aspect: 1.0, focal: None };
    frame.geom = Some(geom);
    let character = GradientPaint::new(Gradient::new(GradientKind::Radial, two()));
    let mut text = TextObject::point(Point::new(100.0, 100.0), "Hi", CharStyle { fill: Paint::Gradient(Box::new(character)), ..Default::default() });
    text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
    text.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(frame.clone())), Paint::None, 0.0)));
    d.node_mut(id).unwrap().kind = NodeKind::Text(Box::new(text));
    let mut selection = Selection::default();
    selection.set_type_paths([id]);
    let paint = paint();
    let a = Annotator::of(&cx(&d, &selection, &paint)).unwrap();
    assert_eq!(a.geom, geom);
    assert_eq!(a.gradient, frame.gradient);
    selection.type_paths.clear();
    assert_eq!(Annotator::of(&cx(&d, &selection, &paint)).unwrap().gradient.kind, GradientKind::Radial);
}

#[test]
fn a_type_path_click_uses_the_clicked_frames_active_fill() {
    use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, FillLayer, StrokeLayer, TextKind, TextObject};

    let (mut d, clicked) = doc_with_rect();
    let other = d.alloc_id();
    let frame = |x, items| {
        let mut text = TextObject::point(Point::new(x, 100.0), "Frame", CharStyle::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
        text.type_path_paint = Some(Box::new(Appearance { items, ..Appearance::default() }));
        NodeKind::Text(Box::new(text))
    };
    let fill = |start, end| {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, two()));
        g.geom = Some(GradientGeom { start, end, aspect: 1.0, focal: None });
        AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(g))))
    };
    let lower = fill(Point::new(125.0, 110.0), Point::new(125.0, 160.0));
    let upper = fill(Point::new(110.0, 125.0), Point::new(160.0, 125.0));
    d.node_mut(clicked).unwrap().kind = frame(100.0, vec![lower, upper]);
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(two()[0].color), 1.0));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, Node::new(other, frame(300.0, vec![stroke]))).unwrap();

    let mut selection = Selection::default();
    selection.set_type_paths([clicked, other]);
    let paint = paint();
    let mut cx = cx(&d, &selection, &paint);
    cx.appearance_item = Some(0);
    let mut tool = GradientTool::default();
    let at = Point::new(170.0, 180.0);
    tool.pointer(&cx, &ev(PointerKind::Down, at));
    let actions = tool.pointer(&cx, &ev(PointerKind::Up, at));
    let (cmd, params) = exec(&actions[0]);
    assert_eq!(cmd, "paint.setGradientGeom");
    assert_eq!(params["typePath"], json!(clicked.0));
    assert_eq!(params["item"], json!(0));
    let (start, end) = (point(&params["start"]), point(&params["end"]));
    assert!((end.x - start.x).abs() < 1e-9 && end.y > start.y, "the active fill has a vertical vector: {params}");
}

/// Freeform and linear annotators share the selected frame owner, with characters used only for whole text.
#[test]
fn type_path_review_freeform_annotator_reads_the_selected_frame() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};
    let (mut d, id) = doc_with_rect();
    let freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, two()));
    let mut text =
        TextObject::point(Point::new(100.0, 100.0), "Hi", CharStyle { fill: Paint::Gradient(Box::new(freeform.clone())), ..Default::default() });
    text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
    text.type_path_paint =
        Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.0)));
    d.node_mut(id).unwrap().kind = NodeKind::Text(Box::new(text));
    let mut selection = Selection::default();
    selection.set_type_paths([id]);
    let paint = paint();
    assert!(super::super::freeform::Annotator::of(&cx(&d, &selection, &paint)).is_none());
    let NodeKind::Text(text) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    text.type_path_paint.as_mut().unwrap().set_fill(Paint::Gradient(Box::new(freeform)));
    assert!(super::super::freeform::Annotator::of(&cx(&d, &selection, &paint)).is_some());
    selection.type_paths.clear();
    assert!(super::super::freeform::Annotator::of(&cx(&d, &selection, &paint)).is_some());
    selection.clear();
    assert!(super::super::freeform::Annotator::of(&cx(&d, &selection, &paint)).is_none());
}

/// A type path in a compound shape keeps its own paint, so a click on its frame aims at the type.
#[test]
fn a_click_on_a_type_path_in_a_compound_shape_aims_at_the_type() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let (mut d, _, owner, sibling) = compound_with_gradient_member();
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(220.0, 100.0, 320.0, 200.0)) };
    text.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::default_art()));
    d.node_mut(sibling).unwrap().kind = NodeKind::Text(Box::new(text));
    let shape = d.node_mut(owner).unwrap();
    let NodeKind::Compound { children, .. } = &shape.kind else { panic!("compound") };
    shape.kind = NodeKind::Group { children: children.clone(), clip: false };
    shape.extras_mut().compound_shape = true;
    let mut s = Selection::default();
    s.set_type_paths([sibling]);
    let p = paint();
    let mut context = cx(&d, &s, &p);
    context.outline = true;
    let at = Point::new(320.0, 170.0);
    assert_eq!(selected_paint_at(&context, at).map(|n| n.id), Some(sibling));
    assert_eq!(d.appearance_owner(d.node(sibling).unwrap()).id, owner);
}

/// Annotators share the engine fallback when a selected frame lacks the active stroke index.
#[test]
fn review6_frame_annotator_resolves_selection_wide_rows() {
    use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, StrokeLayer, TextKind, TextObject};
    let (mut d, a) = doc_with_rect();
    let b = d.alloc_id();
    let make = |id, lower: bool| {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
        let grad = |angle| {
            let mut g = GradientPaint::new(Gradient::default());
            g.angle = angle;
            AppearanceItem::Stroke(StrokeLayer::new(Paint::Gradient(Box::new(g)), 3.0))
        };
        let mut ap = Appearance::default();
        if lower {
            ap.items.push(grad(15.0));
        }
        ap.items.push(grad(70.0));
        t.type_path_paint = Some(Box::new(ap));
        Node::new(id, NodeKind::Text(Box::new(t)))
    };
    *d.node_mut(a).unwrap() = make(a, true);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, make(b, false)).unwrap();
    let mut selection = Selection::default();
    selection.set_type_paths([a, b]);
    let paint = paint();
    let mut context = cx(&d, &selection, &paint);
    context.fill_active = false;
    context.appearance_item = Some(1);
    // Row 1 is absent on B, so both tool and command use the top stroke.
    assert_eq!(super::paint_item(&context), None);
    context.appearance_item = Some(0);
    assert_eq!(super::paint_item(&context), Some(0));
    context.appearance_item = Some(99);
    assert_eq!(super::paint_item(&context), None);
}

#[test]
fn explicit_gradient_member_target_accepts_a_click_on_its_own_art() {
    let (d, mut s, _, _) = compound_with_gradient_member();
    let member = s.objects[0];
    s.target = Some(member);
    let p = paint();
    let mut context = cx(&d, &s, &p);
    // The member's own fill row is the active Appearance row.
    context.appearance_item = d.node(member).unwrap().appearance.items.iter().position(|it| it.is_fill());
    assert!(context.appearance_item.is_some());
    assert_eq!(selected_paint_at(&context, Point::new(150.0, 150.0)).map(|n| n.id), Some(member));
    assert!(selected_paint_at(&context, Point::new(270.0, 150.0)).is_none(), "a click on the sibling member is refused");
}

#[test]
fn review_explicit_gradient_member_target_does_not_accept_its_sibling() {
    let (d, mut s, owner, _) = compound_with_gradient_member();
    let p = paint();
    let sibling_at = Point::new(270.0, 150.0);
    assert_eq!(selected_paint_at(&cx(&d, &s, &p), sibling_at).map(|n| n.id), Some(owner));
    s.target = s.objects.first().copied();
    assert!(selected_paint_at(&cx(&d, &s, &p), sibling_at).is_none());
}
