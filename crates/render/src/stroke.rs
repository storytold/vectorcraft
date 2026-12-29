//! Raster-only stroke fitting: preserve thin curved bands through fill flattening, and draw the
//! rims of wide curved strokes as lines centered on their curves.

use crate::effects;
use crate::kurbo::{Affine, CubicBez, Line, ParamCurve, ParamCurveDeriv, PathEl, PathSeg, Point, QuadBez, Shape, Vec2};
use craft_geom::bez::has_length;
use craft_geom::{BezPath, FillRule, PathData};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean_checked};
use vectorcraft_doc::{StrokeAlign, StrokeLayer};

/// The outline, to fill non-zero, of what plain stroke `st` paints along `path` at `width`: its line
/// ([`outline`]) and its arrowheads, all turned the same way round. Outlines of opposite turns would
/// leave a hole where they overlap. A stroke aligned inside or outside a closed path, filled with
/// `rule`, is cut to its side, but kept whole when that fails or loses a thin part of it.
pub(crate) fn painted_outline(path: &BezPath, rule: FillRule, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    let pieces = effects::stroke::stroke_pieces(path, st);
    let mut all = outline(&pieces.line, st, width, tol);
    for head in pieces.heads {
        let opposite = all.area() * head.outline.area() < 0.0;
        all.extend(if opposite { head.outline.reverse_subpaths() } else { head.outline });
    }
    let op = match st.align {
        StrokeAlign::Inside if effects::stroke::is_closed(path) => BoolOp::Intersect,
        StrokeAlign::Outside if effects::stroke::is_closed(path) => BoolOp::Difference,
        _ => return all,
    };
    let (whole, area) = (PathData::from_bezpath(&all), PathData::from_bezpath(path));
    try_boolean_checked(&whole, FillRule::NonZero, &area, rule, op, DEFAULT_PRECISION).map_or(all, |cut| cut.to_bezpath())
}

/// Vello flattens the two sides of a filled stroke independently at 0.25 device pixels.
/// For strokes narrower than four times the raster tolerance, fit and preflatten the
/// band more tightly. Wider strokes and the document/export geometry are unchanged.
///
/// A plain stroke (no dashes, no width profile) along a line with curves is drawn as lines first
/// ([`thin_line`]) and outlined by [`thin_band`], with one line on each side for each line of the
/// path unless trimming removes an inner lobe. Other thin strokes are fitted and flattened at
/// the fine tolerance.
pub(crate) fn outline(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    if width >= tol * 4.0 {
        return effects::stroke::line_outline(line, st, width, tol);
    }
    // Closed endpoint rounding must not consume a substantial part of a subpixel band.
    let fine = (tol / 8.0).min(width / 32.0).max(1e-4);
    if let Some((lines, starts)) = thin_line(line, st, width)
        && (!effects::stroke::trims_inner_lobes()
            || !effects::stroke::may_have_inner_lobe(line, st, width)
            || !effects::stroke::has_inner_lobe(line, st, width, fine))
        && let Some(band) = thin_band(&lines, &corners(line, &starts, st, width), st, width, fine)
    {
        return band;
    }
    let outline = effects::stroke::line_outline(line, st, width, fine);
    let mut flat = BezPath::new();
    // Keep upstream's per-curve work cap for untrusted or extreme coordinates.
    craft_geom::flatten(outline.iter(), fine, |el| flat.push(el));
    flat
}

/// The lines a thin stroke's curves are drawn with lie within about this share of its width of the
/// curve, before their ends are moved out ([`draw_lines`]).
const THIN_CHORD: f64 = 1.0 / 6.0;
/// Where two lines of a thin stroke meet at an angle whose sine is at most this, and turn by less
/// than a right angle, [`thin_band`] offsets both sides to where the two lines' offsets cross,
/// whatever the stroke's join.
const THIN_SMOOTH: f64 = 0.8;

/// `line` with all its curves drawn as lines within about [`THIN_CHORD`] of `width` of them, for a
/// stroke `st` narrower than four raster tolerances ([`outline`]), and the element that each of its
/// segments starts at. `None` for a stroke with a width profile or dashes, for a line with no curves,
/// and when a curve can't be drawn as lines ([`lines`]).
fn thin_line(line: &BezPath, st: &StrokeLayer, width: f64) -> Option<(BezPath, Vec<usize>)> {
    if st.profile.is_some() || st.dash.is_some() || !(width > 0.0 && width.is_finite()) {
        return None;
    }
    let (lines, starts) = lines(line, 0.0, width * THIN_CHORD)?;
    lines.elements().iter().all(|el| !matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..))).then_some((lines, starts))
}

