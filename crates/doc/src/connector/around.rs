//! Right-angle routes that pass around shapes. A route leaves each end squarely and passes around the two
//! objects it connects and the other objects in its way instead of crossing them. A connector takes such a
//! route once, as waypoints, when it is drawn; it is not looked for again when its objects move.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use craft_geom::{Point, Rect};

use super::Attachment;
use super::sides::{BEND_COST, Heading};

/// Space kept between a route and the objects it passes, in document units. Objects closer together than
/// twice this share the gap between them.
const CLEARANCE: f64 = 12.0;
/// A corner on the line midway between the two connected objects costs this much less, so that a route with
/// a free choice of where to cross turns in the middle of the gap.
const MIDWAY_DISCOUNT: f64 = 0.01;
/// The most other objects a route looks at: the ones nearest to its ends.
const MAX_OTHERS: usize = 32;

const HEADINGS: [Heading; 4] = [Heading::East, Heading::South, Heading::West, Heading::North];

/// An end of a route: where it attaches, and the extent of the object it attaches to.
#[derive(Clone, Copy)]
struct End {
    at: Attachment,
    own: Option<Rect>,
}

/// The corners of a right-angle route from `a` to `b`, both included. `own` is the extent of the object each
/// end is attached to, and `others` the extents of the objects to pass around.
pub(super) fn corners(a: Attachment, b: Attachment, own: [Option<Rect>; 2], others: &[Rect]) -> Vec<Point> {
    if !a.at.is_finite() || !b.at.is_finite() {
        return vec![a.at, b.at];
    }
    let usable = |r: &Rect| r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite();
    let end = |at: Attachment, own: Option<Rect>| End { at, own: own.filter(usable).map(|r| r.abs()) };
    let (a, b) = (end(a, own[0]), end(b, own[1]));
    let open = |end: End| End { own: None, ..end };
    let mut others: Vec<Rect> = others.iter().filter(|r| usable(r)).map(|r| r.abs()).collect();
    let reach = |r: &Rect| {
        let to = |p: Point| (r.x0 - p.x).max(p.x - r.x1).max(0.0) + (r.y0 - p.y).max(p.y - r.y1).max(0.0);
        to(a.at.at).min(to(b.at.at))
    };
    others.sort_by(|p, q| reach(p).total_cmp(&reach(q)));
    others.truncate(MAX_OTHERS);
    let points = match clearance(&a, &b) {
        Some(margin) => search(a, b, margin, &others).or_else(|| search(a, b, margin, &[])).or_else(|| search(open(a), open(b), margin, &[])),
        // The objects overlap, so there is no way around them.
        None => search(open(a), open(b), CLEARANCE.min(a.at.at.distance(b.at.at) / 4.0), &[]),
    };
    simplify(points.unwrap_or_else(|| vec![a.at.at, b.at.at]))
}

/// The margin to keep around the objects, or `None` when one end lies on or inside the other object.
fn clearance(a: &End, b: &End) -> Option<f64> {
    if a.own.is_none() && b.own.is_none() {
        return Some(CLEARANCE.min(a.at.at.distance(b.at.at) / 4.0));
    }
    let extent = |end: &End| end.own.unwrap_or_else(|| Rect::from_points(end.at.at, end.at.at));
    let (ra, rb) = (extent(a), extent(b));
    let gap = (rb.x0 - ra.x1).max(ra.x0 - rb.x1).max(rb.y0 - ra.y1).max(ra.y0 - rb.y1);
    (gap > 0.0).then(|| CLEARANCE.min(gap / 2.0))
}

/// Where the route stops running straight out of an end: clear of the end's own object.
fn stub(end: &End, heading: Option<Heading>, margin: f64) -> Point {
    let Some(heading) = heading else { return end.at.at };
    let out = end.at.at + heading.vec() * margin;
    let Some(r) = end.own.map(|r| r.inflate(margin, margin)) else { return out };
    match heading {
        Heading::East => Point::new(out.x.max(r.x1), out.y),
        Heading::West => Point::new(out.x.min(r.x0), out.y),
        Heading::South => Point::new(out.x, out.y.max(r.y1)),
        Heading::North => Point::new(out.x, out.y.min(r.y0)),
    }
}

