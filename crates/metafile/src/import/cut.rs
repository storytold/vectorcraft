//! Clips that reach past what they clip, cut to the box of it. A clip to the outside of a shape has
//! a rectangle around the whole drawing, and a damaged or hostile one can reach any distance.

use craft_geom::{BezPath, FillRule, Line, ParamCurve, PathEl, PathSeg, Point, Rect, Shape, kurbo};
use kurbo::ParamCurveExtrema;

use super::{LIMIT, around, sane};

/// Does `path` reach further than an import keeps, or start with an upright rectangle around the
/// whole of `frame` that other figures follow (a clip to the outside of them)?
pub(super) fn wide(path: &BezPath, frame: Rect) -> bool {
    let els = path.elements();
    // One rectangle has at most 6 elements ([`around`]).
    let next = els.iter().take(7).skip(1).position(|e| matches!(e, PathEl::MoveTo(_)));
    let first = next.and_then(|n| els.get(..=n)).map(|figure| BezPath::from_vec(figure.to_vec()));
    first.is_some_and(|first| around(&first, frame)) || !sane(path.bounding_box())
}

/// `path` cut to `b`: a path within `b` that covers the same part of it under `rule`. Figures
/// within `b` stay as they are. Curves keep their parts within `b`, and what lies past a side of
/// `b` runs along that side. None when it covers all of `b`, and an empty path when it covers none
/// or reaches too far to tell where it crosses `b` ([`PRECISE`]).
pub(super) fn cut_to(path: &BezPath, rule: FillRule, b: Rect) -> Option<BezPath> {
    let hold = |p: Point| Point::new(p.x.max(b.x0).min(b.x1), p.y.max(b.y0).min(b.y1));
    // The control points of a curve within a box reach at most 5 times as far as the box does.
    let near = |p: Point| p.x.abs() <= 6.0 * LIMIT && p.y.abs() <= 6.0 * LIMIT;
    let mut out = BezPath::new();
    // Whether any edge runs through `b`, and how often the figures without one wind around it.
    let (mut edges, mut around_all) = (false, 0);
    for figure in path.elements().chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_))) {
        let segs: Vec<PathSeg> = kurbo::segments(figure.iter().copied()).collect();
        let (Some(first), Some(last)) = (segs.first(), segs.last()) else { continue };
        // A clip closes every figure.
        let close = PathSeg::Line(Line::new(last.end(), first.start()));
        if segs.iter().chain([&close]).any(|s| imprecise(s, b)) {
            return Some(BezPath::new());
        }
        let within = segs.iter().all(|s| b.contains_rect(Shape::bounding_box(s)));
        let start = hold(first.start());
        let mut at = start;
        let mut through = false;
        let mut cut = vec![PathEl::MoveTo(start)];
        for seg in segs.iter().copied().chain([close]) {
            let mut from = 0.0;
            for to in piece_ends(&seg, b) {
                let end = hold(point_at(&seg, to));
                // Every point of a piece past `b` is held on its sides. Moving there from where the
                // piece is, it passes over no point inside `b`, so the figure winds around each of
                // them as often as before.
                let mid = seg.eval((from + to) / 2.0);
                match seg.subsegment(from..to) {
                    PathSeg::Cubic(c) if hold(mid) == mid && near(c.p1) && near(c.p2) => {
                        through = true;
                        cut.push(PathEl::CurveTo(c.p1, c.p2, end));
                    }
                    PathSeg::Quad(q) if hold(mid) == mid && near(q.p1) => {
                        through = true;
                        cut.push(PathEl::QuadTo(q.p1, end));
                    }
                    _ if end != at => {
                        let mid = at.midpoint(end);
                        through |= b.x0 < mid.x && mid.x < b.x1 && b.y0 < mid.y && mid.y < b.y1;
                        cut.push(PathEl::LineTo(end));
                    }
                    _ => {}
                }
                at = end;
                from = to;
            }
        }
        // The close draws a last line to the start.
        if matches!(cut.last(), Some(PathEl::LineTo(p)) if *p == start) {
            cut.pop();
        }
        cut.push(PathEl::ClosePath);
        let cut = BezPath::from_vec(cut);
        // A figure that only runs along the sides winds equally often around every point inside.
        let winds = if through { 0 } else { cut.winding(b.center()) };
        edges |= through;
        around_all += winds;
        if through && within {
            out.extend(figure.iter().copied());
        } else if through || winds != 0 {
            out.extend(cut);
        }
    }
    let all = match rule {
        FillRule::NonZero => around_all != 0,
        FillRule::EvenOdd => around_all % 2 != 0,
    };
    match (edges, all) {
        (true, _) => Some(out),
        (false, true) => None,
        (false, false) => Some(BezPath::new()),
    }
}

