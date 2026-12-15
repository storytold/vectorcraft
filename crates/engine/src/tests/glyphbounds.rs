//! Align panel menu › Align to Glyph Bounds (#4231): with Point Text or Area Text on, Align and
//! Distribute measure that kind of type by the ink of its glyphs instead of its em box or frame.

use std::sync::Arc;

use craft_geom::{FillRule, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn id(v: Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A document with a 50 pt square at (10, 10), lowercase "ace" (no ascenders or descenders, so
/// its ink sits inside its em box) as point type with its baseline at (100, 300), and as area
/// type in a 200 × 100 pt frame at (100, 350); Align to Glyph Bounds set as `point` and `area`.
fn doc(point: bool, area: bool) -> (Session, NodeId, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let square = id(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})));
    let pt = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 48, "text": "ace"})));
    let ar = id(run(&mut s, "text.create", json!({"x": 100, "y": 350, "size": 48, "area": {"width": 200, "height": 100}, "text": "ace"})));
    run(&mut s, "prefs.set", json!({"values": {"alignGlyphBoundsPoint": point, "alignGlyphBoundsArea": area}}));
    (s, square, pt, ar)
}

/// The em box (point type) or frame (area type): what Align measures by default.
fn em(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// The ink of the type's glyphs on the page.
fn ink(s: &Session, id: NodeId) -> Rect {
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ink_bounds().unwrap())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn node_mut(s: &mut Session, id: NodeId) -> &mut Node {
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap()
}

#[test]
fn optical_center_aligns_the_enclosed_triangle_area_only_when_enabled() {
    for optical in [false, true] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        assert!(!s.prefs.align_optical_centers);
        let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 L60 0 L0 90 Z"})));
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        if optical {
            run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
        }
        run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
        let bounds = em(&s, triangle);
        let center = bounds.center();
        let (expected_x, expected_y) = if optical { (310.0, 315.0) } else { (300.0, 300.0) };
        assert!(close(center.x, expected_x) && close(center.y, expected_y), "{optical}: {bounds:?}");
        run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
        assert_eq!(em(&s, triangle), bounds);

        run(&mut s, "object.align", json!({"horizontal": "left", "to": "artboard"}));
        assert!(close(em(&s, triangle).x0, 0.0));
    }
}

#[test]
fn optical_center_skips_unpainted_paths_and_uses_bounds_when_all_objects_fall_back() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 L60 0 L0 90 Z"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let center = em(&s, triangle).center();
    assert!(close(center.x, 300.0) && close(center.y, 300.0), "{center:?}");

    let rectangle = id(run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20})));
    run(&mut s, "paint.setFill", json!({"color": "#000000", "opacity": 0}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "opacity": 0}));
    let collective = em(&s, triangle).union(em(&s, rectangle)).center();
    run(&mut s, "select.set", json!({"ids": [triangle.0, rectangle.0]}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "selection"}));
    for object in [triangle, rectangle] {
        assert!(em(&s, object).center().distance(collective) < 1e-6);
    }

    run(&mut s, "paint.setFill", json!({"ids": [rectangle.0], "color": "#000000", "opacity": 100}));
    let guide = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 V90 Z"})));
    run(&mut s, "paint.setFill", json!({"color": "#000000", "opacity": 100}));
    run(&mut s, "select.set", json!({"ids": [triangle.0, rectangle.0, guide.0]}));
    let group = id(run(&mut s, "object.group", json!({})));
    let node = node_mut(&mut s, guide);
    let NodeKind::Path { guide, .. } = &mut node.kind else { panic!("expected path") };
    *guide = true;
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let center = em(&s, rectangle).center();
    assert!(close(center.x, 300.0) && close(center.y, 300.0), "{center:?}");
    assert!(em(&s, group).center().distance(center) > 1.0);
}

