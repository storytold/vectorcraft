//! Which way the parts of a path wind.
//!
//! The non-zero rule adds up the turns of everything on a path, so two parts that wind opposite ways
//! leave a hole where they overlap. A Transform effect, which can put copies of a path on one path with
//! it, uses these functions to keep its copies from doing that.

use std::f64::consts::{PI, TAU};

use craft_geom::{FillRule, ParamCurve, PathData, Point, Rect, SubPath, Vec2};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_area, try_boolean};

/// The most pairs of subpaths whose boxes [`winds_both_ways`] compares.
const MAX_PAIRS: usize = 1_000_000;

/// How many chords stand for a curved segment in [`winding`].
const CHORDS: u32 = 4;

/// The distance in points up to which two points are one point for [`winding`]: the direction from one to
/// the other can be rounding alone.
const SAME_POINT: f64 = 1e-6;

/// Do parts of what `path` fills wind opposite ways? They do in a subpath that crosses itself like a figure
/// eight, and where a subpath that winds against the largest one leaves the area of those that wind like the
/// largest. A hole lies in the shape around it, so it is no such part. The boxes of the subpaths tell for
/// most of them, and [`leaves`] for the others. The answer is no for more than [`MAX_PAIRS`] pairs of subpaths.
pub(crate) fn winds_both_ways(path: &PathData) -> bool {
    let mut areas = Vec::with_capacity(path.subpaths.len());
    for sp in &path.subpaths {
        let (area, turns) = winding(sp);
        if turns < 0.5 {
            return true;
        }
        areas.push(area);
    }
    let largest = areas.iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
    let wound = |way: f64| -> Vec<SubPath> {
        let wound = path.subpaths.iter().zip(&areas).filter(|(_, area)| **area * way > 0.0);
        wound.map(|(sp, _)| sp.clone()).collect()
    };
    let against = wound(-largest.signum());
    if against.is_empty() {
        return false;
    }
    let around = wound(largest.signum());
    if against.len().saturating_mul(around.len()) > MAX_PAIRS {
        return false;
    }
    let boxes = |parts: &[SubPath]| -> Vec<Rect> { parts.iter().filter_map(|sp| PathData::single(sp.clone()).bounds()).collect() };
    let shapes = boxes(&around);
    let lies_in_one = |hole: &Rect| shapes.iter().any(|shape| shape.inflate(SAME_POINT, SAME_POINT).contains_rect(*hole));
    !boxes(&against).iter().all(lies_in_one) || leaves(against, around)
}

/// Does a part of the area of the subpaths `holes` lie outside the area of the subpaths `shapes`? Open
/// subpaths are closed by a line. The answer is no for a part as thin as the error of path operations, and for
/// subpaths that are too complex for these.
fn leaves(holes: Vec<SubPath>, shapes: Vec<SubPath>) -> bool {
    let closed = |mut parts: Vec<SubPath>| {
        parts.iter_mut().for_each(|sp| sp.closed = true);
        PathData::new(parts)
    };
    let (holes, shapes) = (closed(holes), closed(shapes));
    let rule = FillRule::NonZero;
    let outside = try_boolean(&holes, rule, &shapes, rule, BoolOp::Difference, DEFAULT_PRECISION);
    outside.and_then(|outside| try_area(&outside, rule)).is_ok_and(|area| area > DEFAULT_PRECISION * holes.length())
}

/// Turn around every other copy in `path`, which holds copies of `each` subpaths one after another: the
/// second, the fourth and so on. When each copy is the one before it mirrored, they all wind one way then.
pub(crate) fn turn_every_other(path: &mut PathData, each: usize) {
    for copy in path.subpaths.chunks_mut(each.max(1)).skip(1).step_by(2) {
        copy.iter_mut().for_each(SubPath::reverse);
    }
}

/// The area of `sp`, positive when it runs clockwise on the screen, and how many times its outline turns
/// around in the direction of that area: once for an outline that doesn't cross itself, and not at all for a
/// figure eight. An open subpath is closed by a line.
fn winding(sp: &SubPath) -> (f64, f64) {
    let Some(start) = sp.anchors.first().map(|a| a.p) else { return (0.0, 1.0) };
    let mut edges: Vec<(Point, Vec2)> = vec![];
    let mut at = start;
    let mut line_to = |p: Point| {
        if at.distance(p) > SAME_POINT {
            edges.push((at, p - at));
            at = p;
        }
    };
    for i in 0..sp.segment_count() {
        let curve = sp.segment(i);
        if !sp.segment_is_line(i) {
            (1..CHORDS).for_each(|k| line_to(curve.eval(f64::from(k) / f64::from(CHORDS))));
        }
        line_to(curve.p3);
    }
    line_to(start);
    if edges.len() < 3 {
        return (0.0, 1.0);
    }
    let length: f64 = edges.iter().map(|(_, edge)| edge.hypot()).sum();
    let area = edges.iter().map(|(from, edge)| (*from - start).cross(*edge)).sum::<f64>() / 2.0;
    // The halves of a figure eight can have equal areas, and an outline can go out and back along one line.
    // The sign of the sum is then rounding alone.
    let even = area.abs() <= 1e-9 * length * length;
    let way = if even { 1.0 } else { area.signum() };
    let next = edges.iter().skip(1).chain(edges.first());
    let turned = edges.iter().zip(next).map(|((_, edge), (_, next))| turn(*edge, *next, way)).sum::<f64>() / TAU;
    if even { (0.0, turned.abs()) } else { (area, turned * way) }
}

