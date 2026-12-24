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
fn optical_center_skips_unpainted_paths() {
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
    run(&mut s, "paint.setFill", json!({"color": "#000000", "opacity": 100}));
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
fn optical_center_uses_collective_bounds_when_all_objects_fall_back() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let large = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 90})));
    let small = id(run(&mut s, "shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [large.0, small.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#000000", "opacity": 0}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "opacity": 0}));
    let (large_bounds, small_bounds) = (em(&s, large), em(&s, small));
    let collective = large_bounds.union(small_bounds).center();
    let align = json!({"horizontal": "center", "to": "selection"});
    run(&mut s, "object.align", align.clone());
    for object in [large, small] {
        assert!(close(em(&s, object).center().x, collective.x));
    }

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    for object in [large, small] {
        assert!(close(em(&s, object).center().x, 300.0));
    }

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.key", json!({"id": small.0}));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "key"}));
    for object in [large, small] {
        assert!(close(em(&s, object).center().x, small_bounds.center().x));
    }

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "paint.setFill", json!({"ids": [small.0], "color": "#000000", "opacity": 100}));
    let weighted =
        (large_bounds.center().x * large_bounds.area() + small_bounds.center().x * small_bounds.area()) / (large_bounds.area() + small_bounds.area());
    run(&mut s, "object.align", align);
    for object in [large, small] {
        assert!(close(em(&s, object).center().x, weighted));
    }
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
fn optical_center_counts_resolved_brush_art() {
    use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};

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
        for (brush, base, draws) in [
            (None, paint.clone(), false),
            (Some("3 pt. Round"), paint.clone(), false),
            (Some("Bristle Round"), paint.clone(), false),
            (Some("Tapered Stroke"), paint.clone(), true),
            (Some("Missing brush"), paint.clone(), false),
            (Some("3 pt. Round"), Paint::solid(Color::BLACK), true),
            (Some("Bristle Round"), Paint::solid(Color::BLACK), true),
            (Some("Missing brush"), Paint::solid(Color::BLACK), true),
        ] {
            node_mut(&mut s, painted).appearance.set_stroke(base);
            let stroke = node_mut(&mut s, painted).appearance.stroke_mut().unwrap();
            stroke.width = 1.0;
            stroke.brush = brush.map(Into::into);
            run(&mut s, "object.align", align.clone());
            let b = em(&s, member);
            let center = if draws { craft_geom::Point::new(b.x0 + b.width() / 3.0, b.y0 + b.height() / 3.0) } else { b.center() };
            assert!(center.distance(craft_geom::Point::new(300.0, 300.0)) < 1e-6, "{painted:?}, {brush:?}: {b:?}");
        }
        node_mut(&mut s, painted).appearance.set_stroke(Paint::None);
    }
}

#[test]
fn optical_center_counts_stopless_freeform_brush_paint() {
    use craft_geom::Point;
    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let first = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})));
    let last = id(run(&mut s, "shape.rectangle", json!({"x": 500, "y": 0, "width": 20, "height": 20})));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M100 0 H160 L100 90 Z"})));
    node_mut(&mut s, triangle).appearance.set_fill(Paint::None);
    let group = id(run(&mut s, "object.group", json!({})));
    let middle = (em(&s, first).center().x + em(&s, last).center().x) / 2.0;

    let freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
    let transparent_point = FreeformPoint { opacity: 0.0, ..FreeformPoint::new(Point::ZERO, Color::BLACK) };
    let mut explicit = freeform.clone();
    explicit.freeform = Some(Freeform { points: vec![transparent_point], ..Default::default() });
    let mut empty_points = freeform.clone();
    empty_points.freeform = Some(Freeform::default());
    let mut transparent_stop = GradientStop::new(0.0, Color::BLACK);
    transparent_stop.opacity = 0.0;
    let transparent_stops = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![transparent_stop]));
    let linear = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]));
    let cases = [
        (freeform, true, "automatic points without stops"),
        (empty_points, true, "explicit empty point list"),
        (explicit, false, "transparent explicit point"),
        (transparent_stops, false, "transparent stop"),
        (linear, false, "stopless linear gradient"),
    ];
    for painted in [triangle, group] {
        for brush in [Some("3 pt. Round"), Some("Bristle Round"), Some("Missing brush"), None] {
            for (gradient, draws, case) in &cases {
                let appearance = &mut node_mut(&mut s, painted).appearance;
                appearance.set_stroke(Paint::Gradient(Box::new(gradient.clone())));
                let stroke = appearance.stroke_mut().unwrap();
                stroke.width = 1.0;
                stroke.brush = brush.map(Into::into);
                let center = |s: &Session| {
                    let b = em(s, triangle);
                    if *draws { b.x0 + b.width() / 3.0 } else { b.center().x }
                };
                run(&mut s, "select.set", json!({"ids": [triangle.0]}));
                run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
                assert!(close(center(&s), 300.0), "align {painted:?}, {brush:?}, {case}: {}", center(&s));
                run(&mut s, "select.set", json!({"ids": [first.0, triangle.0, last.0]}));
                run(&mut s, "object.distribute", json!({"horizontal": "center"}));
                assert!(close(center(&s), middle), "distribute {painted:?}, {brush:?}, {case}: {}", center(&s));
            }
        }
        node_mut(&mut s, painted).appearance.set_stroke(Paint::None);
    }
}