/// One axis of the routing grid: sorted positions, and which of them is the middle of the gap.
struct Lines {
    at: Vec<f64>,
    midway: Option<f64>,
}

impl Lines {
    fn new(stops: [f64; 2], a: (f64, f64), b: (f64, f64), walls: impl Iterator<Item = (f64, f64)>) -> Self {
        let mut at = stops.to_vec();
        for (lo, hi) in walls {
            at.extend([lo, hi]);
        }
        let midway = if a.1 < b.0 {
            Some((a.1 + b.0) / 2.0)
        } else if b.1 < a.0 {
            Some((b.1 + a.0) / 2.0)
        } else {
            None
        };
        at.extend(midway);
        at.sort_by(f64::total_cmp);
        at.dedup_by(|x, y| (*x - *y).abs() <= 1e-9);
        Self { at, midway }
    }

    fn index(&self, value: f64) -> usize {
        let mut best = 0;
        for (i, x) in self.at.iter().enumerate() {
            if (x - value).abs() < (self.at[best] - value).abs() {
                best = i;
            }
        }
        best
    }

    fn is_midway(&self, i: usize) -> bool {
        self.midway.is_some_and(|m| (self.at[i] - m).abs() <= 1e-9)
    }
}

/// A state waiting in the search, nearest first.
struct Open {
    cost: f64,
    state: usize,
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.total_cmp(&self.cost).then(other.state.cmp(&self.state))
    }
}

