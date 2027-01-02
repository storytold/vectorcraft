//! The points of one contour of a near-matching shape, laid out so that a glyph's contour is
//! compared with them from any start, in either direction, as two plain lists of points.

use kurbo::Point;

use super::{NEAR_OVERSAMPLE, SAMPLES, mul};

/// The points a contour of a near-matching shape is read at.
const POINTS: usize = SAMPLES * NEAR_OVERSAMPLE;
/// Points compared between two looks at the limit of [`squares_below`].
const STRIDE: usize = 8;
/// [`closest_start`] tries one start in this many before all of them.
const COARSE: usize = 8;

/// A closed contour's [`POINTS`] points, for reading every [`NEAR_OVERSAMPLE`]th one from any start.
pub(super) struct Ring {
    forward: Vec<Point>,
    back: Vec<Point>,
}

impl Ring {
    /// The ring of a contour's points; `None` unless there are [`POINTS`] of them.
    pub(super) fn new(points: &[Point]) -> Option<Ring> {
        let points: &[Point; POINTS] = points.try_into().ok()?;
        // The points a step apart lie side by side, twice over, so a reading that passes the
        // contour's start is one slice too.
        let laid = |at: &dyn Fn(usize) -> usize| {
            let steps = (0..NEAR_OVERSAMPLE).flat_map(|first| (0..2 * SAMPLES).map(move |j| (first + j * NEAR_OVERSAMPLE) % POINTS));
            steps.filter_map(|i| points.get(at(i)).copied()).collect::<Vec<Point>>()
        };
        Some(Ring { forward: laid(&|i| i), back: laid(&|i| (POINTS - i) % POINTS) })
    }

    /// The [`SAMPLES`] points a step apart from point `start` on, forward or `back`.
    pub(super) fn whole(&self, start: usize, back: bool) -> &[Point] {
        let start = start % POINTS;
        let (list, start) = if back { (&self.back, (POINTS - start) % POINTS) } else { (&self.forward, start) };
        let from = (start % NEAR_OVERSAMPLE) * 2 * SAMPLES + start / NEAR_OVERSAMPLE;
        list.get(from..from + SAMPLES).unwrap_or_default()
    }

    /// The [`SAMPLES`] points a step apart from `start` on, forward or `back`. A start between two
    /// points is read on the lines that join them, into `between`.
    pub(super) fn from<'a>(&'a self, start: f64, back: bool, between: &'a mut [Point; SAMPLES]) -> &'a [Point] {
        let start = start.rem_euclid(POINTS as f64);
        let (first, part) = (start.floor() as usize, start.fract());
        if part == 0.0 {
            return self.whole(first, back);
        }
        for ((out, p), q) in between.iter_mut().zip(self.whole(first, back)).zip(self.whole(first + 1, back)) {
            *out = p.lerp(*q, part);
        }
        between
    }
}

/// Sums the squared distances between `glyph`'s points turned by `z` and `shape`'s points.
/// Both slices have the same number of points. The sum stops early if it reaches `limit`.
pub(super) fn squares_below(glyph: &[Point], shape: &[Point], z: (f64, f64), limit: f64) -> f64 {
    debug_assert_eq!(glyph.len(), shape.len());
    let mut total = 0.0;
    for (a, b) in glyph.chunks(STRIDE).zip(shape.chunks(STRIDE)) {
        #[cfg(test)]
        COMPARED.set(COMPARED.get() + a.len());
        for (p, q) in a.iter().zip(b) {
            total += q.distance_squared(mul(z, *p));
        }
        if total >= limit {
            break;
        }
    }
    total
}

/// The start among the points of `rings` that takes `glyph`'s points, turned by `z`, closest: the sum
/// of the squared distances there, the ring's place in `rings`, the point it starts at and whether it
/// runs back. Of starts as close, the first, forward before back. `None` when no sum is finite.
pub(super) fn closest_start(glyph: &[Point], rings: &[&Ring], z: (f64, f64)) -> Option<(f64, usize, usize, bool)> {
    let mut closest: Option<(f64, usize, bool, usize)> = None;
    // One start in COARSE gives a distance that most of the others pass within their first points. Each
    // start is compared once, so the points compared are never more than those of all the starts.
    for coarse in [true, false] {
        for (i, ring) in rings.iter().enumerate() {
            for back in [false, true] {
                for k in (0..POINTS).filter(|k| k.is_multiple_of(COARSE) == coarse) {
                    // One as close as the closest so far is compared to its end: it may come before it.
                    let limit = closest.map_or(f64::INFINITY, |c| c.0.next_up());
                    let squares = squares_below(glyph, ring.whole(k, back), z, limit);
                    if squares < limit && closest.is_none_or(|c| (squares, i, back, k) < c) {
                        closest = Some((squares, i, back, k));
                    }
                }
            }
        }
    }
    closest.map(|(squares, i, back, k)| (squares, i, k, back))
}

