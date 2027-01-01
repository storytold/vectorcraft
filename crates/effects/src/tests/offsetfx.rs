//! Offset Path follows the area a path fills on the page.

use std::sync::Arc;

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops::Join;
use kurbo::{BezPath, Point, Shape};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeId, NodeKind, StrokeLayer};

use super::{close, fx};
use crate::offset::kept::OFFSETS_MADE;
use crate::{GeomContext, apply_geometry_with, offset_filled};

/// Two squares that wind alike, one inside the other.
const NESTED: &str = "M10 10h80v80h-80zM30 30h40v40h-40z";
/// The two squares with the inner one turned around, which is a hole by both rules.
const RING: &str = "M10 10h80v80h-80zM30 30v40h40v-40z";
/// A five-pointed star whose lines cross.
const STAR: &str = "M50 10L73.51 82.36L11.96 37.64L88.04 37.64L26.49 82.36Z";

fn path(d: &str) -> PathData {
    PathData::from_bezpath(&BezPath::from_svg(d).unwrap())
}

/// The Offset Path effect on `d` filled by `rule`.
fn effect(d: &str, rule: FillRule, offset: f64) -> BezPath {
    let p = path(d);
    let ctx = GeomContext { rule, ..GeomContext::default() };
    apply_geometry_with(&[fx("path.offsetPath", json!({ "offset": offset }))], &p, p.bounds().unwrap(), &ctx).to_bezpath()
}

#[test]
fn a_hole_by_the_even_odd_rule_shrinks_as_the_shape_grows() {
    for (offset, outer, hole) in [(3.0, 86.0, 34.0), (-3.0, 74.0, 46.0)] {
        let out = effect(NESTED, FillRule::EvenOdd, offset);
        assert_eq!(out.winding(Point::new(50.0, 50.0)), 0, "{offset}: the hole stays empty");
        assert!(close(out.area().abs(), outer * outer - hole * hole, 0.1), "{offset}: {}", out.area());
        let star = effect(STAR, FillRule::EvenOdd, offset);
        assert_eq!(star.winding(Point::new(50.0, 50.0)), 0, "{offset}: the middle of the star stays empty");
        assert_ne!(star.winding(Point::new(50.0, 25.0)), 0, "{offset}: its points stay filled");
    }
}

#[test]
fn a_hole_stays_beside_a_subpath_that_winds_the_other_way() {
    // The rules fill areas that differ by the 100 pt² where the squares overlap, and the signed areas
    // of the three subpaths add up to what the non-zero rule fills.
    let out = effect("M0 0h20v20h-20zM10 10h20v20h-20zM40 0v10h5v-10z", FillRule::EvenOdd, 1.0);
    assert_eq!(out.winding(Point::new(15.0, 15.0)), 0);
}

#[test]
fn a_small_hole_stays_in_a_large_shape() {
    let out = effect("M0 0h12000v12000h-12000zM100 100h.2v.2h-.2z", FillRule::EvenOdd, 0.05);
    assert_eq!(out.winding(Point::new(100.1, 100.1)), 0);
}

#[test]
fn an_inset_is_not_cut_along_edges_inside_the_fill() {
    // The second square touches the first: the edge they share doesn't show.
    for (d, area) in [(NESTED, 74.0 * 74.0), ("M10 10h40v40h-40zM50 10h40v40h-40z", 74.0 * 34.0)] {
        let out = effect(d, FillRule::NonZero, -3.0);
        assert!(close(out.area().abs(), area, 0.1), "{d}: {}", out.area());
    }
    let star = effect(STAR, FillRule::NonZero, -1.0);
    assert_eq!(star.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count(), 1, "one star, not pieces of it");
}

#[test]
fn a_path_whose_edges_all_show_is_offset_as_it_is() {
    let circle = "M80 50C80 66.57 66.57 80 50 80C33.43 80 20 66.57 20 50C20 33.43 33.43 20 50 20C66.57 20 80 33.43 80 50Z";
    for d in [circle, RING, &format!("{circle}M100 0h20v20h-20z")] {
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            for delta in [2.0, -2.0] {
                let p = path(d);
                let out = offset_filled(&p, rule, delta, Join::Miter, 4.0).unwrap();
                assert_eq!(out, craft_pathops::offset_path(&p, delta, Join::Miter, 4.0), "{d} {rule:?} {delta}");
            }
        }
    }
}