#[test]
fn optical_center_skips_unpainted_brush_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, PatternBrush, Scatter};
    use vectorcraft_color::{Color, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let source = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    node_mut(&mut s, triangle).appearance.set_fill(Paint::None);
    node_mut(&mut s, triangle).appearance.set_stroke(Paint::solid(Color::BLACK));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    let target = craft_geom::Point::new(300.0, 300.0);
    for (case, painted, visible, opacity, grouped, draws) in [
        ("unpainted root", false, true, 1.0, false, false),
        ("hidden descendant", true, false, 1.0, true, false),
        ("transparent root", true, true, 0.0, false, false),
        ("visible descendant", true, true, 1.0, true, true),
        ("hidden root", true, false, 1.0, false, true),
    ] {
        let art = node_mut(&mut s, source);
        art.appearance.set_stroke(Paint::None);
        art.appearance.set_fill(if painted { Paint::solid(Color::BLACK) } else { Paint::None });
        art.visible = visible;
        art.opacity = opacity;
        let art = if grouped { Node::group(NodeId(0), vec![Arc::new(art.clone())]) } else { art.clone() };
        let mut end_tile = art.clone();
        end_tile.visible = true;
        end_tile.opacity = 1.0;
        end_tile.appearance.set_fill(Paint::solid(Color::BLACK));
        let brushes = [
            Brush { name: "Art".into(), kind: BrushKind::Art(ArtBrush { art: art.clone(), ..Default::default() }) },
            Brush { name: "Scatter".into(), kind: BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }) },
            Brush { name: "Pattern".into(), kind: BrushKind::Pattern(PatternBrush { side: art, end: Some(end_tile), ..Default::default() }) },
        ];
        vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &brushes);
        for brush in &brushes {
            node_mut(&mut s, triangle).appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
            run(&mut s, "object.align", align.clone());
            let bounds = em(&s, triangle);
            let center =
                if draws { craft_geom::Point::new(bounds.x0 + bounds.width() / 3.0, bounds.y0 + bounds.height() / 3.0) } else { bounds.center() };
            assert!(center.distance(target) < 1e-6, "{} with {case}: {bounds:?}", brush.name);
        }
    }
}

