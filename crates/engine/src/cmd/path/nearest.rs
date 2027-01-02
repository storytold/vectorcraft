//! The order in which Join connects open subpaths: always the two whose ends lie nearest each other, and of several
//! pairs at one distance the pair that comes first in the list.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use craft_geom::{Point, Rect};

use super::nearest_orientation;

/// The most ends in a part of the tree that has no smaller parts.
const LEAF: usize = 8;

/// The subpath nearest to an earlier one, by the distance between an end of each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NearestPair {
    /// The place of the other subpath in the list.
    pub(super) other: usize,
    /// How to orient the two, as [`super::joined_subpath`] takes it.
    pub(super) reverse: (bool, bool),
    pub(super) distance: f64,
}

impl NearestPair {
    /// True when this pair is joined before `than`, a pair with the same first subpath.
    fn before(&self, than: &Self) -> bool {
        self.distance.total_cmp(&than.distance).then(self.other.cmp(&than.other)).is_lt()
    }
}

/// The unjoined ends in a part of the tree.
#[derive(Clone, Copy)]
struct Live {
    /// The box around them.
    bounds: Rect,
    /// The lowest and the highest place in the list of the subpaths they belong to.
    owners: (usize, usize),
}

impl Live {
    fn with(self, other: Self) -> Self {
        Self { bounds: self.bounds.union(other.bounds), owners: (self.owners.0.min(other.owners.0), self.owners.1.max(other.owners.1)) }
    }
}

/// A part of the tree of ends.
struct Part {
    /// `None` when every end in it is joined.
    live: Option<Live>,
    above: Option<usize>,
    holds: Holds,
}

enum Holds {
    /// Two smaller parts.
    Parts(usize, usize),
    /// Ends by number.
    Ends(Vec<usize>),
}

