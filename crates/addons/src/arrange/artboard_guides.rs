//! The guides that run along an artboard's edges.

use std::collections::HashSet;

use craft_geom::{Anchor, PathData, Point, Rect};
use vectorcraft_doc::{Document, NodeId, NodeKind};

/// `r`'s corners as an exact hash key, whichever way round `r` runs.
pub fn rect_key(r: Rect) -> [u64; 4] {
    let r = r.abs();
    [r.x0, r.y0, r.x1, r.y1].map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// How many nodes [`guide_rectangles`] looked at on this thread.
    pub static GUIDE_NODES_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rectangles that the guides in `layer` draw, as [`rect_key`]s.
pub fn guide_rectangles(d: &Document, layer: Option<NodeId>) -> HashSet<[u64; 4]> {
    let mut rects = HashSet::new();
    if let Some(n) = layer.and_then(|id| d.node(id)) {
        n.walk(&mut |c| {
            #[cfg(any(test, feature = "test-access"))]
            GUIDE_NODES_VISITED.with(|count| count.set(count.get() + 1));
            // The anchors' bounds: `traces` only accepts segments that stay between their anchors.
            if let NodeKind::Path { path, guide: true, .. } = &c.kind
                && let [sp] = &path.subpaths[..]
                && let Some(first) = sp.anchors.first()
            {
                let r = sp.anchors.iter().fold(Rect::from_points(first.p, first.p), |r, a| r.union_pt(a.p));
                let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
                if traces(path, &corners) {
                    rects.insert(rect_key(r));
                }
            }
        });
    }
    rects
}

/// Does the segment from `a` to `b` run straight along a horizontal or vertical line, from `a` to `b`
/// without turning back? Its handles lie on that line, and the curve's position along it never reverses.
fn straight(a: &Anchor, b: &Anchor) -> bool {
    let along = |f: fn(Point) -> f64, g: fn(Point) -> f64| {
        if [a.h_out, b.h_in].iter().any(|h| g(*h) != g(a.p)) || g(a.p) != g(b.p) {
            return false;
        }
        let s = (f(b.p) - f(a.p)).signum();
        let [p0, p1, p2, p3] = [a.p, a.h_out, b.h_in, b.p].map(|p| f(p) * s);
        // The derivative along the line, as a quadratic Bernstein form: never negative on [0, 1].
        let (u, v, w) = (p1 - p0, p2 - p1, p3 - p2);
        let curve = u - 2.0 * v + w;
        let vertex = if curve > 0.0 && (0.0..=1.0).contains(&((u - v) / curve)) { u - (u - v) * (u - v) / curve } else { 0.0 };
        u >= 0.0 && w >= 0.0 && vertex >= 0.0
    };
    if a.p == b.p {
        return a.h_out == a.p && b.h_in == a.p;
    }
    along(|p| p.x, |p| p.y) || along(|p| p.y, |p| p.x)
}

/// Is `path` one closed run of straight segments through `corners`, from any corner, either way round?
fn traces(path: &PathData, corners: &[Point; 4]) -> bool {
    let [sp] = &path.subpaths[..] else { return false };
    if !sp.closed || sp.anchors.len() < 4 {
        return false;
    }
    let n = sp.anchors.len();
    if (0..n).any(|i| !straight(&sp.anchors[i], &sp.anchors[(i + 1) % n])) {
        return false;
    }
    // A last anchor on the first one only closes the path: the check above has kept its handles on that
    // point, so the corners are read without it.
    let m = if sp.anchors[n - 1].p == sp.anchors[0].p { n - 1 } else { n };
    let points: Vec<Point> = sp
        .anchors
        .iter()
        .take(m)
        .enumerate()
        .filter_map(|(i, a)| {
            let prev = sp.anchors[(i + m - 1) % m].p;
            let next = sp.anchors[(i + 1) % m].p;
            let interior = (prev.x == a.p.x && a.p.x == next.x && a.p.y > prev.y.min(next.y) && a.p.y < prev.y.max(next.y))
                || (prev.y == a.p.y && a.p.y == next.y && a.p.x > prev.x.min(next.x) && a.p.x < prev.x.max(next.x));
            (!interior).then_some(a.p)
        })
        .collect();
    let [first, second, _, _] = &points[..] else { return false };
    let (Some(start), Some(next)) = (corners.iter().position(|c| c == first), corners.iter().position(|c| c == second)) else {
        return false;
    };
    // 1 runs the way `corners` does, 3 the other way.
    let step = (next + 4 - start) % 4;
    (step == 1 || step == 3) && points.iter().enumerate().all(|(k, p)| *p == corners[(start + k * step) % 4])
}
