//! Outline Stroke, Scribble and Convert to Shape with `onArt` on, which work on what an object's fills
//! and strokes draw.

use craft_geom::{FillRule, PathData, Point, Rect, SubPath, shapes};
use kurbo::Shape;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Effect, Node, NodeId, NodeKind};

use crate::{has_painted_effects, reshape};

const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };
const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };

/// A 100 pt square at the origin with a blue fill under a 10 pt red stroke, and effect `id`.
fn square(id: &str, params: Value) -> Node {
    let looks = Appearance::basic(Paint::solid(BLUE), Paint::solid(RED), 10.0);
    let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), looks);
    n.appearance.effects.push(Effect { id: id.into(), params, visible: true });
    n
}

/// What a path paints with: whether each item is a fill, and its color.
type Paints = Vec<(bool, Option<Color>)>;

/// The bounds of each path and compound path of the art of `n`, bottom first, and what it paints with.
fn drawn(n: &Node) -> Vec<(Rect, Paints)> {
    fn add(n: &Node, out: &mut Vec<(Rect, Paints)>) {
        if let NodeKind::Group { children, .. } = &n.kind {
            children.iter().for_each(|c| add(c, out));
            return;
        }
        let painted = |i: &AppearanceItem| (i.is_fill(), i.paint().color());
        out.push((n.geometric_bounds().unwrap_or(Rect::ZERO), n.appearance.items.iter().filter(|i| crate::paints(i)).map(painted).collect()));
    }
    let mut out = vec![];
    add(&reshape(None, n, None).unwrap(), &mut out);
    out
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.01)
}

/// The fill stays on the path, and the stroke's area is filled with the stroke's color.
#[test]
fn outline_stroke_on_art_keeps_the_fill_and_fills_the_strokes_area() {
    let art = drawn(&square("path.outlineStroke", json!({"onArt": true})));
    let [(fill, fill_paint), (stroke, stroke_paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*fill, Rect::new(0.0, 0.0, 100.0, 100.0)), "{fill:?}");
    assert_eq!(fill_paint, &[(true, Some(BLUE))]);
    assert!(near(*stroke, Rect::new(-5.0, -5.0, 105.0, 105.0)), "{stroke:?}");
    assert_eq!(stroke_paint, &[(true, Some(RED))]);
}

/// A switch stored as a number is on unless it is 0, as the other switches of an effect are.
#[test]
fn on_art_stored_as_a_number_draws_as_the_switch() {
    for (stored, on) in [(1, true), (0, false)] {
        assert_eq!(has_painted_effects(&square("path.outlineStroke", json!({"onArt": stored}))), on, "{stored}");
    }
    assert_eq!(drawn(&square("path.outlineStroke", json!({"onArt": 1}))).len(), 2, "the fill and the stroke's area");
}

/// The effect's own width counts in place of the stroke's 10 pt, stored as a number or as text.
#[test]
fn outline_stroke_on_art_takes_its_width_from_text() {
    for width in [json!(30.0), json!("30 pt")] {
        let art = drawn(&square("path.outlineStroke", json!({"onArt": true, "width": width})));
        assert_eq!(art.len(), 2, "{width}");
        assert!(near(art[1].0, Rect::new(-15.0, -15.0, 115.0, 115.0)), "{width}: {:?}", art[1].0);
    }
}

/// Copies that a Transform effect makes after Outline Stroke each keep their fill under their own
/// stroke, above the whole copy below.
#[test]
fn copies_of_an_outlined_stroke_keep_each_fill_with_its_stroke() {
    let mut n = square("path.outlineStroke", json!({"onArt": true}));
    n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 1}), visible: true });
    let colors: Vec<Option<Color>> = drawn(&n).iter().flat_map(|(_, paint)| paint.iter().map(|p| p.1)).collect();
    assert_eq!(colors, [Some(BLUE), Some(RED), Some(BLUE), Some(RED)]);
    // A fill that keeps a geometry effect of its own is copied with its stroke too.
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2.0}), visible: true };
    n.appearance.items[0].effects_mut().push(offset);
    let colors: Vec<Option<Color>> = drawn(&n).iter().flat_map(|(_, paint)| paint.iter().map(|p| p.1)).collect();
    assert_eq!(colors, [Some(BLUE), Some(RED), Some(BLUE), Some(RED)]);
}