#[test]
fn optical_center_counts_only_placed_pattern_brush_corners() {
    use std::f64::consts::TAU;
    use std::fmt::Write as _;
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    use vectorcraft_color::{Color, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let source = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let mut corner = node_mut(&mut s, source).clone();
    corner.appearance.set_fill(Paint::solid(Color::BLACK));
    corner.appearance.set_stroke(Paint::None);
    let mut side = corner.clone();
    side.appearance.set_fill(Paint::None);
    let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: Some(corner.clone()), inner_corner: Some(corner), ..Default::default() });
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[Brush { name: "Corners".into(), kind }]);

    let mut polygon = String::new();
    for i in 0..13 {
        let angle = TAU * f64::from(i) / 13.0;
        let (sin, cos) = angle.sin_cos();
        let command = if i == 0 { 'M' } else { 'L' };
        write!(polygon, "{command}{} {} ", 100.0 * cos, 100.0 * sin).unwrap();
    }
    polygon.push('Z');
    let target = craft_geom::Point::new(300.0, 300.0);
    // The open segment extends the bounds past the square's centroid.
    for (d, square) in [(polygon.as_str(), false), ("M0 0 H100 V100 H0 Z M150 40 L200 60", true)] {
        let path = id(run(&mut s, "path.create", json!({"d": d})));
        let node = node_mut(&mut s, path);
        node.appearance.set_fill(Paint::None);
        node.appearance.set_stroke(Paint::solid(Color::BLACK));
        let stroke = node.appearance.stroke_mut().unwrap();
        stroke.width = 1.0;
        stroke.brush = Some("Corners".into());
        run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
        let bounds = em(&s, path);
        let center = if square { craft_geom::Point::new(bounds.x0 + 50.0, bounds.y0 + 50.0) } else { bounds.center() };
        assert!(center.distance(target) < 1e-6, "square={square}: {bounds:?}");
    }
}

#[test]
fn optical_center_uses_fallback_for_unplaceable_pattern_brush_corner() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let source = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let mut inner = node_mut(&mut s, source).clone();
    inner.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let mut side = inner.clone();
    side.appearance.set_fill(Paint::None);
    let vertical = PathData::new(vec![SubPath::polyline(&[Point::ZERO, Point::new(0.0, 10.0)], false)]);
    let outer = Node::path(NodeId(0), vertical, Appearance::basic(Paint::None, Paint::None, 0.0));
    let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: Some(outer), inner_corner: Some(inner), ..Default::default() });
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[Brush { name: "Corner fallback".into(), kind }]);

    // Every turn of this triangle uses the outer corner.
    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Corner fallback".into());
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));

    let bounds = em(&s, triangle);
    let centroid = Point::new(bounds.x0 + bounds.width() / 3.0, bounds.y0 + bounds.height() / 3.0);
    assert!(centroid.distance(Point::new(300.0, 300.0)) < 1e-6, "{bounds:?}");
}

#[test]
fn optical_center_uses_bounds_for_unplaceable_pattern_brush_side() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let source = id(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let mut corner = node_mut(&mut s, source).clone();
    corner.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let vertical = PathData::new(vec![SubPath::polyline(&[Point::ZERO, Point::new(0.0, 10.0)], false)]);
    let side = Node::path(NodeId(0), vertical, Appearance::basic(Paint::None, Paint::None, 0.0));
    let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: Some(corner.clone()), inner_corner: Some(corner), ..Default::default() });
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[Brush { name: "Vertical side".into(), kind }]);

    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Vertical side".into());
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));

    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(Point::new(300.0, 300.0)) < 1e-6, "{bounds:?}");
}

#[test]
fn optical_center_uses_bounds_for_unplaceable_art_brush() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Direction};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let horizontal = PathData::new(vec![SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0)], false)]);
    let art = Node::path(NodeId(0), horizontal, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let kind = BrushKind::Art(ArtBrush { art, direction: Direction::TopToBottom, ..Default::default() });
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[Brush { name: "Top to bottom".into(), kind }]);

    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Top to bottom".into());
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));

    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(Point::new(300.0, 300.0)) < 1e-6, "{bounds:?}");
}

#[test]
fn optical_center_uses_bounds_for_scatter_brush_art_without_bounds() {
    use craft_geom::{PathData, Point};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let art = Node::path(NodeId(0), PathData::new(vec![]), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[Brush { name: "Empty scatter".into(), kind }]);

    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Empty scatter".into());
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));

    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(Point::new(300.0, 300.0)) < 1e-6, "{bounds:?}");
}