/// Furthest from the origin (points) that a slanted or curved edge is followed from. One that comes
/// from further away crosses a box near the origin at a place known only roughly.
const PRECISE: f64 = 1e12;

/// Whether `seg` may run through `b` and reaches past [`PRECISE`]. A level or upright line crosses
/// `b` at its own height or place, however long it is.
fn imprecise(seg: &PathSeg, b: Rect) -> bool {
    let own = Shape::bounding_box(seg);
    let straight = matches!(seg, PathSeg::Line(l) if l.p0.x == l.p1.x || l.p0.y == l.p1.y);
    !straight && !apart(own, b) && [own.x0, own.y0, own.x1, own.y1].iter().any(|v| v.abs() > PRECISE)
}

/// Whether `own` lies past one side of `b`.
fn apart(own: Rect, b: Rect) -> bool {
    own.x1 < b.x0 || own.x0 > b.x1 || own.y1 < b.y0 || own.y0 > b.y1
}

/// The point of `seg` at `t`: at 0 and 1 its own ends (a line's sum rounds a near end to its far
/// one's precision).
fn point_at(seg: &PathSeg, t: f64) -> Point {
    if t <= 0.0 {
        seg.start()
    } else if t >= 1.0 {
        seg.end()
    } else {
        seg.eval(t)
    }
}