/// Each copy of an outlined stroke and its fill carries the fill's shadow, turned and scaled with that
/// copy, with and without a geometry effect of the fill's own. Scale Strokes & Effects doesn't scale
/// the shadow a second time. The shadow around the fill's own copies follows as well.
#[test]
fn copies_of_an_outlined_stroke_turn_the_fills_shadow() {
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    let shadow = |x: f64, y: f64| effect("stylize.dropShadow", json!({"x": x, "y": y, "blur": 4.0}));
    let offset = effect("path.offsetPath", json!({"offset": 2.0}));
    let beside = effect("distort.transform", json!({"moveH": 5.0, "copies": 1}));
    let one = vec![(0.0, -20.0), (10.0, 0.0)];
    // The shadow around both of the fill's copies, then the one on each, in the copy and the original.
    let shared = vec![(10.0, 0.0), (0.0, -20.0), (0.0, -20.0), (0.0, 5.0), (10.0, 0.0), (10.0, 0.0)];
    for (own, strokes, want) in [
        (vec![shadow(10.0, 0.0)], false, one.clone()),
        (vec![offset.clone(), shadow(10.0, 0.0)], false, one.clone()),
        (vec![offset, shadow(10.0, 0.0)], true, one),
        (vec![shadow(10.0, 0.0), beside, shadow(0.0, 5.0)], true, shared),
    ] {
        let mut n = square("path.outlineStroke", json!({"onArt": true}));
        let turn = json!({"rotate": 90.0, "scaleH": 200.0, "scaleV": 200.0, "copies": 1, "strokes": strokes});
        n.appearance.effects.push(effect("distort.transform", turn));
        *n.appearance.items[0].effects_mut() = own;
        let mut shadows = vec![];
        reshape(None, &n, None).unwrap().walk(&mut |m| {
            for list in std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(AppearanceItem::effects)) {
                shadows.extend(crate::raster_effects_of(list, m.id.0).into_iter().filter_map(|r| match r {
                    crate::RasterFx::DropShadow { dx, dy, .. } => Some((dx, dy)),
                    _ => None,
                }));
            }
        });
        let same = |(a, b): (&(f64, f64), &(f64, f64))| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
        assert!(shadows.len() == want.len() && shadows.iter().zip(&want).all(same), "strokes {strokes}: {shadows:?}");
    }
}

/// The copies of an outlined stroke and its fill count what the fill's own Roughen makes in each, and
/// stop before they pass the budget.
#[test]
fn copies_of_an_outlined_stroke_count_the_fills_own_effect() {
    let outline = Effect { id: "path.outlineStroke".into(), params: json!({"onArt": true}), visible: true };
    let copies = Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 5}), visible: true };
    let roughen = Effect { id: "distort.roughen".into(), params: json!({"size": 2, "relative": false, "detail": 20}), visible: true };
    // How many times the pieces are drawn within `anchors`, the original included.
    let made = |roughened: bool, anchors: usize| {
        let mut n = square("path.outlineStroke", json!({}));
        n.appearance.effects.clear();
        if roughened {
            n.appearance.items[0].effects_mut().push(roughen.clone());
        }
        let mut art = Node::group(NodeId(9), vec![std::sync::Arc::new(n)]);
        let budget = crate::geometry::Budget { anchors, ..crate::geometry::Budget::EFFECTS };
        crate::reshape::reshape_leaves_within(&mut art, &[&outline, &copies], budget, None);
        art.children().unwrap().len()
    };
    let most = crate::geometry::MAX_EFFECT_ANCHORS;
    assert_eq!((made(false, most), made(true, most)), (6, 6));
    assert_eq!(made(false, 300), 6, "the pieces alone fit");
    assert!(made(true, 300) < 6, "the roughened fills don't");
}