#[test]
fn optical_center_uses_bounds_when_scatter_spacing_places_no_copy() {
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brush = |name: &str, spacing: f64| Brush {
        name: name.into(),
        kind: BrushKind::Scatter(Scatter { art: art.clone(), spacing: (spacing, spacing), ..Default::default() }),
    };
    // The first copy sits half a step along the path: 500 pt with a 10,000% spacing, past the end of
    // the 258 pt outline, and 5 pt with 100%.
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[brush("Sparse", 10000.0), brush("Dense", 100.0)]);

    let triangle = |s: &mut Session, brush: &str| {
        let triangle = id(run(s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
        let node = node_mut(s, triangle);
        node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        node.appearance.stroke_mut().unwrap().brush = Some(brush.into());
        run(s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
        em(s, triangle)
    };

    let sparse = triangle(&mut s, "Sparse");
    assert!(sparse.center().distance(Point::new(300.0, 300.0)) < 1e-6, "{sparse:?}");
    let dense = triangle(&mut s, "Dense");
    assert!(dense.center().distance(Point::new(300.0, 300.0)) > 1.0, "{dense:?}");
}

#[test]
fn optical_center_uses_bounds_for_sparse_scatter_with_an_effect_on_an_unpainted_fill() {
    use craft_geom::{Point, shapes};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brush = Brush { name: "Sparse".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (10000.0, 10000.0), ..Default::default() }) };
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[brush]);

    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Sparse".into());
    node.appearance.fill_mut().unwrap().effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard", "bounds": "geometric"}));

    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(Point::new(300.0, 300.0)) < 1e-6, "{bounds:?}");
}

#[test]
fn optical_center_counts_sparse_scatter_inside_a_group_with_a_visible_effect() {
    use craft_geom::{Point, shapes};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let brush = Brush { name: "Sparse".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (10000.0, 10000.0), ..Default::default() }) };
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[brush]);

    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 V90 L60 0 Z"})));
    let node = node_mut(&mut s, triangle);
    node.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    node.appearance.stroke_mut().unwrap().brush = Some("Sparse".into());
    let group = id(run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [triangle.0]}));

    let target = Point::new(300.0, 300.0);
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard", "bounds": "geometric"});
    run(&mut s, "object.align", align.clone());
    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(target) < 1e-6, "{bounds:?}");

    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 60.0, "joins": "round"}), visible: true };
    node_mut(&mut s, group).appearance.effects.push(offset);
    run(&mut s, "object.align", align);
    let bounds = em(&s, triangle);
    assert!(bounds.center().distance(target) > 1.0, "{bounds:?}");
}

#[test]
fn optical_center_counts_brush_text_frame_paint() {
    use craft_geom::{Point, shapes};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, PatternBrush, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, Effect, TextKind, TextObject};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    let shape = node_mut(&mut s, triangle);
    shape.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let frame = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut text = TextObject::point(Point::ZERO, "a", CharStyle { fill: Paint::None, stroke: Paint::None, ..Default::default() });
    text.kind = TextKind::Area { frame: frame.clone() };
    let side = Node::path(NodeId(2), frame, Appearance::basic(Paint::None, Paint::None, 0.0));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    let target = Point::new(300.0, 300.0);
    let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut transparent = fill.clone();
    transparent.fill_mut().unwrap().opacity = 0.0;
    let mut rasterized = transparent.clone();
    rasterized.effects.push(Effect { id: vectorcraft_render::effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true });
    for (case, appearance, draws) in [
        ("no frame paint", None, false),
        ("transparent frame fill", Some(transparent), false),
        ("white Rasterize on a transparent frame", Some(rasterized), true),
        ("painted frame fill", Some(fill), true),
        ("painted frame stroke", Some(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)), true),
    ] {
        text.type_path_paint = appearance.map(Box::new);
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let brushes = [
            Brush { name: "Scatter frame".into(), kind: BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }) },
            Brush {
                name: "Pattern corner frame".into(),
                kind: BrushKind::Pattern(PatternBrush { side: side.clone(), outer_corner: Some(art.clone()), ..Default::default() }),
            },
            Brush { name: "Art frame".into(), kind: BrushKind::Art(ArtBrush { art: art.clone(), ..Default::default() }) },
            Brush { name: "Pattern side frame".into(), kind: BrushKind::Pattern(PatternBrush { side: art, ..Default::default() }) },
        ];
        vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &brushes);
        for (brush, draws) in brushes.iter().zip([draws, draws, false, false]) {
            node_mut(&mut s, triangle).appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
            run(&mut s, "object.align", align.clone());
            let bounds = em(&s, triangle);
            let center = if draws { Point::new(bounds.x0 + bounds.width() / 3.0, bounds.y0 + bounds.height() / 3.0) } else { bounds.center() };
            assert!(center.distance(target) < 1e-6, "{} with {case}: {bounds:?}", brush.name);
        }
    }
}