/// Where the pieces of `seg` end (its parameter, in order, 1 last): each piece is within `b`, or past
/// one side or one corner of it.
fn piece_ends(seg: &PathSeg, b: Rect) -> Vec<f64> {
    let mut ends = vec![1.0];
    let own = Shape::bounding_box(seg);
    if apart(own, b) || b.contains_rect(own) {
        return ends;
    }
    for range in seg.extrema_ranges() {
        for (across, side) in [(true, b.x0), (true, b.x1), (false, b.y0), (false, b.y1)] {
            let past = |t: f64| {
                let p = point_at(seg, t);
                (if across { p.x } else { p.y }) > side
            };
            let (mut lo, mut hi) = (range.start, range.end);
            let start = past(lo);
            if start == past(hi) {
                continue;
            }
            // Between its extrema a segment crosses a side once: halve down to the last bits of `t`.
            for _ in 0..52 {
                let mid = (lo + hi) / 2.0;
                if past(mid) == start { lo = mid } else { hi = mid }
            }
            ends.push(hi);
        }
    }
    ends.sort_by(f64::total_cmp);
    ends.dedup();
    ends
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;

    use super::*;

    const B: Rect = Rect::new(0.0, 0.0, 100.0, 60.0);

    /// Whether `cut` winds around points of `B` as `path` does, on a grid that misses the edges.
    fn covers_alike(path: &BezPath, cut: &BezPath) -> bool {
        // An open figure counts as closed.
        let mut path = path.clone();
        path.close_path();
        (0..20).all(|i| {
            (0..12).all(|j| {
                let p = Point::new(2.37 + 5.0 * f64::from(i), 2.41 + 5.0 * f64::from(j));
                path.winding(p) == cut.winding(p)
            })
        })
    }

    #[test]
    fn a_cut_path_stays_in_the_box_and_covers_the_same_of_it() {
        let ellipse = |x, y, rx, ry| shapes::ellipse(Rect::new(x - rx, y - ry, x + rx, y + ry)).to_bezpath();
        let svg = |d: &str| BezPath::from_svg(d).unwrap();
        let cases = [
            // Across one side, across two that meet, and across two that face each other.
            ellipse(0.0, 30.0, 20.0, 10.0),
            ellipse(100.0, 60.0, 50.0, 30.0),
            ellipse(50.0, 30.0, 40.0, 90.0),
            // A curve that leaves the box and comes back between its ends.
            svg("M10 10 C40 -60 60 -60 90 10 L90 50 L10 50 Z"),
            // An open figure, which a clip closes across the box.
            svg("M-50 -50 L150 -20 L150 90"),
            // A bow tie, a figure run twice, and a quadratic curve.
            svg("M-20 -20 L120 80 L120 -20 L-20 80 Z"),
            svg("M-9 5 L50 5 L50 90 L-9 90 L-9 5 L50 5 L50 90 L-9 90 Z"),
            svg("M-10 30 Q50 -80 110 30 Z"),
        ];
        for path in cases {
            let cut = cut_to(&path, FillRule::EvenOdd, B).unwrap();
            assert!(B.inflate(1e-9, 1e-9).contains_rect(cut.bounding_box()), "{:?} of {}", cut.bounding_box(), path.to_svg());
            assert!(covers_alike(&path, &cut), "{} cut to {}", path.to_svg(), cut.to_svg());
        }
    }

    #[test]
    fn a_cut_path_keeps_what_is_in_the_box_and_leaves_out_what_misses_it() {
        let svg = |d: &str| BezPath::from_svg(d).unwrap();
        // Figures past one side, past a corner, and around a corner without reaching the box.
        let missing = "M-90 10 L-20 10 L-20 50 Z M-30 -30 L-5 -30 L-5 -5 Z M-90 10 L10 -90 L-90 -90 Z ";
        let inside = "M10 10 C20 0 30 0 40 10 L40 20";
        assert_eq!(cut_to(&svg(&format!("{missing}{inside}")), FillRule::EvenOdd, B), Some(svg(inside)));
        assert_eq!(cut_to(&svg(missing), FillRule::EvenOdd, B), Some(BezPath::new()));
    }

    #[test]
    fn a_path_around_the_box_covers_all_of_it_or_none() {
        let mut path = shapes::rectangle(Rect::new(-1e30, -1e30, 1e30, 1e30)).to_bezpath();
        assert_eq!(cut_to(&path, FillRule::EvenOdd, B), None);
        // A second figure around the box takes it away under the even-odd rule only.
        path.extend(shapes::ellipse(Rect::new(-300.0, -300.0, 400.0, 400.0)).to_bezpath());
        assert_eq!(cut_to(&path, FillRule::EvenOdd, B), Some(BezPath::new()));
        assert_eq!(cut_to(&path, FillRule::NonZero, B), None);
    }

    #[test]
    fn a_corner_in_the_box_stays_where_it_is_however_far_its_edges_reach() {
        // A slanted edge from a hundred million points away, and one from too far to follow.
        let corner = |far: f64| cut_to(&BezPath::from_svg(&format!("M{far} 15 L70 42 L70 200 Z")).unwrap(), FillRule::EvenOdd, B).unwrap();
        let cut = corner(1e8);
        assert!(cut.elements().contains(&PathEl::LineTo(Point::new(70.0, 42.0))), "{}", cut.to_svg());
        assert_eq!([(71.0, 43.0), (71.0, 41.0), (69.0, 43.0)].map(|p| cut.winding(p.into()) != 0), [true, false, false], "{}", cut.to_svg());
        assert_eq!(corner(1e20), BezPath::new());
        // Upright edges are followed from anywhere.
        let bar = shapes::rectangle(Rect::new(20.0, -1e30, 40.0, 30.0)).to_bezpath();
        assert_eq!(cut_to(&bar, FillRule::EvenOdd, B).unwrap().bounding_box(), Rect::new(20.0, 0.0, 40.0, 30.0));
    }

    #[test]
    fn a_curve_in_a_large_box_keeps_its_bulge() {
        // The control points are past the import's limit, and the curve they bend is within the box.
        let tall = Rect::new(0.0, 0.0, 100.0, 900_000.0);
        let path = BezPath::from_svg("M20 0 C20 1100000 80 1100000 80 0 L80 -50 L20 -50 Z").unwrap();
        let cut = cut_to(&path, FillRule::EvenOdd, tall).unwrap();
        let point = Point::new(50.0, 800_000.0);
        assert!(path.winding(point) != 0 && cut.winding(point) != 0, "{}", cut.to_svg());
    }

    #[test]
    fn paths_that_start_with_a_rectangle_around_the_picture_or_reach_too_far_are_wide() {
        let around = "M-10 -10 L110 -10 L110 70 L-10 70 Z ";
        let wide = |d: &str| wide(&BezPath::from_svg(d).unwrap(), B);
        assert!(wide(&format!("{around}M20 20 L40 20 L40 40 Z")));
        assert!(wide("M20 20 L2000000 20 L40 40 Z"));
        // The rectangle alone, one that leaves out a part of the picture, and a shape alone.
        assert!(!wide(around));
        assert!(!wide("M10 -10 L110 -10 L110 70 L10 70 Z M20 20 L40 20 L40 40 Z"));
        assert!(!wide("M20 20 L40 20 L40 40 Z"));
    }
}
