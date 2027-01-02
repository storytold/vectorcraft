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
    placed_squares_below(glyph, shape, limit, |p| turn(z, p))
}

/// A glyph's point `p` turned by `z`.
#[inline]
fn turn(z: (f64, f64), p: Point) -> Point {
    #[cfg(test)]
    TURNED.set(TURNED.get() + 1);
    mul(z, p)
}

/// [`squares_below`] for `glyph`'s points as `place` moves them. A point is moved when it is compared.
#[inline]
fn placed_squares_below(glyph: &[Point], shape: &[Point], limit: f64, place: impl Fn(Point) -> Point) -> f64 {
    debug_assert_eq!(glyph.len(), shape.len());
    let add = |total: f64, a: &[Point], b: &[Point]| {
        #[cfg(test)]
        COMPARED.set(COMPARED.get() + a.len());
        a.iter().zip(b).fold(total, |sum, (p, q)| sum + q.distance_squared(place(*p)))
    };
    let ((glyph, glyph_rest), (shape, shape_rest)) = (glyph.as_chunks::<STRIDE>(), shape.as_chunks::<STRIDE>());
    let mut total = 0.0;
    // These chunks have a length known at compile time. The points after them are added last.
    for (a, b) in glyph.iter().zip(shape) {
        total = add(total, a, b);
        if total >= limit {
            return total;
        }
    }
    add(total, glyph_rest, shape_rest)
}

/// The start among the points of `rings` that takes `glyph`'s points, turned by `z`, closest: the sum
/// of the squared distances there, the ring's place in `rings`, the point it starts at and whether it
/// runs back. Of starts as close, the first, forward before back. `None` when no sum is finite.
pub(super) fn closest_start(glyph: &[Point], rings: &[&Ring], z: (f64, f64)) -> Option<(f64, usize, usize, bool)> {
    let mut closest: Option<(f64, usize, bool, usize)> = None;
    // Every start is compared with the same turned points.
    debug_assert_eq!(glyph.len(), SAMPLES);
    let mut turned = [Point::ZERO; SAMPLES];
    for (to, p) in turned.iter_mut().zip(glyph) {
        *to = turn(z, *p);
    }
    // One start in COARSE gives a distance that most of the others pass within their first points. Each
    // start is compared once, so the points compared are never more than those of all the starts.
    for coarse in [true, false] {
        for (i, ring) in rings.iter().enumerate() {
            for back in [false, true] {
                for k in (0..POINTS).filter(|k| k.is_multiple_of(COARSE) == coarse) {
                    // One as close as the closest so far is compared to its end: it may come before it.
                    let limit = closest.map_or(f64::INFINITY, |c| c.0.next_up());
                    let squares = placed_squares_below(&turned, ring.whole(k, back), limit, |p| p);
                    if squares < limit && closest.is_none_or(|c| (squares, i, back, k) < c) {
                        closest = Some((squares, i, back, k));
                    }
                }
            }
        }
    }
    closest.map(|(squares, i, back, k)| (squares, i, k, back))
}

