//! Which way the parts of a path wind.
//!
//! The non-zero rule adds up the turns of everything on a path, so two parts that wind opposite ways
//! leave a hole where they overlap. A Transform effect, which can put copies of a path on one path with
//! it, uses these functions to keep its copies from doing that.

use craft_geom::kurbo::ParamCurveDeriv;
use craft_geom::{BezPath, ParamCurve, PathData, Point, Rect, Shape, SubPath, Vec2};
use craft_pathops::DEFAULT_PRECISION;
use craft_pathops::addons::pathtools::{Place, crossings};

mod sweep;

/// The most segments whose crossings [`winds_both_ways`] looks for.
const MAX_CROSSED: usize = 3000;

/// The most places that [`winds_both_ways`] looks at, about, on a path that it cannot look at as a whole.
const PLACES: usize = 128;

/// The most work that [`winds_both_ways`] does for one path after the search for crossings. [`winding_at`] takes
/// one for each outline whose box it compares, and [`ELEMENT_WORK`] for each element of an outline around the
/// point. [`sweep::winds_both_ways`] can take half of the work, [`sweep::EDGE_WORK`] for each edge at a height.
const MAX_WORK: usize = 1 << 25;
const ELEMENT_WORK: usize = 16;

/// The distance in points up to which two points are one point.
const SAME_POINT: f64 = 1e-6;

/// Do parts of what `path` fills wind opposite ways, so that the turns of the path around some points add up to
/// more than zero and around others to less? They do in a subpath that crosses itself like a figure eight, and
/// where a hole leaves the shape around it or is in it twice. The turns only change across the path, and along
/// it only where it crosses itself, so one place between each two crossings tells for both sides of that
/// stretch. Open subpaths are closed by a line. A part about as thin as the error of path operations can be missed.
///
/// A path with more than [`MAX_CROSSED`] segments, or with crossings that are too tangled, is looked at from top to
/// bottom first ([`sweep::winds_both_ways`]). That finds parts with room for a square with sides of about twice
/// the same error. When it finds none, or takes more than half of [`MAX_WORK`] because very many edges lie side
/// by side, about [`PLACES`] places on the path are looked at too. A narrower part between these places can be
/// missed. `None` when the answer is not known: the search from top to bottom took too much, and the places show no
/// parts that wind opposite ways. `None` also when the places between crossings take more than [`MAX_WORK`].
pub(crate) fn winds_both_ways(path: &PathData) -> Option<bool> {
    let (closed, outlines) = closed_outlines(path);
    let Some(aside) = precision(&outlines) else { return Some(false) };
    let count: usize = closed.subpaths.iter().map(SubPath::segment_count).sum();
    let crossed = (count <= MAX_CROSSED).then(|| crossings(&[&closed], true)).flatten();
    let mut half = MAX_WORK / 2;
    let swept = if crossed.is_none() { sweep::winds_both_ways(&outlines, aside, &mut half) } else { None };
    if swept == Some(true) {
        return swept;
    }
    // What the places tell when all of them wind one way. Those between crossings stand for the whole path.
    let one_way = if crossed.is_some() { Some(false) } else { swept };
    let mut cuts = cuts(&closed, count, crossed);
    let (mut left, mut with, mut against) = (MAX_WORK / 2 + half, false, false);
    for (sp, cuts) in closed.subpaths.iter().zip(&mut cuts) {
        for (place, normal) in places(sp, cuts) {
            for side in [place + normal * aside, place - normal * aside] {
                let Some(turns) = winding_at(&outlines, side, &mut left) else { return swept };
                with |= turns > 0;
                against |= turns < 0;
            }
            if with && against {
                return Some(true);
            }
        }
    }
    one_way
}

/// The subpaths of `path` that have segments, closed, and the outline of each.
fn closed_outlines(path: &PathData) -> (PathData, Vec<Outline>) {
    let closed = PathData::new(path.subpaths.iter().map(SubPath::closed_for_fill).filter(|sp| sp.segment_count() > 0).collect());
    let outlines = closed.subpaths.iter().map(Outline::of).collect();
    (closed, outlines)
}

/// How far from `outlines` a place beside them is: the error of path operations, or less when they are small.
/// `None` without outlines.
fn precision(outlines: &[Outline]) -> Option<f64> {
    let all = outlines.iter().map(|o| o.bounds).reduce(|a, b| a.union(b))?;
    Some(DEFAULT_PRECISION.min(1e-3 * all.width().max(all.height())))
}

/// A subpath as a path of its own.
struct Outline {
    path: BezPath,
    bounds: Rect,
    /// What it takes of [`MAX_WORK`] to count its turns around a point.
    work: usize,
}

