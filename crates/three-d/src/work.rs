//! How much work building 3D geometry takes. Most stages of a surface count their steps before they
//! run, from sizes known by then (the outline's points, its edges, the bands and slices of a solid,
//! the steps of a sweep), or the segments of the outlines that a boolean unites or cuts. A stage
//! whose steps show only as it runs, such as a search or the copies an effect makes, counts them when
//! it ends and has a limit of its own. With these counts a caller that builds many surfaces can bound
//! them together ([`within_geometry_work`]) as well as each by its own limits. A step is one edge of
//! an outline looked at.

use std::cell::Cell;

use craft_geom::{PathData, Rect};

/// The steps one point of an outline or profile counts as, sampled or placed.
pub(crate) const POINT: usize = 8;

/// The steps one face counts as: its corners placed, projected, shaded and kept.
pub(crate) const FACE: usize = 32;

/// The steps one pair of segments counts as when outlines are united, where the pair's bounds
/// overlap and the segments may cross.
pub(crate) const PAIR: usize = 64;

/// Most pairs of segments [`spend_overlap_work`] counts: the boolean refuses outlines with more
/// segments whose bounds overlap (`craft_pathops`).
const MAX_UNION_PAIRS: usize = 1 << 22;

// Not carried: a limit and its count hold for one build, which stays on its thread.
thread_local! {
    static WORK: Cell<u64> = const { Cell::new(0) };
    /// The [`WORK`] past which nothing more is built, within [`within_geometry_work`].
    static MOST: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// The steps taken on this thread so far to build 3D geometry. It only grows: a caller compares it
/// before and after a build.
pub fn geometry_work() -> u64 {
    WORK.get()
}

/// `build`, with at most `steps` steps of 3D geometry. A build that needs more stops at the count
/// that passes them, or at the next one, and gives an error or an incomplete result: before the
/// stage that would pass them, or after it where the stage is counted when it ends.
/// [`geometry_work`] then counts more than `steps` for it, which tells the caller that it did not fit.
pub fn within_geometry_work<T>(steps: u64, build: impl FnOnce() -> T) -> T {
    let _restore = Restore(MOST.get());
    MOST.set(WORK.get().saturating_add(steps).min(MOST.get()));
    build()
}

/// `build` without the limit of the enclosing [`within_geometry_work`], for a build whose result is
/// kept for later uses and so has to be complete. Its steps count, so the next count after it is
/// refused when they do not fit.
pub fn whole_geometry_work<T>(build: impl FnOnce() -> T) -> T {
    let _restore = Restore(MOST.get());
    MOST.set(u64::MAX);
    build()
}

/// Sets [`MOST`] back to what it was when dropped.
struct Restore(u64);

impl Drop for Restore {
    fn drop(&mut self) {
        MOST.set(self.0);
    }
}

/// Counts `steps`, before they are taken where their number is known by then. `false` when they do
/// not fit the enclosing [`within_geometry_work`]: no more are to be taken then, and every later
/// count in it gives `false` too.
pub fn spend_geometry_work(steps: usize) -> bool {
    let work = WORK.get().saturating_add(u64::try_from(steps).unwrap_or(u64::MAX));
    WORK.set(work);
    work <= MOST.get()
}

/// Counts the work of drawing `faces` faces, as [`spend_geometry_work`] counts steps.
pub fn spend_face_work(faces: usize) -> bool {
    spend_geometry_work(faces.saturating_mul(FACE))
}

/// [`spend_geometry_work`] as the result a build returns.
pub(crate) fn charge(steps: usize) -> Result<(), String> {
    if spend_geometry_work(steps) { Ok(()) } else { Err("The 3D surfaces take too much work together".into()) }
}

/// The bounds of each segment of `path`, taken around its control points.
pub fn segment_boxes(path: &PathData) -> Vec<Rect> {
    let drawn = path.subpaths.iter().filter(|sp| sp.anchors.len() >= 2);
    let segments = drawn.flat_map(|sp| (0..sp.segment_count()).map(move |i| sp.segment(i)));
    segments.map(|c| Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2)).collect()
}

/// Counts the work of uniting outlines whose segments have the bounds `boxes`, before it is done:
/// each box, and each pair of boxes that overlap, a possible crossing, as `times` pairs. `false` as
/// [`spend_geometry_work`] gives it.
pub fn spend_overlap_work(boxes: &[Rect], times: usize) -> bool {
    let pairs = overlapping_pairs(boxes).saturating_mul(times).min(MAX_UNION_PAIRS);
    spend_geometry_work(boxes.len().saturating_mul(POINT).saturating_add(pairs.saturating_mul(PAIR)))
}