/// A fill with an Offset Path of its own is copied together with the outlined stroke too, with the
/// offset applied once.
#[test]
fn copies_of_an_outlined_stroke_keep_a_fill_with_its_own_offset() {
    let mut n = square("path.outlineStroke", json!({"onArt": true}));
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 10.0, "joins": "miter", "miterLimit": 4.0}), visible: true };
    n.appearance.items[0].effects_mut().push(offset);
    n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 1}), visible: true });
    let art = drawn(&n);
    let colors: Vec<Option<Color>> = art.iter().flat_map(|(_, paint)| paint.iter().map(|p| p.1)).collect();
    assert_eq!(colors, [Some(BLUE), Some(RED), Some(BLUE), Some(RED)]);
    let [(lower, _), _, (upper, _), _] = art.as_slice() else { panic!("{art:?}") };
    assert!((lower.width() - 120.0).abs() < 0.01 && (upper.width() - 120.0).abs() < 0.01, "{art:?}");
}

/// The object opacity of a path stays on the group its pieces become, and a path at 0% opacity gives
/// Convert to Shape no paint.
#[test]
fn on_art_pieces_keep_one_object_opacity() {
    let on_group = |id: &str, opacities: [f32; 2]| {
        let member = |k: usize| {
            let mut m = square(id, json!({}));
            m.appearance.effects.clear();
            m.opacity = opacities[k];
            std::sync::Arc::new(m)
        };
        let mut art = Node::group(NodeId(9), vec![member(0), member(1)]);
        let effect = Effect { id: id.into(), params: json!({"onArt": true}), visible: true };
        crate::reshape::reshape_leaves(&mut art, &[&effect], std::slice::from_ref(&effect), crate::reshape::ArtOf::MEMBERS, None);
        art
    };
    let art = on_group("path.outlineStroke", [0.5, 1.0]);
    let outlined = &art.children().unwrap()[0];
    assert_eq!(outlined.opacity, 0.5);
    let pieces = outlined.children().unwrap();
    assert!(pieces.len() == 2 && pieces.iter().all(|p| p.opacity == 1.0), "{pieces:?}");

    let art = on_group("convertToShape.rectangle", [1.0, 0.0]);
    let painted: Vec<bool> = art.children().unwrap().iter().map(|c| c.appearance.items.iter().any(crate::paints)).collect();
    assert_eq!(painted, [true, false]);
}

/// The geometry effects of a stroke of its own run before its area is outlined.
#[test]
fn outline_stroke_on_art_follows_the_strokes_own_offset() {
    let mut n = square("path.outlineStroke", json!({"onArt": true}));
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 10.0, "joins": "miter", "miterLimit": 4.0}), visible: true };
    n.appearance.stroke_mut().unwrap().effects.push(offset);
    let art = drawn(&n);
    let [_, (stroke, _)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*stroke, Rect::new(-15.0, -15.0, 115.0, 115.0)), "{stroke:?}");
}

#[test]
fn convert_to_shape_on_art_uses_painted_row_pieces_and_keeps_a_failed_rows_paint() {
    let params = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let mut n = square("convertToShape.rectangle", params);
    n.appearance.items.truncate(1);
    let returned = Rect::new(20.0, 10.0, 60.0, 80.0);
    let red = serde_json::to_value(Paint::solid(RED)).unwrap();
    for (id, output, bounds, color) in [
        ("test.onart.painted", json!({"objects": [{"path": shapes::rectangle(returned), "fills": [red]}]}), returned, RED),
        ("test.onart.failed", json!({"objects": "none"}), Rect::new(0.0, 0.0, 100.0, 100.0), BLUE),
    ] {
        super::painted::install_painting(id, &output);
        *n.appearance.items[0].effects_mut() = vec![Effect { id: format!("plugin.{id}"), params: json!({}), visible: true }];
        let art = drawn(&n);
        vectorcraft_plugins::registry::remove(id);
        let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
        assert!(near(*b, bounds), "{id}: {b:?}");
        assert_eq!(paint, &[(true, Some(color))], "{id}");
    }
}

