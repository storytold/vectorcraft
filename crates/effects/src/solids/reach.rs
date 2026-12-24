//! Whether the art placed on a face of a 3D object's mesh shows on it: its filled area is tested
//! against the face's own triangles, so art in a hole of the face, or only near it, does not.

use std::borrow::Borrow;

use craft_geom::{FillRule, PathData, PathEl, Point, Rect, Vec2};

/// The most steps taken to find whether the art of one face reaches it ([`paths_reach`]): one for
/// each triangle a path is compared with and for each edge of the path compared with a triangle, and
/// [`STEPS_PER_EDGE`] to cut each edge.
pub const MAX_REACH_STEPS: u64 = 1 << 26;
const STEPS_PER_EDGE: u64 = 64;

/// Does the filled area of any of `paths` overlap one of `triangles`, whose corners lie at the points
/// `corners`? A hole of the face has no triangles, so art in it does not. Curves are followed within
/// 1/100,000 of the face's size. `steps` counts the work, and past [`MAX_REACH_STEPS`] the answer is
/// yes for a path whose bounds overlap the face.
pub fn paths_reach<P: Borrow<PathData>>(
    paths: impl IntoIterator<Item = (P, FillRule)>,
    corners: &[Point],
    triangles: &[[u32; 3]],
    steps: &mut u64,
) -> bool {
    let Some(face) = corners.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { return false };
    let size = face.width().max(face.height());
    // An area that only touches an edge does not overlap it, whichever way the numbers are rounded.
    let rounding = 1e-9 * size;
    let overlap = |a: Rect, b: Rect| a.x0.max(b.x0) < a.x1.min(b.x1) && a.y0.max(b.y0) < a.y1.min(b.y1);
    paths.into_iter().any(|(path, rule)| {
        let path = path.borrow();
        let Some(bounds) = path.bounds().filter(|b| overlap(*b, face)) else { return false };
        let Some(edges) = straight_edges(path, 1e-5 * size, steps) else { return true };
        triangles.iter().any(|t| {
            *steps = steps.saturating_add(1);
            if *steps > MAX_REACH_STEPS {
                return true;
            }
            let [Some(a), Some(b), Some(c)] = t.map(|i| usize::try_from(i).ok().and_then(|i| corners.get(i)).copied()) else { return false };
            if !overlap(Rect::from_points(a, b).union_pt(c), bounds) {
                return false;
            }
            *steps = steps.saturating_add(edges.len() as u64);
            if *steps > MAX_REACH_STEPS {
                return true;
            }
            let (b, c) = if (b - a).cross(c - a) < 0.0 { (c, b) } else { (b, c) };
            // How far a point lies inside each side of the triangle.
            let sides = [(a, b), (b, c), (c, a)].map(|(p, q)| (p, Vec2::new(p.y - q.y, q.x - p.x) / (q - p).hypot()));
            let inside = |p: Point| sides.map(|(on, inward)| (p - on).dot(inward) - rounding);
            let middle = Point::new((a.x + b.x + c.x) / 3.0, (a.y + b.y + c.y) / 3.0);
            // Without an edge of the area in it, the triangle lies wholly inside or outside.
            inside(middle).iter().all(|d| *d > 0.0)
                && (edges.iter().any(|(p, q)| enters(inside(*p), inside(*q))) || {
                    let winding = winding(&edges, middle);
                    match rule {
                        FillRule::NonZero => winding != 0,
                        FillRule::EvenOdd => winding % 2 != 0,
                    }
                })
        })
    })
}

/// Does a straight line have a part inside a triangle, given how far its start and its end lie
/// inside each side?
fn enters(start: [f64; 3], end: [f64; 3]) -> bool {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (a, b) in start.into_iter().zip(end) {
        if a <= 0.0 && b <= 0.0 {
            return false;
        }
        if a < 0.0 {
            from = from.max(a / (a - b));
        } else if b < 0.0 {
            to = to.min(a / (a - b));
        }
    }
    from < to
}

/// How many times the closed contours of `edges` go around `p`.
fn winding(edges: &[(Point, Point)], p: Point) -> i64 {
    let around = |(a, b): &(Point, Point)| {
        let down = a.y <= p.y;
        if down == (b.y <= p.y) || a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) <= p.x {
            return 0;
        }
        if down { 1 } else { -1 }
    };
    edges.iter().map(around).sum()
}

/// The edges of the filled area of `path`, its curves cut into straight pieces within `tolerance`:
/// an open contour is filled up to the straight line back to its start. `None` when they take
/// `steps` past [`MAX_REACH_STEPS`].
fn straight_edges(path: &PathData, tolerance: f64, steps: &mut u64) -> Option<Vec<(Point, Point)>> {
    let mut edges = vec![];
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    let taken = std::cell::Cell::new(*steps);
    // Past the limit no further curve is followed.
    let elements = path.to_bezpath().into_iter().take_while(|_| taken.get() <= MAX_REACH_STEPS);
    let mut edge = |a: Point, b: Point| {
        taken.set(taken.get().saturating_add(STEPS_PER_EDGE));
        if a != b && taken.get() <= MAX_REACH_STEPS {
            edges.push((a, b));
        }
    };
    craft_geom::flatten(elements, tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            edge(last, start);
            (start, last) = (p, p);
        }
        PathEl::LineTo(p) => {
            edge(last, p);
            last = p;
        }
        PathEl::ClosePath => {
            edge(last, start);
            last = start;
        }
        PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
    });
    edge(last, start);
    *steps = taken.get();
    (*steps <= MAX_REACH_STEPS).then_some(edges)
}
