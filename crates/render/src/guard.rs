//! The guard band: a shape that reaches far past the view (a huge rectangle seen up close, a long
//! line at a deep zoom) is cut down, in `f64` document space, to the part near the view before it
//! is drawn. The rasterizer works in `f32` device pixels, which place a point millions of pixels
//! away to tens of pixels, and stroking the whole shape at screen tolerance would make millions of
//! segments.
//!
//! For fills, curves near the band are flattened to a fraction of a pixel. The rest become chords
//! (a Bézier stays inside its control box), and the resulting polygons are clipped to the band.
//! Sutherland–Hodgman preserves winding inside the band for both fill rules. For strokes, paths
//! are split into runs inside the band, keeping curves with control boxes wholly inside it. The
//! fill band extends past the view by the view's own size. The stroke band adds the reach of the
//! widest stroke so the edges the clip adds lie off screen.

use craft_geom::{Affine, BezPath, Point, Rect};

use crate::kurbo::{CubicBez, Line, ParamCurve, PathEl};

/// A shape whose control box, drawn through the view, reaches past this many device pixels from
/// the frame's origin on either axis is cut to the guard band before drawing ([`needs_cut`]).
/// Within it `f32` places a point to 1/16 px.
pub(crate) const TRIGGER_PX: f64 = 1.0e6;

/// Maximum subdivision depth for a curve near the band.
const MAX_DEPTH: u32 = 24;

/// Does a shape with control box `control` (document units), drawn through `view`, reach past
/// [`TRIGGER_PX`]?
pub(crate) fn needs_cut(control: Rect, view: Affine) -> bool {
    let b = view.transform_rect_bbox(control);
    ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= TRIGGER_PX)
}

/// The guard band in document space: the visible region `visible` grown by its own larger side and
/// by `reach` (how far a stroke paints past its path, in document units) on every side.
pub(crate) fn band(visible: Rect, reach: f64) -> Rect {
    let reach = if reach.is_finite() { reach.max(0.0) } else { 0.0 };
    let grow = visible.width().max(visible.height()) + reach;
    visible.inflate(grow, grow)
}

/// `bp` flattened to polylines, one per subpath (with whether it is closed), finely (to `tol`,
/// document units) where it comes near `band` and as chords elsewhere.
fn flatten_near(bp: &BezPath, band: Rect, tol: f64) -> Vec<(Vec<Point>, bool)> {
    let tol = if tol.is_finite() && tol > 0.0 { tol } else { 1.0 };
    let mut out: Vec<(Vec<Point>, bool)> = vec![];
    let mut cur: Vec<Point> = vec![];
    let mut last = Point::ZERO;
    let flush = |cur: &mut Vec<Point>, out: &mut Vec<(Vec<Point>, bool)>, closed: bool| {
        if cur.len() > 1 {
            out.push((std::mem::take(cur), closed));
        } else {
            cur.clear();
        }
    };
    for el in bp.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                flush(&mut cur, &mut out, false);
                cur.push(p);
                last = p;
            }
            PathEl::LineTo(p) => {
                cur.push(p);
                last = p;
            }
            PathEl::QuadTo(a, b) => {
                cubic_near(CubicBez::new(last, last + (a - last) * (2.0 / 3.0), b + (a - b) * (2.0 / 3.0), b), band, tol, 0, &mut cur);
                last = b;
            }
            PathEl::CurveTo(a, b, c) => {
                cubic_near(CubicBez::new(last, a, b, c), band, tol, 0, &mut cur);
                last = c;
            }
            PathEl::ClosePath => {
                // The next segment starts where this subpath started.
                if let Some(&first) = cur.first() {
                    last = first;
                }
                let start = cur.first().copied();
                flush(&mut cur, &mut out, true);
                if let Some(p) = start {
                    cur.push(p);
                }
            }
        }
    }
    flush(&mut cur, &mut out, false);
    out
}