#[test]
fn on_art_uses_the_strokes_scaled_weight_and_dashes() {
    let line = SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0)], false);
    for id in ["path.outlineStroke", "convertToShape.rectangle"] {
        let mut looks = (*square(id, json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0})).appearance).clone();
        looks.items.remove(0);
        let stroke = looks.stroke_mut().unwrap();
        stroke.dash = Some(Dash { pattern: vec![30.0, 30.0], offset: 0.0, align_corners: false });
        stroke.effects.push(Effect {
            id: "distort.transform".into(),
            params: json!({"scaleH": 200.0, "scaleV": 200.0, "objects": false, "strokes": true}),
            visible: true,
        });
        let art = drawn(&Node::path(NodeId(7), PathData::single(line.clone()), looks));
        let [(bounds, _)] = art.as_slice() else { panic!("{id}: {art:?}") };
        assert!(near(*bounds, Rect::new(0.0, -10.0, 60.0, 10.0)), "{id}: {bounds:?}");
    }
}

#[test]
fn outline_stroke_on_art_keeps_the_strokes_gradient_placement() {
    let mut n = square("path.outlineStroke", json!({"onArt": true, "width": 30.0}));
    let bounds = n.geometric_bounds().unwrap();
    let stroke = n.appearance.stroke_mut().unwrap();
    let gradient = GradientPaint::new(Gradient::default());
    let expected = gradient.resolve(stroke.paint_bounds(bounds));
    stroke.paint = Paint::Gradient(Box::new(gradient));

    let art = reshape(None, &n, None).unwrap();
    let outlined = &art.children().unwrap()[0].children().unwrap()[1];
    let paint = &outlined.appearance.fill().unwrap().paint;
    let Paint::Gradient(gradient) = paint else { panic!("{paint:?}") };
    assert_eq!(gradient.geom, Some(expected));
}

/// The fill and the stroke's area each get their own lines, which are not stroked again.
#[test]
fn scribble_on_art_hatches_the_fill_and_the_strokes_area_in_their_own_paints() {
    let params = json!({"onArt": true, "strokeWidth": 1.0, "spacing": 2.0, "overlapVariation": 0.0, "spacingVariation": 0.0});
    let art = drawn(&square("stylize.scribble", params));
    let [(fill, fill_paint), (stroke, stroke_paint)] = art.as_slice() else { panic!("{art:?}") };
    assert_eq!((fill_paint.as_slice(), stroke_paint.as_slice()), ([(true, Some(BLUE))].as_slice(), [(true, Some(RED))].as_slice()));
    assert!(fill.x0 > -2.0 && fill.x1 < 102.0, "{fill:?}");
    assert!(stroke.x0 < -3.0 && stroke.x1 > 103.0, "the lines cover the outer half of the stroke: {stroke:?}");
}

#[test]
fn scribble_on_art_closes_every_open_fill_contour() {
    let params = json!({"onArt": true, "angle": 0.0, "overlapVariation": 0.0, "spacingVariation": 0.0});
    let mut n = square("stylize.scribble", params);
    n.appearance.items.truncate(1);
    let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("a path") };
    *rule = FillRule::EvenOdd;
    path.subpaths.extend(shapes::rectangle(Rect::new(0.0, 120.0, 100.0, 220.0)).subpaths);
    let closed = drawn(&n);
    assert!(closed.iter().any(|(bounds, _)| bounds.y0 < 100.0 && bounds.y1 > 120.0));
    let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
    for contour in &mut path.subpaths {
        contour.closed = false;
    }
    assert_eq!(drawn(&n), closed);
}