/// Counts the work of one boolean on `areas` together before it is done: each segment of them, and
/// each pair whose bounds overlap ([`spend_overlap_work`]). An open subpath counts with the segment
/// that closes it, as a boolean closes it. `false` as [`spend_geometry_work`] gives it.
pub fn spend_boolean_work<'a>(areas: impl IntoIterator<Item = &'a PathData>) -> bool {
    let mut boxes = vec![];
    for area in areas {
        boxes.extend(segment_boxes(area));
        let open = area.subpaths.iter().filter(|sp| !sp.closed && sp.anchors.len() >= 2);
        boxes.extend(open.filter_map(|sp| {
            let (last, first) = (sp.anchors.last()?, sp.anchors.first()?);
            Some(Rect::from_points(last.p, first.p))
        }));
    }
    spend_overlap_work(&boxes, 1)
}

/// Counts the work of uniting `areas` before it is done: a boolean on each alone, then one on all of
/// them ([`spend_boolean_work`]). `false` as [`spend_geometry_work`] gives it.
pub fn spend_union_work(areas: &[&PathData]) -> bool {
    areas.iter().all(|area| spend_boolean_work([*area])) && (areas.len() < 2 || spend_boolean_work(areas.iter().copied()))
}

/// [`spend_boolean_work`] on the outlines of `path` as the result a build returns.
pub(crate) fn charge_union(path: &PathData) -> Result<(), String> {
    if spend_boolean_work([path]) { Ok(()) } else { charge(0) }
}

/// Counts that are added to at a place and summed up to one, each in the logarithm of their number
/// (a Fenwick tree).
struct Counts(Vec<isize>);

impl Counts {
    fn add(&mut self, place: usize, by: isize) {
        let mut i = place + 1;
        while let Some(count) = self.0.get_mut(i) {
            *count += by;
            i += 1 << i.trailing_zeros();
        }
    }

    /// The sum of the counts before place `end`.
    fn before(&self, end: usize) -> isize {
        let (mut i, mut sum) = (end, 0);
        while i > 0 {
            sum += self.0.get(i).copied().unwrap_or(0);
            i -= 1 << i.trailing_zeros();
        }
        sum
    }
}

/// How many pairs of `boxes` overlap, those that touch included. The boxes are swept by their left
/// and right ends, with the lower and upper ends of the open ones counted by place.
fn overlapping_pairs(boxes: &[Rect]) -> usize {
    let mut ys: Vec<f64> = boxes.iter().flat_map(|b| [b.y0, b.y1]).collect();
    ys.sort_by(f64::total_cmp);
    let below = |y: f64| ys.partition_point(|v| *v < y);
    let upto = |y: f64| ys.partition_point(|v| *v <= y);
    // Left ends before right ends at the same place: boxes that touch overlap. Adding 0 makes -0 the
    // same place as 0.
    let mut ends: Vec<(f64, bool, &Rect)> = boxes.iter().flat_map(|b| [(b.x0 + 0.0, false, b), (b.x1 + 0.0, true, b)]).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (mut lower, mut upper) = (Counts(vec![0; ys.len() + 1]), Counts(vec![0; ys.len() + 1]));
    let mut pairs = 0usize;
    for (_, closes, b) in ends {
        if closes {
            lower.add(below(b.y0), -1);
            upper.add(below(b.y1), -1);
            continue;
        }
        // The open boxes that start at or below its top, without those that end under it.
        let met = lower.before(upto(b.y1)) - upper.before(below(b.y0));
        pairs = pairs.saturating_add(usize::try_from(met).unwrap_or(0));
        lower.add(below(b.y0), 1);
        upper.add(below(b.y1), 1);
    }
    pairs
}

#[cfg(test)]
mod tests {
    use craft_geom::{FillRule, Point, SubPath};

    use super::*;
    use crate::{Bevel, BevelShape, Extrude, Inflate, Revolve, View};

    /// The steps `build` counts.
    fn steps<T>(build: impl FnOnce() -> T) -> u64 {
        let before = geometry_work();
        build();
        geometry_work() - before
    }

    fn square(x: f64, y: f64, size: f64) -> SubPath {
        SubPath::polyline(&[Point::new(x, y), Point::new(x + size, y), Point::new(x + size, y + size), Point::new(x, y + size)], true)
    }

