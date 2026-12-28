//! The hems and grommets of a banner.

use craft_geom::{Point, Rect};

/// Two grommet centers closer than this are one grommet (the corner that two sides share).
const SAME: f64 = 1e-6;

/// Which sides are on: top, right, bottom and left.
pub type Sides = [bool; 4];

/// The grommet centers of banner `r`: on each chosen side, `inset` inside the edge, one at each end
/// (`inset` from the edges across it) and the rest spread evenly between them, as few as keep them
/// at most `spacing` apart. They go round the banner clockwise from the top left; a corner that two
/// chosen sides share has one grommet. `None` when there would be more than `limit`.
pub fn grommet_centers(r: Rect, inset: f64, spacing: f64, sides: Sides, limit: usize) -> Option<Vec<Point>> {
    let (l, t, rt, b) = (r.x0 + inset, r.y0 + inset, r.x1 - inset, r.y1 - inset);
    // Each side from its start to its end, clockwise.
    let runs = [
        (Point::new(l, t), Point::new(rt, t)),
        (Point::new(rt, t), Point::new(rt, b)),
        (Point::new(rt, b), Point::new(l, b)),
        (Point::new(l, b), Point::new(l, t)),
    ];
    let mut out: Vec<Point> = vec![];
    for ((a, z), on) in runs.into_iter().zip(sides) {
        if !on {
            continue;
        }
        let gaps = ((z - a).hypot() / spacing - 1e-9).ceil().max(1.0);
        if !gaps.is_finite() || gaps > limit as f64 {
            return None;
        }
        let gaps = gaps as usize;
        for i in 0..=gaps {
            let p = a.lerp(z, i as f64 / gaps as f64);
            // A side starts where the one before it ends, and the last one ends where the first
            // starts.
            let shared = |q: Option<&Point>| q.is_some_and(|q| (*q - p).hypot() < SAME);
            if !shared(out.last()) && !shared(out.first()) {
                out.push(p);
            }
            if out.len() > limit {
                return None;
            }
        }
    }
    Some(out)
}