#[cfg(test)]
thread_local! {
    /// The ends that [`NearestEnds`] measured a distance to on this thread.
    pub(super) static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The ends of the open subpaths that Join connects, in a tree of boxes, and a queue with the distance from each subpath
/// to the nearest later one. A join only takes ends away from the subpaths before it, so a distance in the queue is never
/// more than the present one, and it is measured again when its turn comes.
pub(super) struct NearestEnds {
    /// Ends `2 * i` and `2 * i + 1` are the first and the last point of subpath `i` as it was given.
    points: Vec<Point>,
    /// The subpath each end belongs to now, `None` once it is joined.
    owner: Vec<Option<usize>>,
    /// The first and the last end of each subpath now, `None` once it is joined to an earlier one.
    ends: Vec<Option<(usize, usize)>>,
    parts: Vec<Part>,
    /// The part of the tree that lists each end.
    leaf: Vec<usize>,
    /// The bits of the distance, which sort as the distance does because it is not negative, and the subpath.
    queue: BinaryHeap<Reverse<(u64, usize)>>,
}

impl NearestEnds {
    /// `ends` has the first and the last point of each subpath.
    pub(super) fn new(ends: &[(Point, Point)]) -> Self {
        let points: Vec<Point> = ends.iter().flat_map(|&(first, last)| [first, last]).collect();
        let mut all: Vec<usize> = (0..points.len()).collect();
        let mut nearest = Self {
            owner: all.iter().map(|end| Some(end / 2)).collect(),
            ends: (0..ends.len()).map(|i| Some((2 * i, 2 * i + 1))).collect(),
            parts: vec![],
            leaf: vec![0; points.len()],
            queue: BinaryHeap::with_capacity(ends.len()),
            points,
        };
        nearest.add_part(&mut all, None);
        for i in 0..ends.len() {
            nearest.enqueue(i);
        }
        nearest
    }

    /// Add the part of the tree that holds `ends`, and its smaller parts, and return its number.
    fn add_part(&mut self, ends: &mut [usize], above: Option<usize>) -> usize {
        let at = self.parts.len();
        let live = self.live_of(ends);
        self.parts.push(Part { live, above, holds: Holds::Ends(vec![]) });
        let holds = match live {
            Some(live) if ends.len() > LEAF => {
                let points = &self.points;
                let wide = live.bounds.width() >= live.bounds.height();
                let along = |end: usize| if wide { points[end].x } else { points[end].y };
                // Ends at one place stay in the order of the list, so those of the first subpaths are found together.
                ends.sort_unstable_by(|&a, &b| along(a).total_cmp(&along(b)).then(a.cmp(&b)));
                let (low, high) = ends.split_at_mut(ends.len() / 2);
                Holds::Parts(self.add_part(low, Some(at)), self.add_part(high, Some(at)))
            }
            _ => {
                for &end in ends.iter() {
                    self.leaf[end] = at;
                }
                Holds::Ends(ends.to_vec())
            }
        };
        self.parts[at].holds = holds;
        at
    }

    /// The unjoined ends of `ends`.
    fn live_of(&self, ends: &[usize]) -> Option<Live> {
        let live = ends.iter().filter_map(|&end| {
            let (p, owner) = (self.points[end], self.owner[end]?);
            Some(Live { bounds: Rect::new(p.x, p.y, p.x, p.y), owners: (owner, owner) })
        });
        live.reduce(Live::with)
    }

    /// Put subpath `i` in the queue with the distance to the nearest later one.
    fn enqueue(&mut self, i: usize) {
        if let Some(pair) = self.later(i) {
            self.queue.push(Reverse((pair.distance.to_bits(), i)));
        }
    }

    /// The nearest two subpaths, which leave the queue: [`Self::merge`] must follow.
    pub(super) fn pair(&mut self) -> Option<(usize, NearestPair)> {
        while let Some(Reverse((distance, i))) = self.queue.pop() {
            let Some(pair) = self.later(i) else { continue };
            if pair.distance.to_bits() <= distance {
                return Some((i, pair));
            }
            self.queue.push(Reverse((pair.distance.to_bits(), i)));
        }
        None
    }

    /// `pair`, which [`Self::pair`] gave for subpath `i`, was joined into `i`, whose last point is now `last`.
    pub(super) fn merge(&mut self, i: usize, pair: NearestPair, last: Point) {
        let (Some((first_a, last_a)), Some((first_b, last_b))) = (self.ends[i], self.ends[pair.other].take()) else { return };
        let (far_a, near_a) = if pair.reverse.0 { (last_a, first_a) } else { (first_a, last_a) };
        let far_b = if pair.reverse.1 { first_b } else { last_b };
        // A single point that lies on the end it was joined to leaves that end as the last point.
        let end = if self.points[far_b] == last { far_b } else { near_a };
        self.ends[i] = Some((far_a, end));
        for gone in [first_a, last_a, first_b, last_b] {
            self.owner[gone] = None;
        }
        for kept in [far_a, end] {
            self.owner[kept] = Some(i);
        }
        for changed in [first_a, last_a, first_b, last_b] {
            self.refresh(self.leaf[changed]);
        }
        self.enqueue(i);
    }

    /// Work out again which unjoined ends part `at` and those around it have.
    fn refresh(&mut self, at: usize) {
        let mut next = Some(at);
        while let Some(at) = next {
            let live = match &self.parts[at].holds {
                Holds::Ends(ends) => self.live_of(ends),
                Holds::Parts(a, b) => [self.parts[*a].live, self.parts[*b].live].into_iter().flatten().reduce(Live::with),
            };
            self.parts[at].live = live;
            next = self.parts[at].above;
        }
    }

    /// The subpath after `i` whose ends lie nearest those of `i`, the first of several at one distance.
    fn later(&self, i: usize) -> Option<NearestPair> {
        let (first, last) = self.ends[i]?;
        let mut best = None;
        for from in [first, last] {
            self.search(0, i, self.points[from], &mut best);
        }
        best
    }

    /// Put in `best` the nearest subpath after `i` with an end in part `at`, when it is joined to `i` before `best`. `from`
    /// is an end of `i`.
    fn search(&self, at: usize, i: usize, from: Point, best: &mut Option<NearestPair>) {
        if self.skips(at, i, from, best.as_ref()) {
            return;
        }
        match &self.parts[at].holds {
            Holds::Ends(ends) => {
                for &end in ends {
                    let Some(other) = self.owner[end].filter(|&other| other > i) else { continue };
                    let Some(pair) = self.measure(i, other) else { continue };
                    if best.is_none_or(|best| pair.before(&best)) {
                        *best = Some(pair);
                    }
                }
            }
            &Holds::Parts(a, b) => {
                let (near, far) = if self.distance_to(b, from) < self.distance_to(a, from) { (b, a) } else { (a, b) };
                self.search(near, i, from, best);
                self.search(far, i, from, best);
            }
        }
    }

    /// True when part `at` has no end of a subpath after `i` that is joined to `i` before `best`.
    fn skips(&self, at: usize, i: usize, from: Point, best: Option<&NearestPair>) -> bool {
        let Some(live) = self.parts[at].live else { return true };
        if live.owners.1 <= i {
            return true;
        }
        best.is_some_and(|best| {
            // The distance to a box and the distance to a point on its side can differ in their last digits.
            let distance = self.distance_to(at, from) * (1.0 - 1e-12);
            distance > best.distance || (distance >= best.distance && live.owners.0 >= best.other)
        })
    }

    /// The distance from `from` to the box around the unjoined ends of part `at`, rounded as
    /// [`Point::distance`] rounds: a very small one is zero in both.
    fn distance_to(&self, at: usize, from: Point) -> f64 {
        self.parts[at].live.map_or(f64::INFINITY, |Live { bounds: b, .. }| {
            let (dx, dy) = ((b.x0 - from.x).max(from.x - b.x1).max(0.0), (b.y0 - from.y).max(from.y - b.y1).max(0.0));
            Point::ORIGIN.distance(Point::new(dx, dy))
        })
    }

    fn measure(&self, i: usize, other: usize) -> Option<NearestPair> {
        #[cfg(test)]
        MEASURED.set(MEASURED.get() + 1);
        let points = |(first, last): (usize, usize)| (self.points[first], self.points[last]);
        let (distance, reverse) = nearest_orientation(points(self.ends[i]?), points(self.ends[other]?));
        Some(NearestPair { other, reverse, distance })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first and the last point of a subpath.
    type Ends = (Point, Point);

    /// The pair to join next, found by comparing every two subpaths.
    fn compared(ends: &[Option<Ends>]) -> Option<(usize, NearestPair)> {
        let mut best: Option<(usize, NearestPair)> = None;
        for (i, from) in ends.iter().enumerate() {
            for (other, to) in ends.iter().enumerate().skip(i + 1) {
                let (Some(from), Some(to)) = (from, to) else { continue };
                let (distance, reverse) = nearest_orientation(*from, *to);
                if best.is_none_or(|(_, best)| distance < best.distance) {
                    best = Some((i, NearestPair { other, reverse, distance }));
                }
            }
        }
        best
    }

    /// Join all of `ends` and give `each` the unjoined ends and the pair to join next. Returns how many distances were
    /// measured.
    fn join_all(ends: &[Ends], mut each: impl FnMut(&[Option<Ends>], (usize, NearestPair))) -> usize {
        MEASURED.set(0);
        let mut nearest = NearestEnds::new(ends);
        let mut left: Vec<_> = ends.iter().copied().map(Some).collect();
        for _ in 1..ends.len() {
            let (i, pair) = nearest.pair().unwrap();
            each(&left, (i, pair));
            let (a, b) = (left[i].unwrap(), left[pair.other].take().unwrap());
            let first = if pair.reverse.0 { a.1 } else { a.0 };
            let last = if pair.reverse.1 { b.0 } else { b.1 };
            left[i] = Some((first, last));
            nearest.merge(i, pair, last);
        }
        assert!(nearest.pair().is_none());
        MEASURED.get()
    }

    /// Level segments of length 6, ten units apart both ways, `side` in each row.
    fn grid(side: usize) -> Vec<(Point, Point)> {
        let at = |k: usize| Point::new((k % side) as f64 * 10.0, (k / side) as f64 * 10.0);
        (0..side * side).map(|k| (at(k), at(k) + (6.0, 0.0))).collect()
    }

    /// Segments whose places and order look random, on whole units so that many distances are equal.
    fn scattered(count: u64) -> Vec<(Point, Point)> {
        let mut seed = 7u64;
        let mut unit = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % 90) as f64
        };
        (0..count).map(|_| (Point::new(unit(), unit()), Point::new(unit(), unit()))).collect()
    }

    /// Equal distances, ends at one point and single points are joined in the order that comparing every two gives.
    #[test]
    fn joins_follow_the_nearest_ends_and_then_the_list() {
        let same = vec![(Point::new(3.0, 4.0), Point::new(3.0, 4.0)); 40];
        let fan: Vec<_> = (0..40).map(|k| (Point::new(5.0, 5.0), Point::new(f64::from(k % 7), f64::from(k % 5)))).collect();
        let mut turned = grid(7);
        for (k, ends) in turned.iter_mut().enumerate() {
            if k % 3 == 0 {
                *ends = (ends.1, ends.0);
            }
        }
        turned.reverse();
        let mut dots = scattered(60);
        for ends in dots.iter_mut().step_by(2) {
            ends.1 = ends.0;
        }
        let far = vec![(Point::new(1e200, 0.0), Point::new(-1e200, 0.0)); 12];
        let small = |p: Point| Point::new(p.x * 1e-170, p.y * 1e-170);
        let tiny: Vec<_> = scattered(40).into_iter().map(|(first, last)| (small(first), small(last))).collect();
        for (name, ends) in [
            ("grid", grid(8)),
            ("turned", turned),
            ("scattered", scattered(150)),
            ("same", same),
            ("fan", fan),
            ("dots", dots),
            ("far", far),
            ("tiny", tiny),
        ] {
            join_all(&ends, |left, next| assert_eq!(Some(next), compared(left), "{name}"));
        }
    }

    /// Joining a grid of segments measures a few ends for each one, far fewer than there are pairs.
    #[test]
    fn a_join_measures_only_ends_nearby() {
        let ends = grid(60);
        let mut joins = 0;
        let measured = join_all(&ends, |_, _| joins += 1);
        assert_eq!(joins, ends.len() - 1);
        // Comparing every two would measure 1,799 distances for each segment on average.
        assert!(measured > 0 && measured < ends.len() * 450, "{measured}");
    }
}