/// A corner of a path drawn as lines: which element of the lines ([`corners`]) or which point of a
/// subpath ([`band_sub`]) it is at, and the tip of the stroke's miter there. The tip is `None` when
/// the stroke has another join, or the miter limit bevels the corner.
type Corner = (usize, Option<Point>);

/// The corners of `line` for stroke `st` drawn at `width`, in order: where two of its segments with
/// length meet with tangents that are not in line ([`SMOOTH`]). `starts` holds the element of the
/// lines `line` is drawn with that each of its segments starts at ([`lines`]). The miter tips follow
/// the segments' tangents, as those of a wider stroke and of the stroke's bounds do
/// ([`StrokeLayer::miter_tip`]). The lines a curve is drawn with can meet at a sharper angle, and
/// their miter would reach past those bounds.
fn corners(line: &BezPath, starts: &[usize], st: &StrokeLayer, width: f64) -> Vec<Corner> {
    let tangents = |seg: PathSeg| {
        let c = match seg {
            PathSeg::Line(l) => CubicBez::new(l.p0, l.p0, l.p1, l.p1),
            other => cubic(other)?,
        };
        Some((start_tangent(&c)?, end_tangent(&c)?))
    };
    let drawn = StrokeLayer { width, align: StrokeAlign::Center, ..st.clone() };
    let mut out = Vec::new();
    let mut starts = starts.iter();
    // A span of `f64::INFINITY` gives every segment no steps: only the segments are wanted.
    for sub in subpaths(line.elements(), f64::INFINITY, 1.0).unwrap_or_default() {
        let segs: Vec<(PathSeg, usize)> = sub.segs.iter().zip(starts.by_ref()).map(|((s, _), &at)| (*s, at)).filter(|(s, _)| has_length(s)).collect();
        let mut before = if sub.closed { segs.last().map(|(s, _)| *s) } else { None };
        for (b, at) in segs {
            let Some(a) = before.replace(b) else { continue };
            let smooth = match (tangents(a).map(|t| t.1), tangents(b).map(|t| t.0)) {
                (Some(u), Some(v)) => u.dot(v) > 0.0 && u.cross(v).abs() <= SMOOTH * u.hypot() * v.hypot(),
                _ => false,
            };
            if !smooth {
                out.push((at, drawn.miter_tip(false, &a, &b)));
            }
        }
    }
    out
}

/// The outline of stroke `st` at `width` along `lines`, a path of lines only ([`thin_line`]), to fill
/// with the non-zero rule. Each side of each line is offset by half the width. Where two lines meet
/// at a small angle ([`THIN_SMOOTH`]) both sides go to where the offsets cross. Elsewhere the
/// stroke's join is drawn at the path's corners (`corners`, by the elements of `lines`, [`corners`])
/// and a round join where the lines a curve is drawn with meet. An open subpath ends in the stroke's
/// caps, with round parts drawn as lines within `fine` of their arcs. `None` when a subpath has fewer
/// than two distinct points or a point that isn't finite, or is closed and no wider or taller than
/// the stroke: those take [`effects::stroke::line_outline`].
fn thin_band(lines: &BezPath, corners: &[Corner], st: &StrokeLayer, width: f64, fine: f64) -> Option<BezPath> {
    let h = width / 2.0;
    // The angle between two points of an arc of radius `h` drawn as lines within `fine` of it.
    let step = 2.0 * (1.0 - (fine / h).min(1.0)).acos().max(1e-3);
    let mut out = BezPath::new();
    let mut pts: Vec<Point> = Vec::new();
    let mut closed = false;
    // The corners not reached yet, and those of the subpath being read, by the points in `pts`.
    let mut ahead = corners.iter().peekable();
    let mut here: Vec<Corner> = Vec::new();
    let flush = |pts: &mut Vec<Point>, here: &mut Vec<Corner>, closed: bool, out: &mut BezPath| -> Option<()> {
        if pts.is_empty() {
            return Some(());
        }
        if closed && pts.len() > 1 && pts.first() == pts.last() {
            pts.pop();
        }
        if pts.len() < 2 || !pts.iter().all(|p| p.is_finite()) {
            return None;
        }
        if closed {
            let (lo, hi) =
                pts.iter().fold((pts[0], pts[0]), |(lo, hi), p| (Point::new(lo.x.min(p.x), lo.y.min(p.y)), Point::new(hi.x.max(p.x), hi.y.max(p.y))));
            if (hi.x - lo.x).min(hi.y - lo.y) <= width {
                return None;
            }
        }
        band_sub(out, pts, here, closed, st, h, step);
        pts.clear();
        here.clear();
        Some(())
    };
    for (i, el) in lines.elements().iter().enumerate() {
        match *el {
            PathEl::MoveTo(p) => {
                flush(&mut pts, &mut here, closed, &mut out)?;
                closed = false;
                pts.push(p);
            }
            PathEl::LineTo(p) => {
                if pts.last() != Some(&p) {
                    pts.push(p);
                }
            }
            PathEl::ClosePath => closed = true,
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => return None,
        }
        while let Some(&(_, tip)) = ahead.next_if(|(at, _)| *at <= i) {
            here.push((pts.len().saturating_sub(1), tip));
        }
    }
    flush(&mut pts, &mut here, closed, &mut out)?;
    Some(out)
}