impl Outline {
    fn of(sp: &SubPath) -> Self {
        let mut path = BezPath::new();
        sp.to_bezpath_into(&mut path);
        Self { bounds: path.bounding_box(), work: path.elements().len().saturating_mul(ELEMENT_WORK), path }
    }
}

/// How many times `outlines` turn around `p`, those that wind one way minus those that wind the other way.
/// `None` when that takes more than the work `left`.
fn winding_at(outlines: &[Outline], p: Point, left: &mut usize) -> Option<i32> {
    *left = left.checked_sub(outlines.len())?;
    let mut turns = 0;
    for outline in outlines.iter().filter(|o| o.bounds.contains(p)) {
        *left = left.checked_sub(outline.work)?;
        turns += outline.path.winding(p);
    }
    Some(turns)
}

/// Where each subpath of `path` crosses itself or another one, as the number of the segment plus the place on
/// it, in order. Without the crossings of a path (`crossed`), the starts of about [`PLACES`] of its `count`
/// segments.
fn cuts(path: &PathData, count: usize, crossed: Option<Vec<Vec<Place>>>) -> Vec<Vec<f64>> {
    let mut cuts = vec![vec![]; path.subpaths.len()];
    let found: Vec<Place> = if let Some(paths) = crossed {
        paths.into_iter().flatten().collect()
    } else {
        let starts = path.subpaths.iter().enumerate().flat_map(|(at, sp)| (0..sp.segment_count()).map(move |segment| (at, segment, 0.0)));
        starts.step_by(count / PLACES + 1).collect()
    };
    for (at, segment, t) in found {
        if let Some(cuts) = cuts.get_mut(at) {
            cuts.push(segment as f64 + t);
        }
    }
    cuts
}

/// A place on each stretch of the closed subpath `sp` between two of `cuts`, with the direction across `sp`
/// there. A segment that starts and ends at one point is a stretch of its own.
fn places(sp: &SubPath, cuts: &mut Vec<f64>) -> Vec<(Point, Vec2)> {
    let count = sp.segment_count();
    let is_loop = |segment: &usize| {
        let curve = sp.segment(*segment);
        curve.p0.distance(curve.p3) <= SAME_POINT
    };
    cuts.extend((0..count).filter(is_loop).flat_map(|segment| [segment as f64, (segment + 1) as f64]));
    if cuts.is_empty() {
        cuts.push(0.0);
    }
    cuts.sort_by(f64::total_cmp);
    let around = cuts.first().map(|first| first + count as f64);
    let next = cuts.iter().skip(1).copied().chain(around);
    cuts.iter().copied().zip(next).filter_map(|(from, to)| place_between(sp, from, to)).collect()
}

/// The middle of the longest part of a segment of the closed subpath `sp` between `from` and `to`, with the
/// direction across `sp` there. `None` when `sp` has no length there.
fn place_between(sp: &SubPath, from: f64, to: f64) -> Option<(Point, Vec2)> {
    let mut longest = (0.0, None);
    for at in from.floor() as usize..to.ceil() as usize {
        let (start, end) = ((from - at as f64).max(0.0), (to - at as f64).min(1.0));
        if end - start <= 1e-9 {
            continue;
        }
        let curve = sp.segment(at % sp.segment_count().max(1));
        let middle = (start + end) / 2.0;
        let place = curve.eval(middle);
        let length = curve.eval(start).distance(place) + place.distance(curve.eval(end));
        let along = curve.deriv().eval(middle).to_vec2();
        if length > longest.0 && along.hypot() > 0.0 {
            longest = (length, Some((place, Vec2::new(-along.y, along.x) / along.hypot())));
        }
    }
    longest.1
}

