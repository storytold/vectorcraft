//! Copies that a Transform effect mirrors paint what the same copies paint without the mirroring.

use craft_geom::{FillRule, PathData, Point, Shape, SubPath};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, Dash, Effect, FillLayer, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer, WidthProfile,
};

use super::{fx, svg_path as path};
use crate::{GeomContext, apply_geometry_with, expand_outlined, has_transform_art};

const SQUARE: &str = "M0 0h20v20h-20z";
/// A square with a square hole.
const RING: &str = "M0 0h20v20h-20zM5 5v10h10v-10z";
/// Two triangles that wind opposite ways, drawn by one line that crosses itself.
const EIGHT: &str = "M0 0L20 20V0L0 20Z";

fn fill() -> AppearanceItem {
    AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))
}

/// A black 2 pt stroke, changed by `style`.
fn stroke(style: impl FnOnce(&mut StrokeLayer)) -> AppearanceItem {
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    style(&mut stroke);
    AppearanceItem::Stroke(stroke)
}

/// A black 2 pt stroke inside its path, changed by `style`.
fn inside(style: impl FnOnce(&mut StrokeLayer)) -> AppearanceItem {
    stroke(|s| {
        s.align = StrokeAlign::Inside;
        style(s);
    })
}

/// `item` with an Offset Path effect of its own.
fn offset(mut item: AppearanceItem) -> AppearanceItem {
    item.effects_mut().push(fx("path.offsetPath", json!({"offset": 2})));
    item
}

/// The path `d`, which the non-zero rule fills, with the fills and strokes `items`.
fn painted(d: &str, items: Vec<AppearanceItem>) -> Node {
    Node::path(NodeId(1), path(d), Appearance { items, ..Appearance::default() })
}

/// The path that `effect` makes of `n`, as an effect of the object or, with `on_item`, of its first fill or
/// stroke.
fn made(n: &Node, effect: Effect, on_item: bool) -> PathData {
    let path = n.path_data().unwrap();
    let ctx = GeomContext::of(n);
    let ctx = if on_item { ctx.item(&n.appearance.items[0]) } else { ctx };
    apply_geometry_with(&[effect], path, path.bounds().unwrap(), &ctx)
}

/// The paths in `n`.
fn paths(n: &Node) -> Vec<PathData> {
    let mut out = vec![];
    n.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            out.push(path.clone());
        }
    });
    out
}

/// Each copy lies over a part of the one before it. Mirrored copies fill the same points as copies that are
/// not mirrored, for everything that takes the copies as one area, and a hole that no copy covers stays.
#[test]
fn mirrored_copies_leave_no_hole_where_they_overlap() {
    let mut clip = painted(RING, vec![stroke(|_| {})]);
    let NodeKind::Path { clipping, .. } = &mut clip.kind else { panic!("a path") };
    *clipping = true;
    let cases = [
        ("a fill", painted(RING, vec![fill()]), vec![false, true]),
        ("a stroke inside the path", painted(RING, vec![inside(|_| {})]), vec![false, true]),
        ("a stroke outside the path", painted(RING, vec![stroke(|s| s.align = StrokeAlign::Outside)]), vec![false, true]),
        ("a fill and a stroke", painted(RING, vec![fill(), stroke(|_| {})]), vec![false]),
        ("a path without paint", painted(RING, vec![]), vec![false]),
        ("a clipping path", clip, vec![false]),
    ];
    for (what, n, places) in cases {
        for (on_item, copies) in places.iter().flat_map(|on_item| (1..=3).map(move |copies| (*on_item, copies))) {
            let covered = |mirror: bool| -> Vec<(i32, i32)> {
                let out = made(&n, fx("distort.transform", json!({"moveV": 12, "reflectX": mirror, "copies": copies})), on_item).to_bezpath();
                let points = (0..60).flat_map(|y| (0..20).map(move |x| (x, y)));
                points.filter(|(x, y)| out.winding(Point::new(f64::from(*x) + 0.5, f64::from(*y) + 0.5)) != 0).collect()
            };
            let plain = covered(false);
            assert!(plain.contains(&(10, 16)), "{what}: two copies cover this point");
            assert!(!plain.contains(&(10, 8)), "{what}: the first hole is above every copy");
            assert_eq!(covered(true), plain, "{what}, {copies} copies, on the fill or stroke: {on_item}");
        }
    }
}