/// Adds the outline of one subpath with the distinct points `pts` (at least two, the last not
/// repeating the first when `closed`) to `out`: for an open subpath one contour, its left side,
/// the end cap, its right side backward and the start cap; for a closed one its left side and its
/// right side backward, as two contours. `h` is half the width and `step` the angle between the
/// points of a round join or cap. A sharp turn takes the stroke's join at one of this subpath's
/// `corners`, in the order of `pts`, and a round join elsewhere.
fn band_sub(out: &mut BezPath, pts: &[Point], corners: &[Corner], closed: bool, st: &StrokeLayer, h: f64, step: f64) {
    use vectorcraft_doc::{LineCap, LineJoin};
    let n = pts.len();
    let chords = if closed { n } else { n - 1 };
    // The direction of line `i` (from point `i` to the next) as a unit vector, and its normal.
    let dir = |i: usize| (pts[(i + 1) % n] - pts[i % n]).normalize();
    let norm = |u: Vec2| Vec2::new(-u.y, u.x);
    // Points on an arc of radius `h` around `c` from `from` to `to` (both of length `h`), turning
    // by `angle` (positive: from `from` toward its normal), without its first point.
    let arc = |side: &mut Vec<Point>, c: Point, from: Vec2, angle: f64| {
        let k = (angle.abs() / step).ceil().max(1.0) as usize;
        for j in 1..=k {
            let a = angle * j as f64 / k as f64;
            let (s, co) = a.sin_cos();
            side.push(c + Vec2::new(from.x * co - from.y * s, from.x * s + from.y * co));
        }
    };
    let (mut left, mut right) = (Vec::with_capacity(n + 2), Vec::with_capacity(n + 2));
    // The corner at point `i`, asked for in order.
    let mut ahead = corners.iter().peekable();
    let mut corner = |i: usize| {
        let mut found = None;
        while let Some(&(_, tip)) = ahead.next_if(|(at, _)| *at <= i) {
            found = Some(tip);
        }
        found
    };
    let join = |left: &mut Vec<Point>, right: &mut Vec<Point>, p: Point, corner: Option<Option<Point>>, ua: Vec2, ub: Vec2| {
        let (na, nb) = (norm(ua) * h, norm(ub) * h);
        let (cross, dot) = (ua.cross(ub), ua.dot(ub));
        // Where the offsets of the two lines cross, on the right side; the left one is opposite.
        let miter = (na + nb) / (1.0 + dot);
        if dot > 0.0 && cross.abs() <= THIN_SMOOTH {
            left.push(p - miter);
            right.push(p + miter);
            return;
        }
        // The outer side of the turn: the left side when the path turns toward its normal.
        let (outer, inner, sign) = if cross > 0.0 { (left, right, -1.0) } else { (right, left, 1.0) };
        inner.push(p - na * sign);
        inner.push(p);
        inner.push(p - nb * sign);
        outer.push(p + na * sign);
        // Only the path's corners take the stroke's join; where the lines of a curve turn sharply
        // the stroke along the curve is round.
        match corner {
            // The tip lies ahead of the lines' turn. One that very tight curves put to its side or
            // behind it would cut a hole into the band.
            Some(tip) if st.join != LineJoin::Round => {
                let ahead = ua - ub;
                outer.extend(tip.filter(|&tip| (tip - p).dot(ahead) > h * ahead.hypot()));
            }
            _ => arc(outer, p, na * sign, cross.atan2(dot)),
        }
        outer.push(p + nb * sign);
    };
    if closed {
        for (i, &p) in pts.iter().enumerate() {
            join(&mut left, &mut right, p, corner(i), dir(i + n - 1), dir(i));
        }
        contour(out, left.iter().copied());
        contour(out, right.iter().rev().copied());
        return;
    }
    let (first, last) = (dir(0), dir(chords - 1));
    let square = |u: Vec2| if st.cap == LineCap::Square { u * h } else { Vec2::ZERO };
    left.push(pts[0] - norm(first) * h - square(first));
    right.push(pts[0] + norm(first) * h - square(first));
    for (i, &p) in pts.iter().enumerate().take(chords).skip(1) {
        join(&mut left, &mut right, p, corner(i), dir(i - 1), dir(i));
    }
    let end = pts[n - 1];
    left.push(end - norm(last) * h + square(last));
    right.push(end + norm(last) * h + square(last));
    let mut ring = left;
    if st.cap == LineCap::Round {
        arc(&mut ring, end, -norm(last) * h, std::f64::consts::PI);
        ring.pop();
    }
    ring.extend(right.iter().rev().copied());
    if st.cap == LineCap::Round {
        arc(&mut ring, pts[0], norm(first) * h, std::f64::consts::PI);
        ring.pop();
    }
    contour(out, ring.into_iter());
}