#[test]
fn optical_center_counts_open_members_when_the_group_fills_them() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let open = id(run(&mut s, "path.create", json!({"d": "M0 0 L60 0 L0 90"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = id(run(&mut s, "object.group", json!({})));
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    node_mut(&mut s, group).appearance = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, black.clone(), 1.0).into();
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let center = em(&s, open).center();
    assert!(close(center.x, 300.0) && close(center.y, 300.0), "{center:?}");

    node_mut(&mut s, group).appearance.set_fill(black);
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let bounds = em(&s, open);
    assert!(close(bounds.x0 + 20.0, 300.0) && close(bounds.y0 + 30.0, 300.0), "{bounds:?}");
}

#[test]
fn optical_center_uses_ancestor_paint_for_a_selected_member() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let member = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let inner = id(run(&mut s, "object.group", json!({})));
    let outer = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});

    run(&mut s, "object.align", align.clone());
    let before = em(&s, member);
    let artboard_center = before.center();
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    node_mut(&mut s, outer).appearance.set_stroke(black.clone());
    run(&mut s, "object.align", align.clone());
    let after = em(&s, member);
    let centroid = craft_geom::Point::new(after.x0 + after.width() / 3.0, after.y0 + after.height() / 3.0);
    assert!(centroid.distance(artboard_center) < 1e-6, "{before:?} -> {after:?}");

    node_mut(&mut s, outer).opacity = 0.0;
    run(&mut s, "object.align", align.clone());
    assert!(em(&s, member).center().distance(artboard_center) < 1e-6);

    let layer = s.doc().unwrap().doc.layer_of(member).unwrap();
    node_mut(&mut s, layer).appearance.set_fill(black);
    let NodeKind::Path { path, .. } = &mut node_mut(&mut s, member).kind else { panic!("expected path") };
    path.subpaths[0].closed = false;
    for selected in [member, inner] {
        run(&mut s, "select.set", json!({"ids": [selected.0]}));
        run(&mut s, "object.align", align.clone());
        assert!(em(&s, member).center().distance(after.center()) < 1e-6);
    }
}

#[test]
fn optical_center_aligns_filled_member_inside_clipping_group() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let member = id(run(&mut s, "path.create", json!({"d": "M100 100 H160 L100 190 Z"})));
    run(&mut s, "paint.setFill", json!({"color": "#000000"}));
    let clip = id(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 580, "height": 580})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [member.0, clip.0]}));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));

    let bounds = em(&s, member);
    assert!(close(bounds.x0 + bounds.width() / 3.0, 300.0) && close(bounds.y0 + bounds.height() / 3.0, 300.0), "{bounds:?}");
}

#[test]
fn optical_center_ignores_transparent_gradient_paint() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let member = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = id(run(&mut s, "object.group", json!({})));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    run(&mut s, "object.align", align.clone());
    let reference = em(&s, member);
    let gradient = |opacity| {
        let mut first = GradientStop::new(0.0, Color::BLACK);
        first.opacity = opacity;
        let mut last = GradientStop::new(1.0, Color::WHITE);
        last.opacity = 0.0;
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![first, last]))))
    };
    for painted in [group, member] {
        node_mut(&mut s, painted).appearance.set_fill(gradient(0.0));
        run(&mut s, "object.align", align.clone());
        assert!(em(&s, member).center().distance(reference.center()) < 1e-6, "transparent fill on {painted:?}");
        node_mut(&mut s, painted).appearance.set_fill(gradient(0.5));
        run(&mut s, "object.align", align.clone());
        let bounds = em(&s, member);
        let centroid = craft_geom::Point::new(bounds.x0 + bounds.width() / 3.0, bounds.y0 + bounds.height() / 3.0);
        assert!(centroid.distance(reference.center()) < 1e-6, "visible fill on {painted:?}: {bounds:?}");
        node_mut(&mut s, painted).appearance.set_fill(Paint::None);
        run(&mut s, "object.align", align.clone());
    }

    let NodeKind::Path { path, .. } = &mut node_mut(&mut s, member).kind else { panic!("expected path") };
    path.subpaths[0].closed = true;
    node_mut(&mut s, member).appearance.set_stroke(gradient(0.0));
    run(&mut s, "object.align", align);
    assert!(em(&s, member).center().distance(reference.center()) < 1e-6);
}

#[test]
fn optical_center_counts_brush_art_independent_of_stroke_paint() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let member = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    let mut gradient = Gradient::default();
    for stop in &mut gradient.stops {
        stop.opacity = 0.0;
    }
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    node_mut(&mut s, member).appearance.set_fill(Paint::None);
    let group = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    for painted in [member, group] {
        let appearance = &mut node_mut(&mut s, painted).appearance;
        appearance.set_stroke(paint.clone());
        let stroke = appearance.stroke_mut().unwrap();
        stroke.width = 1.0;
        stroke.brush = Some("Tapered Stroke".into());
        run(&mut s, "object.align", align.clone());
        let b = em(&s, member);
        let center = craft_geom::Point::new(b.x0 + b.width() / 3.0, b.y0 + b.height() / 3.0);
        assert!(center.distance(craft_geom::Point::new(300.0, 300.0)) < 1e-6, "{painted:?}: {b:?}");
        node_mut(&mut s, painted).appearance.set_stroke(Paint::None);
    }
}