fn assert_brush_art_center(s: &mut Session, cases: impl IntoIterator<Item = (vectorcraft_doc::Node, bool, &'static str)>) {
    use craft_geom::{Point, shapes};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, PatternBrush, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    run(s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let triangle = id(run(s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    node_mut(s, triangle).appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let side = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    for (art, draws, case) in cases {
        let keeps_art = !matches!(art.kind, NodeKind::Text(_));
        let brushes = [
            (BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }), draws, "scatter"),
            (BrushKind::Pattern(PatternBrush { side: side.clone(), outer_corner: Some(art.clone()), ..Default::default() }), draws, "pattern corner"),
            (BrushKind::Art(ArtBrush { art: art.clone(), ..Default::default() }), draws && keeps_art, "art"),
            (BrushKind::Pattern(PatternBrush { side: art, ..Default::default() }), draws && keeps_art, "pattern side"),
        ];
        vectorcraft_brush::store(
            Arc::make_mut(&mut s.doc_mut().unwrap().doc),
            &brushes.iter().map(|(kind, _, name)| Brush { name: (*name).into(), kind: kind.clone() }).collect::<Vec<_>>(),
        );
        for (_, draws, name) in brushes {
            node_mut(s, triangle).appearance.stroke_mut().unwrap().brush = Some(name.into());
            run(s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
            let b = em(s, triangle);
            let center = if draws { Point::new(b.x0 + b.width() / 3.0, b.y0 + b.height() / 3.0) } else { b.center() };
            assert!(center.distance(Point::new(300.0, 300.0)) < 1e-6, "{name} with {case}: {b:?}");
        }
    }
}

#[test]
fn optical_center_counts_brush_inline_graphics() {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{Appearance, Symbol};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (name, fill) in [("Empty", Paint::None), ("Painted", Paint::solid(Color::BLACK))] {
        let art = Node::path(NodeId(3), rect.clone(), Appearance::basic(fill, Paint::None, 0.0));
        doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let inline_node = |name| {
        let style = CharStyle { fill: Paint::None, stroke: Paint::None, ..Default::default() };
        let mut text = TextObject::point(Point::ZERO, "", style.clone());
        text.runs = vec![TextRun::inline(InlineArt::new(name), style)];
        Node::new(NodeId(1), NodeKind::Text(Box::new(text)))
    };
    for (name, target) in [("One", "Painted"), ("Two", "One"), ("Three", "Two"), ("Four", "Three"), ("Cycle", "Cycle")] {
        doc.symbols.push(Symbol { name: name.into(), art: Arc::new(inline_node(target)), dynamic: false });
    }
    let cases = [("Missing", false), ("Empty", false), ("Cycle", false), ("Painted", true), ("Three", true), ("Four", false)]
        .map(|(name, draws)| (inline_node(name), draws, name));
    assert_brush_art_center(&mut s, cases);
}

#[test]
fn optical_center_counts_brush_color_glyphs() {
    use craft_geom::Point;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font, colr_family, colr_font};

    let _fonts = crate::adding_fonts();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let db = vectorcraft_text::FontDb::global();
    db.add_font(colr_font(true).unwrap());
    db.add_font(colour_bitmap_font(true).unwrap());
    let cases = [
        ("a", colr_family(true), false, "unpainted outline glyph"),
        ("", colr_family(true), false, "empty color-font text"),
        (&COLOUR_CHAR.to_string(), colr_family(true), true, "COLR glyph"),
        (&COLOUR_CHAR.to_string(), colour_bitmap_family(true), true, "bitmap glyph"),
    ]
    .map(|(string, family, draws, case)| {
        let style = CharStyle { font_family: family.into(), fill: Paint::None, stroke: Paint::None, ..Default::default() };
        let text = TextObject::point(Point::ZERO, string, style);
        (Node::new(NodeId(1), NodeKind::Text(Box::new(text))), draws, case)
    });
    assert_brush_art_center(&mut s, cases);
}

#[test]
fn optical_center_counts_brush_crop_marks() {
    use craft_geom::shapes;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Effect};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let cases = [(false, "hidden crop marks"), (true, "visible crop marks")].map(|(visible, case)| {
        let mut art = Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::None, Paint::None, 0.0));
        art.appearance.effects.push(Effect { id: vectorcraft_render::effects::CROP_MARKS.into(), params: json!({}), visible });
        (art, visible, case)
    });
    assert_brush_art_center(&mut s, cases);
}