/// A mirrored copy runs the other way along its outline. That shows in dashes, arrowheads, width profiles,
/// brush art and gradients along a stroke, and in an outline that Outline Stroke makes of one. The even-odd
/// rule does not go by the direction.
#[test]
fn a_mirrored_copy_keeps_its_direction_where_it_shows() {
    let ramp = GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))],
    ));
    let dashed = || inside(|s| s.dash = Some(Dash { pattern: vec![3.0], ..Dash::default() }));
    let mut outlined = fill();
    outlined.effects_mut().push(fx("path.outlineStroke", json!({})));
    let mut even_odd = painted(SQUARE, vec![fill()]);
    let NodeKind::Path { rule, .. } = &mut even_odd.kind else { panic!("a path") };
    *rule = FillRule::EvenOdd;
    let cases = [
        ("a centered stroke", painted(SQUARE, vec![stroke(|_| {})]), vec![false, true]),
        ("dashes", painted(SQUARE, vec![dashed()]), vec![false, true]),
        ("an arrowhead at the start", painted(SQUARE, vec![inside(|s| s.start_arrow = Some(Arrowhead::Triangle))]), vec![false, true]),
        ("an arrowhead at the end", painted(SQUARE, vec![inside(|s| s.end_arrow = Some(Arrowhead::Triangle))]), vec![false, true]),
        ("a width profile", painted(SQUARE, vec![inside(|s| s.profile = Some(WidthProfile::lens()))]), vec![false, true]),
        ("a brush", painted(SQUARE, vec![inside(|s| s.brush = Some("Charcoal".into()))]), vec![false, true]),
        ("a gradient", painted(SQUARE, vec![inside(|s| s.paint = Paint::Gradient(Box::new(ramp)))]), vec![false, true]),
        ("dashes over a fill", painted(SQUARE, vec![fill(), dashed()]), vec![false]),
        ("a fill that outlines a dashed stroke", painted(SQUARE, vec![outlined, dashed()]), vec![true]),
        ("the even-odd rule", even_odd, vec![false, true]),
    ];
    let copy = fx("distort.transform", json!({"moveV": 12, "reflectX": true, "copies": 1}));
    let square = path(SQUARE);
    let (map, _) = crate::distort::transform_map(square.bounds().unwrap(), &copy.params, 1);
    let want: Vec<SubPath> = [square.clone(), square.transformed(map)].into_iter().flat_map(|copy| copy.subpaths).collect();
    for (what, n, places) in cases {
        for on_item in places {
            assert_eq!(made(&n, copy.clone(), on_item).subpaths, want, "{what}, on the fill or stroke: {on_item}");
        }
    }
}

/// Parts that wind opposite ways leave a hole where one copy's part overlaps another's, and a stroke inside
/// or outside its path follows the outline of all copies. Each copy of such an object is an object of its own.
#[test]
fn copies_that_one_path_cannot_paint_are_separate_objects() {
    let apart = "M0 0h20v20h-20zM30 0v10h10v-10z";
    let between = "M0 0h40v10h-30v30h-10zM20 20v10h10v-10z";
    let outside = || stroke(|s| s.align = StrokeAlign::Outside);
    for (what, d, item, separate) in [
        ("a figure eight", EIGHT, fill(), true),
        ("a square between the legs of an L that winds the other way", between, fill(), true),
        ("squares that wind opposite ways", apart, fill(), true),
        ("a stroke inside the path", SQUARE, inside(|_| {}), true),
        ("a stroke outside the path", SQUARE, outside(), true),
        ("a square with a hole", RING, fill(), false),
        ("a centered stroke", SQUARE, stroke(|_| {}), false),
        ("a stroke of an open path", "M0 0h20v20h-20", inside(|_| {}), false),
        ("brush art", SQUARE, inside(|s| s.brush = Some("Charcoal".into())), false),
        ("a fill that offsets the copies together", EIGHT, offset(fill()), false),
        ("a stroke that offsets the copies together", SQUARE, offset(outside()), false),
    ] {
        let mut n = painted(d, vec![item]);
        n.appearance.effects.push(fx("distort.transform", json!({"moveV": 12, "copies": 2})));
        assert_eq!(has_transform_art(&n), separate, "{what}");
        if separate {
            let art = paths(&expand_outlined(None, &n, None).unwrap());
            let parts: Vec<usize> = art.iter().map(|path| path.subpaths.len()).collect();
            assert_eq!(parts, [path(d).subpaths.len(); 3], "{what}: the object and its two copies");
        }
    }
}