#[test]
fn optical_center_counts_pattern_paint() {
    use vectorcraft_doc::{PatternDef, pattern::pattern_paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let member = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    run(&mut s, "object.align", align.clone());
    let target = em(&s, member).center();
    node_mut(&mut s, group).appearance.set_fill(pattern_paint("Test tile"));
    run(&mut s, "object.align", align.clone());
    let painted = em(&s, member);
    assert!(painted.center().distance(target) > 1.0, "the missing pattern draws a mark");

    let mut tile = node_mut(&mut s, member).clone();
    tile.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    tile.id = doc.alloc_id();
    doc.patterns.push(PatternDef::new("Test tile", vec![Arc::new(tile)]));
    run(&mut s, "object.align", align);
    assert!(em(&s, member).center().distance(painted.center()) < 1e-6, "the tile has artwork");
}

#[test]
fn optical_center_keeps_painted_groups_within_the_outline_budget() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));

    // The coincident edges fit the sweep budget once per member. Counting every member again
    // for the group's paint exceeds it.
    let triangles: Vec<_> = (0..550).map(|_| id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"}))).0).collect();
    run(&mut s, "select.set", json!({"ids": triangles}));
    let inner = id(run(&mut s, "object.group", json!({})));
    let open = id(run(&mut s, "path.create", json!({"d": "M100 0 H160 L100 90"})));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "select.set", json!({"ids": [inner.0, open.0]}));
    let group = id(run(&mut s, "object.group", json!({})));

    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let before = em(&s, inner);
    assert!(close(before.x0 + 20.0, 300.0) && close(before.y0 + 30.0, 300.0), "{before:?}");

    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    node_mut(&mut s, inner).appearance.set_fill(black.clone());
    node_mut(&mut s, group).appearance.set_fill(black);
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let after = em(&s, inner);
    // The outer group alone paints the second triangle. Equal areas put the centroid midway.
    assert!(close(before.x0 - after.x0, 50.0) && close(before.y0, after.y0), "{before:?} -> {after:?}");
}

#[test]
fn optical_center_keeps_fill_rules_for_coincident_outlines() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let path = json!({"d": "M0 0 H90 V90 H0 Z M50 20 H80 V50 H50 Z"});
    let first = id(run(&mut s, "path.create", path.clone()));
    let second = id(run(&mut s, "path.create", path));
    for id in [first, second] {
        let NodeKind::Path { rule, .. } = &mut node_mut(&mut s, id).kind else { panic!("expected path") };
        *rule = FillRule::EvenOdd;
    }
    run(&mut s, "select.set", json!({"ids": [first.0, second.0]}));
    let group = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(em(&s, group).center().x > 301.0);

    let NodeKind::Path { rule, .. } = &mut node_mut(&mut s, second).kind else { panic!("expected path") };
    *rule = FillRule::NonZero;
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(close(em(&s, group).center().x, 300.0));
}

#[test]
fn optical_center_skips_glyphs_without_paint() {
    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let letter = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    let text = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    let node = node_mut(&mut s, text);
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    let mut unpainted = t.runs[0].clone();
    unpainted.text = "WWW".into();
    let mut fill = GradientPaint::new(Gradient::new(GradientKind::Freeform, Gradient::default().stops));
    // Placed freeform gradients use their points' opacity, independently of the stored stops.
    let point = FreeformPoint { opacity: 0.0, ..FreeformPoint::new(craft_geom::Point::new(100.0, 300.0), Color::BLACK) };
    fill.freeform = Some(Freeform { points: vec![point], ..Freeform::default() });
    unpainted.style.fill = Paint::Gradient(Box::new(fill));
    unpainted.style.stroke = Paint::None;
    t.runs.push(unpainted);
    crate::cmd::typecmd::refresh_bounds(t);
    let left_before = em(&s, text).x0;
    let letter_before = em(&s, letter).x0;
    for object in [letter, text] {
        run(&mut s, "select.set", json!({"ids": [object.0]}));
        run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    }
    let text_move = em(&s, text).x0 - left_before;
    let letter_move = em(&s, letter).x0 - letter_before;
    assert!(close(text_move, letter_move), "{text_move} vs {letter_move}");

    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(close(em(&s, text).center().x, 300.0));

    let whole = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "LWWW", "color": "#000000"})));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    node_mut(&mut s, text).appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(close(em(&s, text).x0, em(&s, whole).x0));
}

#[test]
fn optical_center_aligns_underlined_text_the_same_with_group_paint() {
    use vectorcraft_color::{Color, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let text = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    let NodeKind::Text(t) = &mut node_mut(&mut s, text).kind else { panic!("expected text") };
    t.runs[0].style.underline = true;
    t.runs[0].style.fill = Paint::None;
    let group = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    let fill = Paint::solid(Color::BLACK);

    node_mut(&mut s, text).appearance.set_fill(fill.clone());
    run(&mut s, "object.align", align.clone());
    let own = em(&s, text).center();

    node_mut(&mut s, text).appearance.set_fill(Paint::None);
    node_mut(&mut s, group).appearance.set_fill(fill);
    run(&mut s, "object.align", align);
    let inherited = em(&s, text).center();
    assert!(own.distance(inherited) < 1e-6, "{own:?} vs {inherited:?}");
}

#[test]
fn optical_center_aligns_text_by_the_shape_of_its_ink() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let letter = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let ink_center = ink(&s, letter).center();
    // The upright leg and foot place the ink's balance point left and below its box center.
    assert!(ink_center.x > 301.0 && ink_center.y < 299.0, "{ink_center:?}");
}