#[test]
fn scribble_on_art_hatches_nonzero_regions_with_nested_or_crossing_contours() {
    let params = json!({
        "onArt": true, "angle": 0.0, "curviness": 0.0, "strokeWidth": 1.0, "spacing": 4.0,
        "overlapVariation": 0.0, "spacingVariation": 0.0
    });
    let mut n = square("stylize.scribble", params);
    n.appearance.items.truncate(1);
    let ink_at_center = |n: &Node| {
        let art = reshape(None, n, None).unwrap();
        let piece = &art.children().unwrap()[0].children().unwrap()[0];
        let (hatched, _) = crate::reshape::leaf_geometry(piece).unwrap();
        hatched.to_bezpath().winding(Point::new(50.0, 50.0)) != 0
    };
    let mut nested = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    nested.subpaths.extend(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)).subpaths);
    let star = SubPath::polyline(&[(50.0, 0.0), (80.0, 100.0), (0.0, 38.0), (100.0, 38.0), (20.0, 100.0)].map(Point::from), true);
    for path in [nested, PathData::single(star)] {
        let NodeKind::Path { path: target, rule, .. } = &mut n.kind else { panic!("a path") };
        *target = path;
        *rule = FillRule::NonZero;
        assert!(ink_at_center(&n));
        let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("a path") };
        *rule = FillRule::EvenOdd;
        assert!(!ink_at_center(&n));
    }
}

/// The shape is sized from the outer edge of the stroke and has the topmost paint alone.
#[test]
fn convert_to_shape_on_art_draws_one_shape_with_the_topmost_paint() {
    let params = json!({"onArt": true, "relative": true, "extraW": 20.0, "extraH": 20.0});
    let mut n = square("convertToShape.rectangle", params);
    let shape = Rect::new(-15.0, -15.0, 115.0, 115.0);
    let art = drawn(&n);
    let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, shape), "{b:?}");
    assert_eq!(paint, &[(false, Some(RED))]);
    n.appearance.items.reverse();
    let art = drawn(&n);
    let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, shape), "{b:?}");
    assert_eq!(paint, &[(true, Some(BLUE))]);
}

#[test]
fn convert_to_shape_on_art_excludes_a_contour_that_fills_no_area() {
    let params = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let mut n = square("convertToShape.rectangle", params);
    n.appearance.items.truncate(1);
    let expected = drawn(&n);
    let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
    path.subpaths.push(SubPath::polyline(&[Point::new(200.0, 0.0), Point::new(300.0, 0.0)], false));
    let art = drawn(&n);
    let ([(actual, paint)], [(expected, expected_paint)]) = (art.as_slice(), expected.as_slice()) else { panic!("{art:?}") };
    assert!(near(*actual, *expected), "{actual:?} vs {expected:?}");
    assert_eq!(paint, expected_paint);
}

/// A fill closes an open contour with a straight line, whatever handles its ends have.
#[test]
fn on_art_closes_an_open_fill_without_its_unused_end_handles() {
    let shape = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let scribble = json!({"onArt": true, "angle": 0.0, "overlapVariation": 0.0, "spacingVariation": 0.0});
    for (id, params) in [("convertToShape.rectangle", shape), ("stylize.scribble", scribble)] {
        let mut n = square(id, params);
        n.appearance.items.truncate(1);
        let mut open = SubPath::polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(Point::from), false);
        let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
        *path = PathData::single(open.clone());
        let expected = drawn(&n);
        assert_eq!(expected.len(), 1, "{id}: {expected:?}");
        open.anchors.first_mut().unwrap().h_in = Point::new(-80.0, 0.0);
        open.anchors.last_mut().unwrap().h_out = Point::new(-80.0, 100.0);
        let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
        *path = PathData::single(open);
        assert_eq!(drawn(&n), expected, "{id}");
    }
}