    /// A closed polygon of `count` straight edges around a circle.
    fn polygon(count: usize) -> PathData {
        let at = |i: usize| {
            let (s, c) = (std::f64::consts::TAU * i as f64 / count as f64).sin_cos();
            Point::new(100.0 + 100.0 * c, 100.0 + 100.0 * s)
        };
        PathData::single(SubPath::polyline(&(0..count).map(at).collect::<Vec<_>>(), true))
    }

    fn extrude(path: &PathData, options: Extrude) -> Result<Vec<crate::Facet>, String> {
        crate::extrude(path, FillRule::NonZero, path.bounds().unwrap(), options, View::default())
    }

    #[test]
    fn a_limit_holds_to_the_step_and_ends_with_its_build() {
        let (at_limit, past) = within_geometry_work(10, || (spend_geometry_work(10), spend_geometry_work(1)));
        assert!(at_limit && !past);
        assert!(spend_geometry_work(1_000), "no limit outside");
        // A limit inside another never gives more than the outer one has left.
        let inner = within_geometry_work(10, || within_geometry_work(1_000, || spend_geometry_work(11)));
        assert!(!inner);
        assert_eq!(steps(|| within_geometry_work(1, || spend_geometry_work(5))), 5, "steps refused are counted");
    }

    #[test]
    fn boolean_work_counts_the_straight_closing_chord() {
        let mut open = square(0.0, 0.0, 10.0);
        open.closed = false;
        let plain = PathData::single(open.clone());
        open.anchors[0].h_in = Point::new(-100.0, 0.0);
        open.anchors[3].h_out = Point::new(-100.0, 10.0);
        let handled = PathData::single(open);
        let neighbor = PathData::single(square(-30.0, 0.0, 10.0));
        let budget = steps(|| spend_boolean_work([&plain, &neighbor]));
        assert!(within_geometry_work(budget, || spend_boolean_work([&handled, &neighbor])));
    }

    /// An extruded solid counts at least [`FACE`] for each face it builds, more for more points,
    /// bevel steps and twist, and the same each time.
    #[test]
    fn an_extruded_solid_counts_its_faces_before_they_are_built() {
        let options = Extrude { depth: 20.0, ..Extrude::default() };
        let bevel = Some(Bevel { shape: BevelShape::Rounded, width: 4.0, ..Bevel::default() });
        let (small, large) = (polygon(8), polygon(400));
        let plain = steps(|| extrude(&small, options).unwrap());
        assert_eq!(steps(|| extrude(&small, options).unwrap()), plain);
        // A closed solid draws only the faces turned toward the viewer; it builds one for each edge.
        assert!(plain >= (8 * FACE) as u64, "{plain}");
        let more = steps(|| extrude(&large, options).unwrap());
        assert!(more >= (400 * FACE) as u64 && more > 10 * plain, "{more} {plain}");
        let beveled = steps(|| extrude(&small, Extrude { bevel, ..options }).unwrap());
        assert!(beveled > plain, "{beveled} {plain}");
        let twisted = steps(|| extrude(&small, Extrude { twist: 180.0, ..options }).unwrap());
        assert!(twisted > plain, "{twisted} {plain}");
    }

    /// A build stops before the stage that passes the limit, and one that fits exactly is built.
    #[test]
    fn a_solid_past_the_steps_it_may_take_is_not_built() {
        let path = polygon(200);
        let options = Extrude { depth: 20.0, ..Extrude::default() };
        let needed = steps(|| extrude(&path, options).unwrap());
        let built = within_geometry_work(needed, || extrude(&path, options)).unwrap();
        assert_eq!(built, extrude(&path, options).unwrap());
        assert!(!built.is_empty());
        let mut result = Ok(vec![]);
        let taken = steps(|| result = within_geometry_work(100, || extrude(&path, options)));
        assert!(result.is_err());
        assert!(taken > 100 && taken < needed, "stopped part way: {taken} of {needed}");
        // An inflated shape and a sweep stop too.
        let b = path.bounds().unwrap();
        let inflate = || crate::inflate(&path, FillRule::NonZero, b, Inflate::default(), View::default());
        let revolve = || crate::revolve(&path, b, Revolve::default());
        assert!(inflate().is_ok() && revolve().is_ok());
        for needed in [steps(inflate), steps(revolve)] {
            assert!(needed > (200 * FACE) as u64, "{needed}");
        }
        assert!(within_geometry_work(steps(inflate) / 2, inflate).is_err());
        assert!(within_geometry_work(steps(revolve) / 2, revolve).is_err());
    }

