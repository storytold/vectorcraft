//! Right-angle connector routes. A route leaves each port squarely and passes around the two
//! objects it connects instead of crossing them.

use craft_geom::{Point, Rect, Vec2};

use super::Attachment;

/// Space kept between a route and the objects it connects, in document units. Objects closer
/// together than twice this share the gap between them.
pub(super) const CLEARANCE: f64 = 12.0;
/// Radius of a rounded route's corners, in document units, where the legs are long enough for it.
pub(super) const CORNER_RADIUS: f64 = 8.0;
/// Length a route may grow to save one corner.
pub(super) const BEND_COST: f64 = 24.0;
/// A corner on the line midway between the two objects costs this much less, so that a route with
/// a free choice of where to cross turns in the middle of the gap.
const MIDWAY_DISCOUNT: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heading {
    East,
    South,
    West,
    North,
}

impl Heading {
    const ALL: [Self; 4] = [Self::East, Self::South, Self::West, Self::North];

    /// The axis direction nearest to `v`. A port with no direction, such as a center, has none.
    pub(super) fn of(v: Vec2) -> Option<Self> {
        if !v.is_finite() || v == Vec2::ZERO {
            return None;
        }
        Some(if v.x.abs() >= v.y.abs() {
            if v.x > 0.0 { Self::East } else { Self::West }
        } else if v.y > 0.0 {
            Self::South
        } else {
            Self::North
        })
    }

    pub(super) fn vec(self) -> Vec2 {
        match self {
            Self::East => Vec2::new(1.0, 0.0),
            Self::South => Vec2::new(0.0, 1.0),
            Self::West => Vec2::new(-1.0, 0.0),
            Self::North => Vec2::new(0.0, -1.0),
        }
    }

    pub(super) fn opposite(self) -> Self {
        match self {
            Self::East => Self::West,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::North => Self::South,
        }
    }

    pub(super) fn is_horizontal(self) -> bool {
        matches!(self, Self::East | Self::West)
    }
}

/// The corners of a right-angle route from `a` to `b`, both included.
pub(super) fn route(a: Attachment, b: Attachment) -> Vec<Point> {
    if !a.at.is_finite() || !b.at.is_finite() {
        return vec![a.at, b.at];
    }
    let usable =
        |end: Attachment| end.obstacle.filter(|r| r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite()).map(|r| r.abs());
    let (a, b) = (Attachment { obstacle: usable(a), ..a }, Attachment { obstacle: usable(b), ..b });
    let open = |end: Attachment| Attachment { obstacle: None, ..end };
    let points = match clearance(&a, &b) {
        Some(margin) => search(a, b, margin).or_else(|| search(open(a), open(b), margin)),
        // The objects overlap, so there is no way around them.
        None => search(open(a), open(b), CLEARANCE.min(a.at.distance(b.at) / 4.0)),
    };
    simplify(points.unwrap_or_else(|| vec![a.at, b.at]))
}

/// The margin to keep around the objects, or `None` when one end lies on or inside the other object.
fn clearance(a: &Attachment, b: &Attachment) -> Option<f64> {
    if a.obstacle.is_none() && b.obstacle.is_none() {
        return Some(CLEARANCE.min(a.at.distance(b.at) / 4.0));
    }
    let extent = |end: &Attachment| end.obstacle.unwrap_or_else(|| Rect::from_points(end.at, end.at));
    let (ra, rb) = (extent(a), extent(b));
    let gap = (rb.x0 - ra.x1).max(ra.x0 - rb.x1).max(rb.y0 - ra.y1).max(ra.y0 - rb.y1);
    (gap > 0.0).then(|| CLEARANCE.min(gap / 2.0))
}