#[test]
fn optical_center_subtracts_a_hole_from_the_surrounding_area() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    // The oppositely wound 30 × 30 cutout pulls the centroid away from (65, 35).
    let shape = id(run(&mut s, "path.create", json!({"d": "M0 0 H90 V90 H0 Z M50 20 V50 H80 V20 Z"})));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let bounds = em(&s, shape);
    assert!(close(bounds.x0 + 42.5, 300.0) && close(bounds.y0 + 46.25, 300.0), "{bounds:?}");
}

#[test]
fn optical_center_distribution_spaces_centroids_and_keeps_the_end_objects() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let first = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M100 0 L160 0 L100 90 Z"})));
    let last = id(run(&mut s, "shape.rectangle", json!({"x": 300, "y": 0, "width": 20, "height": 20})));
    let (left, right) = (em(&s, first), em(&s, last));
    run(&mut s, "select.set", json!({"ids": [triangle.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = id(run(&mut s, "object.group", json!({})));
    node_mut(&mut s, group).appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    run(&mut s, "select.set", json!({"ids": [first.0, triangle.0, last.0]}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "object.distribute", json!({"horizontal": "center"}));
    let mid = (left.center().x + right.center().x) / 2.0;
    assert!(close(em(&s, triangle).x0 + 20.0, mid));
    assert_eq!((em(&s, first), em(&s, last)), (left, right));
}

/// Aligns `ids` to the left and the top of the selection (the square is left and above them).
fn align_top_left(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
    run(s, "object.align", json!({"horizontal": "left"}));
    run(s, "object.align", json!({"vertical": "top"}));
}

#[test]
fn glyph_ink_sits_inside_the_em_box_of_lowercase_type() {
    let (s, _, pt, ar) = doc(false, false);
    for t in [pt, ar] {
        let (e, i) = (em(&s, t), ink(&s, t));
        assert!(i.y0 > e.y0 + 1.0 && i.x0 > e.x0, "{t:?}: ink {i:?} inside {e:?}");
    }
}

#[test]
fn point_text_aligns_by_its_glyphs_with_point_text_on() {
    for on in [false, true] {
        let (mut s, square, pt, _) = doc(on, false);
        align_top_left(&mut s, &[square, pt]);
        let r = if on { ink(&s, pt) } else { em(&s, pt) };
        assert!(close(r.x0, 10.0) && close(r.y0, 10.0), "Point Text {on}: {r:?}");
        // The square stays where it is: it is the selection's top-left.
        assert_eq!(em(&s, square), Rect::new(10.0, 10.0, 60.0, 60.0));
    }
}

#[test]
fn area_text_aligns_by_its_glyphs_with_area_text_on() {
    for on in [false, true] {
        let (mut s, square, _, ar) = doc(false, on);
        align_top_left(&mut s, &[square, ar]);
        let r = if on { ink(&s, ar) } else { em(&s, ar) };
        assert!(close(r.x0, 10.0) && close(r.y0, 10.0), "Area Text {on}: {r:?}");
    }
}

/// Point Text leaves area type measured by its frame, and Area Text leaves point type measured
/// by its em box.
#[test]
fn the_two_toggles_are_independent() {
    let (mut s, square, _, ar) = doc(true, false);
    align_top_left(&mut s, &[square, ar]);
    let r = em(&s, ar);
    assert!(close(r.x0, 10.0) && close(r.y0, 10.0), "area type by its frame: {r:?}");
    let (mut s, square, pt, _) = doc(false, true);
    align_top_left(&mut s, &[square, pt]);
    let r = em(&s, pt);
    assert!(close(r.x0, 10.0) && close(r.y0, 10.0), "point type by its em box: {r:?}");
}

/// Distribute measures type by its glyphs too: the point type's ink left edge lands halfway
/// between the two squares' left edges.
#[test]
fn distribute_spaces_point_text_by_its_glyphs() {
    for on in [false, true] {
        let (mut s, square, pt, _) = doc(on, false);
        let far = id(run(&mut s, "shape.rectangle", json!({"x": 410, "y": 10, "width": 50, "height": 50})));
        run(&mut s, "select.set", json!({"ids": [square.0, pt.0, far.0]}));
        run(&mut s, "object.distribute", json!({"horizontal": "left"}));
        let r = if on { ink(&s, pt) } else { em(&s, pt) };
        assert!(close(r.x0, 210.0), "Point Text {on}: {r:?}");
    }
}