/// Append the points after `c.p0` of cubic `c` to `out`: its chord when its control box is
/// outside `band` or it is flat to `tol`, else both halves.
fn cubic_near(c: CubicBez, band: Rect, tol: f64, depth: u32, out: &mut Vec<Point>) {
    if ![c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.is_finite()) {
        // Keep a finite endpoint so the fill can continue along the original contour.
        if c.p3.is_finite() {
            out.push(c.p3);
        }
        return;
    }
    let cb = Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2);
    let outside = cb.x1 < band.x0 || cb.x0 > band.x1 || cb.y1 < band.y0 || cb.y0 > band.y1;
    // The control points' distance from the chord bounds the curve's.
    let chord = Line::new(c.p0, c.p3);
    let flat = [c.p1, c.p2].iter().all(|p| distance_to_segment(*p, chord) <= tol);
    if outside || flat || depth >= MAX_DEPTH {
        out.push(c.p3);
        return;
    }
    let (a, b) = c.subdivide();
    cubic_near(a, band, tol, depth + 1, out);
    cubic_near(b, band, tol, depth + 1, out);
}

fn distance_to_segment(p: Point, l: Line) -> f64 {
    let d = l.p1 - l.p0;
    let len2 = d.hypot2();
    if len2 <= 0.0 {
        return p.distance(l.p0);
    }
    let t = ((p - l.p0).dot(d) / len2).clamp(0.0, 1.0);
    p.distance(l.p0 + d * t)
}

/// Clip polygon `poly` (closed) to `r` (Sutherland–Hodgman).
fn clip_polygon(poly: &[Point], r: Rect) -> Vec<Point> {
    // One pass per edge of `r`: (inside test, intersection with the edge line).
    type Inside = fn(Point, Rect) -> bool;
    type Cross = fn(Point, Point, Rect) -> Point;
    let passes: [(Inside, Cross); 4] = [
        (|p, r| p.x >= r.x0, |a, b, r| cross_x(a, b, r.x0)),
        (|p, r| p.x <= r.x1, |a, b, r| cross_x(a, b, r.x1)),
        (|p, r| p.y >= r.y0, |a, b, r| cross_y(a, b, r.y0)),
        (|p, r| p.y <= r.y1, |a, b, r| cross_y(a, b, r.y1)),
    ];
    let mut pts = poly.to_vec();
    for (inside, cross) in passes {
        let Some(&first_prev) = pts.last() else { break };
        let mut next = Vec::with_capacity(pts.len() + 4);
        let mut prev = first_prev;
        for &p in &pts {
            match (inside(prev, r), inside(p, r)) {
                (true, true) => next.push(p),
                (true, false) => next.push(cross(prev, p, r)),
                (false, true) => {
                    next.push(cross(prev, p, r));
                    next.push(p);
                }
                (false, false) => {}
            }
            prev = p;
        }
        pts = next;
    }
    pts
}

fn cross_x(a: Point, b: Point, x: f64) -> Point {
    let t = if b.x != a.x { (x - a.x) / (b.x - a.x) } else { 0.0 };
    Point::new(x, a.y + (b.y - a.y) * t)
}

fn cross_y(a: Point, b: Point, y: f64) -> Point {
    let t = if b.y != a.y { (y - a.y) / (b.y - a.y) } else { 0.0 };
    Point::new(a.x + (b.x - a.x) * t, y)
}

/// The part of segment `a`–`b` inside `r` (Liang–Barsky), if any.
fn clip_segment(a: Point, b: Point, r: Rect) -> Option<(Point, Point)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-d.x, a.x - r.x0), (d.x, r.x1 - a.x), (-d.y, a.y - r.y0), (d.y, r.y1 - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    // An end the clip does not move stays exactly where it is, so the next segment of an open line
    // continues from it and the stroke keeps its join there.
    let at = |t: f64| {
        if t == 0.0 {
            a
        } else if t == 1.0 {
            b
        } else {
            a + d * t
        }
    };
    (t0 <= t1).then(|| (at(t0), at(t1)))
}