#[test]
fn an_open_subpath_beside_a_hole_is_still_outlined() {
    for offset in [3.0, -3.0] {
        let out = effect(&format!("{NESTED}M100 20L140 20"), FillRule::EvenOdd, offset);
        assert_eq!(out.winding(Point::new(50.0, 50.0)), 0, "{offset}: the hole stays empty");
        assert_ne!(out.winding(Point::new(120.0, 22.0)), 0, "{offset}: the line has its outline");
    }
}

#[test]
fn a_closed_line_and_a_tiny_square_beside_a_hole_still_grow() {
    for (extra, at) in [("M100 20L140 20Z", (120.0, 22.0)), ("M100 20h.01v.01h-.01z", (102.0, 22.0))] {
        let out = effect(&format!("{NESTED}{extra}"), FillRule::EvenOdd, 3.0);
        assert_eq!(out.winding(Point::new(50.0, 50.0)), 0, "{extra}: the hole stays empty");
        assert_ne!(out.winding(Point::from(at)), 0, "{extra} has its band");
    }
}

/// A star of 31 points, each joined to the 15th after it.
fn many_pointed_star() -> PathData {
    let point = |i: u32| Point::new(50.0, 50.0) + 50.0 * kurbo::Vec2::from_angle(f64::from(i * 15 % 31) * std::f64::consts::TAU / 31.0);
    PathData::single(SubPath::polyline(&(0..31).map(point).collect::<Vec<_>>(), true))
}

#[test]
fn a_path_whose_outline_is_too_complex_to_offset_is_offset_as_it_is() {
    let star = many_pointed_star();
    let offset = |p: &PathData| craft_pathops::try_offset_path(p, 3.0, Join::Miter, 4.0);
    let outline = crate::offset::fill_outline(&star, FillRule::EvenOdd, false).unwrap();
    assert!(offset(&outline).is_err());
    let offset_fill = || offset_filled(&star, FillRule::EvenOdd, 3.0, Join::Miter, 4.0);
    let expected = Ok(offset(&star).unwrap());
    assert_eq!(offset_fill(), expected);
    assert_eq!(crate::noting_incomplete_effects(offset_fill), (expected, true));
}

/// Measuring an object and then painting it makes its offset once, and so does showing an earlier value
/// again. Other values and another path get offsets of their own.
#[test]
fn the_live_effect_makes_each_offset_once() {
    let run = |d: &str, offset: f64| {
        let before = OFFSETS_MADE.get();
        let out = effect(d, FillRule::EvenOdd, offset);
        (out, OFFSETS_MADE.get() - before)
    };
    let (nested, moved) = ("M318.91 10h80v80h-80zM338.91 30h40v40h-40z", "M318.92 10h80v80h-80zM338.92 30h40v40h-40z");
    let (first, made) = run(nested, 3.0);
    assert_eq!(made, 1);
    assert_eq!(run(nested, 3.0), (first.clone(), 0));
    let (inset, made) = run(nested, -3.0);
    assert_eq!(made, 1);
    assert_ne!(inset, first);
    assert_eq!(run(moved, 3.0).1, 1);
    assert_eq!(run(nested, 3.0), (first, 0));
    let direct = offset_filled(&path(nested), FillRule::EvenOdd, -3.0, Join::Miter, 4.0).unwrap();
    assert_eq!(inset, direct.to_bezpath());
}

/// An offset left incomplete is reported each time the effect gives it, also when it was kept.
#[test]
fn a_kept_offset_is_still_reported_as_incomplete() {
    let star = many_pointed_star();
    let ctx = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::default() };
    let effects = [fx("path.offsetPath", json!({"offset": 3.0}))];
    let run = || crate::noting_incomplete_effects(|| apply_geometry_with(&effects, &star, star.bounds().unwrap(), &ctx));
    let before = OFFSETS_MADE.get();
    let first = run();
    assert!(first.1);
    assert_eq!(run(), first);
    assert_eq!(OFFSETS_MADE.get() - before, 1);
}

/// `d` filled by `rule`, with a stroke of its own alone.
fn stroked(d: &str, fill_rule: FillRule) -> Node {
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0));
    let mut n = Node::path(NodeId(2), path(d), Appearance { items: vec![stroke], ..Appearance::default() });
    let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("a path") };
    *rule = fill_rule;
    n
}