/// A line that the one contour of a fill runs out and back along paints nothing.
#[test]
fn convert_to_shape_on_art_excludes_a_retraced_line_of_a_contour() {
    let params = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let mut n = square("convertToShape.rectangle", params);
    n.appearance.items.truncate(1);
    let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0), (300.0, 0.0)];
    *path = PathData::single(SubPath::polyline(&corners.map(Point::from), true));
    let art = drawn(&n);
    let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, Rect::new(0.0, 0.0, 100.0, 100.0)), "{b:?}");
    assert_eq!(paint, &[(true, Some(BLUE))]);
}

#[test]
fn convert_to_shape_on_art_ignores_a_fill_without_area() {
    let params = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let mut n = square("convertToShape.rectangle", params);
    n.appearance.items.reverse();
    n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![20.0, 200.0], offset: 0.0, align_corners: false });
    for end in [Point::new(100.0, 0.0), Point::new(100.0, 100.0)] {
        let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
        *path = PathData::single(SubPath::polyline(&[Point::ZERO, end], false));
        let mut stroke_only = n.clone();
        stroke_only.appearance.items.truncate(1);
        let expected = drawn(&stroke_only);
        let [(b, paint)] = expected.as_slice() else { panic!("{expected:?}") };
        assert!(b.x1 < end.x && paint == &[(false, Some(RED))], "{expected:?}");
        assert_eq!(drawn(&n), expected);
    }
}

/// Convert to Shape leaves out what draws nothing, a stroke at 0% opacity and an unfilled path's
/// undashed end, and makes one shape of the pieces that an Outline Stroke before it gives.
#[test]
fn convert_to_shape_on_art_is_sized_from_what_shows() {
    let params = json!({"onArt": true, "relative": true, "extraW": 0.0, "extraH": 0.0});
    let mut clear = square("convertToShape.rectangle", params.clone());
    clear.appearance.stroke_mut().unwrap().opacity = 0.0;
    let art = drawn(&clear);
    let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, Rect::new(0.0, 0.0, 100.0, 100.0)), "{b:?}");
    assert_eq!(paint, &[(true, Some(BLUE))]);

    let looks = (*square("convertToShape.rectangle", params.clone()).appearance).clone();
    let line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false);
    let mut dashed = Node::path(NodeId(7), PathData::single(line), looks);
    dashed.appearance.items.remove(0);
    dashed.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![60.0, 60.0], offset: 0.0, align_corners: false });
    let art = drawn(&dashed);
    let [(b, _)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, Rect::new(0.0, -5.0, 60.0, 5.0)), "{b:?}");

    let mut outlined = square("path.outlineStroke", json!({"onArt": true}));
    outlined.appearance.effects.push(Effect { id: "convertToShape.rectangle".into(), params, visible: true });
    let mut art = drawn(&outlined);
    art.retain(|(_, paint)| !paint.is_empty());
    let [(b, paint)] = art.as_slice() else { panic!("{art:?}") };
    assert!(near(*b, Rect::new(-5.0, -5.0, 105.0, 105.0)), "{b:?}");
    assert_eq!(paint, &[(true, Some(RED))]);
}

/// Without `onArt`, and with the effect hidden, the object is drawn as one path with all its paints.
#[test]
fn an_effect_without_on_art_keeps_the_object_whole() {
    assert!(!has_painted_effects(&square("path.outlineStroke", json!({}))));
    assert!(!has_painted_effects(&square("path.outlineStroke", json!({"onArt": false}))));
    let mut hidden = square("path.outlineStroke", json!({"onArt": true}));
    assert!(has_painted_effects(&hidden));
    hidden.appearance.effects[0].visible = false;
    assert!(!has_painted_effects(&hidden));
}