/// Append polygon `poly` to `out` as a closed subpath (nothing when it is empty).
fn push_polygon(out: &mut BezPath, poly: Vec<Point>) {
    let mut it = poly.into_iter();
    let Some(first) = it.next() else { return };
    out.move_to(first);
    for p in it {
        out.line_to(p);
    }
    out.close_path();
}

/// `bp` cut to `band` for a fill: each subpath closed and clipped as a polygon. `tol` is the
/// flattening tolerance in document units (a fraction of a pixel).
pub(crate) fn clip_fill(bp: &BezPath, band: Rect, tol: f64) -> BezPath {
    let mut out = BezPath::new();
    for (poly, _) in flatten_near(bp, band, tol) {
        push_polygon(&mut out, clip_polygon(&poly, band));
    }
    out
}

/// The pieces of one subpath that lie in the band, as [`clip_stroke`] collects them: runs of
/// segments that join one another, each with the point it starts at.
struct Runs {
    band: Rect,
    tol: f64,
    runs: Vec<(Point, Vec<PathEl>)>,
    /// Where the last run ends, while the next piece can continue it.
    pen: Option<Point>,
    /// Whether any part of the subpath was left out.
    cut: bool,
}

impl Runs {
    fn new(band: Rect, tol: f64) -> Self {
        Self { band, tol, runs: vec![], pen: None, cut: false }
    }

    /// Add `el`, which ends at `end` and starts at `start`, to the last run, or start a run.
    fn push(&mut self, start: Point, el: PathEl, end: Point) {
        match self.runs.last_mut() {
            Some((_, els)) if self.pen == Some(start) => els.push(el),
            _ => self.runs.push((start, vec![el])),
        }
        self.pen = Some(end);
    }

    /// The next piece starts a new run.
    fn break_run(&mut self) {
        self.pen = None;
        self.cut = true;
    }

    /// The part of line `a`–`b` in the band.
    fn line(&mut self, a: Point, b: Point) {
        match clip_segment(a, b, self.band) {
            Some((s, e)) => {
                if s != a {
                    self.break_run();
                }
                self.push(s, PathEl::LineTo(e), e);
                if e != b {
                    self.break_run();
                }
            }
            None => self.break_run(),
        }
    }

    /// Keep a cubic whose control box is inside the band and discard one whose box is outside.
    /// For a crossing piece, subdivide to preserve tangents at interior endpoints. Use the chord
    /// at the depth limit, or for a flat piece with no strictly interior endpoint.
    fn cubic(&mut self, c: CubicBez, depth: u32) {
        if ![c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.is_finite()) {
            self.break_run();
            return;
        }
        let cb = Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2);
        let b = self.band;
        if cb.x1 < b.x0 || cb.x0 > b.x1 || cb.y1 < b.y0 || cb.y0 > b.y1 {
            self.break_run();
            return;
        }
        if cb.x0 >= b.x0 && cb.x1 <= b.x1 && cb.y0 >= b.y0 && cb.y1 <= b.y1 {
            self.push(c.p0, PathEl::CurveTo(c.p1, c.p2, c.p3), c.p3);
            return;
        }
        let strictly_inside = |p: Point| p.x > b.x0 && p.x < b.x1 && p.y > b.y0 && p.y < b.y1;
        let chord = Line::new(c.p0, c.p3);
        if depth >= MAX_DEPTH
            || (!strictly_inside(c.p0) && !strictly_inside(c.p3) && [c.p1, c.p2].iter().all(|p| distance_to_segment(*p, chord) <= self.tol))
        {
            self.line(c.p0, c.p3);
            return;
        }
        let (h0, h1) = c.subdivide();
        self.cubic(h0, depth + 1);
        self.cubic(h1, depth + 1);
    }

    /// Append the runs to `out`. A closed subpath that lies wholly in the band stays closed; a
    /// closed one that was cut joins its last run to its first where they meet at its start.
    fn finish(mut self, out: &mut BezPath, start: Point, closed: bool) {
        if closed && self.runs.len() > 1 && self.pen == Some(start) && self.runs.first().is_some_and(|(s, _)| *s == start) {
            let (_, first) = self.runs.remove(0);
            if let Some((_, last)) = self.runs.last_mut() {
                last.extend(first);
            }
        }
        let whole = closed && !self.cut;
        for (s, els) in self.runs {
            out.move_to(s);
            for el in els {
                out.push(el);
            }
            if whole {
                out.close_path();
            }
        }
    }
}