/// Adds the closed contour through `pts` to `out`.
fn contour(out: &mut BezPath, mut pts: impl Iterator<Item = Point>) {
    if let Some(p) = pts.next() {
        out.move_to(p);
        for p in pts {
            out.line_to(p);
        }
        out.close_path();
    }
}

/// Strokes at least this many tolerances wide (8 device pixels at a tolerance of 0.25 px) have
/// their long curves drawn as lines by [`wide`].
const WIDE: f64 = 32.0;
/// A curve of a wide stroke's outline is drawn as lines when its control points span at least this
/// many tolerances (32 device pixels at 0.25 px) across or down.
const SPAN: f64 = 128.0;
/// The chords [`wide`] draws a curve with lie within about this many tolerances of it, before
/// their ends are moved out.
const CHORD: f64 = 0.8;
/// The most lines [`wide`] draws one outline's curves with. An outline that would take more is
/// drawn as it is.
const MAX_LINES: usize = 1 << 20;
/// Two curves meet smoothly when the sine of the angle between their tangents where they meet is
/// at most this.
const SMOOTH: f64 = 0.01;

/// Whether an outline made in the space `m` maps to device pixels, with a tolerance of at most a
/// quarter of `px` (the size of a device pixel in that space, [`crate::frame::Frame::px`]), stays
/// within that tolerance on the device: whether `m` stretches no length by more than `1 / px`.
/// `false` for a transform that collapses or isn't finite.
pub(crate) fn fine(m: Affine, px: f64) -> bool {
    let [a, b, c, d, _, _] = m.as_coeffs();
    let (sum, det) = (a * a + b * b + c * c + d * d, a * d - b * c);
    // The largest singular value of the linear part.
    let most = ((sum + (sum * sum - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt();
    det != 0.0 && most.is_finite() && px.is_finite() && px > 0.0 && most * px <= 1.0 + 1e-9
}

/// `outline`, the outline of a stroke `width` wide made at tolerance `tol`, with its long curves
/// ([`SPAN`]) drawn as lines that lie within about half of `tol` on either side of the curve, when
/// the stroke is at least [`WIDE`] tolerances wide. Vello draws a curve with chords that all lie
/// on its inner side, up to 0.25 device pixels in, which leaves a wide stroke's rims too light
/// outside and too dark inside. Here each line end is moved out by half the gap between the curve
/// and its chords, and the lines cross the curve. Where two such curves meet smoothly the shared
/// end moves too; elsewhere (a corner, a line, a short curve) the end stays on the curve and the
/// first or last line is half as long. Narrower strokes, outlines with no long curve and outlines
/// that would take more than [`MAX_LINES`] lines are returned as they are.
pub(crate) fn wide(outline: BezPath, width: f64, tol: f64) -> BezPath {
    if !(tol > 0.0 && tol.is_finite() && width >= tol * WIDE) {
        return outline;
    }
    lines(&outline, tol * SPAN, tol * CHORD).map_or(outline, |(lines, _)| lines)
}

/// One subpath: where it starts, its segments, each with the most steps it is drawn with as lines
/// ([`steps`]; 0: drawn as it is), and whether it is closed.
struct Sub {
    start: Point,
    segs: Vec<(PathSeg, usize)>,
    closed: bool,
}

/// `path` with its curves whose control points span at least `span` across or down drawn as lines
/// within about `chord` of them ([`wide`], [`thin_line`]), and the element of the result that ends
/// where each segment of `path` starts ([`subpaths`], every subpath's in one list); `None` when it
/// has no such curve, would take more than [`MAX_LINES`] lines, or does not start each subpath with a
/// move.
fn lines(path: &BezPath, span: f64, chord: f64) -> Option<(BezPath, Vec<usize>)> {
    let subs = subpaths(path.elements(), span, chord)?;
    let mut total = 0usize;
    for (_, steps) in subs.iter().flat_map(|s| &s.segs) {
        if *steps > 0 {
            total = total.saturating_add(steps.saturating_add(2));
        }
    }
    if total == 0 || total > MAX_LINES {
        return None;
    }
    let (mut out, mut starts) = (BezPath::new(), Vec::new());
    for sub in &subs {
        draw_sub(&mut out, &mut starts, sub, chord);
    }
    Some((out, starts))
}

/// The subpaths of `els`, each segment with its steps ([`steps`]). A close adds a line back to the
/// start when the subpath ends elsewhere. `None` when a segment comes before any move or after a
/// close without a move.
fn subpaths(els: &[PathEl], span: f64, chord: f64) -> Option<Vec<Sub>> {
    let mut subs: Vec<Sub> = Vec::new();
    for el in els {
        if let PathEl::MoveTo(p) = *el {
            subs.push(Sub { start: p, segs: Vec::new(), closed: false });
            continue;
        }
        let sub = subs.last_mut()?;
        if sub.closed {
            return None;
        }
        let last = sub.segs.last().map_or(sub.start, |(s, _)| s.end());
        let seg = match *el {
            PathEl::LineTo(p) => PathSeg::Line(Line::new(last, p)),
            PathEl::QuadTo(a, b) => PathSeg::Quad(QuadBez::new(last, a, b)),
            PathEl::CurveTo(a, b, c) => PathSeg::Cubic(CubicBez::new(last, a, b, c)),
            PathEl::ClosePath | PathEl::MoveTo(_) => {
                if last != sub.start {
                    sub.segs.push((PathSeg::Line(Line::new(last, sub.start)), 0));
                }
                sub.closed = true;
                continue;
            }
        };
        sub.segs.push((seg, steps(seg, span, chord)));
    }
    Some(subs)
}

/// The cubic that draws curve `seg`; `None` for a line.
fn cubic(seg: PathSeg) -> Option<CubicBez> {
    match seg {
        PathSeg::Cubic(c) => Some(c),
        PathSeg::Quad(q) => Some(q.raise()),
        PathSeg::Line(_) => None,
    }
}

/// How many equal steps of its parameter keep the chords of curve `seg` within `chord` of it (by
/// the second differences of its control points), when its control points span at least `min`
/// across or down; 0 for a line, a shorter curve, a curve with a point that isn't finite, and a
/// curve that would take more than [`MAX_LINES`] steps.
fn steps(seg: PathSeg, min: f64, chord: f64) -> usize {
    let Some(c) = cubic(seg) else { return 0 };
    let pts = [c.p0, c.p1, c.p2, c.p3];
    if !pts.iter().all(|p| p.is_finite()) {
        return 0;
    }
    let (lo, hi) = pts.iter().fold((Point::new(f64::INFINITY, f64::INFINITY), Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY)), |(lo, hi), p| {
        (Point::new(lo.x.min(p.x), lo.y.min(p.y)), Point::new(hi.x.max(p.x), hi.y.max(p.y)))
    });
    let span = (hi.x - lo.x).max(hi.y - lo.y);
    if !span.is_finite() || span < min {
        return 0;
    }
    let second = |a: Point, b: Point, c: Point| (a.to_vec2() - b.to_vec2() * 2.0 + c.to_vec2()).hypot();
    let bend = second(c.p0, c.p1, c.p2).max(second(c.p1, c.p2, c.p3));
    let n = (0.75 * bend / chord).sqrt().ceil().max(1.0);
    if !n.is_finite() || n > MAX_LINES as f64 {
        return 0;
    }
    n as usize
}

/// The direction curve `c` leaves its start in, or `None` when all its points are at its start.
fn start_tangent(c: &CubicBez) -> Option<Vec2> {
    [c.p1, c.p2, c.p3].into_iter().map(|p| p - c.p0).find(|v| v.hypot2() > 0.0)
}

/// The direction curve `c` reaches its end in, or `None` when all its points are at its end.
fn end_tangent(c: &CubicBez) -> Option<Vec2> {
    [c.p2, c.p1, c.p0].into_iter().map(|p| c.p3 - p).find(|v| v.hypot2() > 0.0)
}

/// How many pieces of a curve [`params`] measures its bending on.
const SAMPLES: usize = 32;

/// A chord whose curve lies more than this many times `chord` from it ([`off_chord`]) is drawn with
/// more steps ([`params`]).
const FIT: f64 = 2.0;

/// The parameters curve `c` has its line ends at, and whether its first and its last step are
/// halves. Each step holds an equal share of the curve's bending (the integral of the square root
/// of its curvature along it), and there are as many as keep each chord within about `chord` of the
/// curve, at most `most` (its equal steps, [`steps`]). When the curve between two line ends lies
/// more than [`FIT`] times `chord` from their chord ([`off_chord`]), as where a curve turns back
/// within a step, the count doubles, up to `most`; when `most` such steps still don't fit, the
/// steps are equal. The steps are also equal when the bending can't be measured (a cusp, or a point
/// that isn't finite) or is 0. The first or last step is halved when that end stays on the curve
/// (`pin_start`, `pin_end`); a curve of one step is then drawn in two halves.
fn params(c: &CubicBez, most: usize, chord: f64, pin_start: bool, pin_end: bool) -> (Vec<f64>, (bool, bool)) {
    let (d1, d2) = (c.deriv(), c.deriv().deriv());
    let bend = |u: f64| {
        let (v, a) = (d1.eval(u).to_vec2(), d2.eval(u).to_vec2());
        (v.cross(a).abs() / v.hypot()).sqrt()
    };
    let mut sums = [0.0; SAMPLES + 1];
    let mut before = bend(0.0);
    for j in 1..=SAMPLES {
        let here = bend(j as f64 / SAMPLES as f64);
        sums[j] = sums[j - 1] + (before + here) / 2.0;
        before = here;
    }
    let total = sums[SAMPLES];
    let most = most.max(1);
    // The parameter at which a share `s` (0 to 1) of the bending lies before it.
    let at = |s: f64| -> f64 {
        let want = s * total;
        let j = sums.partition_point(|&x| x <= want).clamp(1, SAMPLES);
        let (lo, hi) = (sums[j - 1], sums[j]);
        let part = if hi > lo { ((want - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
        (j as f64 - 1.0 + part) / SAMPLES as f64
    };
    // The line ends of `n` steps, each holding a share `step(s)` of the curve.
    let cut = |n: usize, step: &dyn Fn(f64) -> f64| -> (Vec<f64>, (bool, bool)) {
        if n == 1 && (pin_start || pin_end) {
            return (vec![0.0, step(0.5), 1.0], (true, true));
        }
        let h = 1.0 / n as f64;
        let mut t = Vec::with_capacity(n + 3);
        t.push(0.0);
        if pin_start {
            t.push(step(h / 2.0));
        }
        t.extend((1..n).map(|k| step(k as f64 * h)));
        if pin_end {
            t.push(step(1.0 - h / 2.0));
        }
        t.push(1.0);
        (t, (pin_start, pin_end))
    };
    if total.is_finite() && total > 0.0 {
        let mut n = ((total / SAMPLES as f64 / (8.0 * chord).sqrt()).ceil() as usize).clamp(1, most);
        loop {
            let fit = cut(n, &at);
            if fit.0.windows(2).all(|w| off_chord(c, w[0], w[1]) <= FIT * chord) {
                return fit;
            }
            if n >= most {
                break;
            }
            n = n.saturating_mul(2).min(most);
        }
    }
    cut(most, &|s| s)
}

/// How far curve `c` between parameters `a` and `b` lies from the chord between its points there:
/// the farthest it lies to either side of the chord's line, or before the chord's start or past its
/// end along it. For a chord of no length, the farthest the curve's control points between `a` and
/// `b` lie from it.
fn off_chord(c: &CubicBez, a: f64, b: f64) -> f64 {
    let (p, q) = (c.eval(a), c.eval(b));
    let along = q - p;
    let len = along.hypot();
    if !(len > 0.0 && len.is_finite()) {
        let s = c.subsegment(a..b);
        return [s.p1, s.p2, s.p3].iter().map(|x| (*x - p).hypot()).fold(0.0, f64::max);
    }
    let u = along / len;
    // The derivative, t² k2 + t k1 + k0.
    let d = c.deriv();
    let (k2, k1, k0) = (d.p0.to_vec2() - d.p1.to_vec2() * 2.0 + d.p2.to_vec2(), (d.p1 - d.p0) * 2.0, d.p0.to_vec2());
    let mut far: f64 = 0.0;
    // Where the curve moves along the chord's line or across it, its distance across it or its
    // position along it is largest or smallest.
    for (a2, a1, a0) in [(k2.cross(u), k1.cross(u), k0.cross(u)), (k2.dot(u), k1.dot(u), k0.dot(u))] {
        for t in roots(a2, a1, a0) {
            if t > a && t < b {
                let v = c.eval(t) - p;
                let ahead = v.dot(u);
                far = far.max(v.cross(u).abs()).max(-ahead).max(ahead - len);
            }
        }
    }
    far
}

/// The real roots of `a2 t² + a1 t + a0`, with NaN in place of a root that doesn't exist (none when
/// every coefficient is 0).
fn roots(a2: f64, a1: f64, a0: f64) -> [f64; 2] {
    if a2 == 0.0 {
        return [-a0 / a1, f64::NAN];
    }
    let disc = a1 * a1 - 4.0 * a2 * a0;
    if disc < 0.0 {
        return [f64::NAN; 2];
    }
    // The root that adds two numbers of the same sign, and the other from their product.
    let r = -(a1 + a1.signum() * disc.sqrt()) / 2.0;
    if r == 0.0 {
        return [0.0, f64::NAN];
    }
    [r / a2, a0 / r]
}

/// How far the curve `c` lies from the chord between parameters `a` and `b`, at its parameter
/// midway: the part across the chord of the curve's point there minus the chord's middle. A chord
/// of no length keeps the whole difference.
fn bulge(c: &CubicBez, a: f64, b: f64) -> Vec2 {
    let (p, q) = (c.eval(a), c.eval(b));
    let gap = c.eval((a + b) / 2.0) - p.midpoint(q);
    let along = q - p;
    let len2 = along.hypot2();
    if !(len2 > 0.0 && len2.is_finite()) {
        return gap;
    }
    gap - along * (gap.dot(along) / len2)
}

/// A curve of a subpath drawn as lines: the curve, its line ends' parameters, whether its first and
/// its last step are halves ([`params`]), and how far the curve lies from its first and last
/// chords ([`bulge`]).
struct Drawn {
    curve: CubicBez,
    t: Vec<f64>,
    halves: (bool, bool),
    first: Vec2,
    last: Vec2,
}

/// Draws `sub` into `out`, its curves with steps as lines ([`wide`]) with chords within about
/// `chord` of them, and its other segments as they are. Adds the element of `out` that each segment
/// starts at to `starts`. A curve whose points all coincide draws nothing.
fn draw_sub(out: &mut BezPath, starts: &mut Vec<usize>, sub: &Sub, chord: f64) {
    let n = sub.segs.len();
    let curve = |i: usize| sub.segs.get(i).filter(|(_, steps)| *steps > 0).and_then(|(s, _)| cubic(*s));
    // Whether segment `i` starts where the one before it ends, both drawn as lines and meeting
    // smoothly: there the shared end moves off the curve with both.
    let smooth: Vec<bool> = (0..n)
        .map(|i| {
            let before = if i == 0 { sub.closed.then(|| n - 1) } else { Some(i - 1) };
            let (Some(a), Some(b)) = (before.and_then(curve), curve(i)) else { return false };
            match (end_tangent(&a), start_tangent(&b)) {
                (Some(u), Some(v)) => u.dot(v) > 0.0 && u.cross(v).abs() <= SMOOTH * u.hypot() * v.hypot(),
                _ => false,
            }
        })
        .collect();
    // Whether segment `i` ends where the next one starts, as above; the last one's next is the
    // first, which starts smoothly only on a closed subpath.
    let meets = |i: usize| smooth.get((i + 1) % n).copied().unwrap_or(false);
    let drawn: Vec<Option<Drawn>> = (0..n)
        .map(|i| {
            let c = curve(i)?;
            let steps = sub.segs.get(i).map_or(1, |(_, s)| *s);
            let (t, halves) = params(&c, steps, chord, !smooth.get(i).copied().unwrap_or(false), !meets(i));
            let (first, last) = match (t.first().zip(t.get(1)), t.len().checked_sub(2).and_then(|k| t.get(k).zip(t.last()))) {
                (Some((a, b)), Some((c2, d))) => (bulge(&c, *a, *b), bulge(&c, *c2, *d)),
                _ => (Vec2::ZERO, Vec2::ZERO),
            };
            Some(Drawn { curve: c, t, halves, first, last })
        })
        .collect();
    // How far the start of segment `i` moves: half the curve's gap from the chords on either side.
    let moved = |i: usize| -> Vec2 {
        if !smooth.get(i).copied().unwrap_or(false) {
            return Vec2::ZERO;
        }
        let before = if i == 0 { n - 1 } else { i - 1 };
        match (drawn.get(before).and_then(Option::as_ref), drawn.get(i).and_then(Option::as_ref)) {
            (Some(a), Some(b)) => (a.last + b.first) / 4.0,
            _ => Vec2::ZERO,
        }
    };
    out.move_to(sub.start + moved(0));
    for (i, (seg, _)) in sub.segs.iter().enumerate() {
        starts.push(out.elements().len().saturating_sub(1));
        let end = seg.end() + moved((i + 1) % n);
        match (drawn.get(i).and_then(Option::as_ref), seg) {
            // The points on it would differ from its ends by rounding, and turn there.
            (Some(_), seg) if !has_length(seg) => {}
            (Some(d), _) => draw_lines(out, d, end),
            (None, PathSeg::Line(_)) => out.line_to(end),
            (None, PathSeg::Quad(q)) => out.quad_to(q.p1, end),
            (None, PathSeg::Cubic(c)) => out.curve_to(c.p1, c.p2, end),
        }
    }
    if sub.closed {
        out.close_path();
    }
}

/// Draws curve `d` into `out` as lines to its inner line ends, each moved out by half the curve's
/// gap from the chords beside it, and a line to `end`. Beside a halved step, which lies a quarter
/// as far from the curve, the whole step's gap is used: half the other chord's gap, or the two
/// halves' gaps together.
fn draw_lines(out: &mut BezPath, d: &Drawn, end: Point) {
    let t = &d.t;
    let last = t.len().saturating_sub(2);
    for k in 1..t.len().saturating_sub(1) {
        let (Some(&a), Some(&u), Some(&b)) = (t.get(k - 1), t.get(k), t.get(k + 1)) else { continue };
        let (before, after) = (bulge(&d.curve, a, u), bulge(&d.curve, u, b));
        let shift = match (d.halves.0 && k == 1, d.halves.1 && k == last) {
            (true, true) => before + after,
            (true, false) => after / 2.0,
            (false, true) => before / 2.0,
            (false, false) => (before + after) / 4.0,
        };
        out.line_to(d.curve.eval(u) + shift);
    }
    out.line_to(end);
}
