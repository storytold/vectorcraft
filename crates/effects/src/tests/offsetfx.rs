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