/// `bp` cut to `band` for a stroke: each subpath split into the runs of its segments inside the
/// band. Curves inside the band stay curves, so caps and joins near the view keep their
/// directions. Crossing pieces are subdivided and can become lines at the band's edge, using
/// `tol` (document units) for flatness. A closed subpath wholly inside the band stays closed, and
/// a subpath with all its points at one point inside the band (a dot) is kept.
pub(crate) fn clip_stroke(bp: &BezPath, band: Rect, tol: f64) -> BezPath {
    let tol = if tol.is_finite() && tol > 0.0 { tol } else { 1.0 };
    let inside = |p: Point| p.x >= band.x0 && p.x <= band.x1 && p.y >= band.y0 && p.y <= band.y1;
    let mut out = BezPath::new();
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    let mut runs = Runs::new(band, tol);
    // Whether the subpath has a segment yet, and whether all its points are at its start.
    let (mut segments, mut still) = (false, true);
    let end_subpath = |runs: Runs, out: &mut BezPath, start: Point, closed: bool, segments: bool, still: bool| {
        if !segments || still {
            if inside(start) {
                out.move_to(start);
                if segments {
                    out.line_to(start);
                }
                if closed {
                    out.close_path();
                }
            }
        } else {
            runs.finish(out, start, closed);
        }
    };
    let mut open = false;
    for el in bp.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if open {
                    end_subpath(std::mem::replace(&mut runs, Runs::new(band, tol)), &mut out, start, false, segments, still);
                }
                (start, last, segments, still, open) = (p, p, false, true, true);
            }
            PathEl::LineTo(p) => {
                runs.line(last, p);
                still &= p == start;
                (last, segments, open) = (p, true, true);
            }
            PathEl::QuadTo(a, b) => {
                runs.cubic(CubicBez::new(last, last + (a - last) * (2.0 / 3.0), b + (a - b) * (2.0 / 3.0), b), 0);
                still &= a == start && b == start;
                (last, segments, open) = (b, true, true);
            }
            PathEl::CurveTo(a, b, c) => {
                runs.cubic(CubicBez::new(last, a, b, c), 0);
                still &= a == start && b == start && c == start;
                (last, segments, open) = (c, true, true);
            }
            PathEl::ClosePath => {
                if !open {
                    continue;
                }
                if last != start {
                    runs.line(last, start);
                }
                end_subpath(std::mem::replace(&mut runs, Runs::new(band, tol)), &mut out, start, true, segments, still);
                // A segment after the close, with no move of its own, starts where the subpath
                // started.
                (last, segments, still, open) = (start, false, true, false);
            }
        }
    }
    if open {
        end_subpath(runs, &mut out, start, false, segments, still);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kurbo::{Circle, Shape};

    fn area(bp: &BezPath) -> f64 {
        bp.area().abs()
    }

    /// A curve with a handle that isn't a number is not subdivided: the fill goes on from its end
    /// point and keeps its area.
    #[test]
    fn a_fill_keeps_the_chord_of_a_curve_with_a_non_finite_handle() {
        let band = Rect::new(0.0, 0.0, 30.0, 30.0);
        let mut bp = BezPath::new();
        bp.move_to((5.0, 5.0));
        bp.curve_to((10.0, f64::NAN), (20.0, 5.0), (25.0, 5.0));
        bp.line_to((25.0, 25.0));
        bp.line_to((5.0, 25.0));
        bp.close_path();

        let cut = clip_fill(&bp, band, 1e-3);
        assert!(cut.elements().len() < 64);
        assert!(cut.is_finite());
        assert_ne!(cut.winding(Point::new(15.0, 10.0)), 0);
    }

    /// A curve with a handle that isn't a number is left out of a stroke's cut, which goes on after
    /// it as a new run.
    #[test]
    fn a_curve_with_a_non_finite_handle_breaks_the_stroke_run() {
        let band = Rect::new(0.0, 0.0, 30.0, 30.0);
        let mut bp = BezPath::new();
        bp.move_to((5.0, 5.0));
        bp.line_to((10.0, 5.0));
        bp.curve_to((15.0, f64::NAN), (15.0, 5.0), (20.0, 5.0));
        bp.line_to((25.0, 5.0));

        let cut = clip_stroke(&bp, band, 1e-3);
        assert!(cut.elements().len() < 64);
        assert!(cut.is_finite());
        assert!(matches!(cut.elements(), [PathEl::MoveTo(_), PathEl::LineTo(_), PathEl::MoveTo(_), PathEl::LineTo(_)]));
    }

    /// A huge square seen through a small view: the cut keeps exactly the square's part inside the
    /// band, and nothing is left near `f32`'s limits.
    #[test]
    fn a_huge_fill_is_cut_to_the_band() {
        let huge = Rect::new(-1.0e9, -1.0e9, 1.0e9, 1.0e9).to_path(0.1);
        let view = Rect::new(10.0, 10.0, 20.0, 20.0);
        let b = band(view, 0.0);
        assert_eq!(b, Rect::new(0.0, 0.0, 30.0, 30.0));
        let cut = clip_fill(&huge, b, 1e-3);
        assert!((area(&cut) - 900.0).abs() < 1e-6, "{}", area(&cut));
        assert_eq!(cut.control_box().union(b), b, "inside the band");
        // A drawing transform that zooms 1e4 × onto the view puts the square's corners 1e13 px
        // away; the cut keeps them within a few view sizes.
        let zoom = Affine::scale(1.0e4) * Affine::translate((-10.0, -10.0));
        assert!(needs_cut(huge.control_box(), zoom) && !needs_cut(cut.control_box(), zoom));
    }

    /// A stroke's reach grows the band beyond the view's own size.
    #[test]
    fn the_band_takes_in_the_stroke_reach() {
        let view = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert_eq!(band(view, 5.0), Rect::new(-5.0, -5.0, 35.0, 35.0));
        assert_eq!(band(view, f64::NAN), band(view, 0.0), "a reach that isn't a number adds nothing");
        assert_eq!(band(view, -3.0), band(view, 0.0));
    }

    /// A circle much larger than the view keeps its curve where it crosses the band (within the
    /// tolerance), and both fill rules keep a hole that lies in the band.
    #[test]
    fn curves_near_the_band_stay_curves_and_holes_stay_holes() {
        let r = 1.0e8;
        let circle = Circle::new((0.0, 0.0), r).to_path(1e-3);
        // A view on the circle's rim at the top.
        let view = Rect::new(-5.0, -r - 5.0, 5.0, -r + 5.0);
        let b = band(view, 0.0);
        let cut = clip_fill(&circle, b, 1e-4);
        assert!(!cut.elements().is_empty());
        for el in cut.elements() {
            if let PathEl::LineTo(p) | PathEl::MoveTo(p) = el {
                let on_rim = (p.to_vec2().hypot() - r).abs() < 1e-2;
                let on_band = (p.x - b.x0).abs() < 1e-6 || (p.x - b.x1).abs() < 1e-6 || (p.y - b.y0).abs() < 1e-6 || (p.y - b.y1).abs() < 1e-6;
                assert!(on_rim || on_band, "{p:?} is on the rim or the band");
            }
        }
        let outer = Rect::new(-1.0e9, -1.0e9, 1.0e9, 1.0e9).to_path(0.1);
        let inner = Rect::new(12.0, 12.0, 18.0, 18.0).to_path(0.1);
        let b = band(Rect::new(10.0, 10.0, 20.0, 20.0), 0.0);
        let in_hole = Point::new(15.0, 15.0);
        let in_ring = Point::new(5.0, 5.0);

        // Same-direction contours form a hole under even-odd filling.
        let mut ring = outer.clone();
        ring.extend(inner.iter());
        let cut = clip_fill(&ring, b, 1e-3);
        for p in [in_hole, in_ring] {
            assert_eq!(cut.winding(p), ring.winding(p), "{p:?}");
        }

        // Opposite-direction contours form a hole under nonzero filling.
        let mut ring = outer;
        ring.extend(inner.reverse_subpaths());
        let cut = clip_fill(&ring, b, 1e-3);
        assert_eq!(cut.winding(in_hole), 0);
        assert_ne!(cut.winding(in_ring), 0);
    }

    /// An open line across the canvas becomes the piece crossing the band; one wholly outside it
    /// leaves nothing.
    #[test]
    fn an_open_line_is_split_to_the_pieces_in_the_band() {
        let mut line = BezPath::new();
        line.move_to((-1.0e9, 15.0));
        line.line_to((1.0e9, 15.0));
        let cut = clip_stroke(&line, Rect::new(0.0, 0.0, 30.0, 30.0), 1e-3);
        assert_eq!(cut.elements(), [PathEl::MoveTo(Point::new(0.0, 15.0)), PathEl::LineTo(Point::new(30.0, 15.0))]);
        let mut far = BezPath::new();
        far.move_to((100.0, 100.0));
        far.line_to((200.0, 100.0));
        assert!(clip_stroke(&far, Rect::new(0.0, 0.0, 30.0, 30.0), 1e-3).elements().is_empty());
    }

    /// A stroke's cut keeps a curve inside the band as the same curve, and a dot (a subpath with
    /// one anchor, closed or not) inside the band; a dot outside it goes.
    #[test]
    fn a_stroke_cut_keeps_curves_and_dots_in_the_band() {
        let band = Rect::new(0.0, 0.0, 30.0, 30.0);
        let mut bp = BezPath::new();
        bp.move_to((-1.0e9, 10.0));
        bp.line_to((5.0, 10.0));
        bp.curve_to((10.0, 0.0), (20.0, 0.0), (25.0, 10.0));
        bp.move_to((12.0, 20.0));
        bp.close_path();
        bp.move_to((18.0, 20.0));
        bp.move_to((100.0, 100.0));
        bp.close_path();
        let cut = clip_stroke(&bp, band, 1e-3);
        assert_eq!(
            cut.elements(),
            [
                PathEl::MoveTo(Point::new(0.0, 10.0)),
                PathEl::LineTo(Point::new(5.0, 10.0)),
                PathEl::CurveTo(Point::new(10.0, 0.0), Point::new(20.0, 0.0), Point::new(25.0, 10.0)),
                PathEl::MoveTo(Point::new(12.0, 20.0)),
                PathEl::ClosePath,
                PathEl::MoveTo(Point::new(18.0, 20.0)),
            ]
        );
    }

    /// A curve that starts inside the band and runs far past it keeps its starting direction, so
    /// a cap or join there does not turn, even when the curve is flat to the tolerance.
    #[test]
    fn a_stroke_cut_keeps_the_tangent_at_an_interior_endpoint() {
        let start = Point::ZERO;
        let mut bp = BezPath::new();
        bp.move_to(start);
        // The first control point is within the flatness tolerance of the horizontal chord.
        bp.curve_to((0.0, 1e-4), (1.0e6, 0.0), (2.0e6, 0.0));
        let cut = clip_stroke(&bp, Rect::new(-15.0, -15.0, 15.0, 15.0), 1e-3);
        assert!(
            matches!(cut.elements(), [PathEl::MoveTo(p), PathEl::CurveTo(control, ..), ..]
                if *p == start && control.x == start.x && control.y > start.y),
            "the first segment should leave the start along the original tangent"
        );
    }

    /// A closed subpath the band cuts through its start is one run through that start, so its
    /// stroke joins there; one wholly inside the band stays closed.
    #[test]
    fn a_cut_closed_subpath_runs_on_through_its_start() {
        let band = Rect::new(0.0, 0.0, 30.0, 30.0);
        let mut tri = BezPath::new();
        tri.move_to((15.0, 15.0));
        tri.line_to((1.0e9, 15.0));
        tri.line_to((15.0, 1.0e9));
        tri.close_path();
        let cut = clip_stroke(&tri, band, 1e-3);
        assert_eq!(cut.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count(), 1, "{:?}", cut.elements());
        assert!(!cut.elements().contains(&PathEl::ClosePath));
        assert!(cut.elements().contains(&PathEl::LineTo(Point::new(15.0, 15.0))), "the run passes through the start");
        let small = Rect::new(5.0, 5.0, 25.0, 25.0).to_path(0.1);
        assert_eq!(clip_stroke(&small, band, 1e-3).elements().last(), Some(&PathEl::ClosePath));
    }

    /// An open line that comes in from far away and turns inside the band keeps its turn as one
    /// subpath, so its stroke joins there instead of ending in two caps.
    #[test]
    fn a_turn_inside_the_band_stays_one_subpath() {
        let turn = Point::new(15.3, 15.7);
        let mut bp = BezPath::new();
        bp.move_to((-1.0e9, 0.1));
        bp.line_to(turn);
        bp.line_to((15.3, 1.0e9));
        let cut = clip_stroke(&bp, Rect::new(0.0, 0.0, 30.0, 30.0), 1e-3);
        let moves = cut.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
        assert_eq!(moves, 1, "{:?}", cut.elements());
        assert!(cut.elements().contains(&PathEl::LineTo(turn)));
    }

    /// A segment drawn after a closed subpath with no move of its own starts where that subpath
    /// started, as the path draws it.
    #[test]
    fn a_segment_after_a_close_starts_at_the_subpath_start() {
        let mut bp = BezPath::new();
        bp.move_to((5.0, 5.0));
        bp.line_to((25.0, 5.0));
        bp.line_to((25.0, 25.0));
        bp.close_path();
        bp.line_to((5.0, 25.0));
        let cut = clip_stroke(&bp, Rect::new(0.0, 0.0, 30.0, 30.0), 1e-3);
        let open: Vec<_> = cut.elements().iter().skip_while(|e| !matches!(e, PathEl::ClosePath)).skip(1).copied().collect();
        assert_eq!(open, [PathEl::MoveTo(Point::new(5.0, 5.0)), PathEl::LineTo(Point::new(5.0, 25.0))]);
    }

    /// Junk never panics: a tolerance that isn't a number, empty paths, a degenerate band.
    #[test]
    fn odd_input_is_safe() {
        let sq = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
        assert!(clip_fill(&BezPath::new(), Rect::new(0.0, 0.0, 1.0, 1.0), 0.1).elements().is_empty());
        assert!(!clip_fill(&sq, Rect::new(0.0, 0.0, 1.0, 1.0), f64::NAN).elements().is_empty());
        assert!(clip_stroke(&sq, Rect::new(50.0, 50.0, 50.0, 50.0), 0.0).elements().is_empty());
        assert!(!needs_cut(sq.control_box(), Affine::IDENTITY));
        assert!(needs_cut(sq.control_box(), Affine::scale(f64::NAN)));
    }
}