#[test]
fn optical_center_counts_white_brush_rasterize_backgrounds() {
    use craft_geom::shapes;
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer};
    use vectorcraft_render::Renderer;
    use vectorcraft_render::effects::RASTERIZE;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let blank = Node::path(NodeId(100), path, Appearance::default());
    let rasterize = |background, visible| Effect { id: RASTERIZE.into(), params: json!({"background": background}), visible };
    let object = |background, visible| {
        let mut art = blank.clone();
        art.appearance.effects.push(rasterize(background, visible));
        art
    };
    let row = |paint, opacity, visible| {
        let mut art = blank.clone();
        let fill = FillLayer { opacity, visible, effects: vec![rasterize("white", true)], ..FillLayer::new(paint) };
        art.appearance.items.push(AppearanceItem::Fill(fill));
        art
    };
    let blank_paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    let mut container = Node::group(NodeId(101), vec![Arc::new(blank.clone())]);
    container.appearance.effects.push(rasterize("white", true));
    let cases = [
        (object("transparent", true), false, "transparent Rasterize"),
        (object("white", false), false, "hidden white Rasterize"),
        (row(Paint::None, 1.0, true), false, "Rasterize on a no-paint row"),
        (row(blank_paint.clone(), 1.0, false), false, "Rasterize on a hidden row"),
        (object("WHITE", true), true, "white object Rasterize"),
        (container, true, "white group Rasterize"),
        (row(blank_paint, 0.0, true), true, "white Rasterize around a transparent fill"),
    ];
    for (art, draws, case) in &cases {
        let mut doc = Document::new(30.0, 30.0);
        doc.insert(Some(doc.layers[0].id), 0, art.clone()).unwrap();
        let pixels = Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 30.0, 30.0), 1.0, false).pixels;
        assert_eq!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0), *draws, "{case}");
    }
    assert_brush_art_center(&mut s, cases);
}

#[test]
fn optical_center_counts_other_brush_effect_art() {
    use craft_geom::shapes;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect};
    use vectorcraft_render::effects::addons::halftone::HALFTONE;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let plugin_art = |name, paint: Paint| {
        let id = format!("test.engine.opticalBrush.{name}");
        let manifest = json!({"id": id, "name": name, "version": "1", "kind": "effect", "api": 2, "paintOutput": true, "params": {}});
        let output = json!({"objects": [{"path": path, "fills": [paint]}]});
        let wat = vectorcraft_plugins::wat::returning(&manifest.to_string(), &output.to_string());
        vectorcraft_plugins::registry::install_bytes(&wat::parse_str(wat).unwrap()).unwrap();
        format!("plugin.{id}")
    };
    let painted = plugin_art("painted", Paint::solid(Color::BLACK));
    let empty = plugin_art("empty", Paint::None);
    let cases = [
        (HALFTONE, json!({"frequency": 36, "clip": false}), false, "ordinary halftone without ink"),
        (HALFTONE, json!({"frequency": 36, "clip": false, "invert": true}), true, "inverted halftone"),
        (&painted, json!({}), true, "painted live effect"),
        (&empty, json!({}), false, "unpainted live effect"),
        ("plugin.test.engine.opticalBrush.missing", json!({}), false, "missing live effect"),
    ]
    .map(|(effect, params, draws, case)| {
        let mut art = Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::None, Paint::None, 0.0));
        art.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        (art, draws, case)
    });
    assert_brush_art_center(&mut s, cases);
}