/// Copies that a Transform effect makes before Offset Path are offset as one area, whichever of the
/// object, its stroke and its group the two effects are on, mirrored or not and by both fill rules, and a
/// hole they don't cover stays.
#[test]
fn overlapping_transform_copies_are_offset_together() {
    let offset = fx("path.offsetPath", json!({"offset": 2}));
    let art = |d: &str, rule: FillRule, copy: Effect, where_: &str| {
        let mut n = stroked(d, rule);
        let mut group = Node::group(NodeId(1), vec![]);
        match where_ {
            "the object" => n.appearance.effects = vec![copy, offset.clone()],
            "the object and its stroke" => {
                n.appearance.effects = vec![copy];
                n.appearance.items[0].effects_mut().push(offset.clone());
            }
            "its stroke" => *n.appearance.items[0].effects_mut() = vec![copy, offset.clone()],
            "the object and its group" => {
                n.appearance.effects = vec![copy];
                group.appearance.effects = vec![offset.clone()];
            }
            _ => group.appearance.effects = vec![copy, offset.clone()],
        }
        *group.children_mut().unwrap() = vec![Arc::new(n)];
        let art = crate::bake_art(&mut vectorcraft_doc::Document::new(400.0, 400.0), &group).unwrap();
        let mut out = PathData::default();
        art.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                out.subpaths.extend(path.subpaths.iter().cloned());
            }
        });
        out
    };
    for where_ in ["the object", "the object and its stroke", "its stroke", "the object and its group", "its group"] {
        for (rule, mirror) in [(FillRule::EvenOdd, false), (FillRule::EvenOdd, true), (FillRule::NonZero, false), (FillRule::NonZero, true)] {
            let what = format!("{where_}, {rule:?}, mirrored: {mirror}");
            let copy = |by: f64| fx("distort.transform", json!({"moveH": by, "reflectX": mirror, "copies": 1}));
            let out = art("M0 0h20v20h-20z", rule, copy(10.0), where_);
            assert!(out.subpaths.len() == 1 && close(out.subpaths[0].area().abs(), 34.0 * 24.0, 0.1), "{what}: {out:?}");
            let holed = if rule == FillRule::EvenOdd { NESTED } else { RING };
            let out = art(holed, rule, copy(200.0), where_).to_bezpath();
            assert_eq!([50.0, 250.0].map(|x| out.winding(Point::new(x, 50.0))), [0, 0], "{what}: the hole and its copy stay");
        }
    }
}

/// Copies that a Transform mirrors wind the other way, and are united with the others all the same, also
/// when the path has a subpath without anchors, which the copies leave out.
#[test]
fn mirrored_copies_are_offset_together() {
    let square = path("M0 0h20v20h-20z");
    let mut with_empty = square.clone();
    with_empty.subpaths.push(SubPath::default());
    let effects = [fx("distort.transform", json!({"moveH": 10, "reflectX": true, "copies": 1})), fx("path.offsetPath", json!({"offset": 2}))];
    let ctx = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::default() };
    let bare = apply_geometry_with(&effects[..1], &square, square.bounds().unwrap(), &ctx).bounds().unwrap();
    assert!(bare.width() > 20.0 && bare.width() < 60.0, "the copies overlap: {bare:?}");
    let area = (bare.width() + 4.0) * (bare.height() + 4.0);
    for square in [square, with_empty] {
        let out = apply_geometry_with(&effects, &square, square.bounds().unwrap(), &ctx);
        assert!(out.subpaths.len() == 1 && close(out.subpaths[0].area().abs(), area, 0.1), "{out:?}");
    }
}

/// A part of a path covers the copy of a part that winds the other way, and they are offset as one.
#[test]
fn parts_that_wind_opposite_ways_are_offset_with_their_copies() {
    let ctx = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::default() };
    for (d, by) in [("M0 0h20v20h-20zM30 0v20h20v-20zM100 0h40v20h-40z", 30.0), ("M0 0h20v20h-20zM30 0v20h20v-20z", 25.0)] {
        let parts = path(d);
        let effects = [fx("distort.transform", json!({"moveH": by, "copies": 1})), fx("path.offsetPath", json!({"offset": 2}))];
        let out = apply_geometry_with(&effects, &parts, parts.bounds().unwrap(), &ctx).to_bezpath();
        for x in [10.0, 29.0, 40.0, 51.0, 70.0] {
            assert_ne!(out.winding(Point::new(x, 10.0)), 0, "{d}: {x}");
        }
    }
}

/// An Offset Path of 0 leaves the copies before it as they are.
#[test]
fn an_offset_of_zero_changes_no_copies() {
    let squares = path("M0 0h20v20h-20zM10 0h20v20h-20z");
    let ctx = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::default() };
    let copy = fx("distort.transform", json!({"moveH": 200, "copies": 1}));
    let run = |effects: &[Effect]| apply_geometry_with(effects, &squares, squares.bounds().unwrap(), &ctx);
    assert_eq!(run(&[copy.clone(), fx("path.offsetPath", json!({"offset": 0}))]), run(&[copy]));
}
