//! Finds parts of a path that wind opposite ways by going over the whole path from top to bottom.
//!
//! The heights of all corners divide the path into bands. In a band, and above the first crossing in it, the
//! edges keep their order from left to right, so adding up their directions in that order gives the turns of
//! the path everywhere between them. A short loop has bands of its own, however long the rest of the path is.

use craft_geom::{ParamCurve, PathEl, PathSeg, Point, kurbo};

use super::{ELEMENT_WORK, Outline};

/// The work that one edge in one band takes, in the unit of [`super::MAX_WORK`].
pub(super) const EDGE_WORK: usize = 2 * ELEMENT_WORK;

/// The longest curve that is divided into lines, as a multiple of how far the lines can be from it.
const LONGEST_CURVE: f64 = 1e8;

/// Do parts of `outlines`, which are closed, wind opposite ways? A part counts when it has room for an upright
/// square with sides of about twice `least`, and a part without room for one with sides of `least` does not.
/// `None` when the answer takes more than the work `left`, or when a coordinate is not finite. What is known
/// before the search to take too much uses none of `left`.
pub(super) fn winds_both_ways(outlines: &[Outline], least: f64, left: &mut usize) -> Option<bool> {
    if least <= 0.0 {
        // All of the outlines lie in one point.
        return Some(false);
    }
    let farthest = outlines.iter().flat_map(|o| [o.bounds.x0, o.bounds.y0, o.bounds.x1, o.bounds.y1]).fold(0.0, |far: f64, at| far.max(at.abs()));
    // Coordinates far from zero are less exact.
    let slack = (least * 1e-6).max(4.0 * f64::EPSILON * farthest);
    if slack > least / 4.0 {
        return None;
    }
    let mut edges = edges(outlines, least / 4.0, *left / EDGE_WORK)?;
    let mut heights: Vec<f64> = edges.iter().flat_map(|e| [e.top.y, e.bottom.y]).collect();
    heights.sort_unstable_by(f64::total_cmp);
    heights.dedup();
    let rank = |y: f64| heights.partition_point(|h| *h < y);
    let visits = edges.iter().map(|e| rank(e.bottom.y) - rank(e.top.y)).fold(heights.len(), usize::saturating_add);
    if visits.saturating_mul(EDGE_WORK) > *left {
        return None;
    }
    edges.sort_unstable_by(|a, b| a.top.y.total_cmp(&b.top.y));
    let mut rest = edges.into_iter().peekable();
    let (mut active, mut found) = (vec![], Found::new(heights.first().copied().unwrap_or(0.0), least, slack));
    for (top, bottom) in heights.iter().copied().zip(heights.iter().skip(1).copied()) {
        active.retain(|e: &Edge| e.bottom.y > top);
        while let Some(edge) = rest.next_if(|e| e.top.y <= top) {
            active.push(edge);
        }
        let mut at = top;
        // Each pass takes some of the work that is left.
        loop {
            *left = left.checked_sub((active.len() + 1 + found.extra_columns(active.len())).saturating_mul(EDGE_WORK))?;
            let next = sort_to_crossing(&mut active, at, bottom, slack);
            found.look(&active, at, next);
            if found.with.seen && found.against.seen {
                return Some(true);
            }
            if next >= bottom {
                break;
            }
            at = next;
        }
    }
    Some(false)
}

/// A line of an outline that is not level.
struct Edge {
    top: Point,
    bottom: Point,
    /// What the turns around a point change by from the left of the line to its right.
    turn: i32,
    /// Where the line is at the height that the edges are sorted at, and at the end of the band.
    order: (f64, f64),
}

impl Edge {
    /// `None` for a level line.
    fn new(from: Point, to: Point) -> Option<Self> {
        let (top, bottom, turn) = if from.y < to.y { (from, to, 1) } else { (to, from, -1) };
        (top.y < bottom.y).then_some(Self { top, bottom, turn, order: (0.0, 0.0) })
    }

    fn x_at(&self, y: f64) -> f64 {
        if y <= self.top.y {
            self.top.x
        } else if y >= self.bottom.y {
            self.bottom.x
        } else {
            self.top.x + (self.bottom.x - self.top.x) * ((y - self.top.y) / (self.bottom.y - self.top.y))
        }
    }
}

/// The lines of `outlines` that are not level, with each curve as lines at most `tolerance` from it. `None` when
/// there are more than `most`, or when a curve is not finite or very long ([`LONGEST_CURVE`]).
fn edges(outlines: &[Outline], tolerance: f64, most: usize) -> Option<Vec<Edge>> {
    let mut edges = vec![];
    for seg in outlines.iter().flat_map(|o| o.path.segments()) {
        if !seg.is_finite() {
            return None;
        }
        if let PathSeg::Line(line) = seg {
            edges.extend(Edge::new(line.p0, line.p1));
        } else {
            let curve = seg.to_cubic();
            let length = curve.p0.distance(curve.p1) + curve.p1.distance(curve.p2) + curve.p2.distance(curve.p3);
            if length > LONGEST_CURVE * tolerance {
                return None;
            }
            let mut last = seg.start();
            kurbo::flatten([PathEl::MoveTo(last), seg.as_path_el()], tolerance, |el| {
                if let PathEl::LineTo(p) = el
                    && p.is_finite()
                {
                    edges.extend(Edge::new(last, p));
                    last = p;
                }
            });
        }
        if edges.len() > most {
            return None;
        }
    }
    Some(edges)
}