/// The start of `ring`, at most one point before or after point `start`, that takes `glyph`'s points, turned
/// by `z`, closest. Between two points a reading moves along the lines that join them ([`Ring::from`]), so the
/// sum of the squared distances is a parabola there, and its lowest place is computed.
pub(super) fn closest_beside(glyph: &[Point], ring: &Ring, z: (f64, f64), start: usize, back: bool) -> f64 {
    let mut closest = (f64::INFINITY, start as f64);
    for first in [start, start + POINTS - 1] {
        let (mut squares, mut along, mut length) = (0.0, 0.0, 0.0);
        for ((p, from), to) in glyph.iter().zip(ring.whole(first, back)).zip(ring.whole(first + 1, back)) {
            let (gap, step) = (mul(z, *p) - *from, *to - *from);
            squares += gap.hypot2();
            along += gap.dot(step);
            length += step.hypot2();
        }
        let part = if length > 0.0 { (along / length).clamp(0.0, 1.0) } else { 0.0 };
        let lowest = squares - part * (2.0 * along - part * length);
        if lowest < closest.0 {
            closest = (lowest, first as f64 + part);
        }
    }
    closest.1
}

#[cfg(test)]
thread_local! {
    /// How many points [`squares_below`] compared on this thread.
    static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points of a contour, no two alike and none in line with its neighbors.
    fn contour() -> Vec<Point> {
        (0..POINTS)
            .map(|i| {
                let turn = i as f64 / POINTS as f64 * std::f64::consts::TAU;
                Point::new((3.0 + (5.0 * turn).sin()) * turn.cos(), (2.0 + (3.0 * turn).cos()) * turn.sin())
            })
            .collect()
    }

    #[test]
    fn a_ring_reads_every_start_as_the_contour_does() {
        let points = contour();
        let ring = Ring::new(&points).unwrap();
        // Sample `j` from start `k`, counted around the contour point by point.
        let around = |k: f64, j: usize, back: bool| {
            let step = (j * NEAR_OVERSAMPLE) as f64;
            let x = (if back { k - step } else { k + step }).rem_euclid(POINTS as f64);
            let i = x.floor() as usize;
            points[i].lerp(points[(i + 1) % POINTS], x - i as f64)
        };
        // Each point, and the starts between points, those before the first one and after the last too.
        let starts = (0..POINTS).map(|k| k as f64).chain([-0.4375, 0.0625, 63.5, 126.75, 127.4375]);
        for (k, back) in starts.flat_map(|k| [(k, false), (k, true)]) {
            let expected: Vec<Point> = (0..SAMPLES).map(|j| around(k, j, back)).collect();
            assert_eq!(ring.from(k, back, &mut [Point::ZERO; SAMPLES]), expected, "start {k}, back {back}");
        }
        assert!(Ring::new(&points[1..]).is_none(), "a contour with a point missing");
    }

    #[test]
    fn a_start_farther_than_the_closest_one_is_left_early() {
        let points = contour();
        let ring = Ring::new(&points).unwrap();
        let mut room = [Point::ZERO; SAMPLES];
        let glyph = ring.whole(0, false).to_vec();
        let compared = |shape: &[Point], limit: f64| {
            COMPARED.set(0);
            (squares_below(&glyph, shape, (1.0, 0.0), limit), COMPARED.get())
        };
        let far = ring.from(64.0, false, &mut room);
        let (whole, all) = compared(far, f64::INFINITY);
        assert_eq!(all, SAMPLES);
        let expected: f64 = glyph.iter().zip(far).map(|(p, q)| p.distance_squared(*q)).sum();
        assert!((whole - expected).abs() <= 1e-9 * expected, "{whole} for {expected}");
        // A limit it reaches at once ends the comparison, and one it does not reach changes nothing.
        let (part, few) = compared(far, 1e-6);
        assert!(part >= 1e-6, "{part}");
        assert_eq!(few, STRIDE);
        assert_eq!(compared(far, whole * 2.0), (whole, SAMPLES));
    }

    #[test]
    fn the_closest_start_is_the_first_of_the_closest_and_takes_few_comparisons() {
        let points = contour();
        let other: Vec<Point> = points.iter().map(|p| Point::new(p.x * 0.5, p.y + 1.0)).collect();
        let (ring, other) = (Ring::new(&points).unwrap(), Ring::new(&other).unwrap());
        // The points from start 37 back, turned a quarter: the turn z takes them onto the contour again.
        let turned = |list: &[Point]| list.iter().map(|p| Point::new(p.y, -p.x)).collect::<Vec<Point>>();
        let glyph = turned(ring.whole(37, true));
        let z = (0.0, 1.0);
        COMPARED.set(0);
        // The same ring twice: the first one is taken.
        assert_eq!(closest_start(&glyph, &[&other, &ring, &ring], z), Some((0.0, 1, 37, true)));
        let all = 3 * 2 * POINTS * SAMPLES;
        assert!(COMPARED.get() < all / 2, "{} of {all} points compared", COMPARED.get());
        // Away from every start, the distance is that of a look at each of them in full.
        let glyph = turned(other.whole(5, false));
        let mut expected: Option<(f64, usize, usize, bool)> = None;
        for (back, k) in (0..POINTS).map(|k| (false, k)).chain((0..POINTS).map(|k| (true, k))) {
            let squares = squares_below(&glyph, ring.whole(k, back), z, f64::INFINITY);
            if expected.is_none_or(|e| squares < e.0) {
                expected = Some((squares, 0, k, back));
            }
        }
        assert!(expected.is_some_and(|e| e.0 > 0.0), "{expected:?}");
        assert_eq!(closest_start(&glyph, &[&ring], z), expected);
        // Every start of a contour drawn to one point is as close, and none can be left early: the first is
        // taken, and each is compared once.
        let dot = Ring::new(&[Point::new(1.0, 0.0); POINTS]).unwrap();
        COMPARED.set(0);
        assert_eq!(closest_start(&[Point::ZERO; SAMPLES], &[&dot], z), Some((SAMPLES as f64, 0, 0, false)));
        assert_eq!(COMPARED.get(), 2 * POINTS * SAMPLES);
        // The first of the closest is taken when one compared before it is as close.
        let twice = contour().into_iter().step_by(2).cycle().take(POINTS).collect::<Vec<Point>>();
        let twice = Ring::new(&twice).unwrap();
        let glyph = turned(twice.whole(72, false));
        assert_eq!(closest_start(&glyph, &[&twice], z), Some((0.0, 0, 8, false)));
        let glyph = turned(twice.whole(67, false));
        assert_eq!(closest_start(&glyph, &[&twice, &twice], z), Some((0.0, 0, 3, false)));
        assert_eq!(closest_start(&glyph, &[&ring], (f64::NAN, 0.0)), None);
        assert_eq!(closest_start(&glyph, &[], z), None);
    }

    #[test]
    fn the_closest_start_beside_a_point_lies_anywhere_between_its_neighbors() {
        let ring = Ring::new(&contour()).unwrap();
        let mut room = [Point::ZERO; SAMPLES];
        // The turn z takes points turned back a quarter onto the contour again.
        let z = (0.0, 1.0);
        let turned = |list: &[Point]| list.iter().map(|p| Point::new(p.y, -p.x)).collect::<Vec<Point>>();
        // Starts between two sixteenths of a step, before and after the closest point, and on both sides of the
        // contour's own start.
        for (k, back) in [(37.03125, false), (36.59375, true), (0.28125, true), (127.71875, false), (64.0, false)] {
            let glyph = turned(ring.from(k, back, &mut room));
            let found = closest_beside(&glyph, &ring, z, k.round() as usize % POINTS, back);
            let apart = (found - k).rem_euclid(POINTS as f64);
            assert!(apart.min(POINTS as f64 - apart) < 1e-9, "start {k}, back {back}: {found}");
        }
        // A larger glyph lies on no start. None of a fine scan is closer than the one found.
        let glyph: Vec<Point> = turned(ring.from(80.4, false, &mut room)).iter().map(|p| Point::new(p.x * 1.1, p.y)).collect();
        let mut apart = |k: f64| squares_below(&glyph, ring.from(k, false, &mut room), z, f64::INFINITY);
        let least = apart(closest_beside(&glyph, &ring, z, 80, false));
        let scanned = (0..=200).map(|i| apart(79.0 + f64::from(i) / 100.0)).fold(f64::INFINITY, f64::min);
        assert!(least > 0.0 && least <= scanned + 1e-12 && scanned < least * 1.01, "{least} for {scanned}");
        // A contour drawn to one point is as close from every start: its point is kept.
        let dot = Ring::new(&[Point::new(1.0, 0.0); POINTS]).unwrap();
        assert_eq!(closest_beside(&glyph, &dot, z, 5, true), 5.0);
    }
}