/// Where the route stops running straight out of a port: clear of the port's own object.
fn stub(end: &Attachment, heading: Option<Heading>, margin: f64) -> Point {
    let Some(heading) = heading else { return end.at };
    let out = end.at + heading.vec() * margin;
    let Some(r) = end.obstacle.map(|r| r.inflate(margin, margin)) else { return out };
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
    fn new(stops: [f64; 2], a: (f64, f64), b: (f64, f64), walls: &[(f64, f64)]) -> Self {
        let mut at = stops.to_vec();
        for &(lo, hi) in walls {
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

fn search(a: Attachment, b: Attachment, margin: f64) -> Option<Vec<Point>> {
    let (ha, hb) = (Heading::of(a.direction), Heading::of(b.direction));
    let (sa, sb) = (stub(&a, ha, margin), stub(&b, hb, margin));
    let walls: Vec<Rect> = [a.obstacle, b.obstacle].into_iter().flatten().map(|r| r.inflate(margin, margin)).collect();
    let extent = |end: &Attachment, s: Point| end.obstacle.map_or_else(|| Rect::from_points(s, s), |r| r.inflate(margin, margin));
    let (ea, eb) = (extent(&a, sa), extent(&b, sb));
    let x_walls: Vec<_> = walls.iter().map(|r| (r.x0, r.x1)).collect();
    let y_walls: Vec<_> = walls.iter().map(|r| (r.y0, r.y1)).collect();
    let xs = Lines::new([sa.x, sb.x], (ea.x0, ea.x1), (eb.x0, eb.x1), &x_walls);
    let ys = Lines::new([sa.y, sb.y], (ea.y0, ea.y1), (eb.y0, eb.y1), &y_walls);
    let (nx, ny) = (xs.at.len(), ys.at.len());
    let inside = |p: Point| walls.iter().any(|r| p.x > r.x0 + 1e-9 && p.x < r.x1 - 1e-9 && p.y > r.y0 + 1e-9 && p.y < r.y1 - 1e-9);
    let point = |ix: usize, iy: usize| Point::new(xs.at[ix], ys.at[iy]);
    let state = |ix: usize, iy: usize, h: usize| (iy * nx + ix) * 4 + h;
    let start = (xs.index(sa.x), ys.index(sa.y));
    let goal = (xs.index(sb.x), ys.index(sb.y));

    let mut cost = vec![f64::INFINITY; nx * ny * 4];
    let mut from = vec![usize::MAX; nx * ny * 4];
    let mut done = vec![false; nx * ny * 4];
    for (h, heading) in Heading::ALL.into_iter().enumerate() {
        if ha.is_none_or(|ha| ha == heading) {
            cost[state(start.0, start.1, h)] = 0.0;
        }
    }
    // The grid has at most seven lines each way, so a linear scan for the nearest open state is enough.
    while let Some(current) = (0..cost.len()).filter(|&i| !done[i] && cost[i].is_finite()).min_by(|&i, &j| cost[i].total_cmp(&cost[j])) {
        done[current] = true;
        let (cell, h) = (current / 4, current % 4);
        let (ix, iy) = (cell % nx, cell / nx);
        let here = point(ix, iy);
        for (d, heading) in Heading::ALL.into_iter().enumerate() {
            if heading == Heading::ALL[h].opposite() {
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
            }
        }
    }
    // The last leg runs into the port, against its outward direction.
    let arrival = |h: usize| match hb {
        Some(hb) if Heading::ALL[h] == hb => f64::INFINITY,
        Some(hb) if Heading::ALL[h] != hb.opposite() => BEND_COST,
        _ => 0.0,
    };
    let last = (0..4).map(|h| (state(goal.0, goal.1, h), h)).min_by(|&(i, h), &(j, g)| (cost[i] + arrival(h)).total_cmp(&(cost[j] + arrival(g))))?;
    if !(cost[last.0] + arrival(last.1)).is_finite() {
        return None;
    }
    let mut points = vec![b.at, sb];
    let mut at = last.0;
    while at != usize::MAX {
        let cell = at / 4;
        points.push(point(cell % nx, cell / nx));
        at = from[at];
    }
    points.push(sa);
    points.push(a.at);
    points.reverse();
    Some(points)
}

/// Drop repeated points and points on a straight run.
fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for p in points {
        if out.last().is_some_and(|last| last.distance(p) <= 1e-9) {
            continue;
        }
        while let [.., before, last] = out.as_slice() {
            let (u, v) = (*last - *before, p - *last);
            if u.cross(v).abs() <= 1e-9 * (1.0 + u.hypot() * v.hypot()) && u.dot(v) > 0.0 {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(at: (f64, f64), direction: (f64, f64), obstacle: Option<Rect>) -> Attachment {
        Attachment { at: Point::new(at.0, at.1), direction: Vec2::new(direction.0, direction.1), obstacle }
    }

    fn crosses(points: &[Point], r: Rect) -> bool {
        points.windows(2).any(|leg| {
            (1..40).any(|i| {
                let p = leg[0].lerp(leg[1], f64::from(i) / 40.0);
                p.x > r.x0 + 1e-6 && p.x < r.x1 - 1e-6 && p.y > r.y0 + 1e-6 && p.y < r.y1 - 1e-6
            })
        })
    }

    fn is_right_angled(points: &[Point]) -> bool {
        points.windows(2).all(|leg| (leg[0].x - leg[1].x).abs() < 1e-9 || (leg[0].y - leg[1].y).abs() < 1e-9)
    }

    #[test]
    fn facing_ports_on_one_row_join_with_a_single_line() {
        let left = Rect::new(0.0, 0.0, 100.0, 60.0);
        let right = Rect::new(300.0, 0.0, 400.0, 60.0);
        let points = route(end((100.0, 30.0), (1.0, 0.0), Some(left)), end((300.0, 30.0), (-1.0, 0.0), Some(right)));
        assert_eq!(points, vec![Point::new(100.0, 30.0), Point::new(300.0, 30.0)]);
    }

    #[test]
    fn offset_facing_ports_turn_midway_between_the_objects() {
        let left = Rect::new(0.0, 0.0, 100.0, 60.0);
        let right = Rect::new(300.0, 200.0, 400.0, 260.0);
        let points = route(end((100.0, 30.0), (1.0, 0.0), Some(left)), end((300.0, 230.0), (-1.0, 0.0), Some(right)));
        assert_eq!(points.len(), 4, "{points:?}");
        assert!(is_right_angled(&points));
        assert!(points[1].x > left.x1 && points[1].x < right.x0 && (points[1].x - 200.0).abs() < 1e-9, "{points:?}");
    }

    #[test]
    fn a_port_facing_away_goes_around_its_own_object_and_the_target() {
        // The start leaves to the right while the target sits to the left.
        let own = Rect::new(300.0, 0.0, 400.0, 60.0);
        let target = Rect::new(0.0, 0.0, 100.0, 60.0);
        let points = route(end((400.0, 30.0), (1.0, 0.0), Some(own)), end((0.0, 30.0), (-1.0, 0.0), Some(target)));
        assert!(is_right_angled(&points), "{points:?}");
        assert!(!crosses(&points, own) && !crosses(&points, target), "{points:?}");
        assert!(points[1].x > own.x1, "the first leg leaves the port squarely: {points:?}");
        assert!(points[points.len() - 2].x < target.x0, "the last leg enters the port squarely: {points:?}");
    }

    #[test]
    fn the_route_stays_clear_of_both_objects_wherever_the_target_sits() {
        let own = Rect::new(200.0, 200.0, 300.0, 260.0);
        for (dx, dy) in [(-300.0, -200.0), (0.0, -200.0), (300.0, -200.0), (-300.0, 0.0), (300.0, 0.0), (-300.0, 200.0), (0.0, 200.0), (300.0, 200.0)]
        {
            let target = Rect::new(200.0 + dx, 200.0 + dy, 300.0 + dx, 260.0 + dy);
            for (port, out) in
                [((250.0, 200.0), (0.0, -1.0)), ((300.0, 230.0), (1.0, 0.0)), ((250.0, 260.0), (0.0, 1.0)), ((200.0, 230.0), (-1.0, 0.0))]
            {
                let to = end((target.x0, target.center().y), (-1.0, 0.0), Some(target));
                let points = route(end(port, out, Some(own)), to);
                assert!(is_right_angled(&points), "{dx} {dy} {port:?}: {points:?}");
                assert!(!crosses(&points, own) && !crosses(&points, target), "{dx} {dy} {port:?}: {points:?}");
                assert_eq!((points[0], points[points.len() - 1]), (Point::new(port.0, port.1), to.at));
            }
        }
    }

    #[test]
    fn a_free_end_is_reached_from_any_side() {
        let own = Rect::new(0.0, 0.0, 100.0, 60.0);
        let points = route(end((100.0, 30.0), (1.0, 0.0), Some(own)), end((-80.0, 200.0), (0.0, 0.0), None));
        assert!(is_right_angled(&points) && !crosses(&points, own), "{points:?}");
        assert_eq!(points[points.len() - 1], Point::new(-80.0, 200.0));
    }

    #[test]
    fn overlapping_objects_and_unusable_input_still_give_a_route() {
        let a = Rect::new(0.0, 0.0, 100.0, 60.0);
        let b = Rect::new(50.0, 20.0, 150.0, 80.0);
        let points = route(end((100.0, 30.0), (1.0, 0.0), Some(a)), end((50.0, 50.0), (-1.0, 0.0), Some(b)));
        assert!(is_right_angled(&points) && points.len() >= 2, "{points:?}");
        let odd = Rect::new(f64::NAN, 0.0, 1.0, 1.0);
        let points = route(end((0.0, 0.0), (1.0, 0.0), Some(odd)), end((50.0, 50.0), (0.0, 0.0), None));
        assert!(points.iter().all(|p| p.is_finite()) && is_right_angled(&points), "{points:?}");
        assert_eq!(route(end((f64::NAN, 0.0), (1.0, 0.0), None), end((5.0, 5.0), (0.0, 0.0), None)).len(), 2);
    }
}
