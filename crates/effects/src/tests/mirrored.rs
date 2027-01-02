//! Copies that a Transform effect mirrors paint what the same copies paint without the mirroring.

use craft_geom::{FillRule, PathData, Point, Shape, SubPath};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Arrowhead, Dash, Effect, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer, WidthProfile};

use super::{black_fill as fill, comb_with_teeth_of_many_heights, fx, paths_in as paths, square_with_small_loop, svg_path as path};
use crate::{GeomContext, apply_geometry_with, expand_outlined, has_transform_art};

const SQUARE: &str = "M0 0h20v20h-20z";
/// A square with a square hole.
const RING: &str = "M0 0h20v20h-20zM5 5v10h10v-10z";
/// Two triangles that wind opposite ways, drawn by one line that crosses itself.
const EIGHT: &str = "M0 0L20 20V0L0 20Z";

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

/// The mirrored copy of the square lies over the small loop of the first one, which winds against its square.
/// Both wind the same way there, so neither takes the other away.
#[test]
fn a_mirrored_copy_covers_a_small_loop_on_a_path_of_many_segments() {
    let n = Node::path(NodeId(1), square_with_small_loop(true), Appearance { items: vec![fill()], ..Appearance::default() });
    for on_item in [false, true] {
        let out = made(&n, fx("distort.transform", json!({"moveV": -0.25, "reflectX": true, "copies": 1})), on_item);
        let turns = |x: f64, y: f64| out.to_bezpath().winding(Point::new(x, y)).abs();
        assert_eq!([turns(9.75, -0.125), turns(9.75, -0.375), turns(20.0, -0.125)], [2, 1, 1], "on the fill: {on_item}");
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

/// Outline Stroke draws the dashes along each copy when it runs before an Offset Path, so a mirrored copy keeps its
/// direction. An Offset Path that runs first takes the copies as one area. Both effects can follow the Transform
/// effect in its list, be on the stroke, or be on a group around the path. An Outline Stroke with a width of 0 makes
/// no outline, so the Offset Path after it decides.
#[test]
fn the_first_of_outline_stroke_and_offset_path_decides_the_direction_of_mirrored_copies() {
    let n = painted(SQUARE, vec![stroke(|s| s.dash = Some(Dash { pattern: vec![3.0], ..Dash::default() }))]);
    let (outline, grow) = (fx("path.outlineStroke", json!({})), fx("path.offsetPath", json!({"offset": 2})));
    let copy = fx("distort.transform", json!({"moveV": 12, "reflectX": true, "copies": 1}));
    let square = path(SQUARE);
    let (map, _) = crate::distort::transform_map(square.bounds().unwrap(), &copy.params, 1);
    let run = |effects: &[Effect], path: &PathData, on_item: bool| {
        let ctx = GeomContext::of(&n);
        let ctx = if on_item { ctx.item(&n.appearance.items[0]) } else { ctx };
        apply_geometry_with(effects, path, path.bounds().unwrap(), &ctx)
    };
    let no_outline = fx("path.outlineStroke", json!({"width": 0}));
    for (what, later, turned) in [
        ("Outline Stroke first", [outline.clone(), grow.clone()], false),
        ("Outline Stroke without a width first", [no_outline, grow.clone()], true),
        ("Offset Path first", [grow, outline], true),
    ] {
        let mut mirrored = square.transformed(map);
        if turned {
            mirrored.subpaths.iter_mut().for_each(SubPath::reverse);
        }
        let copies = PathData::new(square.subpaths.iter().chain(&mirrored.subpaths).cloned().collect());
        let list: Vec<Effect> = std::iter::once(&copy).chain(&later).cloned().collect();
        for on_item in [false, true] {
            let want = run(&later, &copies, on_item);
            assert!(!want.is_empty(), "{what}: the effects leave an outline");
            assert_eq!(run(&list, &square, on_item).subpaths, want.subpaths, "{what} in the list, on the stroke: {on_item}");
        }
        let mut own = n.clone();
        own.appearance.items[0].effects_mut().extend(later.iter().cloned());
        assert_eq!(made(&own, copy.clone(), false).subpaths, copies.subpaths, "{what} on the stroke");
        let _group = crate::raster::LaterGroups::enter_listed(&later.each_ref(), 9);
        assert_eq!(made(&n, copy.clone(), false).subpaths, copies.subpaths, "{what} on a group");
    }
}

/// The even-odd rule would leave holes where copies overlap, so an Offset Path takes the outline of all of them. An
/// Outline Stroke that runs before it draws the stroke along each copy, also where the copies overlap. Along a path
/// without a stroke it draws a plain one. A Transform with Scale Strokes & Effects earlier in the list of the fill or
/// stroke changes nothing about that.
#[test]
fn strokes_of_copies_by_the_even_odd_rule_run_along_each_copy_before_an_offset() {
    let (outline, grow) = (fx("path.outlineStroke", json!({})), fx("path.offsetPath", json!({"offset": 2})));
    let still = fx("distort.transform", json!({"strokes": true}));
    let square = path(SQUARE);
    let dashed = stroke(|s| s.dash = Some(Dash { pattern: vec![3.0], ..Dash::default() }));
    let rows = [("a plain stroke", stroke(|_| {})), ("a dashed stroke", dashed), ("a fill without a stroke", fill())];
    for ((row, item), mirror) in rows.iter().flat_map(|row| [(row, false), (row, true)]) {
        let mut n = painted(SQUARE, vec![item.clone()]);
        let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("a path") };
        *rule = FillRule::EvenOdd;
        let case = format!("{row}, mirrored {mirror}");
        let copy = fx("distort.transform", json!({"moveV": 12, "reflectX": mirror, "copies": 1}));
        let (map, _) = crate::distort::transform_map(square.bounds().unwrap(), &copy.params, 1);
        let copies = PathData::new([square.clone(), square.transformed(map)].into_iter().flat_map(|copy| copy.subpaths).collect());
        let drawn = |path: &PathData, effects: &[&Effect]| {
            let mut n = n.clone();
            let NodeKind::Path { path: own, .. } = &mut n.kind else { panic!("a path") };
            *own = path.clone();
            n.appearance.items[0].effects_mut().extend(effects.iter().copied().cloned());
            paths(&expand_outlined(None, &n, None).unwrap())
        };
        let after_still = drawn(&square, &[&still, &copy, &outline, &grow]);
        assert_eq!(after_still, drawn(&copies, &[&still, &outline, &grow]), "after another Transform, {case}");
        for (what, later, apart) in [("Outline Stroke first", [&outline, &grow], true), ("Offset Path first", [&grow, &outline], false)] {
            let what = format!("{what}, {case}");
            let mut own = n.clone();
            own.appearance.items[0].effects_mut().extend(later.map(Clone::clone));
            assert_eq!(made(&own, copy.clone(), false).subpaths == copies.subpaths, apart, "{what}, on the fill or stroke");
            let _group = crate::raster::LaterGroups::enter_listed(&later, 9);
            assert_eq!(made(&n, copy.clone(), false).subpaths == copies.subpaths, apart, "{what}, on a group");
        }
        let ctx = GeomContext::of(&n).item(&n.appearance.items[0]);
        let run = |effects: &[Effect], path: &PathData| apply_geometry_with(effects, path, path.bounds().unwrap(), &ctx);
        let want = run(&[outline.clone(), grow.clone()], &copies);
        assert!(!want.is_empty(), "the effects leave an outline");
        let listed = run(&[copy, outline.clone(), grow.clone()], &square);
        assert_eq!(listed.subpaths, want.subpaths, "in the list, {case}");
    }
}

/// Where Outline Stroke and Offset Path are in different places, the one that runs first decides: one after the Transform
/// effect in its list, then one on the stroke, then one on a group around the path.
#[test]
fn later_effects_decide_in_the_order_object_then_stroke_then_group() {
    let (outline, grow) = (fx("path.outlineStroke", json!({})), fx("path.offsetPath", json!({"offset": 2})));
    let copy = fx("distort.transform", json!({"moveV": 12, "reflectX": true, "copies": 1}));
    let square = path(SQUARE);
    let (map, _) = crate::distort::transform_map(square.bounds().unwrap(), &copy.params, 1);
    let kept = square.transformed(map);
    let mut turned = kept.clone();
    turned.subpaths.iter_mut().for_each(SubPath::reverse);
    for (what, on_stroke, on_group, mirrored) in [
        ("Outline Stroke on the stroke, Offset Path on a group", &outline, &grow, &kept),
        ("Offset Path on the stroke, Outline Stroke on a group", &grow, &outline, &turned),
    ] {
        let dashes = Dash { pattern: vec![3.0], ..Dash::default() };
        let mut item = stroke(|s| s.dash = Some(dashes));
        item.effects_mut().push(on_stroke.clone());
        let n = painted(SQUARE, vec![item]);
        let _group = crate::raster::LaterGroups::enter_listed(&[on_group], 9);
        let want: Vec<SubPath> = square.subpaths.iter().chain(&mirrored.subpaths).cloned().collect();
        assert_eq!(made(&n, copy.clone(), false).subpaths, want, "{what}");

        // The same two effects, with the first one in the object's list and the other one on the stroke.
        let mut other = n.clone();
        other.appearance.items[0].effects_mut()[0] = on_group.clone();
        let run = |effects: &[Effect], path: &PathData| apply_geometry_with(effects, path, path.bounds().unwrap(), &GeomContext::of(&other));
        let listed = run(&[copy.clone(), on_stroke.clone()], &square).subpaths;
        assert_eq!(listed, run(std::slice::from_ref(on_stroke), &PathData::new(want)).subpaths, "{what}, moved to the object and the stroke");
    }
}

/// The search for parts that wind both ways gives no answer for this comb. The fill paints each copy as an object of its
/// own. Where the copies stay on one path, the mirrored one keeps its direction.
#[test]
fn copies_of_a_path_that_is_not_looked_at_as_a_whole_are_separate_objects() {
    let comb = comb_with_teeth_of_many_heights();
    let mut n = Node::path(NodeId(1), comb.clone(), Appearance { items: vec![fill()], ..Appearance::default() });
    for mirror in [false, true] {
        let copies = fx("distort.transform", json!({"moveV": 12, "reflectX": mirror, "copies": 2}));
        n.appearance.effects = vec![copies];
        assert!(has_transform_art(&n), "mirrored {mirror}: each copy is an object");
        let art = paths(&expand_outlined(None, &n, None).unwrap());
        let parts: Vec<usize> = art.iter().map(|path| path.subpaths.len()).collect();
        assert_eq!(parts, [1; 3], "mirrored {mirror}: the object and its two copies");
    }
    let copy = fx("distort.transform", json!({"moveV": 12, "reflectX": true, "copies": 1}));
    let (map, _) = crate::distort::transform_map(comb.bounds().unwrap(), &copy.params, 1);
    let want: Vec<SubPath> = [comb.clone(), comb.transformed(map)].into_iter().flat_map(|copy| copy.subpaths).collect();
    assert!(made(&n, copy, true).subpaths == want, "the fill's own copies run as they are mirrored");
}

/// An Offset Path after the Transform effect, in the list or on a group around the path, takes the copies as one
/// area, so they stay on one path. One before the Transform effect leaves each copy an object of its own, and so does
/// a later effect that changes nothing. Expand Appearance offsets each copy of a plain fill by itself, which paints
/// the same area.
#[test]
fn copies_that_a_later_offset_path_takes_stay_on_one_path() {
    let (copy, grow) = (fx("distort.transform", json!({"moveV": 12, "copies": 2})), fx("path.offsetPath", json!({"offset": 2})));
    let aside = fx("distort.transform", json!({"moveH": 100, "copies": 1}));
    let idle = [fx("path.offsetPath", json!({"offset": 0})), fx("distort.tweak", json!({"h": 0, "v": 0}))];
    for (what, d, item, expanded) in [
        ("a figure eight", EIGHT, fill(), 6),
        ("a stroke inside the path", SQUARE, inside(|_| {}), 2),
        ("a stroke outside the path", SQUARE, stroke(|s| s.align = StrokeAlign::Outside), 2),
    ] {
        let with = |effects: &[&Effect]| {
            let mut n = painted(d, vec![item.clone()]);
            n.appearance.effects = effects.iter().copied().cloned().collect();
            n
        };
        assert!(has_transform_art(&with(&[&copy])), "{what}: nothing takes the copies");
        assert!(has_transform_art(&with(&[&grow, &copy])), "{what}: an Offset Path before the copies");
        for idle in &idle {
            assert!(has_transform_art(&with(&[&copy, idle])), "{what}: {} that changes nothing", idle.id);
        }
        assert!(!has_transform_art(&with(&[&copy, &grow])), "{what}: an Offset Path after the copies");
        let art = paths(&expand_outlined(None, &with(&[&copy, &grow, &aside]), None).unwrap());
        assert_eq!(art.len(), expanded, "{what}: objects with the offset copies and the copy of them");
        let _group = crate::raster::LaterGroups::enter_listed(&[&grow], 9);
        assert!(!has_transform_art(&with(&[&copy])), "{what}: an Offset Path on a group");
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
        ("an outline with a small loop that turns back", "M10 60L40 10L40 30L20 30L50 60Z", fill(), true),
        ("a square with a hole that is there twice", "M0 0h40v40h-40zM5 5v10h10v-10zM5 5v10h10v-10z", fill(), true),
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