/// Turn around every other copy in `path`, which holds copies of `each` subpaths one after another: the
/// second, the fourth and so on. When each copy is the one before it mirrored, they all wind one way then.
pub(crate) fn turn_every_other(path: &mut PathData, each: usize) {
    for copy in path.subpaths.chunks_mut(each.max(1)).skip(1).step_by(2) {
        copy.iter_mut().for_each(SubPath::reverse);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{comb_with_teeth_of_many_heights, square_with_small_loop, svg_path as path};
    use craft_geom::{Affine, shapes};

    /// A square twice and a hole in it three times.
    const HOLES: &str = "M0 0h40v40h-40zM0 0h40v40h-40zM5 5v10h10v-10zM5 5v10h10v-10zM5 5v10h10v-10z";

    /// The path with every subpath turned around.
    fn turned(path: &PathData) -> PathData {
        let mut out = path.clone();
        out.subpaths.iter_mut().for_each(SubPath::reverse);
        out
    }

    /// What [`sweep::winds_both_ways`] finds in `path`.
    fn swept(path: &PathData) -> Option<bool> {
        let (_, outlines) = closed_outlines(path);
        sweep::winds_both_ways(&outlines, precision(&outlines)?, &mut (MAX_WORK / 2))
    }

    /// What it finds in `path`, in the path turned around and in the path on a slant.
    fn swept_each_way(path: &PathData) -> [Option<bool>; 3] {
        [swept(path), swept(&turned(path)), swept(&path.transformed(Affine::new([1.0, 0.3, 0.2, 1.0, 0.0, 0.0])))]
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
            ("a hole in a square that is there twice", "M0 0h40v40h-40zM0 0h40v40h-40zM5 5v10h10v-10z"),
            ("a hole that is there twice, in a square that is too", "M0 0h40v40h-40zM0 0h40v40h-40zM5 5v10h10v-10zM5 5v10h10v-10z"),
            ("a hole that leaves one of two squares for the other", "M0 0h20v20h-20zM15 0h20v20h-20zM10 5v10h15v-10z"),
            ("an outline that runs around twice", "M0 0h40v40h-40v-35h35v30h-30v-35z"),
        ] {
            let path = path(d);
            assert_eq!(winds_both_ways(&path), Some(false), "{what}");
            assert_eq!(winds_both_ways(&turned(&path)), Some(false), "{what}, turned around");
            assert_eq!(swept_each_way(&path), [Some(false); 3], "{what}, from top to bottom");
        }
        assert_eq!(winds_both_ways(&PathData::default()), Some(false), "a path without subpaths");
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
            ("a small loop that turns back in an outline that turns once", "M10 60L40 10L40 30L20 30L50 60Z"),
            ("a hole that is there twice", "M0 0h40v40h-40zM5 5v10h10v-10zM5 5v10h10v-10z"),
            ("two holes that overlap", "M0 0h40v40h-40zM5 5v10h10v-10zM10 10v10h10v-10z"),
            ("a hole that is there three times, in a square that is there twice", HOLES),
        ] {
            let path = path(d);
            assert_eq!(winds_both_ways(&path), Some(true), "{what}");
            assert_eq!(winds_both_ways(&turned(&path)), Some(true), "{what}, turned around");
            assert_eq!(swept_each_way(&path), [Some(true); 3], "{what}, from top to bottom");
        }
    }

    /// A figure eight of many short lines, and a square of them.
    #[test]
    fn a_path_of_many_segments_tells_which_way_its_parts_wind() {
        let steps = |from: Point, to: Point| (0..1000).map(move |k| from.lerp(to, f64::from(k) / 1000.0));
        for (corners, both) in
            [([(0.0, 0.0), (20.0, 20.0), (20.0, 0.0), (0.0, 20.0)], true), ([(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)], false)]
        {
            let corners = corners.map(|(x, y)| Point::new(x, y));
            let next = corners.iter().cycle().skip(1);
            let points: Vec<Point> = corners.iter().zip(next).flat_map(|(from, to)| steps(*from, *to)).collect();
            let path = PathData::single(SubPath::polyline(&points, true));
            assert!(path.subpaths[0].segment_count() > MAX_CROSSED);
            assert_eq!(winds_both_ways(&path), Some(both), "{corners:?}");
            assert_eq!(swept_each_way(&path), [Some(both); 3], "{corners:?}");
        }
    }

    /// Beside a square, the first part is wide enough at one end only. The second leans, and each of its short
    /// lines moves it to the side by less than its width. The third consists of strips that are too narrow alone.
    /// The last has short tabs on its left side, and every second one touches it.
    #[test]
    fn narrow_parts_are_found_from_top_to_bottom() {
        let square = path("M0 10h20v20h-20z").subpaths;
        let side = |x: f64| (0..=40).map(move |k| Point::new(x + 0.003 * f64::from(k), 0.001 * f64::from(k)));
        let leaning: Vec<Point> = side(0.0).chain(side(0.05).rev()).collect();
        let upright = |(left, right): (f64, f64), (top, bottom): (f64, f64)| {
            SubPath::polyline(&[(left, top), (left, bottom), (right, bottom), (right, top)].map(Point::from), true)
        };
        let strip = |k: i32| upright((0.0075 * f64::from(k), 0.0075 * f64::from(k + 1)), (0.1 * f64::from(k), 1.0));
        let tab = |k: i32| {
            let sides = [(-0.05, -0.03), (-0.05, 0.0), (-0.025, -0.01), (-0.025, 0.0)][k as usize % 4];
            upright(sides, (0.004 * f64::from(k), 0.004 * f64::from(k + 1)))
        };
        for (what, part) in [
            ("tapered", path("M0 0L1 .1L.12 0Z").subpaths),
            ("leaning", vec![SubPath::polyline(&leaning, true)]),
            ("strips side by side", (0..4).map(strip).collect()),
            ("tabs", std::iter::once(upright((0.0, 0.1), (0.0, 0.08))).chain((0..20).map(tab)).collect()),
        ] {
            for (against, part) in [(true, PathData::new(part.clone())), (false, turned(&PathData::new(part)))] {
                let both = PathData::new(square.iter().chain(&part.subpaths).cloned().collect());
                assert_eq!([swept(&both), swept(&turned(&both))], [Some(against); 2], "{what}, against the square: {against}");
            }
        }
    }

    /// A slanting strip beside the square is 0.012 pt wide. It has no room for an upright square with sides of 0.01
    /// pt, but a place 0.01 pt beside one of its long sides lies in it.
    #[test]
    fn a_narrow_slanting_strip_beside_a_path_of_many_segments_is_found() {
        let strip = path("M1100 0L1200 100L1200.0085 99.9915L1100.0085 -.0085Z");
        for (against, strip) in [(true, strip.clone()), (false, turned(&strip))] {
            let mut both = square_with_small_loop(false);
            both.subpaths.extend(strip.subpaths);
            assert_eq!([winds_both_ways(&both), winds_both_ways(&turned(&both))], [Some(against); 2], "against the square: {against}");
        }
    }

    /// A figure eight so far from zero that a millionth of its precision is less than its coordinates can tell
    /// apart.
    #[test]
    fn a_small_figure_eight_far_away_winds_both_ways_from_top_to_bottom() {
        let far = path("M0 0h.125L0 .125h.125z").transformed(Affine::translate((0.0, 3_000_000.0)));
        assert_eq!([swept(&far), swept(&turned(&far))], [Some(true); 2]);
    }

    /// The square has a thousand short lines on each side, and the loop has four.
    #[test]
    fn a_small_loop_on_a_path_of_many_segments_tells_which_way_it_winds() {
        for against in [true, false] {
            let path = square_with_small_loop(against);
            assert_eq!(path.subpaths[0].segment_count(), 4004);
            let found = [winds_both_ways(&path), winds_both_ways(&turned(&path))];
            assert_eq!(found, [Some(against); 2], "the loop winds against the square: {against}");
            assert_eq!(swept_each_way(&path), [Some(against); 3], "the loop winds against the square: {against}");
        }
    }

    /// The places on the teeth of the comb all wind one way, but they leave out most teeth. The search from top to
    /// bottom would look at all of them, which takes too much.
    #[test]
    fn a_path_that_is_not_looked_at_as_a_whole_gives_no_answer() {
        let comb = comb_with_teeth_of_many_heights();
        assert!(comb.subpaths[0].segment_count() > MAX_CROSSED);
        assert_eq!([swept(&comb), swept(&turned(&comb))], [None; 2], "from top to bottom");
        let (closed, outlines) = closed_outlines(&comb);
        let count = closed.subpaths[0].segment_count();
        let mut left = MAX_WORK;
        let sides = places(&closed.subpaths[0], &mut cuts(&closed, count, None)[0])
            .into_iter()
            .flat_map(|(at, across)| [at + across * 0.01, at - across * 0.01]);
        let turns: Vec<i32> = sides.map(|side| winding_at(&outlines, side, &mut left).unwrap()).collect();
        assert!(turns.len() > PLACES && turns.contains(&0), "{turns:?}");
        assert!(turns.iter().max() == Some(&0) || turns.iter().min() == Some(&0), "{turns:?}");
        assert_eq!([winds_both_ways(&comb), winds_both_ways(&turned(&comb))], [None; 2]);
    }

    /// Looking at a place of each of these squares takes more than the limit of work, so the search from top to
    /// bottom decides, and the last square decides there. Each square that stands a little lower than the one before
    /// it also adds two heights to that search, which is then over its limit too, and nothing tells the answer.
    #[test]
    fn many_separate_squares_tell_whether_one_winds_the_other_way() {
        for (lower, one_way, both_ways) in [(0.0, Some(false), Some(true)), (0.04, None, None)] {
            let square = |k: u32| {
                let (x, y) = (f64::from(k % 100) * 10.0, f64::from(k / 100) * 10.0 + f64::from(k % 100) * lower);
                shapes::rectangle(Rect::new(x, y, x + 5.0, y + 5.0)).subpaths
            };
            let mut squares = PathData::new((0..5001).flat_map(square).collect());
            assert!(2 * squares.subpaths.len().pow(2) > MAX_WORK);
            assert_eq!([winds_both_ways(&squares), swept(&squares)], [one_way; 2], "all wind one way, each {lower} lower");
            squares.subpaths.last_mut().unwrap().reverse();
            let found = [winds_both_ways(&squares), swept(&squares)];
            assert_eq!(found, [both_ways; 2], "the last one winds the other way, each {lower} lower");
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