/// The angle from `edge` to `next`, the edge after it, positive when it is clockwise on the screen. An edge
/// that runs straight back turns half around, clockwise when `way` is 1 and counterclockwise when it is -1.
fn turn(edge: Vec2, next: Vec2, way: f64) -> f64 {
    let (cross, dot) = (edge.cross(next), edge.dot(next));
    if dot < 0.0 && cross.abs() <= 1e-9 * dot.abs() { PI * way } else { cross.atan2(dot) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::svg_path as path;

    /// The path with every subpath turned around.
    fn turned(path: &PathData) -> PathData {
        let mut out = path.clone();
        out.subpaths.iter_mut().for_each(SubPath::reverse);
        out
    }

    #[test]
    fn an_outline_a_hole_and_an_island_wind_one_way() {
        for (what, d) in [
            ("a square", "M0 0h20v20h-20z"),
            ("an open square", "M0 0h20v20h-20"),
            ("a circle", "M0 10C0 4.5 4.5 0 10 0S20 4.5 20 10S15.5 20 10 20S0 15.5 0 10z"),
            ("a star whose lines cross", "M50 10L73.51 82.36L11.96 37.64L88.04 37.64L26.49 82.36Z"),
            ("a square with a spike out of it", "M0 0h10v-20v20h10v20h-20z"),
            ("a square with a cut into it", "M0 0h10v15v-15h10v20h-20z"),
            ("a square with three points at one corner", "M0 0h.0000001v.0000001h20v20h-20z"),
            ("a line out and back", "M0 0h20h-20z"),
            ("a hole in a square", "M0 0h20v20h-20zM5 5v10h10v-10z"),
            ("a hole that shares a corner with its square", "M0 0h20v20h-20zM0 0v10h10v-10z"),
            ("an island in a hole", "M0 0h40v40h-40zM5 5v30h30v-30zM10 10h20v20h-20z"),
            ("a hole in one leg of an L", "M0 0h40v10h-30v30h-10zM2 12v5h5v-5z"),
            (
                "a round hole in a circle",
                "M0 10C0 4.5 4.5 0 10 0S20 4.5 20 10S15.5 20 10 20S0 15.5 0 10zM5 10C5 12.8 7.2 15 10 15S15 12.8 15 10S12.8 5 10 5S5 7.2 5 10z",
            ),
            ("two squares that wind alike", "M0 0h20v20h-20zM30 0h10v10h-10z"),
            ("a square beside a line and a point", "M0 0h20v20h-20zM30 0h10M50 0z"),
        ] {
            let path = path(d);
            assert!(!winds_both_ways(&path), "{what}");
            assert!(!winds_both_ways(&turned(&path)), "{what}, turned around");
        }
        assert!(!winds_both_ways(&PathData::default()), "a path without subpaths");
    }

    #[test]
    fn a_figure_eight_and_parts_side_by_side_wind_both_ways() {
        for (what, d) in [
            ("two triangles of one line", "M0 0L20 20V0L0 20Z"),
            ("two triangles of different size", "M0 0L30 30V0L0 20Z"),
            ("two loops of one curve", "M0 0C100 -100 100 100 0 0C-100 -100 -100 100 0 0Z"),
            ("an open curve that its closing line crosses", "M0 0C10 -20 20 -20 30 0C40 20 50 20 60 0"),
            ("two squares that wind opposite ways", "M0 0h20v20h-20zM30 0v10h10v-10z"),
            ("a hole that leaves its square", "M0 0h20v20h-20zM10 5v10h20v-10z"),
            ("a square between the legs of an L", "M0 0h40v10h-30v30h-10zM20 20v10h10v-10z"),
            ("a hole that leaves a leg of an L", "M0 0h40v10h-30v30h-10zM5 15v10h10v-10z"),
            ("a figure eight beside a square", "M0 0h90v90h-90zM100 0L120 20V0L100 20Z"),
        ] {
            let path = path(d);
            assert!(winds_both_ways(&path), "{what}");
            assert!(winds_both_ways(&turned(&path)), "{what}, turned around");
        }
    }

    #[test]
    fn every_other_copy_is_turned_around() {
        let each = path("M0 0h20v20h-20zM5 5v10h10v-10z");
        let mut copies = PathData::new([&each, &each, &each, &each].into_iter().flat_map(|copy| copy.subpaths.clone()).collect());
        turn_every_other(&mut copies, each.subpaths.len());
        let around = turned(&each);
        let want: Vec<SubPath> = [&each, &around, &each, &around].into_iter().flat_map(|copy| copy.subpaths.clone()).collect();
        assert_eq!(copies.subpaths, want);
        assert!(around.subpaths[0].area() * each.subpaths[0].area() < 0.0, "a turned copy winds the other way");
        // A path without subpaths has nothing to turn.
        let mut none = PathData::default();
        turn_every_other(&mut none, 0);
        assert!(none.is_empty());
    }
}
