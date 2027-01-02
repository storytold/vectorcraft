//! Paths with separate parts that run in opposite directions.
//!
//! The rasterizer adds up the signed areas of all contours in a pixel. Where two contours that run in
//! opposite directions lie beside each other in one pixel, their areas cancel each other out, and the pixel
//! is painted lighter than they cover it, or not at all. [`one_way`] turns separate parts of a path around,
//! so that all of them run the same way. The nonzero and the even-odd rule fill the same area with the
//! path before and after.
//!
//! A part is a set of contours whose boxes overlap, directly or through other contours of the set. It is
//! turned around as a whole, so a hole stays a hole. Two contours of one part keep their directions, and
//! cancel each other out in a pixel when they run in opposite ones.

use std::borrow::Cow;

use craft_geom::{BezPath, PathEl, Rect};

use crate::thin::{Ring, rings};

/// The most work to find the parts of a path: one for each comparison of two boxes and [`WORK_EACH`] for
/// each contour. A path that takes more stays as it is.
const MAX_WORK: usize = 1 << 20;

/// The work for one contour besides the comparisons, such as sorting it by its place.
const WORK_EACH: f64 = 16.0;

/// `path` with each of its separate parts running the way its largest contour does. `path` itself when they
/// do already, or when it takes too long to find its parts.
pub(crate) fn one_way(path: Cow<'_, BezPath>) -> Cow<'_, BezPath> {
    let several = path.elements().iter().skip(1).any(|el| matches!(el, PathEl::MoveTo(_)));
    if !several {
        return path;
    }
    let rings = rings(&path);
    let Some(turned) = turned(&rings) else { return path };
    let mut out = BezPath::new();
    for (ring, turned) in rings.iter().zip(turned) {
        let contour = path.elements()[ring.elements.clone()].iter().copied();
        if turned {
            out.extend(contour.collect::<BezPath>().reverse_subpaths());
        } else {
            out.extend(contour);
        }
    }
    Cow::Owned(out)
}

/// Which of `rings`, the contours of a path, to turn around: those of each part whose largest contour runs
/// against the largest of all. `None` when there is no such part.
fn turned(rings: &[Ring]) -> Option<Vec<bool>> {
    let way = rings.iter().map(|ring| ring.area).max_by(|a, b| a.abs().total_cmp(&b.abs()))?;
    if only_holes_differ(rings, way) {
        return None;
    }
    let parts = parts(rings)?;
    // The largest contour of each part that runs as `way` does, and the largest one that runs against it.
    let mut largest = vec![[0.0_f64; 2]; rings.len()];
    for (ring, &part) in rings.iter().zip(&parts) {
        let size = &mut largest[part][usize::from(ring.area * way < 0.0)];
        *size = size.max(ring.area.abs());
    }
    let turned: Vec<bool> = parts.iter().map(|&part| largest[part][1] > largest[part][0]).collect();
    turned.contains(&true).then_some(turned)
}

/// Does each ring that runs against `way` lie in the box of a larger one that does not, listed next before
/// or next after it? Type and traced art list a shape and its holes like that, and have no part to turn.
fn only_holes_differ(rings: &[Ring], way: f64) -> bool {
    let round = |ring: &Ring, hole: &Ring| ring.holds(hole) && ring.area.abs() >= hole.area.abs();
    let mut last: Option<&Ring> = None;
    // The holes listed before the ring round them.
    let mut before: Vec<&Ring> = Vec::new();
    for ring in rings {
        let side = ring.area * way;
        if side > 0.0 {
            if !before.drain(..).all(|hole| round(ring, hole)) {
                return false;
            }
            last = Some(ring);
        } else if side < 0.0 && !last.is_some_and(|last| round(last, ring)) {
            before.push(ring);
        }
    }
    before.is_empty()
}

/// The part that each of `rings` is in, as the index of one ring of that part. The boxes of two parts do not
/// overlap. `None` when it takes more than [`MAX_WORK`] to find them.
fn parts(rings: &[Ring]) -> Option<Vec<usize>> {
    let whole = rings.iter().map(|ring| ring.bounds).reduce(|a, b| a.union(b))?;
    // How many boxes a line down the path and a line across it meet on average.
    let down = rings.iter().map(|ring| ring.bounds.width()).sum::<f64>() / whole.width();
    let across = rings.iter().map(|ring| ring.bounds.height()).sum::<f64>() / whole.height();
    if rings.len() as f64 * (down.min(across) + WORK_EACH) > MAX_WORK as f64 {
        return None;
    }
    // The line that meets fewer of them moves over the path.
    let place = |b: Rect| if across < down { Rect::new(b.y0, b.x0, b.y1, b.x1) } else { b };
    let mut boxes: Vec<(Rect, usize)> = rings.iter().enumerate().map(|(i, ring)| (place(ring.bounds), i)).collect();
    boxes.sort_unstable_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    let mut part: Vec<usize> = (0..rings.len()).collect();
    let mut open: Vec<(Rect, usize)> = Vec::new();
    let mut left = MAX_WORK;
    for (at, i) in boxes {
        left = left.checked_sub(open.len())?;
        open.retain(|(before, _)| before.x1 > at.x0);
        for &(before, other) in &open {
            if before.y0 < at.y1 && at.y0 < before.y1 {
                let (a, b) = (first_of(&mut part, other), first_of(&mut part, i));
                part[a] = b;
            }
        }
        open.push((at, i));
    }
    Some((0..rings.len()).map(|i| first_of(&mut part, i)).collect())
}

/// The ring that stands for the part of ring `i`. Each ring in `part` leads to another one of its part, and
/// that one leads to itself.
fn first_of(part: &mut [usize], mut i: usize) -> usize {
    while part[i] != i {
        part[i] = part[part[i]];
        i = part[i];
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Point, Shape};

    /// A rectangle that runs clockwise on screen, or the other way when `against`.
    fn rect(r: (f64, f64, f64, f64), against: bool) -> BezPath {
        let path = Rect::new(r.0, r.1, r.2, r.3).to_path(0.1);
        if against { path.reverse_subpaths() } else { path }
    }

    fn joined(parts: &[BezPath]) -> BezPath {
        parts.iter().flat_map(|part| part.iter()).collect()
    }

    /// The signed area of each contour that `path` has after [`one_way`].
    fn areas(path: &BezPath) -> Vec<f64> {
        rings(&one_way(Cow::Borrowed(path))).iter().map(|ring| ring.area).collect()
    }

    fn stays(path: &BezPath) -> bool {
        matches!(one_way(Cow::Borrowed(path)), Cow::Borrowed(_))
    }

    /// A path whose parts all run one way is not copied, whichever way that is and wherever it lists the
    /// holes of its shapes.
    #[test]
    fn a_path_whose_parts_run_one_way_stays() {
        let (shape, hole) = ((0.0, 0.0, 10.0, 10.0), (2.0, 2.0, 4.0, 4.0));
        let (island, second_hole) = ((2.5, 2.5, 3.5, 3.5), (6.0, 6.0, 8.0, 8.0));
        let (beside, its_hole) = ((20.0, 0.0, 28.0, 8.0), (22.0, 2.0, 26.0, 6.0));
        for turned in [false, true] {
            let (ring, hole_in) = (|r| rect(r, turned), |r| rect(r, !turned));
            for (what, path) in [
                ("an empty path", BezPath::new()),
                ("one shape", ring(shape)),
                ("two shapes", joined(&[ring(shape), ring(beside)])),
                ("a hole after its shape", joined(&[ring(shape), hole_in(hole), ring(beside), hole_in(its_hole)])),
                ("a hole before its shape", joined(&[hole_in(hole), ring(shape), hole_in(its_hole), ring(beside)])),
                ("an island in a hole", joined(&[ring(shape), hole_in(hole), ring(island), hole_in(second_hole)])),
                ("all holes last", joined(&[ring(shape), ring(beside), hole_in(hole), hole_in(its_hole)])),
            ] {
                assert!(stays(&path), "{what}, turned {turned}");
            }
        }
    }

    /// The parts that run against the largest contour are turned around with their holes and islands, also
    /// where two of them touch. The path fills the same area.
    #[test]
    fn separate_parts_run_as_the_largest_contour_does() {
        let largest = rect((0.0, 0.0, 10.0, 10.0), false);
        let (touching, hole) = (rect((10.0, 0.0, 18.0, 8.0), true), rect((12.0, 2.0, 16.0, 6.0), false));
        let island = rect((13.0, 3.0, 15.0, 5.0), true);
        let apart = rect((30.0, 30.0, 33.0, 33.0), false);
        let path = joined(&[hole.clone(), touching.clone(), largest.clone(), island, apart]);
        assert_eq!(areas(&path), [-16.0, 64.0, 100.0, 4.0, 9.0]);
        let turned = one_way(Cow::Borrowed(&path));
        for (x, y) in [(5.0, 5.0), (11.0, 1.0), (12.5, 2.5), (14.0, 4.0), (31.0, 31.0), (20.0, 20.0)] {
            let at = Point::new(x, y);
            assert_eq!(turned.winding(at).abs(), path.winding(at).abs(), "at {at}");
        }
        // The largest contour sets the direction, also when it runs the other way and comes last.
        assert_eq!(areas(&joined(&[touching.reverse_subpaths(), hole.reverse_subpaths(), largest.reverse_subpaths()])), [-64.0, 16.0, -100.0]);
    }

    /// Contours whose boxes overlap, directly or through a third one, keep their directions to each other.
    #[test]
    fn contours_whose_boxes_overlap_stay_one_part() {
        let (first, over, last) = (rect((0.0, 0.0, 10.0, 10.0), false), rect((8.0, 8.0, 14.0, 14.0), true), rect((13.0, 0.0, 16.0, 9.0), true));
        assert!(stays(&joined(&[first.clone(), over.clone()])), "the largest contour of the part runs as the largest of all does");
        assert!(stays(&joined(&[last.clone(), over.clone(), first.clone()])), "the one over both joins the last one to the first");
        let largest = rect((20.0, 0.0, 40.0, 20.0), true);
        assert_eq!(areas(&joined(&[first, over, last, largest])), [-100.0, 36.0, 27.0, -400.0], "the part is turned around as a whole");
    }

    /// 3,000 bars in one path that run one way and the other in turn, each where `bar` puts it.
    fn bars(bar: impl Fn(f64) -> (f64, f64, f64, f64)) -> BezPath {
        joined(&(0..3000_u32).map(|i| rect(bar(f64::from(i)), i % 2 == 1)).collect::<Vec<_>>())
    }

    /// Many parts in a row or in a column are found. Bars that take too long to compare keep their directions.
    #[test]
    fn many_parts_are_found_within_a_limit() {
        let wide = bars(|at| (0.0, at, 5000.0, at + 0.5));
        let tall = bars(|at| (5000.0 + at, 5000.0, 5000.5 + at, 10000.0));
        for (what, path) in [("one above the other", &wide), ("side by side", &tall)] {
            assert!(!stays(path), "bars {what}");
            let areas = areas(path);
            assert_eq!(areas.len(), 3000, "bars {what}");
            assert!(areas.iter().all(|area| *area == areas[0]), "bars {what} all run one way");
        }
        // A line down or across this path meets more than a thousand of its bars on average.
        assert!(stays(&joined(&[wide, tall])));
    }

    /// A path with a point that is not a number stays, and an open contour is turned as a closed one is.
    #[test]
    fn unusual_contours_are_taken() {
        let shape = rect((0.0, 0.0, 10.0, 10.0), false);
        let lost = BezPath::from_vec(vec![PathEl::MoveTo(Point::new(20.0, 0.0)), PathEl::LineTo(Point::new(f64::NAN, 5.0)), PathEl::ClosePath]);
        assert!(stays(&joined(&[shape.clone(), lost])));
        let corner = [(20.0, 0.0), (20.0, 4.0), (24.0, 4.0)].map(Point::from);
        let open = BezPath::from_vec(vec![PathEl::MoveTo(corner[0]), PathEl::LineTo(corner[1]), PathEl::LineTo(corner[2])]);
        let path = one_way(Cow::Owned(joined(&[shape.clone(), open]))).into_owned();
        let turned = [PathEl::MoveTo(corner[2]), PathEl::LineTo(corner[1]), PathEl::LineTo(corner[0])];
        assert_eq!(path.elements(), [shape.elements(), turned.as_slice()].concat());
    }
}