    /// Outlines that overlap count each pair that may cross before they are united; outlines apart
    /// from each other count only their own corners.
    #[test]
    fn a_union_counts_the_pairs_that_may_cross() {
        let apart = PathData::new((0..20).map(|i| square(f64::from(i) * 20.0, 0.0, 10.0)).collect());
        let over = PathData::new((0..20).map(|i| square(f64::from(i), f64::from(i), 10.0)).collect());
        let (apart, over) = (steps(|| charge_union(&apart).unwrap()), steps(|| charge_union(&over).unwrap()));
        assert!(over > apart, "{over} {apart}");
        assert!(apart >= (20 * 4 * PAIR) as u64, "the corners of each square: {apart}");
        assert!(within_geometry_work(apart, || charge_union(&PathData::new(vec![square(0.0, 0.0, 10.0)]))).is_ok());
        // Squares in one column overlap across but not down: only the corners of each count.
        let stacked = PathData::new((0..1_500).map(|i| square(0.0, f64::from(i) * 20.0, 10.0)).collect());
        assert_eq!(steps(|| charge_union(&stacked).unwrap()), (6_000 * (POINT + PAIR)) as u64);
        // More pairs than a union takes count as the most it takes.
        let piled = PathData::new((0..1_000).map(|_| square(0.0, 0.0, 10.0)).collect());
        assert_eq!(steps(|| charge_union(&piled).unwrap()), (4_000 * POINT + MAX_UNION_PAIRS * PAIR) as u64);
    }

    /// A boolean counts its areas together, open ones as closed; a union counts each area alone first.
    #[test]
    fn a_boolean_counts_its_areas_together_and_a_union_each_alone_too() {
        let (a, b) = (PathData::new(vec![square(0.0, 0.0, 10.0)]), PathData::new(vec![square(5.0, 5.0, 10.0)]));
        let one = steps(|| assert!(spend_boolean_work([&a])));
        // Its four corners.
        assert_eq!(one, (4 * (POINT + PAIR)) as u64);
        // Two squares that overlap cross at two places.
        let both = steps(|| assert!(spend_boolean_work([&a, &b])));
        assert_eq!(both, 2 * one + (2 * PAIR) as u64);
        assert_eq!(steps(|| assert!(spend_union_work(&[&a, &b]))), 2 * one + both);
        assert_eq!(steps(|| assert!(spend_union_work(&[&a]))), one);
        let mut open = a.clone();
        open.subpaths[0].closed = false;
        assert_eq!(steps(|| assert!(spend_boolean_work([&open]))), one);
        assert!(!within_geometry_work(both - 1, || spend_boolean_work([&a, &b])));
    }

    /// A build whose result is kept runs to its end inside a limit, also a limit passed before it,
    /// and what follows it is refused.
    #[test]
    fn a_kept_build_is_whole_and_counts_against_the_limit() {
        let taken = steps(|| {
            within_geometry_work(10, || {
                assert!(whole_geometry_work(|| spend_geometry_work(100)));
                assert!(!spend_geometry_work(0), "the limit is back, and passed");
                assert!(whole_geometry_work(|| spend_geometry_work(1)));
            });
        });
        assert_eq!(taken, 101);
    }

    /// The sweep counts the pairs that comparing every two boxes counts, those that touch and those
    /// without a width included.
    #[test]
    fn overlapping_boxes_are_counted_exactly() {
        let boxes: Vec<Rect> = (0..60u32)
            .map(|i| {
                let (x, y) = (f64::from(i * 7 % 23), f64::from(i * 11 % 19));
                Rect::new(x, y, x + f64::from(i % 5), y + f64::from(i % 4))
            })
            .collect();
        let meet = |a: &Rect, b: &Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
        let every: usize = boxes.iter().enumerate().map(|(i, a)| boxes.iter().skip(i + 1).filter(|b| meet(a, b)).count()).sum();
        assert_eq!((overlapping_pairs(&boxes), every), (43, 43));
        // Boxes that touch at 0, whichever zero each of them ends or starts at.
        for (end, start) in [(0.0, 0.0), (-0.0, 0.0), (0.0, -0.0)] {
            let touching = [Rect::new(-5.0, 0.0, end, 10.0), Rect::new(start, 5.0, 5.0, 15.0)];
            assert_eq!(overlapping_pairs(&touching), 1, "{end:?} and {start:?}");
        }
    }
}