#[cfg(test)]
thread_local! {
    /// How many points [`squares_below`] compared on this thread.
    static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many points [`turn`] turned on this thread.
    static TURNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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

    /// The sum of [`squares_below`] with each point turned when it is compared, and how many were compared.
    fn turned_one_by_one(glyph: &[Point], shape: &[Point], z: (f64, f64), limit: f64) -> (f64, usize) {
        let (mut total, mut compared) = (0.0, 0);
        for (i, (p, q)) in glyph.iter().zip(shape).enumerate() {
            if i > 0 && i.is_multiple_of(STRIDE) && total >= limit {
                break;
            }
            let (x, y) = (q.x - (z.0 * p.x - z.1 * p.y), q.y - (z.1 * p.x + z.0 * p.y));
            total += x * x + y * y;
            compared += 1;
        }
        (total, compared)
    }

    /// [`closest_start`] by [`turned_one_by_one`], and how many points it compared.
    fn closest_one_by_one(glyph: &[Point], rings: &[&Ring], z: (f64, f64)) -> (Option<(f64, usize, usize, bool)>, usize) {
        let (mut closest, mut all): (Option<(f64, usize, bool, usize)>, usize) = (None, 0);
        for coarse in [true, false] {
            for (i, ring) in rings.iter().enumerate() {
                for (back, k) in [false, true].into_iter().flat_map(|back| (0..POINTS).map(move |k| (back, k))) {
                    if k.is_multiple_of(COARSE) != coarse {
                        continue;
                    }
                    let limit = closest.map_or(f64::INFINITY, |c| c.0.next_up());
                    let (squares, compared) = turned_one_by_one(glyph, ring.whole(k, back), z, limit);
                    all += compared;
                    if squares < limit && closest.is_none_or(|c| (squares, i, back, k) < c) {
                        closest = Some((squares, i, back, k));
                    }
                }
            }
        }
        (closest.map(|(squares, i, back, k)| (squares, i, k, back)), all)
    }

    /// `count` points between -50 and 50, the same ones for the same `seed`.
    fn scattered(seed: u64, count: usize) -> Vec<Point> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1_u64 << 53) as f64 * 100.0 - 50.0
        };
        (0..count).map(|_| Point::new(next(), next())).collect()
    }

    #[test]
    fn points_turned_once_give_the_sums_of_points_turned_for_each_start() {
        let bits = |found: Option<(f64, usize, usize, bool)>| found.map(|(squares, i, k, back)| (squares.to_bits(), i, k, back));
        let ring = Ring::new(&scattered(1, POINTS)).unwrap();
        let other = Ring::new(&scattered(2, POINTS)).unwrap();
        // The same points 16 times around, so every eighth start is as close.
        let repeated: Vec<Point> = scattered(3, 8).into_iter().cycle().take(POINTS).collect();
        let repeated = Ring::new(&repeated).unwrap();
        assert_eq!(repeated.whole(3, true), repeated.whole(11, true));
        let on_ring = ring.whole(37, true).to_vec();
        let on_repeated = repeated.whole(67, false).to_vec();
        let plain = (0.6, -0.8);
        /// The name of a case, the glyph's points, the rings and the turn.
        type Case<'a> = (&'a str, &'a [Point], &'a [&'a Ring], (f64, f64));
        let cases: [Case; _] = [
            ("scattered points", &scattered(4, SAMPLES), &[&ring], plain),
            ("a glyph on the second of three rings", &on_ring, &[&other, &ring, &ring], (1.0, 0.0)),
            ("starts as close", &on_repeated, &[&repeated, &other, &repeated], (1.0, 0.0)),
            ("starts as close, turned", &on_repeated, &[&repeated, &other, &repeated], plain),
            ("a turn of zero", &on_ring, &[&ring, &other], (0.0, 0.0)),
            ("sums past the largest number", &on_ring, &[&ring], (1e200, 1.0)),
            ("a turn that is not a number", &on_ring, &[&ring], (f64::NAN, 0.0)),
            ("no rings", &on_ring, &[], plain),
        ];
        for (case, glyph, rings, z) in cases {
            COMPARED.set(0);
            TURNED.set(0);
            let found = closest_start(glyph, rings, z);
            let counts = (COMPARED.get(), TURNED.get());
            let (expected, compared) = closest_one_by_one(glyph, rings, z);
            assert_eq!(bits(found), bits(expected), "{case}");
            assert_eq!(counts, (compared, SAMPLES), "points compared and turned: {case}");
        }
    }

    #[test]
    fn a_sum_takes_the_points_past_the_last_whole_stride() {
        let z = (0.6, -0.8);
        for count in [0, 1, STRIDE - 1, STRIDE, STRIDE + 1, 2 * STRIDE + 5, SAMPLES] {
            let (glyph, shape) = (scattered(1, count), scattered(2, count));
            let whole = turned_one_by_one(&glyph, &shape, z, f64::INFINITY).0;
            for limit in [f64::INFINITY, whole.next_up(), whole, whole / 2.0, 0.0] {
                COMPARED.set(0);
                let found = squares_below(&glyph, &shape, z, limit);
                let (expected, compared) = turned_one_by_one(&glyph, &shape, z, limit);
                assert_eq!((found.to_bits(), COMPARED.get()), (expected.to_bits(), compared), "{count} points below {limit}");
            }
        }
    }
}
