//! Offset Path follows the area a path fills on the page.

use craft_geom::{FillRule, PathData};
use craft_pathops::Join;
use kurbo::{BezPath, Point, Shape};
use serde_json::json;

use super::{close, fx};
use crate::{GeomContext, apply_geometry_with, offset_filled};

/// Two squares that wind alike, one inside the other.
const NESTED: &str = "M10 10h80v80h-80zM30 30h40v40h-40z";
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
    let ring = "M10 10h80v80h-80zM30 30v40h40v-40z";
    for d in [circle, ring, &format!("{circle}M100 0h20v20h-20z")] {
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

#[test]
fn a_path_whose_outline_is_too_complex_to_offset_is_offset_as_it_is() {
    // A star of 31 points, each joined to the 15th after it.
    let point = |i: u32| Point::new(50.0, 50.0) + 50.0 * kurbo::Vec2::from_angle(f64::from(i * 15 % 31) * std::f64::consts::TAU / 31.0);
    let star = PathData::single(craft_geom::SubPath::polyline(&(0..31).map(point).collect::<Vec<_>>(), true));
    let offset = |p: &PathData| craft_pathops::try_offset_path(p, 3.0, Join::Miter, 4.0);
    let outline = crate::offset::fill_outline(&star, FillRule::EvenOdd, false).unwrap();
    assert!(offset(&outline).is_err());
    assert_eq!(offset_filled(&star, FillRule::EvenOdd, 3.0, Join::Miter, 4.0), Ok(offset(&star).unwrap()));
}

#[test]
fn overlapping_transform_copies_are_offset_together() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

    let effects = [fx("distort.transform", json!({"moveH": 10, "copies": 1})), fx("path.offsetPath", json!({"offset": 2}))];
    let square = path("M0 0h20v20h-20z");
    let ctx = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::default() };
    let own = apply_geometry_with(&effects, &square, square.bounds().unwrap(), &ctx);
    // The effects of a group around it.
    let mut leaf = Node::path(NodeId(2), square.clone(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let NodeKind::Path { rule, .. } = &mut leaf.kind else { panic!("a path") };
    *rule = FillRule::EvenOdd;
    let mut group = Node::group(NodeId(1), vec![Arc::new(leaf)]);
    crate::reshape::reshape_leaves_within(&mut group, &effects.each_ref(), crate::geometry::Budget::EFFECTS, None);
    let (grouped, _) = crate::reshape::leaf_geometry(&group.children().unwrap()[0]).unwrap();
    // Copies of the object, and Offset Path on its stroke.
    let mut object = Node::path(NodeId(3), PathData::default(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    object.appearance.effects.push(effects[0].clone());
    object.appearance.items[1].effects_mut().push(effects[1].clone());
    let ctx_of = GeomContext { rule: FillRule::EvenOdd, ..GeomContext::of(&object) };
    let copied = apply_geometry_with(&object.appearance.effects, &square, square.bounds().unwrap(), &ctx_of);
    let stroke = &object.appearance.items[1];
    let on_stroke = apply_geometry_with(stroke.effects(), &copied, copied.bounds().unwrap(), &ctx_of.item(stroke));
    for (what, out) in [("own effects", own), ("effects of its group", grouped), ("an effect of its stroke", on_stroke)] {
        assert!(out.subpaths.len() == 1 && close(out.subpaths[0].area().abs(), 34.0 * 24.0, 0.1), "{what}: {out:?}");
    }
    // Copies of a hole that don't overlap keep it.
    let nested = path(NESTED);
    let apart = [fx("distort.transform", json!({"moveH": 200, "copies": 1})), fx("path.offsetPath", json!({"offset": 2}))];
    let out = apply_geometry_with(&apart, &nested, nested.bounds().unwrap(), &ctx).to_bezpath();
    assert_eq!([50.0, 250.0].map(|x| out.winding(Point::new(x, 50.0))), [0, 0]);
}