/// Sort `active`, the edges in the band from `at` to `bottom`, from left to right as they are just below `at`.
/// Returns where the first two of them cross below that, or `bottom`. Edges that change places by no more than
/// `slack` do not count as crossing. The result is at least `slack` below `at`, or it is `bottom`.
fn sort_to_crossing(active: &mut [Edge], at: f64, bottom: f64, slack: f64) -> f64 {
    let below = at + slack;
    let thin = below + slack >= bottom;
    let height = if thin { (at + bottom) / 2.0 } else { below };
    for edge in active.iter_mut() {
        edge.order = (edge.x_at(height), edge.x_at(bottom));
    }
    active.sort_by(|a, b| a.order.0.total_cmp(&b.order.0).then_with(|| a.order.1.total_cmp(&b.order.1)));
    if thin {
        return bottom;
    }
    let mut next = bottom;
    for (a, b) in active.iter().zip(active.iter().skip(1)) {
        let (before, after) = (b.order.0 - a.order.0, a.order.1 - b.order.1);
        if after > slack {
            next = next.min(below + (bottom - below) * (before / (before + after)));
        }
    }
    next.max(below)
}

/// What the search has found so far. It looks at one strip after another, each as high as a part is at least.
struct Found {
    with: Side,
    against: Side,
    /// The top of the strip.
    top: f64,
    /// The width and the height that a part has at least.
    least: f64,
    /// The distance up to which two edges lie on each other.
    slack: f64,
}

/// The parts that wind one way.
#[derive(Default)]
struct Side {
    /// Is there a part with enough room?
    seen: bool,
    /// From where to where such parts cover the strip from its top down to where the search is, from left to
    /// right, and the same for the band before.
    columns: Vec<(f64, f64)>,
    before: Vec<(f64, f64)>,
    /// How many of `before` lie to the left of where the search is.
    passed: usize,
}

impl Found {
    fn new(top: f64, least: f64, slack: f64) -> Self {
        let mut found = Self { with: Side::default(), against: Side::default(), top, least, slack };
        found.start(top);
        found
    }

    /// Start on the strip below `top`.
    fn start(&mut self, top: f64) {
        self.top = top;
        for side in [&mut self.with, &mut self.against] {
            side.columns.clear();
            side.columns.push((f64::NEG_INFINITY, f64::INFINITY));
        }
    }

    /// How many more columns there are than `edges`.
    fn extra_columns(&self, edges: usize) -> usize {
        (self.with.columns.len() + self.against.columns.len()).saturating_sub(edges)
    }

    /// Look at the band from `top` to `bottom`, in which the sorted edges `active` do not cross. The room between
    /// two straight edges is widest at one end of the band, so of a band higher than a strip, the rest of the strip
    /// that the search is in and one strip at each end of the band are enough.
    fn look(&mut self, active: &[Edge], top: f64, bottom: f64) {
        let high = bottom - top > self.least;
        let mut at = top;
        loop {
            let end = (self.top + self.least).min(bottom);
            self.look_at(active, at, end);
            if high || end >= bottom {
                break;
            }
            at = end;
        }
        if high {
            for top in [top, bottom - self.least] {
                self.start(top);
                self.look_at(active, top, top + self.least);
            }
            self.start(bottom);
        }
    }

    /// Look at the whole height from `top` to `bottom`, which lies in the strip. At the end of the strip, each
    /// column that is left is a part with enough room, and the next strip starts. Edges that lie on each other
    /// count as one, so a part goes on across an edge that two contours share.
    fn look_at(&mut self, active: &[Edge], top: f64, bottom: f64) {
        self.with.next_band();
        self.against.next_band();
        let (mut turns, mut was, mut from) = (0_i32, 0, 0.0);
        let mut places = active.iter().map(|edge| (edge.turn, edge.x_at(top), edge.x_at(bottom))).peekable();
        while let Some((turn, a, b)) = places.next() {
            turns += turn;
            let same = places.peek().is_some_and(|(_, next_a, next_b)| (next_a - a).abs() <= self.slack && (next_b - b).abs() <= self.slack);
            if same || turns.signum() == was {
                continue;
            }
            if was > 0 {
                self.with.take(from, a.min(b), self.least);
            } else if was < 0 {
                self.against.take(from, a.min(b), self.least);
            }
            from = a.max(b);
            was = turns.signum();
        }
        if bottom >= self.top + self.least {
            self.with.seen |= !self.with.columns.is_empty();
            self.against.seen |= !self.against.columns.is_empty();
            self.start(bottom);
        }
    }
}

impl Side {
    /// Start on the next band of the strip.
    fn next_band(&mut self) {
        std::mem::swap(&mut self.columns, &mut self.before);
        self.columns.clear();
        self.passed = 0;
    }

    /// Take the part between `from` and `to` in the band. Each column of the band before goes on where at least the
    /// width `least` of it lies in the part.
    fn take(&mut self, from: f64, to: f64, least: f64) {
        if self.seen || to - from < least {
            return;
        }
        while let Some(&(left, right)) = self.before.get(self.passed).filter(|before| before.0 < to) {
            let shared = (left.max(from), right.min(to));
            if shared.1 - shared.0 >= least {
                self.columns.push(shared);
            }
            if right > to {
                // The next part can lie below this column too.
                break;
            }
            self.passed += 1;
        }
    }
}