#[test]
fn optical_center_alignment_uses_the_edited_brush_library() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let triangle = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    let mut gradient = Gradient::default();
    for stop in &mut gradient.stops {
        stop.opacity = 0.0;
    }
    let shape = node_mut(&mut s, triangle);
    shape.appearance.set_fill(Paint::None);
    shape.appearance.set_stroke(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
    let name = "Tapered Stroke";
    shape.appearance.stroke_mut().unwrap().brush = Some(name.into());
    let align = json!({"horizontal": "center", "to": "artboard"});
    run(&mut s, "object.align", align.clone());
    let bounds = em(&s, triangle);
    assert!(close(bounds.x0 + bounds.width() / 3.0, 300.0), "the resolved brush enables the centroid: {bounds:?}");

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let library = vectorcraft_brush::library(doc);
    let mut edited = library.clone();
    edited.iter_mut().find(|brush| brush.name == name).unwrap().name = "Renamed Brush".into();
    vectorcraft_brush::store(doc, &edited);
    run(&mut s, "object.align", align.clone());
    let bounds = em(&s, triangle);
    assert!(close(bounds.center().x, 300.0), "the unresolved brush falls back to bounds: {bounds:?}");

    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &library);
    run(&mut s, "object.align", align);
    let bounds = em(&s, triangle);
    assert!(close(bounds.x0 + bounds.width() / 3.0, 300.0), "the restored brush enables the centroid again: {bounds:?}");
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

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.patterns.push(PatternDef::new("Test tile", vec![]));
    run(&mut s, "object.align", align.clone());
    assert!(em(&s, member).center().distance(target) < 1e-6, "a defined pattern with no artwork draws nothing");

    // The canvas draws a tile that holds itself in gray where the tiles stop.
    for (fill, draws, case) in [(vectorcraft_color::Paint::None, false, "unpainted"), (pattern_paint("Test tile"), true, "self-referencing")] {
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let tile = Node::path(doc.alloc_id(), path, vectorcraft_doc::Appearance::basic(fill, vectorcraft_color::Paint::None, 0.0));
        doc.patterns[0] = PatternDef::new("Test tile", vec![Arc::new(tile)]);
        run(&mut s, "object.align", align.clone());
        let center = em(&s, member).center();
        let expected = if draws { painted.center() } else { target };
        assert!(center.distance(expected) < 1e-6, "{case} tile: {center:?}");
    }

    let mut tile = node_mut(&mut s, member).clone();
    tile.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    tile.id = doc.alloc_id();
    doc.patterns[0] = PatternDef::new("Test tile", vec![Arc::new(tile)]);
    run(&mut s, "object.align", align.clone());
    assert!(em(&s, member).center().distance(painted.center()) < 1e-6, "the tile has artwork");

    let flat = vectorcraft_color::Paint::Pattern { pattern: "Test tile".into(), xf: craft_geom::Affine::scale(0.0) };
    node_mut(&mut s, group).appearance.set_fill(flat);
    run(&mut s, "object.align", align);
    assert!(em(&s, member).center().distance(target) < 1e-6, "a pattern placed without an inverse draws nothing");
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
fn optical_center_uses_alignment_bounds_for_text_with_inline_graphics() {
    use craft_geom::shapes;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, Symbol};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 60.0));
    let art = Node::path(doc.alloc_id(), rect, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    doc.symbols.push(Symbol { name: "Inline block".into(), art: Arc::new(art), dynamic: false });
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    for inline_only in [true, false] {
        let text = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "A", "color": "#000000"})));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &doc.node(text).unwrap().kind else { panic!("expected text") };
        let mut t = t.as_ref().clone();
        let inline = TextRun::inline(InlineArt::new("Inline block"), t.runs[0].style.clone());
        if inline_only {
            t.runs.clear();
        }
        t.runs.push(inline);
        let mut t = doc.inline_resolved(&t).into_owned();
        crate::cmd::typecmd::refresh_bounds(&mut t);
        doc.node_mut(text).unwrap().kind = NodeKind::Text(Box::new(t));

        s.prefs.align_optical_centers = false;
        run(&mut s, "object.align", align.clone());
        let expected = em(&s, text).center();
        run(&mut s, "edit.undo", json!({}));
        s.prefs.align_optical_centers = true;
        run(&mut s, "object.align", align.clone());
        let center = em(&s, text).center();
        assert!(center.distance(expected) < 1e-6, "inline_only={inline_only}: {center:?} vs {expected:?}");
    }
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
fn optical_center_fallback_respects_glyph_bounds_for_reshaped_text() {
    for (point, area) in [(true, false), (false, true)] {
        let (mut s, first, point_text, area_text) = doc(point, area);
        let text = if point { point_text } else { area_text };
        run(&mut s, "prefs.set", json!({"values": {"alignOpticalCenters": true, "usePreviewBounds": true}}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [text.0], "item": null}));
        let preview_center = |s: &Session| s.transform_bounds(&[text]).unwrap().center().x;
        assert!((ink(&s, text).center().x - preview_center(&s)).abs() > 10.0);
        run(&mut s, "select.set", json!({"ids": [text.0]}));
        let align = json!({"horizontal": "center", "to": "artboard"});
        run(&mut s, "object.align", align.clone());
        assert!(close(ink(&s, text).center().x, 300.0), "align with glyph bounds for point text={point}");

        let last = id(run(&mut s, "shape.rectangle", json!({"x": 520, "y": 10, "width": 50, "height": 50})));
        run(&mut s, "select.set", json!({"ids": [first.0, text.0, last.0]}));
        let middle = (em(&s, first).center().x + em(&s, last).center().x) / 2.0;
        let distribute = json!({"horizontal": "center"});
        run(&mut s, "object.distribute", distribute.clone());
        assert!(close(ink(&s, text).center().x, middle), "distribute with glyph bounds for point text={point}");

        run(&mut s, "prefs.set", json!({"values": {"alignGlyphBoundsPoint": false, "alignGlyphBoundsArea": false}}));
        run(&mut s, "object.distribute", distribute);
        assert!(close(preview_center(&s), middle), "distribute with preview bounds for point text={point}");
        run(&mut s, "select.set", json!({"ids": [text.0]}));
        run(&mut s, "object.align", align);
        assert!(close(preview_center(&s), 300.0), "align with preview bounds for point text={point}");
    }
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
fn optical_center_aligns_to_key_objects_and_guides() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let key = id(run(&mut s, "path.create", json!({"d": "M0 0 H60 L0 90 Z"})));
    let other = id(run(&mut s, "shape.rectangle", json!({"x": 200, "y": 200, "width": 40, "height": 40})));
    run(&mut s, "select.set", json!({"ids": [key.0, other.0]}));
    let align = json!({"horizontal": "center", "vertical": "center", "to": "key"});
    assert!(s.execute("object.align", &align).is_err());
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 500}));
    run(&mut s, "guide.select", json!({"indexes": [0], "toggle": true}));
    run(&mut s, "select.key", json!({"id": key.0}));
    let before = em(&s, key);
    run(&mut s, "object.align", align.clone());
    assert_eq!(em(&s, key), before);
    let center = craft_geom::Point::new(before.x0 + before.width() / 3.0, before.y0 + before.height() / 3.0);
    assert!(em(&s, other).center().distance(center) < 1e-6);
    assert!(close(s.doc().unwrap().doc.ruler_guides()[0].pos, center.x));

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.key", json!({"guide": 0}));
    let y = em(&s, other).center().y;
    run(&mut s, "object.align", align);
    assert!(close(em(&s, key).x0 + before.width() / 3.0, 500.0));
    assert!(close(em(&s, other).center().x, 500.0));
    assert!(close(em(&s, other).center().y, y));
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