fn search(a: End, b: End, margin: f64, others: &[Rect]) -> Option<Vec<Point>> {
    let (ha, hb) = (Heading::of(a.at.direction), Heading::of(b.at.direction));
    let (sa, sb) = (stub(&a, ha, margin), stub(&b, hb, margin));
    let within = |r: &Rect, p: Point| p.x > r.x0 + 1e-9 && p.x < r.x1 - 1e-9 && p.y > r.y0 + 1e-9 && p.y < r.y1 - 1e-9;
    // An object an end's lead lies in cannot be passed around: the route crosses it.
    let walls: Vec<Rect> = [a.own, b.own]
        .into_iter()
        .flatten()
        .map(|r| r.inflate(margin, margin))
        .chain(others.iter().map(|r| r.inflate(margin, margin)).filter(|r| !within(r, sa) && !within(r, sb)))
        .collect();
    let extent = |end: &End, s: Point| end.own.map_or_else(|| Rect::from_points(s, s), |r| r.inflate(margin, margin));
    let (ea, eb) = (extent(&a, sa), extent(&b, sb));
    let xs = Lines::new([sa.x, sb.x], (ea.x0, ea.x1), (eb.x0, eb.x1), walls.iter().map(|r| (r.x0, r.x1)));
    let ys = Lines::new([sa.y, sb.y], (ea.y0, ea.y1), (eb.y0, eb.y1), walls.iter().map(|r| (r.y0, r.y1)));
    let (nx, ny) = (xs.at.len(), ys.at.len());
    let inside = |p: Point| walls.iter().any(|r| within(r, p));
    let point = |ix: usize, iy: usize| Point::new(xs.at[ix], ys.at[iy]);
    let state = |ix: usize, iy: usize, h: usize| (iy * nx + ix) * 4 + h;
    let start = (xs.index(sa.x), ys.index(sa.y));
    let goal = (xs.index(sb.x), ys.index(sb.y));

    let mut cost = vec![f64::INFINITY; nx * ny * 4];
    let mut from = vec![usize::MAX; nx * ny * 4];
    let mut done = vec![false; nx * ny * 4];
    let mut open = BinaryHeap::new();
    for (h, heading) in HEADINGS.into_iter().enumerate() {
        if ha.is_none_or(|ha| ha == heading) {
            let first = state(start.0, start.1, h);
            cost[first] = 0.0;
            open.push(Open { cost: 0.0, state: first });
        }
    }
    while let Some(Open { state: current, .. }) = open.pop() {
        if std::mem::replace(&mut done[current], true) {
            continue;
        }
        let (cell, h) = (current / 4, current % 4);
        let (ix, iy) = (cell % nx, cell / nx);
        let here = point(ix, iy);
        for (d, heading) in HEADINGS.into_iter().enumerate() {
            if heading == HEADINGS[h].opposite() {
                continue;
            }
            let next = match heading {
                Heading::East if ix + 1 < nx => (ix + 1, iy),
                Heading::West if ix > 0 => (ix - 1, iy),
                Heading::South if iy + 1 < ny => (ix, iy + 1),
                Heading::North if iy > 0 => (ix, iy - 1),
                _ => continue,
            };
            let there = point(next.0, next.1);
            if inside(here.midpoint(there)) {
                continue;
            }
            let turn = if d == h {
                0.0
            } else if xs.is_midway(ix) || ys.is_midway(iy) {
                BEND_COST - MIDWAY_DISCOUNT
            } else {
                BEND_COST
            };
            let total = cost[current] + here.distance(there) + turn;
            let target = state(next.0, next.1, d);
            if total < cost[target] {
                cost[target] = total;
                from[target] = current;
                open.push(Open { cost: total, state: target });
            }
        }
    }
    // The last leg runs into the end, against its outward direction.
    let arrival = |h: usize| match hb {
        Some(hb) if HEADINGS[h] == hb => f64::INFINITY,
        Some(hb) if HEADINGS[h] != hb.opposite() => BEND_COST,
        _ => 0.0,
    };
    let last = (0..4).map(|h| (state(goal.0, goal.1, h), h)).min_by(|&(i, h), &(j, g)| (cost[i] + arrival(h)).total_cmp(&(cost[j] + arrival(g))))?;
    if !(cost[last.0] + arrival(last.1)).is_finite() {
        return None;
    }
    let mut points = vec![b.at.at, sb];
    let mut at = last.0;
    while at != usize::MAX {
        let cell = at / 4;
        points.push(point(cell % nx, cell / nx));
        at = from[at];
    }
    points.push(sa);
    points.push(a.at.at);
    points.reverse();
    Some(points)
}

/// Drops repeated points and points on a straight run.
pub(super) fn simplify(points: Vec<Point>) -> Vec<Point> {
    tidy(points, false)
}

/// [`simplify`], and drops the tip of each leg that runs out and straight back: an elbow turned inside out.
pub(super) fn without_spikes(points: Vec<Point>) -> Vec<Point> {
    tidy(points, true)
}

fn tidy(points: Vec<Point>, spikes: bool) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for p in points {
        if out.last().is_some_and(|last| last.distance(p) <= 1e-9) {
            continue;
        }
        while let [.., before, last] = out.as_slice() {
            let (u, v) = (*last - *before, p - *last);
            if u.cross(v).abs() <= 1e-9 * (1.0 + u.hypot() * v.hypot()) && (spikes || u.dot(v) > 0.0) {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

/// Whether the run of straight legs through `points` passes through the inside of `r`.
pub(super) fn crosses(points: &[Point], r: &Rect) -> bool {
    points.windows(2).any(|leg| {
        let (lo, hi) = (Point::new(leg[0].x.min(leg[1].x), leg[0].y.min(leg[1].y)), Point::new(leg[0].x.max(leg[1].x), leg[0].y.max(leg[1].y)));
        // A leg along an edge of the object is outside it.
        lo.x < r.x1 - 1e-6 && hi.x > r.x0 + 1e-6 && lo.y < r.y1 - 1e-6 && hi.y > r.y0 + 1e-6
    })
}
