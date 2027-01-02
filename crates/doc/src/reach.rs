//! Where a path's strokes paint, from the path's geometry without building their outlines: the
//! visual bounds and the clicks of a stroke take in its alignment, its width profile, miter spikes
//! up to the miter limit, projecting caps and arrowheads. Butt caps end at the path's end points,
//! and a bevel ends at the corners of the two segments it joins. Only clicks at the corners and the caps
//! of a path, on a stroke with a width profile, are tested against the stroke's outline.

use std::borrow::Cow;
use std::ops::Range;

use craft_geom::bez::{CORNER_COS, has_length, kink, segments, subpaths, tangent, unit};
use craft_geom::hit::fill_contains;
use craft_geom::kurbo::{CubicBez, Line, ParamCurveExtrema, ParamCurveNearest};
use craft_geom::{BezPath, FillRule, ParamCurve, PathData, PathSeg, Point, Rect, Shape, Vec2};
use vectorcraft_color::ContourGradient;

use crate::contour_corners::{painted_box, region_box};
use crate::segment_length::{segment_length, segment_param};
use crate::stroke_geometry::{DashCap, contour_region};
use crate::{Appearance, ArrowAlign, Dash, LineCap, LineJoin, StrokeAlign, StrokeLayer, WidthProfile};

/// Arc-length accuracy for placing a point along a profile (document points).
const ARCLEN_ACCURACY: f64 = 1e-3;

/// Each of the subpaths `parts` ([`subpaths`]) with every place to test it at: `closed` for a closed one
/// and those of `open` for an open one.
fn each_at<T: Copy>(parts: Vec<(Range<usize>, bool)>, closed: T, open: Vec<T>) -> impl Iterator<Item = (Range<usize>, bool, T)> {
    parts.into_iter().flat_map(move |(r, is_closed)| {
        let places = if is_closed { vec![closed] } else { open.clone() };
        places.into_iter().map(move |at| (r.clone(), is_closed, at))
    })
}

/// The most fill edges beside a click to test individually.
const MOST_EDGES_BESIDE: usize = 16;

/// The sides of the polygon around a click that stands for its tolerance ([`SideNear::lines`]). Its corners are
/// the tolerance away, and the middles of its sides 0.98 times that.
const PROBE_SIDES: u32 = 16;

/// The stroke's fill side at a click and the fill edges within its tolerance.
pub(crate) struct SideNear {
    p: Point,
    inside: bool,
    in_fill: bool,
    edges: Vec<(PathSeg, f64)>,
}

impl SideNear {
    fn new(bp: &BezPath, rule: FillRule, (p, tol): (Point, f64), inside: bool) -> Self {
        Self { p, inside, in_fill: fill_contains(bp, rule, p), edges: edges_near(bp, p, tol) }
    }

    fn keeps(&self, bp: &BezPath, rule: FillRule, at: Point) -> bool {
        let in_fill = if at == self.p { self.in_fill } else { fill_contains(bp, rule, at) };
        in_fill == self.inside
    }

    /// Does the stroke's side start next to this point on a fill edge?
    fn starts(&self, bp: &BezPath, rule: FillRule, at: Point) -> bool {
        (0..8_i32).any(|k| {
            let off = Vec2::from_angle(f64::from(k) * std::f64::consts::FRAC_PI_4) * crate::stroke_geometry::PROBE_TOL;
            self.keeps(bp, rule, at + off)
        })
    }

    /// Does the stroke's side reach the click, a polygon corner, or a nearby edge?
    fn near_side(&self, bp: &BezPath, rule: FillRule, tol: f64) -> bool {
        self.in_fill == self.inside
            || (0..PROBE_SIDES).any(|k| self.keeps(bp, rule, probe_corner(self.p, tol, k)))
            || self.edges.iter().any(|(edge, t)| self.starts(bp, rule, edge.eval(*t)))
    }

    /// The polygon sides around the click and the straight fill edges within its tolerance.
    fn lines(&self, tol: f64) -> impl Iterator<Item = Line> + '_ {
        let p = self.p;
        let around = (0..PROBE_SIDES).map(move |k| Line::new(probe_corner(p, tol, k), probe_corner(p, tol, k + 1)));
        around.chain(self.edges.iter().filter_map(move |(edge, t)| line_beside(edge, *t, p, tol)))
    }
}

fn probe_corner(p: Point, tol: f64, k: u32) -> Point {
    p + Vec2::from_angle(std::f64::consts::TAU * f64::from(k) / f64::from(PROBE_SIDES)) * tol
}

/// The edges of the fill of `bp` within `tol` of `p`, each with its parameter nearest to `p`: no more than one
/// past [`MOST_EDGES_BESIDE`].
fn edges_near(bp: &BezPath, p: Point, tol: f64) -> Vec<(PathSeg, f64)> {
    crate::stroke_geometry::fill_edges(bp)
        .filter(|edge| has_length(edge) && Shape::bounding_box(edge).inflate(tol, tol).contains(p))
        .filter_map(|edge| {
            let nearest = nearest_point(&edge, p);
            (nearest.distance_sq.sqrt() <= tol).then_some((edge, nearest.t))
        })
        .take(MOST_EDGES_BESIDE + 1)
        .collect()
}

/// The part of a straight `edge` within `tol` of `p`, which is nearest to it at `t`. There is none for a curve:
/// only the line that closes an open subpath for the fill has no stroke of its own along it, and that is
/// straight.
fn line_beside(edge: &PathSeg, t: f64, p: Point, tol: f64) -> Option<Line> {
    let PathSeg::Line(line) = edge else { return None };
    let (dir, at) = (line.p1 - line.p0, line.eval(t));
    // How far the edge runs on within the distance, by its parameter. `at` can be an end of it.
    let (along, d2) = ((p - at).dot(dir) / dir.hypot2(), dir.cross(p - line.p0).powi(2) / dir.hypot2());
    let half = (tol * tol - d2).max(0.0).sqrt() / dir.hypot();
    let [from, to] = [t + along - half, t + along + half].map(|t| t.clamp(0.0, 1.0));
    (from < to).then(|| line.subsegment(from..to))
}

/// The segments of a subpath that have length (zero-length ones, all of whose points coincide,
/// have no direction).
fn drawn(els: &[craft_geom::PathEl]) -> Vec<PathSeg> {
    segments(els).into_iter().filter(has_length).collect()
}

/// The open subpath ends of `segs`: (point, unit direction out of the path) at its start and end.
fn ends(segs: &[PathSeg]) -> Option<[(Point, Vec2); 2]> {
    let (first, last) = (segs.first()?, segs.last()?);
    Some([(first.start(), -tangent(first, 0.0)), (last.end(), tangent(last, 1.0))])
}

/// `out` grown to take in the corners of the projecting caps, reaching `side` past each end of the
/// open subpath `segs`.
fn square_corners(mut out: Rect, segs: &[PathSeg], side: f64) -> Rect {
    for (at, dir) in ends(segs).into_iter().flatten() {
        let n = Vec2::new(-dir.y, dir.x) * side;
        out = out.union_pt(at + dir * side + n).union_pt(at + dir * side - n);
    }
    out
}

/// The joints between consecutive segments (and, `closed`, where the subpath closes): the point
/// and the unit tangents in and out. The one segment of a closed subpath, a curve that ends where it
/// starts, meets itself there.
fn joints(segs: &[PathSeg], closed: bool) -> impl Iterator<Item = (Point, Vec2, Vec2)> + '_ {
    let n = segs.len();
    let pairs = if closed { n } else { n.saturating_sub(1) };
    (0..pairs).map(move |i| {
        let (a, b) = (&segs[i], &segs[(i + 1) % n]);
        (a.end(), tangent(a, 1.0), tangent(b, 0.0))
    })
}

/// The miter spike at a corner with tangents `t_in`, `t_out` of a stroke reaching `side` from its
/// path: its tip and the corner's outer offset points, or `None` when the path doesn't turn there
/// or the miter limit bevels it.
fn miter(at: Point, t_in: Vec2, t_out: Vec2, side: f64, limit: f64) -> Option<[Point; 3]> {
    // cos(half the turn) is sin(half the angle between the segments): the miter is side / it.
    let half = ((1.0 + t_in.dot(t_out)) / 2.0).max(0.0).sqrt();
    if half * limit < 1.0 {
        return None;
    }
    let ([a, b], out) = bevel(at, t_in, t_out, side)?;
    Some([a, at + out * (side / half), b])
}

/// The miter spike at a joint of a path ([`StrokeLayer::miter_spikes`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MiterSpike {
    pub(crate) at: Point,
    pub(crate) t_in: Vec2,
    pub(crate) t_out: Vec2,
    /// The unit direction out of the turn, or `None` where the path does not turn.
    pub(crate) out: Option<Vec2>,
    /// How far the stroke reaches from the path.
    pub(crate) side: f64,
    pub(crate) limit: f64,
}

/// The bevel at a corner with tangents `t_in`, `t_out` of a stroke reaching `side` from its path:
/// the outer corners of the two segments' strokes and the unit direction out of the turn, or
/// `None` when the path doesn't turn there.
fn bevel(at: Point, t_in: Vec2, t_out: Vec2, side: f64) -> Option<([Point; 2], Vec2)> {
    if t_in.dot(t_out) >= CORNER_COS {
        return None;
    }
    let out = unit(t_in - t_out);
    // The offset of each segment on the outer side of the turn.
    let outer = |t: Vec2| {
        let n = Vec2::new(-t.y, t.x);
        if n.dot(out) >= 0.0 { n } else { -n }
    };
    Some(([at + outer(t_in) * side, at + outer(t_out) * side], out))
}

/// The heads' ends of `bp`: the start of its first subpath and the end of its last (or the
/// stroke's `end_arrow_subpath`), when open (as the stroke geometry places them), each with `true`
/// for the end head.
fn head_ends(st: &StrokeLayer, bp: &BezPath) -> Vec<(Point, Vec2, bool)> {
    if st.start_arrow.is_none() && st.end_arrow.is_none() {
        return vec![];
    }
    let subs = subpaths(bp);
    let open_ends = |sub: Option<&(std::ops::Range<usize>, bool)>| sub.filter(|s| !s.1).and_then(|s| ends(&drawn(&bp.elements()[s.0.clone()])));
    let mut out = vec![];
    if st.start_arrow.is_some()
        && let Some([(at, dir), _]) = open_ends(subs.first())
    {
        out.push((at, dir, false));
    }
    if st.end_arrow.is_some()
        && let Some([_, (at, dir)]) = open_ends(subs.get(st.end_arrow_index(subs.len())))
    {
        out.push((at, dir, true));
    }
    out
}

/// Is `p` in one of the arrowhead outlines `heads` ([`StrokeLayer::head_outlines`]), or within `tol` of one?
fn heads_paint_near(heads: &[BezPath], p: Point, tol: f64) -> bool {
    heads.iter().any(|head| crate::stroke_geometry::paints_near(head, p, tol))
}

/// Does `line` meet one of the arrowhead outlines `heads` ([`StrokeLayer::head_outlines`])?
fn heads_meet(heads: &[BezPath], line: Line) -> bool {
    heads.iter().any(|head| crate::stroke_geometry::segment_meets_outline(head, line))
}

fn sample_profile(st: &StrokeLayer, profile: &WidthProfile, closed: bool, u: f64) -> (f64, f64) {
    if closed && st.profile_start_norm() != 0.0 { st.profile_width_at(profile, u, true) } else { profile.at(u) }
}

/// (left, right) width factors where `p`'s nearest point on the subpath `segs` sits (segment `i`
/// at `t`; `lens` are the segments' lengths and `total` is their sum): the profile at that fraction of
/// the subpath's length. Unless the stroke's corners are tested against its outline (`outlined`), it is
/// wider where an end of the segment is a corner. The stroke draws the sides there straight to the
/// corner's join and inner meeting point, which can lie outside the exact width all along the segment.
fn profile_at(
    st: &StrokeLayer,
    profile: &WidthProfile,
    segs: &[PathSeg],
    (lens, total): (&[f64], f64),
    closed: bool,
    outlined: bool,
    (i, t): (usize, f64),
) -> (f64, f64) {
    let n = segs.len();
    let before = lens[..i].iter().sum::<f64>();
    let mut w = sample_profile(st, profile, closed, (before + segment_length(&segs[i].subsegment(0.0..t), ARCLEN_ACCURACY)) / total);
    let corner = |a: usize, b: usize| (closed || a < b) && kink(&segs[a], &segs[b]);
    let starts = n > 1 && !outlined && corner((i + n - 1) % n, i);
    let ends = n > 1 && !outlined && corner(i, (i + 1) % n);
    // A closed subpath's last segment ends where it starts.
    let end = if i + 1 == n { 0.0 } else { before + lens[i] };
    for (is, at) in [(starts, before), (ends, end)] {
        if is {
            let (l, r) = sample_profile(st, profile, closed, at / total);
            w = (w.0.max(l), w.1.max(r));
        }
    }
    w
}

/// Does the curvature of `seg` stay below one over `side` all along it? A curve's first derivative
/// is a mix of its three control differences, and its second a mix of their two differences, which
/// bound the curvature from above. Then the edges of a stroke reaching `side` from it do not fold
/// back, and those edges reach farthest at the ends of `seg` or where its tangent is square to an
/// axis.
fn gentle(seg: &PathSeg, side: f64) -> bool {
    let c = seg.to_cubic();
    let d = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2].map(|v| v * 3.0);
    let along = unit(d[0] + d[1] + d[2]);
    let slowest = d.iter().map(|v| v.dot(along)).fold(f64::INFINITY, f64::min);
    let bend = 2.0 * (d[1] - d[0]).hypot().max((d[2] - d[1]).hypot());
    slowest > 0.0 && side * bend < slowest * slowest
}

/// The box a stroke reaching `side` from `seg` paints across it, from the directions its tangent
/// can take: the tangent is a mix of the nonzero control differences, so when their directions all
/// lie within a quarter turn of the directions' sum, every point across the stroke is in `seg`'s
/// box moved `side` along a normal of one of those directions. `None` when they do not. A handle on
/// its end point adds no direction, so a straight curve with one measures as a line.
fn turning_box(seg: &PathSeg, side: f64) -> Option<Rect> {
    let c = seg.to_cubic();
    let d = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2];
    let moving = || d.iter().map(|v| (*v, v.hypot())).filter(|(_, h)| *h > 0.0).map(|(v, h)| v / h);
    let along = unit(moving().fold(Vec2::ZERO, |s, v| s + v));
    if moving().any(|v| v.dot(along) <= 0.0) {
        return None;
    }
    let angle = |v: &Vec2| along.cross(*v).atan2(along.dot(*v));
    let lo = moving().min_by(|a, b| angle(a).total_cmp(&angle(b)))?;
    let hi = moving().max_by(|a, b| angle(a).total_cmp(&angle(b)))?;
    let n = |t: Vec2| (Vec2::new(t.y, -t.x) * side).to_point();
    let one_side = round_join_box(Point::ZERO, lo, hi, side).unwrap_or_else(|| Rect::from_points(n(lo), n(hi)));
    let reach = one_side.union(Rect::new(-one_side.x1, -one_side.y1, -one_side.x0, -one_side.y0));
    let b = ParamCurveExtrema::bounding_box(seg);
    Some(Rect::new(b.x0 + reach.x0, b.y0 + reach.y0, b.x1 + reach.x1, b.y1 + reach.y1))
}

/// The box a stroke reaching `side` from `seg` paints when it stops square at both ends of `seg`:
/// the corners at the ends and the points across the stroke where the tangent is square to an axis.
/// A curve that bends tighter than `side` is halved up to `depth` times, and a piece still bending
/// that much is measured by [`turning_box`], or grown by `side` on every side when its tangent
/// turns too far.
fn swept_box(seg: &PathSeg, side: f64, depth: u32) -> Rect {
    if !matches!(seg, PathSeg::Line(_)) && !gentle(seg, side) {
        if depth == 0 {
            return turning_box(seg, side).unwrap_or_else(|| ParamCurveExtrema::bounding_box(seg).inflate(side, side));
        }
        return swept_box(&seg.subsegment(0.0..0.5), side, depth - 1).union(swept_box(&seg.subsegment(0.5..1.0), side, depth - 1));
    }
    let across = |t: f64| {
        let (p, tn) = (seg.eval(t), tangent(seg, t));
        let n = Vec2::new(-tn.y, tn.x) * side;
        [p + n, p - n]
    };
    let [a, b] = across(0.0);
    seg.extrema().into_iter().chain([1.0]).flat_map(across).fold(Rect::from_points(a, b), |r, p| r.union_pt(p))
}

/// The box of the arc a round join paints `side` from `at`, where the path turns from tangent
/// `t_in` to `t_out`: the arc runs on the outer side of the turn, and its box comes from its ends
/// and the points on it square to an axis. A joint where the path turns back on itself is given
/// the whole disc's box, and one where it does not turn paints no arc (`None`).
fn round_join_box(at: Point, t_in: Vec2, t_out: Vec2, side: f64) -> Option<Rect> {
    let (t_in, t_out) = (unit(t_in), unit(t_out));
    let turn = t_in.cross(t_out);
    if turn.abs() < 1e-12 {
        return (t_in.dot(t_out) < 0.0).then(|| Rect::from_center_size(at, (2.0 * side, 2.0 * side)));
    }
    let s = turn.signum();
    let outer = |t: Vec2| Vec2::new(t.y, -t.x) * s;
    let (a, b) = (outer(t_in), outer(t_out));
    let axes = [Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, -1.0)];
    let arc = Rect::from_points(at + a * side, at + b * side);
    Some(axes.into_iter().filter(|d| a.cross(*d) * s >= 0.0 && d.cross(b) * s >= 0.0).fold(arc, |r, d| r.union_pt(at + d * side)))
}

/// Is `p` inside the convex polygon `pts` (either winding), or within `tol` of it?
fn in_convex(pts: &[Point], p: Point, tol: f64) -> bool {
    let n = pts.len();
    // Signed distances from each edge's line.
    let (lo, hi) = (0..n).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), i| {
        let e = pts[(i + 1) % n] - pts[i];
        let d = e.cross(p - pts[i]) / e.hypot().max(1e-12);
        (lo.min(d), hi.max(d))
    });
    lo >= -tol || hi <= tol
}

impl StrokeLayer {
    /// Does bounding this stroke need its path's shape: miter spikes, bevels, projecting caps,
    /// arrowheads, an alignment that depends on whether the path is closed, or butt caps, which
    /// stop at the ends of an open path? Else it reaches evenly round it.
    fn needs_shape(&self) -> bool {
        self.turns_with_path(false) || self.align != StrokeAlign::Center
    }

    /// Does how far this stroke reaches past a subpath, `closed` or open, depend on the direction of its
    /// segments: at bevels and miters, and at the butt caps, projecting caps and arrowheads of an open one?
    pub(crate) fn turns_with_path(&self, closed: bool) -> bool {
        self.join != LineJoin::Round || (!closed && (self.cap != LineCap::Round || self.start_arrow.is_some() || self.end_arrow.is_some()))
    }

    /// Does this stroke stop at the corners of its segments along a subpath that is `closed` or
    /// open, where its caps are butt caps on an open subpath or its joins are bevels or miters?
    /// Dashes with round or projecting caps can end at a corner, so with them only butt caps stop.
    fn stops_at_corners(&self, closed: bool) -> bool {
        let capped_dashes = self.cap != LineCap::Butt && self.dash.as_ref().is_some_and(Dash::is_dashed);
        (self.cap == LineCap::Butt && !closed) || (self.join != LineJoin::Round && !capped_dashes)
    }

    /// Does this stroke reach past a subpath that is `closed` or open by a margin that follows the
    /// direction of its segments at their corners: where it stops at them
    /// ([`Self::stops_at_corners`]) or paints miter spikes, which dashes with round or projecting
    /// caps also paint?
    fn reaches_by_corners(&self, closed: bool) -> bool {
        self.stops_at_corners(closed) || self.join == LineJoin::Miter
    }

    /// The box this stroke's body paints along `segs`, the segments with length of a subpath, short
    /// of its caps, joined with `within`: each segment's [`swept_box`] and, with round joins on an
    /// open subpath, the arc each joint between segments paints ([`round_join_box`]), a shallow one
    /// included. A bevel stays inside the boxes of the segments it joins. `None` when `segs` is
    /// empty. Butt dashes stop inside the same box. The caps other than butt ones, the heads and
    /// miter tips are measured apart. A segment in the middle is measured only when its own box
    /// grown by `side`, which holds everything it paints, is not inside the box so far, which
    /// starts as `within` and the first and last segments' boxes.
    fn body_along(&self, segs: &[PathSeg], side: f64, within: Rect) -> Option<Rect> {
        let (first, last) = (segs.first()?, segs.last()?);
        let ends = swept_box(first, side, 3).union(swept_box(last, side, 3)).union(within);
        let body = segs.iter().skip(1).take(segs.len().saturating_sub(2)).fold(ends, |b, s| {
            if b.contains_rect(ParamCurveExtrema::bounding_box(s).inflate(side, side)) { b } else { b.union(swept_box(s, side, 3)) }
        });
        if self.join != LineJoin::Round {
            return Some(body);
        }
        Some(joints(segs, false).fold(body, |b, (at, t_in, t_out)| round_join_box(at, t_in, t_out, side).map_or(b, |j| b.union(j))))
    }

    /// The box this stroke paints along `bp` (geometric bounds `bounds`): an open subpath with butt
    /// caps, and every subpath when the joins are bevels or miters, by [`Self::body_along`] with its
    /// caps, every other subpath by the box of its segments grown by its reach, with `tips` and,
    /// when `measure_tips`, the miter spikes the limit keeps, the corners of projecting caps and the
    /// outlines of the arrowheads.
    fn reach_along(&self, bp: &BezPath, bounds: Rect, tips: Option<Rect>, measure_tips: bool) -> Rect {
        let els = bp.elements();
        let subs = subpaths(bp);
        let mut out = tips.map_or(bounds, |t| bounds.union(t));
        let mut side_max: f64 = 0.0;
        // Dashes put a cap on every dash: projecting ones reach a corner's diagonal anywhere.
        let capped_dashes = self.cap == LineCap::Square && self.dash.as_ref().is_some_and(Dash::is_dashed);
        // A butt cap stops at an open subpath's end, and a bevel, or a miter the limit bevels, at
        // the two segments' corners, so such a subpath is measured along its segments. Every
        // subpath reaches evenly unless one is measured that way; only then is each subpath's own
        // box needed.
        let even_only = !subs.iter().any(|s| self.stops_at_corners(s.1));
        let mut even = even_only.then_some(bounds);
        // Tip-aligned arrowheads shorten the line, and its caps sit on the shortened ends.
        let pieces = crate::arrow::stroke_pieces(bp, self);
        let shortened = matches!(pieces.line, std::borrow::Cow::Owned(_));
        for (r, closed) in subs {
            let side = self.side_reach(self.aligned_as_closed(bp, closed));
            let butt = self.cap == LineCap::Butt && !closed;
            let along = self.stops_at_corners(closed);
            if !along {
                side_max = side_max.max(if capped_dashes { side * std::f64::consts::SQRT_2 } else { side });
            }
            if side <= 0.0 {
                continue;
            }
            let square = self.cap == LineCap::Square && !closed;
            let miters = measure_tips && self.join == LineJoin::Miter;
            if !(along || square || miters || !even_only) {
                continue;
            }
            let segs = drawn(&els[r.clone()]);
            if miters {
                for (at, t_in, t_out) in joints(&segs, closed) {
                    if let Some([_, tip, _]) = miter(at, t_in, t_out, side, self.miter_limit) {
                        out = out.union_pt(tip);
                    }
                }
            }
            if along {
                // The path's bounds are in the box already, so only the segments that can reach
                // past them are measured.
                match self.body_along(&segs, side, out) {
                    Some(body) => out = out.union(body),
                    // A subpath with no length paints at most its caps' dot. A closed subpath with
                    // no segment, a lone anchor, has its dot at that anchor under a round or
                    // projecting cap.
                    None if !butt => {
                        let lone = (self.cap != LineCap::Butt).then(|| els[r.start].end_point()).flatten().map(|p| Rect::from_points(p, p));
                        let dot = segments(&els[r]).iter().map(ParamCurveExtrema::bounding_box).reduce(|a, b| a.union(b)).or(lone);
                        out = dot.map_or(out, |d| out.union(d.inflate(side, side)));
                    }
                    None => {}
                }
                if self.cap == LineCap::Round && !closed {
                    for (at, _) in ends(&segs).into_iter().flatten() {
                        out = out.union(Rect::from_center_size(at, (2.0 * side, 2.0 * side)));
                    }
                }
            } else if !even_only {
                even = craft_geom::union_opt(even, segs.iter().map(ParamCurveExtrema::bounding_box).reduce(|a, b| a.union(b)));
            }
            if square && !shortened {
                out = square_corners(out, &segs, side);
            }
        }
        if shortened && self.cap == LineCap::Square {
            let line = pieces.line.elements();
            // The renderer aligns the stroke along every subpath by whether the path ends closed.
            let side = self.side_reach(crate::stroke_geometry::is_closed(bp));
            for (r, closed) in subpaths(&pieces.line) {
                if side <= 0.0 {
                    continue;
                }
                if closed {
                    // A closed subpath with no length, a lone anchor included, paints the dot at the
                    // whole path's reach when the stroke draws dots.
                    if !self.draws_dots() || craft_geom::kurbo::segments(line[r.clone()].iter().copied()).any(|s| has_length(&s)) {
                        continue;
                    }
                    let lone = line[r.start].end_point().map(|p| Rect::from_points(p, p));
                    let dot = segments(&line[r]).iter().map(ParamCurveExtrema::bounding_box).reduce(|a, b| a.union(b)).or(lone);
                    out = dot.map_or(out, |d| out.union(d.inflate(side, side)));
                    continue;
                }
                let segs = drawn(&line[r.clone()]);
                if segs.is_empty() {
                    // A trim that leaves no length still paints the caps' dot.
                    let dot = segments(&line[r]).iter().map(ParamCurveExtrema::bounding_box).reduce(|a, b| a.union(b));
                    out = dot.map_or(out, |d| out.union(d.inflate(side, side)));
                } else {
                    out = square_corners(out, &segs, side);
                }
            }
        }
        // Heads cut to the inside of the fill stay in the path's bounds, which the box takes in already.
        if self.open_side(bp) != Some(true) {
            for head in pieces.heads {
                if !head.outline.elements().is_empty() {
                    out = out.union(head.outline.bounding_box());
                }
            }
        }
        even.map_or(out, |e| out.union(e.inflate(side_max, side_max)))
    }

    /// The box this stroke paints along `bp`, whose geometric bounds are `bounds`: the bounds grown
    /// by the body's reach, with the tips of the miter spikes the limit keeps, the corners of
    /// projecting caps and the outlines of the arrowheads. The heads of an inside stroke without a
    /// brush add nothing when the path ends closed, since they are cut to its fill. An open subpath
    /// with butt caps does not reach past its ends, and a bevel does not reach round its corner
    /// ([`Self::body_along`]).
    pub fn bounds_on(&self, bp: &BezPath, bounds: Rect) -> Rect {
        self.reach_along(bp, bounds, None, true)
    }

    /// The tip of the miter spike outside the turn where segment `b` follows segment `a` in a subpath of
    /// its path, both with length ([`has_length`]), as far out as [`Self::side_reach`] goes. `closed` tells
    /// whether the whole path ends closed, which decides how an aligned stroke is drawn along every
    /// subpath. `None` when the join is not a miter, the path does not turn there or the miter limit bevels
    /// it, and for an inside stroke of a path that ends closed, though the fill of another subpath can hold
    /// a spike of it. For a stroke with a brush, `closed` is that of the subpath itself, as in
    /// [`Self::bounds_on`]. The only segment with length of a closed subpath follows itself.
    pub fn miter_tip(&self, closed: bool, a: &PathSeg, b: &PathSeg) -> Option<Point> {
        let side = self.side_reach(closed);
        if self.join != LineJoin::Miter || side <= 0.0 {
            return None;
        }
        miter(a.end(), tangent(a, 1.0), tangent(b, 0.0), side, self.miter_limit).map(|[_, tip, _]| tip)
    }

    /// The miter spike at each joint of `bp`, those the limit bevels included.
    pub(crate) fn miter_spikes(&self, bp: &BezPath) -> Vec<MiterSpike> {
        let mut spikes = Vec::new();
        if self.join != LineJoin::Miter {
            return spikes;
        }
        for (r, closed) in subpaths(bp) {
            let side = self.side_reach(closed);
            if side <= 0.0 {
                continue;
            }
            let segs = drawn(&bp.elements()[r]);
            spikes.extend(joints(&segs, closed).map(|(at, t_in, t_out)| MiterSpike {
                at,
                t_in,
                t_out,
                out: bevel(at, t_in, t_out, side).map(|(_, out)| out),
                side,
                limit: self.miter_limit,
            }));
        }
        spikes
    }

    /// [`Self::bounds_on`] with the miter spikes' tips taken from `tips`, the box of the tips of
    /// every joint of `bp` ([`Self::miter_tip`]) or `None` when there are none, instead of measured
    /// along `bp`. It measures the projecting caps and arrowheads as [`Self::bounds_on`] does.
    pub fn bounds_with_tips(&self, bp: &BezPath, bounds: Rect, tips: Option<Rect>) -> Rect {
        self.reach_along(bp, bounds, tips, false)
    }

    /// Does this stroke along `bp` (filled with `rule`) paint within `tol` of `p`? Inside and
    /// outside strokes of closed paths count on their own side only (and within `tol` of the
    /// path), including the arrowheads on open subpaths of a path that ends closed; a width profile
    /// counts at the width of every segment that can reach `p`, as the wider side of a farther one
    /// can paint past the nearest, and at every point of a bending curve that `p` is straight
    /// across from ([`gap_across`]).
    pub fn hits(&self, bp: &BezPath, rule: FillRule, p: Point, tol: f64) -> bool {
        let reach = self.reach() + tol;
        if self.width.is_nan() || self.width <= 0.0 {
            return false;
        }
        // The box of the segments leaves out a closed subpath of one anchor, which has none: away
        // from the segments only the dot a cap draws for such a subpath can paint.
        let in_box = bp.bounding_box().inflate(reach, reach).contains(p);
        if !in_box && !self.draws_dots() {
            return false;
        }
        let near_head = in_box && self.in_head_space(bp, p, tol);
        let (els, parts) = (bp.elements(), subpaths(bp));
        let pieces = std::cell::Cell::new(MOST_PIECES);
        // Open subpaths kept on one side of the path are tested at `p` on that side only, and so are the
        // arrowheads on their ends. The edges of the fill near `p` can cut off what they would paint within
        // `tol` of it, so there they are tested without a tolerance, and then beside those edges.
        let side = self.open_side(bp).filter(|_| parts.iter().any(|(_, closed)| !closed));
        if near_head && side.is_none() {
            return true;
        }
        let beside = side.map(|inside| SideNear::new(bp, rule, (p, tol), inside));
        if near_head && self.heads_hit_on_side(bp, rule, (p, tol), &self.head_outlines(bp), beside.as_ref()) {
            return true;
        }
        if let Some((line, headless)) = self.on_shortened_line(bp) {
            return headless.hits(&line, rule, p, tol);
        }
        if self.caps_each_dash() {
            return self.butt_dashes().hits(bp, rule, p, tol) || self.dash_cap_hit(bp, rule, p, tol);
        }
        let open = match &beside {
            None => vec![(p, tol)],
            Some(side) if side.in_fill == side.inside => vec![(p, if side.edges.is_empty() { tol } else { 0.0 })],
            Some(_) => Vec::new(),
        };
        let mut places = each_at(parts, (p, tol), open);
        let painted = if in_box {
            self.hits_at(bp, rule, places, &pieces)
        } else {
            places.any(|(r, closed, (p, tol))| self.dot_contains(bp, rule, (&els[r], closed), p, tol))
        };
        painted || beside.is_some_and(|side| self.hits_beside_edges(bp, rule, (p, tol), &side, &pieces))
    }

    /// Is `p` within `tol` of the space of an arrowhead on an end of `bp` ([`Self::head_contains`])?
    fn in_head_space(&self, bp: &BezPath, p: Point, tol: f64) -> bool {
        head_ends(self, bp).into_iter().any(|(at, out, end)| self.head_contains(at, out, end, p, tol))
    }

    /// The outlines of the arrowheads this stroke draws along `bp`, before an inside or outside stroke is
    /// cut to its side of the fill. A custom head can have open contours, which are closed here as its fill
    /// closes them.
    fn head_outlines(&self, bp: &BezPath) -> Vec<BezPath> {
        let heads = crate::arrow::stroke_pieces(bp, self).heads;
        heads
            .iter()
            .filter(|head| !head.outline.elements().is_empty())
            .map(|head| crate::hit::close_open_subpaths(&head.outline).into_owned())
            .collect()
    }

    /// Do the heads paint within `tol` of `p` after clipping to the stroke's fill side?
    /// Pass `side` when the nearby fill edges and the click's side are already known.
    pub(crate) fn heads_hit_on_side(&self, bp: &BezPath, rule: FillRule, (p, tol): (Point, f64), heads: &[BezPath], side: Option<&SideNear>) -> bool {
        if heads.is_empty() {
            return false;
        }
        let local;
        let side = match side {
            Some(side) => side,
            None => {
                let Some(inside) = self.open_side(bp) else { return heads_paint_near(heads, p, tol) };
                local = SideNear::new(bp, rule, (p, tol), inside);
                &local
            }
        };
        if side.edges.is_empty() {
            return side.in_fill == side.inside && heads_paint_near(heads, p, tol);
        }
        if side.in_fill == side.inside && heads_paint_near(heads, p, 0.0) {
            return true;
        }
        let rounding = tol.min(crate::stroke_geometry::PROBE_TOL);
        if side.edges.len() > MOST_EDGES_BESIDE && tol > rounding {
            return heads_paint_near(heads, p, tol) && side.near_side(bp, rule, tol);
        }
        // Each segment gets its own nearest point so a nearer part that was clipped cannot hide another.
        let nearest = heads.iter().flat_map(|head| head.segments()).map(|seg| seg.eval(nearest_point(&seg, p).t));
        if nearest.filter(|at| at.distance(p) <= tol).any(|at| side.keeps(bp, rule, at)) {
            return true;
        }
        if side.edges.iter().map(|(edge, t)| edge.eval(*t)).any(|at| heads_paint_near(heads, at, rounding) && side.starts(bp, rule, at)) {
            return true;
        }
        tol > rounding
            && side.lines(tol).any(|line| {
                heads_meet(heads, line)
                    && crate::stroke_geometry::probe_on_side(line, bp, rule, side.inside).0.into_iter().any(|part| heads_meet(heads, part))
            })
    }

    /// Does this stroke along `bp` (filled with `rule`) paint any of the subpaths in `places` within the
    /// tolerance of the point given with it ([`each_at`])? `pieces` are the pieces of curves left to look at
    /// ([`MOST_PIECES`]).
    fn hits_at(
        &self,
        bp: &BezPath,
        rule: FillRule,
        places: impl Iterator<Item = (Range<usize>, bool, (Point, f64))>,
        pieces: &std::cell::Cell<usize>,
    ) -> bool {
        let els = bp.elements();
        // Every dash gets the caps, as wide as the stroke where the dash ends: round ones reach as
        // far as the widest point, projecting ones a corner's diagonal.
        let dash_caps = match self.cap {
            LineCap::Butt => None,
            _ if !self.dash.as_ref().is_some_and(Dash::is_dashed) => None,
            LineCap::Round => Some(1.0),
            LineCap::Square => Some(std::f64::consts::SQRT_2),
        };
        for (r, closed, (p, tol)) in places {
            // Aligned strokes paint on one side of the path only. For the open subpaths the caller sees to that.
            let on_side = |region: Option<bool>, d: f64| region.is_none_or(|inside| d <= tol || fill_contains(bp, rule, p) == inside);
            let segs = drawn(&els[r.clone()]);
            if segs.is_empty() {
                if self.dot_contains(bp, rule, (&els[r], closed), p, tol) {
                    return true;
                }
                continue;
            }
            let (half, region) = self.body_on(bp, closed);
            let segs = self.shown_in_outline(segs, half);
            let full = half * self.profile_max() * dash_caps.unwrap_or(1.0);
            let outlined = self.outlined_loop(&segs, closed);
            // The lengths are only needed when a profiled candidate reaches `p`; compute them
            // once for the whole subpath rather than once per candidate.
            let mut lengths: Option<(Vec<f64>, f64)> = None;
            let reaches = |seg: &PathSeg, r: f64| {
                Shape::bounding_box(seg).inflate(r + tol, r + tol).contains(p) && nearest_on(seg, p).distance_sq.sqrt() <= r + tol
            };
            let measure = || lengths.insert(SubpathArcLen::new(&segs).lengths()).clone();
            let corners = self.corners_near(&segs, closed, (half, full), measure, reaches, |at| at.distance(p) - tol);
            let cornered = corners.is_some();
            // Past a butt cap or a bevel the stroke stops at the segments' corners. With a width profile
            // `stops_before` tells about the butt cap, and the outline of the corners about the bevel.
            let squared = self.profile.is_none() && self.stops_at_corners(closed);
            // Every segment near enough to reach `p`: with a width profile the wider side of a
            // farther segment can paint past the nearest one, so the nearest alone is not enough.
            let near = segs.iter().enumerate().filter_map(|(i, s)| {
                let nr = nearest_on(s, p);
                (nr.distance_sq.sqrt() <= full + tol).then_some((i, nr))
            });
            // The curves among them that bend so far that `p` can be beside more than one part of them.
            let bends = self.measures_across(closed) && outlined.is_none();
            let mut bent: Vec<usize> = Vec::new();
            for (i, nr) in near {
                if bends && !stops_square(&segs[i], full + tol) {
                    bent.push(i);
                }
                let d = nr.distance_sq.sqrt();
                // Asked before the width and the side, which take in the whole path.
                if dash_caps.is_none() && self.stops_before(&segs, closed, full, (i, nr.t), p, (d, tol)) {
                    continue;
                }
                let factor = if dash_caps.is_some() {
                    full / half.max(1e-12)
                } else {
                    self.profile.as_ref().map_or(1.0, |pr| {
                        let (lens, total) = lengths.get_or_insert_with(|| {
                            let lens: Vec<f64> = segs.iter().map(|s| segment_length(s, ARCLEN_ACCURACY)).collect();
                            let total = lens.iter().sum::<f64>().max(1e-12);
                            (lens, total)
                        });
                        let widths = profile_at(self, pr, &segs, (lens, *total), closed, cornered, (i, nr.t));
                        self.side_factor(&segs, (closed, cornered), (full, tol), (i, nr.t), p, widths)
                    })
                };
                if d <= half * factor.max(0.0) + tol
                    && on_side(region, d)
                    && (!squared || self.paints_at_end(&segs, closed, (i, nr.t), p, half, tol))
                    && (!cornered || d <= tol || !past_corner(&segs, (closed, self.is_dashed()), (i, nr.t), p, d))
                {
                    return true;
                }
            }
            if full <= 0.0 {
                continue;
            }
            if let Some(profile) = self.profile.as_ref().filter(|_| !bent.is_empty()) {
                let (lens, total) = lengths.get_or_insert_with(|| SubpathArcLen::new(&segs).lengths());
                let widths = |at: (usize, f64)| profile_at(self, profile, &segs, (&lens[..], *total), closed, true, at);
                let kind = (closed, cornered, self.is_dashed());
                if bent.iter().any(|&i| gap_across(&segs, kind, (half, full, tol), (i, p), &widths, pieces) <= tol) && on_side(region, f64::INFINITY)
                {
                    return true;
                }
            }
            if let Some(seg) = outlined {
                if LoopCorner::new(self, seg, full).holds(p, tol)
                    && on_side(region, f64::INFINITY)
                    && crate::stroke_geometry::corner_outline_hit(self, (&crate::stroke_geometry::Corner::Loop(*seg), half), p, tol)
                {
                    return true;
                }
                continue;
            }
            if let Some(corners) = corners {
                if corners.iter().any(|near| near.holds(p, tol) && crate::stroke_geometry::corner_outline_hit(self, (&near.corner, half), p, tol))
                    && on_side(region, f64::INFINITY)
                {
                    return true;
                }
            } else if self.join == LineJoin::Miter
                && joints(&segs, closed).any(|(at, t_in, t_out)| {
                    miter(at, t_in, t_out, full, self.miter_limit).is_some_and(|[a, tip, b]| in_convex(&[at, a, tip, b], p, tol))
                })
                && on_side(region, f64::INFINITY)
            {
                return true;
            }
            if !closed && self.caps_hit(bp, &segs, |at| at.distance(p) - tol, |cap| crate::stroke_geometry::paints_near(cap, p, tol)) {
                return true;
            }
            if self.cap == LineCap::Square
                && !closed
                && !self.caps_by_width()
                && ends(&segs).into_iter().flatten().any(|(at, dir)| {
                    let n = Vec2::new(-dir.y, dir.x) * full;
                    in_convex(&[at + n, at + n + dir * full, at - n + dir * full, at - n], p, tol)
                })
            {
                return true;
            }
        }
        false
    }

    /// Do the open subpaths paint within `tol` of `p` on the stroke's side of nearby fill edges?
    /// Test toward each subpath, along the edges, and around the tolerance polygon. With more than
    /// [`MOST_EDGES_BESIDE`] edges, test the distance to the uncut stroke and whether its side is near.
    fn hits_beside_edges(&self, bp: &BezPath, rule: FillRule, (p, tol): (Point, f64), side: &SideNear, pieces: &std::cell::Cell<usize>) -> bool {
        if side.edges.is_empty() {
            return false;
        }
        // The open subpaths are as wide as the stroke of a closed path ([`Self::body_on`]), and [`Self::reach`]
        // of an inside one is less: a projecting cap and a miter go as far past it as past any other stroke.
        let miter = if self.join == LineJoin::Miter { self.miter_limit } else { 1.0 };
        let far = self.body(true).0 * self.profile_max() * miter.max(std::f64::consts::SQRT_2);
        let (els, reach) = (bp.elements(), self.reach().max(far) + tol);
        let near = |r: &Range<usize>| {
            let bounds = segments(&els[r.clone()]).iter().map(ParamCurveExtrema::bounding_box).reduce(|a, b| a.union(b));
            bounds.is_none_or(|b| b.inflate(reach, reach).contains(p))
        };
        let open: Vec<_> = subpaths(bp).into_iter().filter(|(r, closed)| !closed && near(r)).map(|(r, _)| r).collect();
        let painted = |r: &Range<usize>, at: Point, tol: f64| self.hits_at(bp, rule, std::iter::once((r.clone(), false, (at, tol))), pieces);
        // The stroke is asked before the side everywhere, which takes in the whole path.
        let rounding = tol.min(crate::stroke_geometry::PROBE_TOL);
        if side.edges.len() > MOST_EDGES_BESIDE && tol > rounding {
            return open.iter().any(|r| painted(r, p, tol)) && side.near_side(bp, rule, tol);
        }
        let towards = |r: &Range<usize>| {
            let nearest = nearest_on_path(segments(&els[r.clone()]), p).or_else(|| els[r.start].end_point())?;
            let d = nearest.distance(p);
            Some(if d <= tol { nearest } else { p + (nearest - p) * (tol / d) })
        };
        if open.iter().any(|r| towards(r).is_some_and(|at| painted(r, at, rounding) && side.keeps(bp, rule, at))) {
            return true;
        }
        let on_edge = |at: Point| open.iter().any(|r| painted(r, at, rounding)) && side.starts(bp, rule, at);
        if side.edges.iter().any(|(edge, t)| on_edge(edge.eval(*t))) {
            return true;
        }
        if tol <= rounding {
            return false;
        }
        let lines: Vec<Line> = side.lines(tol).collect();
        let whole = lines.iter().flat_map(|line| open.iter().map(move |r| (r.clone(), false, *line)));
        if !self.probes_hit(bp, rule, whole, None) {
            return false;
        }
        let parts = lines.iter().flat_map(|line| crate::stroke_geometry::probe_on_side(*line, bp, rule, side.inside).0);
        self.probes_hit(bp, rule, parts.flat_map(|part| open.iter().map(move |r| (r.clone(), false, part))), None)
    }

    /// The side of the whole path `bp` that this stroke paints its open subpaths on, `None` for both. The
    /// renderer aligns every subpath by whether `bp` ends closed: beside a closed subpath at the end of
    /// `bp`, an open one is clipped to the inside or outside of the fill as well. A brush's art is not.
    fn open_side(&self, bp: &BezPath) -> Option<bool> {
        self.body(crate::stroke_geometry::is_closed(bp)).1.filter(|_| self.brush.is_none())
    }

    /// Does this stroke paint along a subpath of `bp` that is `closed` or open as it does along a closed path
    /// ([`Self::body`])? The renderer aligns every subpath by whether `bp` ends closed. A brush's art is not
    /// aligned, so with a brush each subpath tells for itself.
    fn aligned_as_closed(&self, bp: &BezPath, closed: bool) -> bool {
        if self.brush.is_some() { closed } else { crate::stroke_geometry::is_closed(bp) }
    }

    /// [`Self::body`] along a subpath of `bp` that is `closed` or open. The side is `None` for an open one,
    /// which the callers test on that side only ([`Self::open_side`]).
    fn body_on(&self, bp: &BezPath, closed: bool) -> (f64, Option<bool>) {
        let (half, region) = self.body(self.aligned_as_closed(bp, closed));
        (half, region.filter(|_| closed))
    }

    /// The parts of `probe` that can cross what this stroke paints along the open subpaths of `bp` (filled with
    /// `rule`): all of it, or for a stroke that keeps them on one side of `bp` ([`Self::open_side`]) the parts
    /// on that side. The points are those where `probe` can only touch that side, for [`Self::touched`].
    fn open_parts(&self, bp: &BezPath, rule: FillRule, probe: Line) -> (Vec<Line>, Vec<Point>) {
        match self.open_side(bp) {
            Some(inside) if subpaths(bp).iter().any(|(_, closed)| !closed) => crate::stroke_geometry::probe_on_side(probe, bp, rule, inside),
            _ => (vec![probe], Vec::new()),
        }
    }

    /// Does this stroke paint an open subpath of `bp` (filled with `rule`) at any of `touches`
    /// ([`Self::open_parts`])? The points are on the edge of the stroke's side, but for rounding.
    fn touched(&self, bp: &BezPath, rule: FillRule, touches: &[Point]) -> bool {
        let pieces = std::cell::Cell::new(MOST_PIECES_ALONG);
        let open = || subpaths(bp).into_iter().filter(|(_, closed)| !closed);
        touches.iter().any(|&at| self.hits_at(bp, rule, open().map(|(r, closed)| (r, closed, (at, crate::stroke_geometry::PROBE_TOL))), &pieces))
    }

    /// Does this stroke along `bp` (filled with `rule`) paint anywhere along the segment `a..b`?
    /// Covers round and square caps, miter and bevel joins, curve tangents, arrowheads, dots,
    /// alignment, and width profiles along the full segment rather than endpoints only.
    pub fn hits_segment(&self, bp: &BezPath, rule: FillRule, a: Point, b: Point) -> bool {
        if self.width.is_nan() || self.width <= 0.0 {
            return false;
        }
        if a == b {
            return self.hits(bp, rule, a, 0.0);
        }
        let reach = self.reach();
        let els = bp.elements();
        let probe = Line::new(a, b);
        let in_box = reach.is_finite() && segment_meets_rect(a, b, bp.bounding_box().inflate(reach, reach));
        if !in_box && reach.is_finite() {
            if !self.draws_dots() {
                return false;
            }
            let (open, touches) = self.open_parts(bp, rule, probe);
            return each_at(subpaths(bp), probe, open)
                .any(|(r, closed, line)| self.dot_hits_segment(bp, rule, (&els[r], closed), line.p0, line.p1, &line))
                || self.touched(bp, rule, &touches);
        }
        let (shortened, capped) = (self.on_shortened_line(bp), self.caps_each_dash());
        if shortened.is_none() && !capped && (self.hits(bp, rule, a, 0.0) || self.hits(bp, rule, b, 0.0)) {
            return true;
        }
        let (open, touches) = self.open_parts(bp, rule, probe);
        if head_ends(self, bp).into_iter().any(|(at, out, end)| self.head_hits_segment(at, out, end, a, b, &probe))
            && self.heads_meet_on_side(bp, rule, probe, (&open, &touches))
        {
            return true;
        }
        if let Some((line, headless)) = shortened {
            let kept = |p: Point| self.open_side(bp).is_none() || self.heads_hit_on_side(bp, rule, (p, 0.0), &self.head_outlines(bp), None);
            let on_head = |p: Point| self.in_head_space(bp, p, 0.0) && kept(p);
            return on_head(a) || on_head(b) || headless.hits_segment(&line, rule, a, b);
        }
        if capped {
            return self.butt_dashes().hits_segment(bp, rule, a, b) || self.dash_cap_hits_segment(bp, rule, probe);
        }
        self.probes_hit(bp, rule, each_at(subpaths(bp), probe, open), Some(probe)) || self.touched(bp, rule, &touches)
    }

    /// Does `probe`, which runs through the space of an arrowhead of this stroke along `bp`, meet what is left
    /// of the heads on the stroke's side of `bp` (filled with `rule`)? `parts` and `touches` are where `probe`
    /// is on that side ([`Self::open_parts`]). Heads that are not cut to a side ([`Self::open_side`]) count
    /// wherever their space is.
    fn heads_meet_on_side(&self, bp: &BezPath, rule: FillRule, probe: Line, (parts, touches): (&[Line], &[Point])) -> bool {
        let Some(inside) = self.open_side(bp) else { return true };
        let heads = self.head_outlines(bp);
        if !heads_meet(&heads, probe) {
            return false;
        }
        let touched = |at: Point| heads_paint_near(&heads, at, crate::stroke_geometry::PROBE_TOL);
        parts.iter().any(|part| heads_meet(&heads, *part))
            || touches.iter().any(|at| touched(*at))
            || crate::stroke_geometry::ends_at_side(probe, bp, rule, inside).any(touched)
    }

    /// Does this stroke along `bp` (filled with `rule`) paint any of the subpaths in `probes` anywhere along
    /// the line given with it ([`Self::open_parts`])? The ends of `tested` were tested before.
    fn probes_hit(&self, bp: &BezPath, rule: FillRule, probes: impl Iterator<Item = (Range<usize>, bool, Line)>, tested: Option<Line>) -> bool {
        let els = bp.elements();
        let dash_caps = match self.cap {
            LineCap::Butt => None,
            _ if !self.dash.as_ref().is_some_and(Dash::is_dashed) => None,
            LineCap::Round => Some(1.0),
            LineCap::Square => Some(std::f64::consts::SQRT_2),
        };
        let pieces = std::cell::Cell::new(MOST_PIECES_ALONG);
        for (r, closed, line) in probes {
            let (a, b) = (line.p0, line.p1);
            let normal = Vec2::new(-(b.y - a.y), b.x - a.x);
            let proj = |p: Point| line.eval(line.nearest(p, 1e-9).t);
            let segs = drawn(&els[r.clone()]);
            if segs.is_empty() {
                if self.dot_hits_segment(bp, rule, (&els[r], closed), a, b, &line) {
                    return true;
                }
                continue;
            }
            let (half, region) = self.body_on(bp, closed);
            let segs = self.shown_in_outline(segs, half);
            let full = half * self.profile_max() * dash_caps.unwrap_or(1.0);
            let squared = self.profile.is_none() && self.stops_at_corners(closed);
            let outlined = self.outlined_loop(&segs, closed);
            let mut arclen: Option<SubpathArcLen> = None;
            let reaches = |seg: &PathSeg, r: f64| segment_meets_rect(a, b, Shape::bounding_box(seg).inflate(r, r));
            let measure = || arclen.insert(SubpathArcLen::new(&segs)).lengths();
            let corners = self.corners_near(&segs, closed, (half, full), measure, reaches, |at| line.nearest(at, 1e-9).distance_sq.sqrt());
            let (cornered, dashed) = (corners.is_some(), self.is_dashed());
            let pieces = (self.measures_across(closed) && outlined.is_none()).then_some(&pieces);
            let sub = SubpathCtx { bp, rule, segs: &segs, closed, half, full, region, squared, dash_caps, cornered, dashed, pieces };
            let on_side = |pt: Point| region.is_none_or(|inside| fill_contains(bp, rule, pt) == inside);
            let mut reachable: Vec<usize> = Vec::new();
            for (i, &seg) in segs.iter().enumerate() {
                if full.is_finite() && !segment_meets_rect(a, b, Shape::bounding_box(&seg).inflate(full, full)) {
                    continue;
                }
                reachable.push(i);
                // The ends of a whole probe can have been tested first. Those where the fill cuts it were not.
                if tested != Some(line) && (sub.hits_seg(self, i, a, &mut arclen) || sub.hits_seg(self, i, b, &mut arclen)) {
                    return true;
                }
                for x in seg.intersect_line(line) {
                    if (-1e-9..=1.0 + 1e-9).contains(&x.line_t)
                        && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t)
                        && sub.hits_seg(self, i, line.eval(x.line_t.clamp(0.0, 1.0)), &mut arclen)
                    {
                        return true;
                    }
                }
                if sub.hits_seg(self, i, proj(seg.start()), &mut arclen) || sub.hits_seg(self, i, proj(seg.end()), &mut arclen) {
                    return true;
                }
                for u in curve_tangent_extrema(seg, normal).into_iter().flatten() {
                    if sub.hits_seg(self, i, proj(seg.eval(u)), &mut arclen) {
                        return true;
                    }
                }
                // Test entry through either perpendicular end-slice (butt caps, corner-stopped ends).
                if full > 0.0 {
                    for (at, tn) in [(seg.start(), tangent(&seg, 0.0)), (seg.end(), tangent(&seg, 1.0))] {
                        let n = Vec2::new(-tn.y, tn.x) * full;
                        if let Some(pt) = segment_intersects_segment(a, b, at - n, at + n)
                            && sub.hits_seg(self, i, pt, &mut arclen)
                        {
                            return true;
                        }
                    }
                    // Where the stroke folds past an end, the line can cross it away from all of those points.
                    if !stops_square(&seg, full) && points_across(&seg, line, full).into_iter().any(|pt| sub.hits_seg(self, i, pt, &mut arclen)) {
                        return true;
                    }
                }
            }
            if !reachable.is_empty()
                && let Some(pr) = &self.profile
                && !pr.points.is_empty()
                && self.profile_hits_segment(&sub, &reachable, pr, &mut arclen, a, b)
            {
                return true;
            }
            if full <= 0.0 {
                continue;
            }
            if let Some(seg) = outlined {
                let (corner, at) = (LoopCorner::new(self, seg, full), crate::stroke_geometry::Corner::Loop(*seg));
                let side = region.map(|inside| (bp, rule, inside));
                let far = full.max(corner.join);
                if segment_meets_rect(a, b, Shape::bounding_box(seg).inflate(far, far))
                    && crate::stroke_geometry::corner_outline_hit_segment(self, (&at, half), line, side, |p| corner.holds(p, 0.0))
                {
                    return true;
                }
                continue;
            }
            if let Some(corners) = corners {
                let side = region.map(|inside| (bp, rule, inside));
                if corners
                    .iter()
                    .any(|near| crate::stroke_geometry::corner_outline_hit_segment(self, (&near.corner, half), line, side, |p| near.holds(p, 0.0)))
                {
                    return true;
                }
            } else if self.join == LineJoin::Miter
                && joints(&segs, closed).any(|(at, t_in, t_out)| {
                    miter(at, t_in, t_out, full, self.miter_limit)
                        .and_then(|[p1, tip, p2]| segment_in_convex(&[at, p1, tip, p2], a, b))
                        .is_some_and(on_side)
                })
            {
                return true;
            }
            let away = |at: Point| line.nearest(at, 1e-9).distance_sq.sqrt();
            if !closed && self.caps_hit(bp, &segs, away, |cap| crate::stroke_geometry::segment_meets_outline(cap, line)) {
                return true;
            }
            if self.cap == LineCap::Square
                && !closed
                && !self.caps_by_width()
                && ends(&segs).into_iter().flatten().any(|(at, dir)| {
                    let n = Vec2::new(-dir.y, dir.x) * full;
                    segment_in_convex(&[at + n, at + n + dir * full, at - n + dir * full, at - n], a, b).is_some()
                })
            {
                return true;
            }
            if self.profile.is_none()
                && self.stops_at_corners(closed)
                && self.join != LineJoin::Round
                && joints(&segs, closed).any(|(at, t_in, t_out)| {
                    bevel(at, t_in, t_out, half).and_then(|([p1, p2], _)| segment_in_convex(&[at, p1, p2], a, b)).is_some_and(on_side)
                })
            {
                return true;
            }
        }
        false
    }

    fn dot_hits_segment(&self, bp: &BezPath, rule: FillRule, sub: (&[craft_geom::PathEl], bool), a: Point, b: Point, line: &Line) -> bool {
        if !self.draws_dots() || craft_geom::kurbo::segments(sub.0.iter().copied()).any(|s| has_length(&s)) {
            return false;
        }
        let Some(at) = sub.0.first().and_then(craft_geom::PathEl::end_point) else { return false };
        let (half, _) = self.body_on(bp, sub.1);
        let sample = match self.cap {
            LineCap::Square => {
                let sq = Rect::new(at.x - half, at.y - half, at.x + half, at.y + half);
                let Some((ca, cb)) = clip_segment_to_rect(a, b, sq) else { return false };
                ca.lerp(cb, 0.5)
            }
            _ => line.eval(line.nearest(at, 1e-9).t),
        };
        self.dot_contains(bp, rule, sub, sample, 0.0)
    }

    fn head_hits_segment(&self, at: Point, out: Vec2, end: bool, a: Point, b: Point, line: &Line) -> bool {
        let Some(kind) = (if end { &self.end_arrow } else { &self.start_arrow }) else { return false };
        let hw = self.arrow_weight(end);
        match self.arrow_align {
            ArrowAlign::Tip => self.head_contains(at, out, end, line.eval(line.nearest(at, 1e-9).t), 0.0),
            ArrowAlign::Extend => {
                let to_local = |p: Point| {
                    let v = p - at;
                    Point::new(v.dot(out), v.cross(out))
                };
                let half_w = kind.half_width() * hw;
                let r = Rect::new(-kind.reach() * hw, -half_w, kind.length() * hw + self.width / 2.0, half_w);
                segment_meets_rect(to_local(a), to_local(b), r)
            }
        }
    }

    /// Tests whether `a..b` intersects the variable-width stroke along any segment in `reachable`.
    /// Only inspects segments already known to be within `full` reach of `a..b`, using segment-local
    /// hit checks, exact cubic-Hermite roots (plus one-sided step limits) on straight segments, and
    /// side-aware golden-section branch-and-bound on curves.
    fn profile_hits_segment(
        &self,
        sub: &SubpathCtx<'_>,
        reachable: &[usize],
        pr: &WidthProfile,
        arclen: &mut Option<SubpathArcLen>,
        a: Point,
        b: Point,
    ) -> bool {
        let (segs, closed, half, full) = (sub.segs, sub.closed, sub.half, sub.full);
        let al = arclen.get_or_insert_with(|| SubpathArcLen::new(segs));
        let (lens, prefix, total) = (al.lens.clone(), al.prefix.clone(), al.total);
        for &i in reachable {
            let seg = segs[i];
            let seg_bb = Shape::bounding_box(&seg).inflate(full, full);
            let Some((ca, cb)) = clip_segment_to_rect(a, b, seg_bb) else { continue };
            let sub_line = Line::new(ca, cb);
            let sub_len = (cb - ca).hypot();
            let f0 = (prefix[i] / total).clamp(0.0, 1.0);
            let f1 = (prefix[i + 1] / total).clamp(0.0, 1.0);
            let ps = if closed { self.profile_start_norm() } else { 0.0 };
            let ranges = shifted_ranges(f0, f1, ps);
            let seg_max_f = self.widest_on(pr, closed, (f0, f1));
            // Check every profile knot lying on this reachable segment directly (O(log K + K_seg)).
            for (r0, r1) in ranges.into_iter().flatten() {
                let lo_k = (r0 - 1e-9).max(0.0);
                let hi_k = (r1 + 1e-9).min(1.0);
                let start = pr.points.partition_point(|q| q.0.clamp(0.0, 1.0) < lo_k);
                for &(t, _, _) in &pr.points[start..] {
                    let prof_f = t.clamp(0.0, 1.0);
                    if prof_f > hi_k {
                        break;
                    }
                    let frac = self.path_t(prof_f, closed);
                    if frac < f0 - 1e-9 || frac > f1 + 1e-9 {
                        continue;
                    }
                    let local = (frac * total - prefix[i]).clamp(0.0, lens[i]);
                    let u = if lens[i] <= 1e-12 { 0.0 } else { segment_param(&seg, lens[i], local, ARCLEN_ACCURACY) };
                    let at = seg.eval(u);
                    if !seg_bb.contains(at) {
                        continue;
                    }
                    let p_near = sub_line.eval(sub_line.nearest(at, 1e-9).t);
                    if sub.hits_seg(self, i, p_near, arclen) {
                        return true;
                    }
                    let tn = tangent(&seg, u);
                    let (lf, rf) = sample_profile(self, pr, closed, frac);
                    let ln = Vec2::new(tn.y, -tn.x);
                    let c0 = at - ln * (half * rf.max(0.0));
                    let c1 = at + ln * (half * lf.max(0.0));
                    if let Some(pt) = segment_intersects_segment(ca, cb, c0, c1)
                        && sub.hits_seg(self, i, pt, arclen)
                    {
                        return true;
                    }
                }
            }
            if sub_len <= 1e-12 {
                if sub.hits_seg(self, i, ca, arclen) {
                    return true;
                }
                continue;
            }
            // Exact analytical solution for straight segments; side-aware golden-section search for curves.
            if let PathSeg::Line(l) = seg {
                if self.profile_hits_line(sub, (i, l, f0, f1), pr, arclen, (ca, cb)) {
                    return true;
                }
                continue;
            }
            if self.profile_hits_curve(sub, (i, seg, seg_max_f), pr, arclen, (ca, cb)) {
                return true;
            }
        }
        false
    }

    /// Analytical clearance extrema (and one-sided step limits) for a profiled straight segment.
    fn profile_hits_line(
        &self,
        sub: &SubpathCtx<'_>,
        (i, l, f0, f1): (usize, Line, f64, f64),
        pr: &WidthProfile,
        arclen: &mut Option<SubpathArcLen>,
        (ca, cb): (Point, Point),
    ) -> bool {
        let half = sub.half;
        let seg_vec = l.p1 - l.p0;
        let seg_len = seg_vec.hypot();
        if seg_len <= 1e-12 || half <= 0.0 {
            return false;
        }
        let dir = seg_vec / seg_len;
        let ln = Vec2::new(dir.y, -dir.x);
        let sa_side = (ca - l.p0).dot(ln);
        let sb_side = (cb - l.p0).dot(ln);
        let mut pieces: [(Point, Point); 2] = [(ca, cb), (ca, cb)];
        let piece_count = if sa_side * sb_side < 0.0 {
            let t_cross = sa_side / (sa_side - sb_side);
            let mid = ca.lerp(cb, t_cross);
            if sub.hits_seg(self, i, mid, arclen) {
                return true;
            }
            pieces[0] = (ca, mid);
            pieces[1] = (mid, cb);
            2
        } else {
            1
        };
        for &(pa, pb) in &pieces[..piece_count] {
            let xa = (pa - l.p0).dot(dir) / seg_len;
            let xb = (pb - l.p0).dot(dir) / seg_len;
            let (l0, l1) = if (xb - xa).abs() <= 1e-12 {
                if (0.0..=1.0).contains(&xa) { (0.0, 1.0) } else { continue }
            } else {
                let t0 = (0.0 - xa) / (xb - xa);
                let t1 = (1.0 - xa) / (xb - xa);
                let (lo, hi) = (t0.min(t1).max(0.0), t0.max(t1).min(1.0));
                if lo > hi {
                    continue;
                }
                (lo, hi)
            };
            let (qa, qb) = (pa.lerp(pb, l0), pa.lerp(pb, l1));
            if sub.hits_seg(self, i, qa, arclen) || sub.hits_seg(self, i, qb, arclen) {
                return true;
            }
            let is_left = (qa.lerp(qb, 0.5) - l.p0).dot(ln) >= 0.0;
            let sign = if is_left { 1.0 } else { -1.0 };
            let ya = sign * (qa - l.p0).dot(ln);
            let yb = sign * (qb - l.p0).dot(ln);
            let fa = (f0 + (f1 - f0) * ((qa - l.p0).dot(dir) / seg_len).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let fb = (f0 + (f1 - f0) * ((qb - l.p0).dot(dir) / seg_len).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let ps = if sub.closed { self.profile_start_norm() } else { 0.0 };
            if (fb - fa).abs() > 1e-12 {
                let (f_lo, f_hi) = (fa.min(fb), fa.max(fb));
                let target_slope = ((yb - ya) / (fb - fa)) / half;
                for (r0, r1) in shifted_ranges(f_lo, f_hi, ps).into_iter().flatten() {
                    for t in pr.slope_roots(is_left, r0, r1, target_slope) {
                        let pf = self.path_t(t, sub.closed);
                        if pf < f_lo - 1e-9 || pf > f_hi + 1e-9 {
                            continue;
                        }
                        let lam = ((pf - fa) / (fb - fa)).clamp(0.0, 1.0);
                        if sub.hits_seg(self, i, qa.lerp(qb, lam), arclen) {
                            return true;
                        }
                    }
                }
            }
            if profile_step_hits_line(sub, pr, ps, (i, is_left), (fa, fb), (ya, yb), (qa, qb)) {
                return true;
            }
        }
        false
    }

    /// Side-aware priority branch-and-bound with golden-section refinement for a profiled curve.
    fn profile_hits_curve(
        &self,
        sub: &SubpathCtx<'_>,
        (i, seg, seg_max_f): (usize, PathSeg, f64),
        pr: &WidthProfile,
        arclen: &mut Option<SubpathArcLen>,
        (ca, cb): (Point, Point),
    ) -> bool {
        let (half, full) = (sub.half, sub.full);
        let sub_len = (cb - ca).hypot();
        let al = arclen.get_or_insert_with(|| SubpathArcLen::new(sub.segs));
        let side_clearance = |lam: f64, al: &SubpathArcLen| -> f64 {
            let p = ca.lerp(cb, lam);
            let n = nearest_point(&seg, p);
            let d = n.distance_sq.sqrt();
            let across = sub.gap_across(self, i, p, al);
            if sub.dash_caps.is_none() && self.stops_before(sub.segs, sub.closed, full, (i, n.t), p, (d, 0.0)) {
                return d.min(across);
            }
            let widths = profile_at_prefix(self, pr, sub.segs, al, sub.closed, sub.cornered, (i, n.t));
            let gap = d - half * self.side_factor(sub.segs, (sub.closed, sub.cornered), (full, 0.0), (i, n.t), p, widths).max(0.0);
            gap.min(across)
        };
        let refine_interval = |mut a_l: f64, mut b_l: f64, al: &SubpathArcLen| -> bool {
            const INV_PHI: f64 = 0.618_033_988_749_894_9;
            let mut c_l = b_l - (b_l - a_l) * INV_PHI;
            let mut d_l = a_l + (b_l - a_l) * INV_PHI;
            let mut fc = side_clearance(c_l, al);
            let mut fd = side_clearance(d_l, al);
            for _ in 0..32 {
                if fc <= 0.0 && sub.hits_seg_with(self, i, ca.lerp(cb, c_l), Some(al)) {
                    return true;
                }
                if fd <= 0.0 && sub.hits_seg_with(self, i, ca.lerp(cb, d_l), Some(al)) {
                    return true;
                }
                if fc < fd {
                    b_l = d_l;
                    d_l = c_l;
                    fd = fc;
                    c_l = b_l - (b_l - a_l) * INV_PHI;
                    fc = side_clearance(c_l, al);
                } else {
                    a_l = c_l;
                    c_l = d_l;
                    fc = fd;
                    d_l = a_l + (b_l - a_l) * INV_PHI;
                    fd = side_clearance(d_l, al);
                }
            }
            sub.hits_seg_with(self, i, ca.lerp(cb, 0.5 * (a_l + b_l)), Some(al))
        };
        let mut queue: Vec<(f64, f64, f64)> = vec![(0.0, 0.0, 1.0)];
        let mut evals = 0usize;
        while let Some((_, l0, l1)) = queue.pop() {
            evals += 1;
            let lm = 0.5 * (l0 + l1);
            let pm = ca.lerp(cb, lm);
            let nr = seg.nearest(pm, 1e-9);
            let d = nr.distance_sq.sqrt();
            if d <= full && sub.hits_seg_with(self, i, pm, Some(al)) {
                return true;
            }
            let half_len = 0.5 * (l1 - l0) * sub_len;
            let max_w = half * seg_max_f;
            if d - half_len > max_w {
                continue;
            }
            if half_len <= 1e-4 || evals >= 64 {
                if refine_interval(l0, l1, al) {
                    return true;
                }
                if evals >= 64 {
                    break;
                }
                continue;
            }
            let s_left = side_clearance(0.5 * (l0 + lm), al);
            let s_right = side_clearance(0.5 * (lm + l1), al);
            if s_left < s_right {
                queue.push((s_right, lm, l1));
                queue.push((s_left, l0, lm));
            } else {
                queue.push((s_left, l0, lm));
                queue.push((s_right, lm, l1));
            }
            queue.sort_by(|x, y| y.0.total_cmp(&x.0));
        }
        false
    }

    /// Are clicks at the corners of a path tested against this stroke's outline: does it have a width
    /// profile? The outline joins the widths of the two ends that meet at a corner, and the wider end
    /// can paint past the narrower one, which the point of a segment nearest to a click does not tell.
    /// A brush paints its own art, and dashes with caps reach past the outline.
    fn outlines_corners(&self) -> bool {
        let capped_dashes = self.cap != LineCap::Butt && self.is_dashed();
        self.profile.is_some() && self.brush.is_none() && !capped_dashes && self.reach().is_finite()
    }

    fn is_dashed(&self) -> bool {
        self.dash.as_ref().is_some_and(Dash::is_dashed)
    }

    /// Can an arrowhead with its tip on an open end shorten the path, which moves the width profile and
    /// the caps along it?
    fn shortens_ends(&self) -> bool {
        self.arrow_align == ArrowAlign::Tip && (self.start_arrow.is_some() || self.end_arrow.is_some())
    }

    /// The line this stroke draws along `bp` where an arrowhead with its tip on an open end can shorten it
    /// ([`Self::shortens_ends`]), and this stroke without its heads. The width profile, the dashes and the
    /// caps run along that line. `None` when clicks are tested along `bp` itself: without such a head, with a
    /// brush, and for an inside or outside stroke of a path with a closed subpath, whose side is that of the
    /// fill of all of `bp`.
    fn on_shortened_line<'a>(&self, bp: &'a BezPath) -> Option<(Cow<'a, BezPath>, Self)> {
        if !self.shortens_ends() || self.brush.is_some() {
            return None;
        }
        let line = crate::arrow::stroke_pieces(bp, self).line;
        let shortened = matches!(line, Cow::Owned(_));
        if shortened && self.align != StrokeAlign::Center && subpaths(bp).iter().any(|(_, closed)| *closed) {
            return None;
        }
        Some((line, self.headless()))
    }

    fn headless(&self) -> Self {
        Self { start_arrow: None, end_arrow: None, ..self.clone() }
    }

    /// Are the caps of this stroke's dashes tested one by one, each as wide as the stroke is where its dash
    /// ends? Those of a stroke with a width profile are, and projecting ones, whose corners reach farther from
    /// the line's end than the stroke does beside the line. A brush paints its own art.
    fn caps_each_dash(&self) -> bool {
        self.cap != LineCap::Butt
            && self.is_dashed()
            && (self.profile.is_some() || self.cap == LineCap::Square)
            && self.brush.is_none()
            && !self.shortens_ends()
            && self.reach().is_finite()
    }

    /// This stroke without its heads and without the caps of its dashes.
    fn butt_dashes(&self) -> Self {
        Self { cap: LineCap::Butt, ..self.headless() }
    }

    /// How far the caps of the dashes along `bp` can reach from it.
    fn dash_cap_reach(&self, bp: &BezPath) -> f64 {
        self.body(crate::stroke_geometry::is_closed(bp)).0 * self.profile_max() * std::f64::consts::SQRT_2
    }

    /// Does the cap of a dash of this stroke along `bp` (filled with `rule`) paint within `tol` of `p`, on the
    /// side of `bp` the stroke is kept on? A line with too many dashes is drawn solid, with caps on its ends.
    fn dash_cap_hit(&self, bp: &BezPath, rule: FillRule, p: Point, tol: f64) -> bool {
        const SIDES: u32 = 16;
        let reach = self.dash_cap_reach(bp) + tol;
        let near = |seg: &PathSeg| Shape::bounding_box(seg).inflate(reach, reach).contains(p) && nearest_on(seg, p).distance_sq.sqrt() <= reach;
        if !segments(bp.elements()).iter().any(near) {
            return false;
        }
        let painted = |tol: f64| {
            crate::stroke_geometry::any_dash_cap(self, bp, |cap| {
                cap.may_hold(p, tol) && cap.outline(self.cap).is_some_and(|cap| crate::stroke_geometry::paints_near(&cap, p, tol))
            })
        };
        match painted(tol) {
            None => return self.undashed().hits(bp, rule, p, tol),
            Some(false) => return false,
            Some(true) => {}
        }
        let Some(inside) = self.open_side(bp) else { return true };
        // The edges of the fill near `p` cut off what the caps paint past them.
        let side = SideNear::new(bp, rule, (p, tol), inside);
        let on_side = side.in_fill == inside;
        if side.edges.is_empty() {
            return on_side;
        }
        if side.edges.len() > MOST_EDGES_BESIDE || tol <= crate::stroke_geometry::PROBE_TOL {
            return side.near_side(bp, rule, tol);
        }
        if on_side && painted(0.0) == Some(true) {
            return true;
        }
        let corner = |k: u32| p + Vec2::from_angle(std::f64::consts::TAU * f64::from(k) / f64::from(SIDES)) * tol;
        let mut around =
            (0..SIDES).map(|k| Line::new(corner(k), corner(k + 1))).chain(side.edges.iter().filter_map(|(edge, t)| line_beside(edge, *t, p, tol)));
        around.any(|line| self.dash_cap_hits_segment(bp, rule, line))
    }

    /// [`Self::dash_cap_hit`] anywhere along `probe`.
    fn dash_cap_hits_segment(&self, bp: &BezPath, rule: FillRule, probe: Line) -> bool {
        let (a, b, reach) = (probe.p0, probe.p1, self.dash_cap_reach(bp));
        if !segments(bp.elements()).iter().any(|seg| segment_meets_rect(a, b, Shape::bounding_box(seg).inflate(reach, reach))) {
            return false;
        }
        let (parts, touches) = match self.open_side(bp) {
            Some(inside) => crate::stroke_geometry::probe_on_side(probe, bp, rule, inside),
            None => (vec![probe], Vec::new()),
        };
        let meets = |cap: &DashCap| {
            segment_meets_rect(a, b, cap.bounds())
                && cap.outline(self.cap).is_some_and(|cap| {
                    parts.iter().any(|part| crate::stroke_geometry::segment_meets_outline(&cap, *part))
                        || touches.iter().any(|at| crate::stroke_geometry::paints_near(&cap, *at, crate::stroke_geometry::PROBE_TOL))
                })
        };
        crate::stroke_geometry::any_dash_cap(self, bp, meets).unwrap_or_else(|| self.undashed().hits_segment(bp, rule, a, b))
    }

    fn undashed(&self) -> Self {
        Self { dash: None, ..self.headless() }
    }

    /// Does a click on this stroke along a subpath that is `closed` or open count every point of a curve
    /// that it is straight across from, and not only the nearest ([`gap_across`]): does the stroke have a
    /// width profile whose width at such a point is known? Dashes whose caps are not tested one by one
    /// ([`Self::caps_each_dash`]) count as wide as the widest point everywhere.
    fn measures_across(&self, closed: bool) -> bool {
        let capped_dashes = self.cap != LineCap::Butt && self.is_dashed();
        self.profile.is_some() && !capped_dashes && (closed || !self.shortens_ends())
    }

    /// The segments `segs` of a subpath that show in this stroke's outline: for a stroke that outlines
    /// its corners ([`Self::outlines_corners`]), without those so small that the flattened outline
    /// leaves them out. The corner is then between the two segments beside them. All of `segs` when none
    /// would be left. The stroke reaches `half` from the subpath at full width ([`Self::body_on`]).
    fn shown_in_outline(&self, segs: Vec<PathSeg>, half: f64) -> Vec<PathSeg> {
        if !self.outlines_corners() {
            return segs;
        }
        let shown = |seg: &PathSeg| seg.start().distance(seg.end()) > 1e-9 || crate::stroke_geometry::flattens_to_a_line(seg, half);
        let kept: Vec<PathSeg> = segs.iter().copied().filter(shown).collect();
        if kept.is_empty() { segs } else { kept }
    }

    /// The curve of the subpath `segs` (`closed`: a closed one) when this stroke outlines its corners
    /// ([`Self::outlines_corners`]) and the subpath is a closed one of one curve with a corner where it
    /// closes.
    fn outlined_loop<'a>(&self, segs: &'a [PathSeg], closed: bool) -> Option<&'a PathSeg> {
        match segs {
            [seg] if closed && self.outlines_corners() => kink(seg, seg).then_some(seg),
            _ => None,
        }
    }

    /// The corners of the subpath `segs` (`closed`: a closed one) where this stroke, which reaches
    /// `half` from it at full width ([`Self::body_on`]) and `full` where its profile is widest, can
    /// paint what a click tests: one of the two segments at the corner is as
    /// near as its own widest part reaches, or the corner itself is as near as its miter does.
    /// `reaches` tells whether the click is within a distance of a segment, `away` how far it is from a
    /// point, and `lengths` the segments' lengths and their sum. `None` when the corners between
    /// segments are not tested against the outline: for a stroke that does not outline them
    /// ([`Self::outlines_corners`]), for an open subpath that an arrowhead with its tip on the end can
    /// shorten, which moves the profile along it, and for more than [`MOST_CORNERS`] corners. The widths
    /// at a corner then count all along its two segments ([`profile_at`]).
    fn corners_near(
        &self,
        segs: &[PathSeg],
        closed: bool,
        (half, full): (f64, f64),
        lengths: impl FnOnce() -> (Vec<f64>, f64),
        reaches: impl Fn(&PathSeg, f64) -> bool,
        away: impl Fn(Point) -> f64,
    ) -> Option<Vec<NearCorner>> {
        let (pr, n) = (self.profile.as_ref().filter(|_| self.outlines_corners())?, segs.len());
        if n < 2 {
            return Some(vec![]);
        }
        if !closed && self.shortens_ends() {
            return None;
        }
        let near: Vec<bool> = segs.iter().map(|s| reaches(s, full)).collect();
        let spike = |i: usize, side: f64| {
            let (a, b) = (&segs[i], &segs[(i + 1) % n]);
            let spike = (self.join == LineJoin::Miter).then(|| miter(a.end(), tangent(a, 1.0), tangent(b, 0.0), side, self.miter_limit)).flatten();
            spike.map(|[from, tip, to]| [a.end(), from, tip, to])
        };
        let in_miter = |i: usize, side: f64, away: f64| spike(i, side).is_some_and(|[at, _, tip, _]| away <= at.distance(tip));
        let found: Vec<(f64, usize)> = joints(segs, closed)
            .enumerate()
            .map(|(i, (at, ..))| (away(at), i))
            .filter(|&(d, i)| (near[i] || near[(i + 1) % n] || in_miter(i, full, d)) && kink(&segs[i], &segs[(i + 1) % n]))
            .collect();
        if found.is_empty() {
            return Some(vec![]);
        }
        if closed && n == 2 {
            return Some(vec![NearCorner { corner: crate::stroke_geometry::Corner::Both([segs[0], segs[1]]), spike: None, far: [None, None] }]);
        }
        let (lens, total) = lengths();
        // Where each segment starts, and the end of the last, as fractions of the subpath's length.
        let mut starts = vec![0.0];
        let mut before = 0.0;
        for len in lens {
            before += len;
            starts.push(before / total);
        }
        // The profile can step at a corner, so the widths just past each end count too.
        let widest = |from: f64, to: f64| half * self.widest_on(pr, closed, (from - 1e-9, to + 1e-9));
        let paints_along = |i: usize| near[i] && reaches(&segs[i], widest(starts[i], starts[i + 1]));
        // The outline measures the flattened path, on which a step of the profile close to a corner of a
        // path with curves can fall on the corner's other side.
        let curved = segs.iter().any(|s| !matches!(s, PathSeg::Line(_)));
        let steps = |i: usize| curved && i + 1 < n && self.steps_near(pr, closed, starts[i + 1]);
        let widest_at = |i: usize| {
            let (at, off) = (starts[i + 1], if steps(i) { STEP_NEAR } else { 0.0 });
            widest(at - off, at + off)
        };
        let flattened = std::cell::OnceCell::new();
        let corners: Vec<NearCorner> = found
            .into_iter()
            .filter(|&(d, i)| paints_along(i) || paints_along((i + 1) % n) || in_miter(i, widest_at(i), d))
            .take(MOST_CORNERS + 1)
            .map(|(_, i)| {
                let j = (i + 1) % n;
                let at = if i + 1 == n {
                    [(1.0, total); 2]
                } else if steps(i) {
                    let [written, drawn] = flattened.get_or_init(|| crate::stroke_geometry::flattened_starts(self, pr, segs, (closed, half)));
                    [written, drawn].map(|(starts, total)| (starts.get(j).copied().unwrap_or(1.0), *total))
                } else {
                    [(starts[i + 1], total); 2]
                };
                let before = across_corner(segs, closed, i, true).map(|k| segs[k]);
                let after = across_corner(segs, closed, j, false).map(|k| segs[k]);
                let [first, second] = [i, j].map(|k| (segs[k], widest(starts[k], starts[k + 1])));
                let far = [
                    before.and_then(|s| FarEnd::new(s.end(), (tangent(&s, 1.0), tangent(&first.0, 0.0)), &first, &second, s)),
                    after.and_then(|s| FarEnd::new(s.start(), (tangent(&second.0, 1.0), tangent(&s, 0.0)), &second, &first, s)),
                ];
                NearCorner {
                    corner: crate::stroke_geometry::Corner::Joint { segs: [first.0, second.0], at, closed },
                    spike: spike(i, widest_at(i)),
                    far,
                }
            })
            .collect();
        (corners.len() <= MOST_CORNERS).then_some(corners)
    }

    /// Does the profile `pr` step within [`STEP_NEAR`] of the fraction `at` of the length of a subpath
    /// that is `closed` or open?
    fn steps_near(&self, pr: &WidthProfile, closed: bool, at: f64) -> bool {
        let u = if closed { (at - self.profile_start_norm()).rem_euclid(1.0) } else { at };
        let near = |step: f64| (u - step).abs() <= STEP_NEAR || (closed && (u - step).abs() >= 1.0 - STEP_NEAR);
        (closed && pr.at(0.0) != pr.at(1.0) && near(0.0)) || pr.points.windows(2).any(|w| (w[1].0 - w[0].0).abs() <= 1e-9 && near(w[0].0))
    }

    /// The widest side of the profile `pr` between two fractions of the length of a subpath that is
    /// `closed` or open. Both ends of the profile count where it starts on a closed subpath.
    fn widest_on(&self, pr: &WidthProfile, closed: bool, (f0, f1): (f64, f64)) -> f64 {
        let ps = if closed { self.profile_start_norm() } else { 0.0 };
        let widest = shifted_ranges(f0, f1, ps).into_iter().flatten().fold(0.0_f64, |m, (r0, r1)| m.max(profile_max_on_range(pr, r0, r1)));
        if closed && ((ps == 0.0 && f1 >= 1.0 - 1e-9) || (ps > 0.0 && ps >= f0 - 1e-9 && ps <= f1 + 1e-9)) {
            let ((l1, r1), (l0, r0)) = (pr.at(1.0), pr.at(0.0));
            return widest.max(l0.max(r0)).max(l1.max(r1));
        }
        widest
    }

    /// Does this stroke draw a dot for a subpath that never leaves its first point? A round or a
    /// projecting cap draws one on a stroke without a dash pattern or a width profile.
    fn draws_dots(&self) -> bool {
        self.cap != LineCap::Butt && self.profile.is_none() && !self.dash.as_ref().is_some_and(Dash::is_dashed)
    }

    /// Is `p` within `tol` of the dot this stroke draws for the subpath `els` (`closed`: a closed
    /// one) of `bp`, filled with `rule`, when every point of the subpath is its first point
    /// ([`Self::draws_dots`])? A round cap draws a disc there and a projecting cap a square along
    /// the x axis, as wide as the stroke's body along `bp` ([`Self::body_on`]). Where `bp` ends closed,
    /// inside and outside strokes paint on their own side of it only, which is tested here for a closed
    /// subpath.
    fn dot_contains(&self, bp: &BezPath, rule: FillRule, (els, closed): (&[craft_geom::PathEl], bool), p: Point, tol: f64) -> bool {
        if !self.draws_dots() || craft_geom::kurbo::segments(els.iter().copied()).any(|s| has_length(&s)) {
            return false;
        }
        let Some(at) = els.first().and_then(craft_geom::PathEl::end_point) else { return false };
        let (half, region) = self.body_on(bp, closed);
        let v = p - at;
        let d = v.hypot();
        let on_dot = match self.cap {
            LineCap::Square => v.x.abs().max(v.y.abs()) <= half + tol,
            _ => d <= half + tol,
        };
        on_dot && region.is_none_or(|inside| d <= tol || fill_contains(bp, rule, p) == inside)
    }

    /// Does this stroke, where it stops at the corners of its segments ([`Self::stops_at_corners`]),
    /// paint `p`, which is within `side` (and `tol`) of segment `i` of the subpath `segs`
    /// (`closed`: a closed one) and nearest to it at `t`? It does when `p` is not past the end of
    /// the segment that `t` is at, by more than `tol`, and past it when a round cap or a round join
    /// paints there, when the path does not turn at that end, or when `p` is within `tol` of the
    /// bevel's triangle. Projecting caps and miter spikes are checked apart. `p` is painted too where the
    /// stroke folds back to it past the end of a curve that bends tightly ([`folds_to`]). A brush's art
    /// can fold back in other places, so with a brush `p` counts anywhere past the open end of such a curve.
    fn paints_at_end(&self, segs: &[PathSeg], closed: bool, (i, t): (usize, f64), p: Point, side: f64, tol: f64) -> bool {
        let (n, at_start) = (segs.len(), t <= 1e-9);
        let Some(seg) = segs.get(i) else { return true };
        if (!at_start && t < 1.0 - 1e-9) || past_end(seg, at_start, p) <= tol || folds_to(seg, at_start, p, side, tol) {
            return true;
        }
        let at = if at_start { seg.start() } else { seg.end() };
        // The segment on the other side of this end, `None` at the end of an open subpath.
        let other = if at_start { (i > 0 || closed).then(|| (i + n - 1) % n) } else { (i + 1 < n || closed).then(|| (i + 1) % n) };
        let Some(other) = other.and_then(|o| segs.get(o)) else {
            return self.cap == LineCap::Round || (self.brush.is_some() && !stops_square(seg, side));
        };
        if self.join == LineJoin::Round {
            return true;
        }
        let (t_in, t_out) = if at_start { (tangent(other, 1.0), tangent(seg, 0.0)) } else { (tangent(seg, 1.0), tangent(other, 0.0)) };
        // A joint where the path does not turn has no bevel: the stroke runs on through it.
        bevel(at, t_in, t_out, side).is_none_or(|([a, b], _)| in_convex(&[at, a, b], p, tol))
    }

    /// Does segment `i` of the subpath `segs` (`closed`: a closed one), which is nearest to `p` at `t`,
    /// `d` away, stop more than `tol` before `p`: at a smooth joint, where the next segment says what is
    /// painted ([`past_smooth_joint`]), or at a butt cap? A brush paints its own art, which can reach past
    /// the end of the path, as far as the stroke is wide at that end. At a smooth joint the next segment
    /// says what is painted with a brush too. `full` is how far the stroke reaches at its widest.
    fn stops_before(&self, segs: &[PathSeg], closed: bool, full: f64, (i, t): (usize, f64), p: Point, (d, tol): (f64, f64)) -> bool {
        self.past_butt_end(segs, closed, full, (i, t), p, tol) || past_smooth_joint(segs, closed, full, (i, t), p, (d, tol))
    }

    /// Is `p`, whose nearest point on segment `i` of the subpath `segs` (`closed`: a closed one) is at
    /// `t`, more than `tol` past an open end where a butt cap stops this stroke? A stroke that reaches
    /// `full` at its widest can fold back past the end of a curve that bends tightly ([`folds_to`]).
    fn past_butt_end(&self, segs: &[PathSeg], closed: bool, full: f64, (i, t): (usize, f64), p: Point, tol: f64) -> bool {
        self.stops_at_ends()
            && end_at(t).is_some_and(|at_start| {
                across(segs, closed, i, at_start).is_none()
                    && past_end(&segs[i], at_start, p) > tol.max(1e-9)
                    && !folds_to(&segs[i], at_start, p, full, tol)
            })
    }

    /// Are clicks past the open ends of a path tested against caps as wide as the stroke is at each end:
    /// does it have a width profile and round or projecting caps? A brush paints its own art, dashes put
    /// caps of other widths along the path, and an arrowhead with its tip on the end can shorten the path,
    /// which moves its caps.
    fn caps_by_width(&self) -> bool {
        self.profile.is_some() && self.cap != LineCap::Butt && self.brush.is_none() && !self.is_dashed() && !self.shortens_ends()
    }

    /// The width factors (left, right) at the start (`at_start`) or the end of an open subpath whose caps
    /// clicks are tested against ([`Self::caps_by_width`]). Where the profile steps at that end, they are
    /// those on the path's side of the step, as the stroke's outline draws them. A step just before the end
    /// does not count.
    fn cap_widths(&self, at_start: bool) -> Option<(f64, f64)> {
        let profile = self.profile.as_ref().filter(|_| self.caps_by_width())?;
        let (l, r) = if at_start { profile.drawn_around(0.0).1 } else { profile.drawn_around(1.0).0 };
        Some((l.max(0.0), r.max(0.0)))
    }

    /// Does `hit` hold for the outline of a cap at an end of the open subpath `segs` of `bp`? The renderer
    /// aligns the caps by whether the whole path ends closed: beside a closed subpath at the end of `bp`,
    /// those of an inside or outside stroke are twice as wide as on an open path. The caller tests them on
    /// the side they are kept on ([`Self::open_side`]). Only the caps of [`Self::caps_by_width`] are tested.
    /// [`Self::side_factor`] measures a round one with even sides from the end too, but only for a click
    /// that no other part of the end's curve is nearer to. `away` is how far the click is from a point.
    fn caps_hit(&self, bp: &BezPath, segs: &[PathSeg], away: impl Fn(Point) -> f64, hit: impl Fn(&BezPath) -> bool) -> bool {
        let half = self.body(crate::stroke_geometry::is_closed(bp)).0;
        ends(segs).into_iter().flatten().zip([true, false]).any(|((at, out), at_start)| {
            let Some((l, r)) = self.cap_widths(at_start) else { return false };
            // The path leaves its start against its own direction, so its right is on the left there.
            let (first, last) = if at_start { (r * half, l * half) } else { (l * half, r * half) };
            away(at) <= first.max(last) * std::f64::consts::SQRT_2
                && crate::stroke_geometry::end_cap(at, out, (first, last), self.cap).is_some_and(|cap| hit(&cap))
        })
    }

    /// Does this stroke paint nothing past the open ends of its path: does it have butt caps and no
    /// brush, whose art can reach past them?
    fn stops_at_ends(&self) -> bool {
        self.cap == LineCap::Butt && self.brush.is_none()
    }

    /// The width factor that counts at `p`, whose nearest point on segment `i` of the subpath `segs`
    /// (`closed`: a closed one) is at `t`, where the factors of the two sides are `l` and `r`: the one
    /// of the side `p` is on. Past an open end with a brush's art and around a corner it is the wider one,
    /// as those span both sides, or 0 at a corner tested against the stroke's outline (`cornered`). Past
    /// an open end whose cap is tested by its widths ([`Self::caps_by_width`]) it is 0 as well, or the
    /// width at that end for a round cap with even sides. Past a butt end, where the click tolerance `tol`
    /// can still reach the stroke, it is the side's own. It is the wider one too at an end beside a curve
    /// on which the stroke, `full` at its widest, can fold back to `p`.
    fn side_factor(
        &self,
        segs: &[PathSeg],
        (closed, cornered): (bool, bool),
        (full, tol): (f64, f64),
        (i, t): (usize, f64),
        p: Point,
        (l, r): (f64, f64),
    ) -> f64 {
        let seg = &segs[i];
        // Left of the direction of travel (y down) reads the left width.
        let tn = tangent(seg, t);
        let own = if (p - seg.eval(t)).dot(Vec2::new(tn.y, -tn.x)) >= 0.0 { l } else { r };
        let Some(at_start) = end_at(t) else { return own };
        let both = match across(segs, closed, i, at_start) {
            Some((_, true)) if cornered => return 0.0,
            Some((_, true)) => true,
            Some((other, false)) => !stops_square(seg, full) || !stops_square(&segs[other], full),
            None => {
                let past = past_end(seg, at_start, p);
                // Up to `tol` past the end, `p` is beside the end itself, so only paint from elsewhere counts.
                let folds = folds_to(seg, at_start, p, full, if past > tol { tol } else { -1e-9 });
                if past > 1e-9
                    && !folds
                    && let Some((l, r)) = self.cap_widths(at_start)
                {
                    return if self.cap == LineCap::Round && l == r { l } else { 0.0 };
                }
                folds || (past > 1e-9 && !self.stops_at_ends())
            }
        };
        if both { l.max(r) } else { own }
    }

    /// Is `p` within `tol` of where the start (`end == false`) or end arrowhead at `at` (the path
    /// leaving along `out`) can paint? A head reaches [`crate::Arrowhead::reach`] weights from its tip and
    /// [`crate::Arrowhead::half_width`] either side of its line (4.6 and 2 for most). With
    /// [`ArrowAlign::Extend`] a head points along `out` with its tip up to its length (or the cap)
    /// past the end; with [`ArrowAlign::Tip`] its tip is on the end and it lies back along the
    /// chord the path bends through under it, so anywhere within its length of the end.
    fn head_contains(&self, at: Point, out: Vec2, end: bool, p: Point, tol: f64) -> bool {
        let Some(kind) = (if end { &self.end_arrow } else { &self.start_arrow }) else { return false };
        let (hw, v) = (self.arrow_weight(end), p - at);
        match self.arrow_align {
            ArrowAlign::Tip => v.hypot() <= kind.reach() * hw + tol,
            ArrowAlign::Extend => {
                let along = v.dot(out);
                v.cross(out).abs() <= kind.half_width() * hw + tol
                    && along <= kind.length() * hw + self.width / 2.0 + tol
                    && along >= -kind.reach() * hw - tol
            }
        }
    }
}

/// Maximum path elements to outline for exact stroke contour bounds.
const MAX_STROKE_CONTOUR_ELEMENTS: usize = 256;

/// Bounds a stroke contour using exact corners for small undashed, unbrushed strokes with a
/// usable outline, and conservative bounds otherwise.
fn contour_stroke_box(contour: ContourGradient, s: &StrokeLayer, painted: Rect, path: impl Fn() -> BezPath) -> Rect {
    if !contour.is_sharp() || s.brush.is_some() || s.dash.is_some() {
        return contour.bounds(painted);
    }
    let path = path();
    if path.elements().len() > MAX_STROKE_CONTOUR_ELEMENTS {
        return contour.bounds(painted);
    }
    let path = PathData::from_bezpath(&path);
    // The fill rule only tells the sides of a stroke along one of them.
    let rules: &[FillRule] = if s.align == StrokeAlign::Center { &[FillRule::NonZero] } else { &[FillRule::NonZero, FillRule::EvenOdd] };
    let mut all = painted;
    for rule in rules {
        let Ok(region) = contour_region(&path, *rule, s, 0.0) else { return contour.bounds(painted) };
        if region.is_empty() {
            return contour.bounds(painted);
        }
        all = all.union(region_box(contour, painted, &region));
    }
    all
}

impl Appearance {
    /// The visual bounds of a path with geometric bounds `bounds` painted with this appearance:
    /// the bounds with outward contour fills and what each visible stroke, and each hidden one that Crop
    /// Marks go around ([`StrokeLayer::measure_for_marks`]), paints around it
    /// ([`StrokeLayer::bounds_on`]). `bp` is only built when a stroke or a contour fill needs its shape.
    pub fn stroked_bounds(&self, bounds: Rect, bp: impl FnOnce() -> BezPath) -> Rect {
        let path = std::cell::LazyCell::new(bp);
        self.stroked_bounds_by(bounds, || BezPath::clone(&path), |s| s.bounds_on(&path, bounds))
    }

    /// [`Self::stroked_bounds`] with the box of each visible stroke that needs the path's shape
    /// (miter spikes, bevels, projecting or butt caps, arrowheads or an alignment) given by `shaped`.
    /// `path` gives the path itself, which contour gradients with sharp corners need.
    pub fn stroked_bounds_by(&self, bounds: Rect, path: impl Fn() -> BezPath, mut shaped: impl FnMut(&StrokeLayer) -> Rect) -> Rect {
        let filled = self.contour_fills().fold(bounds, |acc, contour| acc.union(painted_box(contour, bounds, &path)));
        self.measured_strokes().fold(filled, |acc, s| {
            let painted = if !s.needs_shape() {
                let o = s.side_reach(false);
                bounds.inflate(o, o)
            } else {
                shaped(s)
            };
            acc.union(match s.paint.contour() {
                Some(contour) => contour_stroke_box(contour, s, painted, &path),
                None => painted,
            })
        })
    }

    /// Does this appearance have a visible stroke that stops at the corners of its segments on an
    /// open subpath or a closed one, or paints miter spikes: butt caps, or bevel and miter joins
    /// ([`StrokeLayer::reaches_by_corners`])?
    pub fn has_cornered_stroke(&self) -> bool {
        self.painted_strokes().any(|s| s.reaches_by_corners(false))
    }

    /// Does a visible stroke of this appearance that stops at the corners of its segments (butt
    /// caps on an open subpath, bevel and miter joins) or paints miter spikes, dashed ones with
    /// round or projecting caps included, run along a subpath of `bp` where it does so, with a
    /// segment that starts or ends at a slant, not square to the axes, once placed by `a`? The
    /// visual box's margin at those corners, and at miter tips, depends on their direction, which a
    /// scale out of proportion changes.
    pub fn has_slanted_stroke_corners(&self, bp: &BezPath, a: craft_geom::Affine) -> bool {
        if !self.has_cornered_stroke() {
            return false;
        }
        let slanted = |v: Vec2| {
            let d = unit(a * v.to_point() - a * Point::ZERO);
            (d.x * d.y).abs() > 1e-9
        };
        let els = bp.elements();
        let subs = subpaths(bp);
        let cornered = |closed: bool| self.painted_strokes().any(|s| s.reaches_by_corners(closed));
        subs.into_iter()
            .filter(|(_, closed)| cornered(*closed))
            .any(|(r, _)| drawn(&els[r]).iter().any(|s| slanted(tangent(s, 0.0)) || slanted(tangent(s, 1.0))))
    }

    /// Does a visible stroke of this appearance along `bp` (filled with `rule`) paint within
    /// `tol` of `p`, including the effect of trimming tight turns?
    pub fn stroke_hit(&self, bp: &BezPath, rule: FillRule, p: Point, tol: f64) -> bool {
        self.painted_strokes().any(|s| crate::hit::painted_stroke_hit(s, bp, rule, p, tol))
    }

    /// Does a visible stroke of this appearance along `bp` (filled with `rule`) paint anywhere
    /// along the segment `a..b`, including the effect of trimming tight turns?
    pub fn stroke_hit_segment(&self, bp: &BezPath, rule: FillRule, a: Point, b: Point) -> bool {
        self.painted_strokes().any(|s| crate::hit::painted_stroke_hit_segment(s, bp, rule, a, b))
    }
}

/// Interior parameters `u` in `(0, 1)` where the curve tangent of `seg` is orthogonal to `normal`
/// (local distance extrema to a line with normal `normal`).
pub(crate) fn curve_tangent_extrema(seg: PathSeg, normal: Vec2) -> [Option<f64>; 2] {
    let valid = |u: f64| (u.is_finite() && u > 1e-9 && u < 1.0 - 1e-9).then_some(u);
    match seg {
        PathSeg::Line(_) => [None, None],
        PathSeg::Quad(q) => {
            let d0 = (q.p1 - q.p0).dot(normal);
            let d1 = (q.p2 - q.p1).dot(normal);
            let den = d0 - d1;
            if den.abs() <= 1e-12 { [None, None] } else { [valid(d0 / den), None] }
        }
        PathSeg::Cubic(c) => {
            let d0 = (c.p1 - c.p0).dot(normal);
            let d1 = (c.p2 - c.p1).dot(normal);
            let d2 = (c.p3 - c.p2).dot(normal);
            let a = d0 - 2.0 * d1 + d2;
            let b = 2.0 * (d1 - d0);
            let disc = b * b - 4.0 * a * d0;
            if disc < 0.0 {
                return [None, None];
            }
            // `a` is no more than rounding for a cubic that draws a quadratic curve. Neither root loses
            // digits to it: the one it stands for is far away, or not finite.
            let q = -0.5 * (b + disc.sqrt().copysign(b));
            [valid(q / a), valid(d0 / q)]
        }
    }
}

/// If segment `a..b` intersects the closed convex polygon `poly` (at least 3 vertices), returns a
/// point on the segment inside or on `poly`. Zero-area (collinear) polygons are tested against the
/// finite span of their edges instead of unbounded half-planes.
fn segment_in_convex(poly: &[Point], a: Point, b: Point) -> Option<Point> {
    let n = poly.len();
    if n < 3 {
        return None;
    }
    let area2: f64 = (0..n)
        .map(|i| {
            let (p, q) = (poly[i], poly[(i + 1) % n]);
            (p.x - poly[0].x) * (q.y - poly[0].y) - (p.y - poly[0].y) * (q.x - poly[0].x)
        })
        .sum();
    if area2.abs() <= 1e-9 {
        return (0..n).find_map(|i| segment_intersects_segment(a, b, poly[i], poly[(i + 1) % n]));
    }
    let ccw = area2 > 0.0;
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for i in 0..n {
        let p = poly[i];
        let e = poly[(i + 1) % n] - p;
        if e.hypot2() <= 1e-18 {
            continue;
        }
        let inward = if ccw { Vec2::new(-e.y, e.x) } else { Vec2::new(e.y, -e.x) };
        let num = (a - p).dot(inward);
        let den = d.dot(inward);
        if den.abs() <= 1e-12 {
            if num < -1e-9 {
                return None;
            }
        } else {
            let t = -num / den;
            if den > 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 + 1e-9 {
                return None;
            }
        }
    }
    let tm = 0.5 * (t0.clamp(0.0, 1.0) + t1.clamp(0.0, 1.0));
    Some(a + d * tm)
}

fn segment_intersects_segment(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let ab = Line::new(a, b);
    let cd = Line::new(c, d);
    if let Some(x) = PathSeg::Line(cd)
        .intersect_line(ab)
        .into_iter()
        .find(|x| (-1e-9..=1.0 + 1e-9).contains(&x.line_t) && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t))
    {
        return Some(ab.eval(x.line_t.clamp(0.0, 1.0)));
    }
    [a, b]
        .into_iter()
        .find(|&pt| cd.nearest(pt, 1e-9).distance_sq <= 1e-12)
        .or_else(|| [c, d].into_iter().find(|&pt| ab.nearest(pt, 1e-9).distance_sq <= 1e-12))
}

struct SubpathArcLen {
    lens: Vec<f64>,
    prefix: Vec<f64>,
    total: f64,
}

impl SubpathArcLen {
    fn new(segs: &[PathSeg]) -> Self {
        let lens: Vec<f64> = segs.iter().map(|s| segment_length(s, ARCLEN_ACCURACY)).collect();
        let mut prefix = Vec::with_capacity(lens.len() + 1);
        prefix.push(0.0);
        for &len in &lens {
            prefix.push(prefix.last().copied().unwrap_or(0.0) + len);
        }
        let total = prefix.last().copied().unwrap_or(0.0).max(1e-12);
        Self { lens, prefix, total }
    }

    /// The segments' lengths and their sum.
    fn lengths(&self) -> (Vec<f64>, f64) {
        (self.lens.clone(), self.total)
    }
}

/// O(1) prefix-indexed equivalent of [`profile_at`].
fn profile_at_prefix(
    st: &StrokeLayer,
    profile: &WidthProfile,
    segs: &[PathSeg],
    al: &SubpathArcLen,
    closed: bool,
    outlined: bool,
    (i, t): (usize, f64),
) -> (f64, f64) {
    let n = segs.len();
    let before = al.prefix[i];
    let mut w = sample_profile(st, profile, closed, (before + segment_length(&segs[i].subsegment(0.0..t), ARCLEN_ACCURACY)) / al.total);
    let corner = |a: usize, b: usize| (closed || a < b) && kink(&segs[a], &segs[b]);
    let starts = n > 1 && !outlined && corner((i + n - 1) % n, i);
    let ends = n > 1 && !outlined && corner(i, (i + 1) % n);
    let end = if i + 1 == n { 0.0 } else { al.prefix[i + 1] };
    for (is, at) in [(starts, before), (ends, end)] {
        if is {
            let (l, r) = sample_profile(st, profile, closed, at / al.total);
            w = (w.0.max(l), w.1.max(r));
        }
    }
    w
}

struct SubpathCtx<'a> {
    bp: &'a BezPath,
    rule: FillRule,
    segs: &'a [PathSeg],
    closed: bool,
    half: f64,
    full: f64,
    region: Option<bool>,
    squared: bool,
    dash_caps: Option<f64>,
    /// The subpath's corners are tested against the stroke's outline
    /// ([`StrokeLayer::outlines_corners`]), so a point past one ([`StrokeLayer::side_factor`],
    /// [`past_corner`]) is not hit here.
    cornered: bool,
    /// The stroke has a dash pattern.
    dashed: bool,
    /// The pieces of curves left to look at, when every point of a curve that a click is straight
    /// across from counts ([`StrokeLayer::measures_across`]).
    pieces: Option<&'a std::cell::Cell<usize>>,
}

/// The most pieces of curves that one click looks at for the points it is straight across from
/// ([`positions_across`]). Past them only the nearest point of each segment counts.
const MOST_PIECES: usize = 1 << 14;

/// [`MOST_PIECES`] for a line between its ends, where it asks at many points. Each end is tested as a click.
/// The lines around a click near an edge of the fill share as many.
const MOST_PIECES_ALONG: usize = 1 << 18;

/// The most pieces of one curve that one point looks at.
const MOST_PIECES_OF_A_CURVE: usize = 64;

/// The shortest piece of a curve that is halved again, as a share of the curve's parameter range.
const SHORTEST_PIECE: f64 = 1.0 / 4096.0;

/// How far along the path a point may be from a point of the path and still be straight across from it.
const ACROSS: f64 = 1e-6;

/// The most corners of a subpath that one click tests against the stroke's outline.
const MOST_CORNERS: usize = 32;

/// How near a step of the width profile is to a corner, as a fraction of the subpath's length, for the
/// flattened length to place the corner.
const STEP_NEAR: f64 = 0.02;

/// A corner whose outline a click is tested against.
struct NearCorner {
    corner: crate::stroke_geometry::Corner,
    /// The area the corner's miter covers at its widest ([`miter`]).
    spike: Option<[Point; 4]>,
    /// The far ends of the corner's two segments: before the first and after the second.
    far: [Option<FarEnd>; 2],
}

/// Where the outline of a corner stops square at the far end of one of its segments, though the path
/// goes on there.
struct FarEnd {
    at: Point,
    /// How far from `at` the square end can lie across the path's next segment.
    reach: f64,
    /// The path's next segment.
    next: PathSeg,
    /// The corner's other segment, and how far it is painted at its widest.
    other: (PathSeg, f64),
}

impl FarEnd {
    /// The end of `seg` at `at`, where the path goes on with `next` in a turn with the unit tangents
    /// `t_in` and `t_out`. `seg` and `other`, the corner's other segment, each come with how far they
    /// are painted at their widest. `None` where `seg` or `next` is too short to tell this end from its
    /// other one.
    fn new(at: Point, (t_in, t_out): (Vec2, Vec2), (seg, widest): &(PathSeg, f64), other: &(PathSeg, f64), next: PathSeg) -> Option<Self> {
        // The inner sides of the two meet this far out: `widest` over the sine of half their angle.
        let reach = widest / ((1.0 + t_in.dot(t_out)) / 2.0).max(0.0).sqrt();
        let long = |s: &PathSeg| s.start().distance(s.end()) >= reach;
        (long(seg) && long(&next)).then_some(Self { at, reach, next, other: *other })
    }
}

impl NearCorner {
    /// Does the outline of this corner say what is painted within `tol` of `p`? Around a far end it does
    /// not where the path's next segment is nearer, unless the corner's miter or its other segment
    /// reaches there: the outline of the corner at that end does.
    fn holds(&self, p: Point, tol: f64) -> bool {
        let crate::stroke_geometry::Corner::Joint { segs: [a, b], .. } = &self.corner else { return true };
        if self.spike.is_some_and(|spike| in_convex(&spike, p, tol)) {
            return true;
        }
        let away = |seg: &PathSeg| nearest_on(seg, p).distance_sq.sqrt();
        self.far
            .iter()
            .flatten()
            .all(|end| end.at.distance(p) > end.reach || away(&end.next) >= away(a).min(away(b)) - 1e-9 || away(&end.other.0) <= end.other.1 + tol)
    }
}

#[cfg(test)]
thread_local! {
    /// The number of calls of [`nearest_on`] on this thread.
    static SEGMENT_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`nearest_point`], counted in tests.
fn nearest_on(seg: &PathSeg, p: Point) -> craft_geom::kurbo::Nearest {
    #[cfg(test)]
    SEGMENT_CHECKS.with(|checks| checks.set(checks.get() + 1));
    nearest_point(seg, p)
}

/// The nearest point of any of the subpath's segments.
fn nearest_on_path(segs: impl IntoIterator<Item = PathSeg>, p: Point) -> Option<Point> {
    segs.into_iter().map(|seg| seg.eval(nearest_point(&seg, p).t)).min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))
}

/// The point of `seg` nearest to `p`. Close to an end with a handle on it, a curve moves so little that
/// the solver can stop just short of that end; a result as far from `p` as the end itself is the end.
fn nearest_point(seg: &PathSeg, p: Point) -> craft_geom::kurbo::Nearest {
    let mut nearest = seg.nearest(p, 1e-9);
    let end = if nearest.t < 1e-4 {
        Some((0.0, seg.start()))
    } else if nearest.t > 1.0 - 1e-4 {
        Some((1.0, seg.end()))
    } else {
        None
    };
    if let Some((t, at)) = end
        && (at - p).hypot2() <= nearest.distance_sq * (1.0 + 1e-12)
    {
        nearest.t = t;
    }
    nearest
}

#[cfg(test)]
thread_local! {
    /// The number of pieces of curves [`positions_across`] looked at on this thread.
    static PIECE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The positions on `seg` that `p` is straight across from: those where the way to `p` is square to the
/// curve, to within [`ACROSS`]. They are where the distance to `p` stops falling or rising, so where
/// `c(t) - p` and the derivative `c'(t)` have a dot product of 0. That is a polynomial of degree 5, and a
/// piece of it changes sign at most as often as its coefficients in Bernstein form do. A piece where they
/// change sign more than once is halved, down to [`SHORTEST_PIECE`]. It can also touch 0 without changing
/// sign, at the center of the curve's bend. Then it does so where a piece is halved, or turns inside one of
/// the shortest pieces, and positions around it can be listed too. Each piece looked at takes one from
/// `pieces`, and none are looked at once it is used up or after [`MOST_PIECES_OF_A_CURVE`].
fn positions_across(seg: &PathSeg, p: Point, pieces: &std::cell::Cell<usize>) -> Vec<f64> {
    let c = seg.to_cubic();
    let q = [c.p0 - p, c.p1 - p, c.p2 - p, c.p3 - p];
    let e = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2];
    let whole = [
        q[0].dot(e[0]),
        (2.0 * q[0].dot(e[1]) + 3.0 * q[1].dot(e[0])) / 5.0,
        (q[0].dot(e[2]) + 6.0 * q[1].dot(e[1]) + 3.0 * q[2].dot(e[0])) / 10.0,
        (3.0 * q[1].dot(e[2]) + 6.0 * q[2].dot(e[1]) + q[3].dot(e[0])) / 10.0,
        (3.0 * q[2].dot(e[2]) + 2.0 * q[3].dot(e[1])) / 5.0,
        q[3].dot(e[2]),
    ];
    let mut found = Vec::new();
    if whole.iter().any(|v| !v.is_finite()) {
        return found;
    }
    let mut open = vec![(whole, 0.0, 1.0)];
    for _ in 0..MOST_PIECES_OF_A_CURVE {
        let Some((piece, from, to)) = open.pop() else { break };
        let Some(left) = pieces.get().checked_sub(1) else { break };
        pieces.set(left);
        #[cfg(test)]
        PIECE_CHECKS.with(|checks| checks.set(checks.get() + 1));
        let changes = piece.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        if changes > 1 && to - from > SHORTEST_PIECE {
            let ((first, second), middle) = (halved(&piece), 0.5 * (from + to));
            open.push((second, middle, to));
            open.push((first, from, middle));
            found.push(middle);
        } else if changes_sign(&piece) {
            found.push(sign_change(piece, from, to));
        } else if changes > 1 {
            found.push(turn(piece, from, to));
        }
    }
    // Not every middle and turn is a 0. At a cusp the derivative is 0 in every direction, and `p` need not
    // be across from it.
    found.retain(|&t| (p - seg.eval(t)).dot(tangent(seg, t)).abs() <= ACROSS);
    found.sort_by(f64::total_cmp);
    found.dedup_by(|a, b| *a - *b <= 1e-9);
    found
}

/// Does the polynomial with the Bernstein coefficients `c` have another sign at its start than at its
/// end? 0 counts as positive, so that a zero where two pieces meet counts in one of them.
fn changes_sign(c: &[f64; 6]) -> bool {
    (c[0] < 0.0) != (c[5] < 0.0)
}

/// The two halves of the polynomial with the Bernstein coefficients `c`.
fn halved(c: &[f64; 6]) -> ([f64; 6], [f64; 6]) {
    let (mut first, mut second, mut row) = (*c, *c, *c);
    for (k, first) in first.iter_mut().enumerate().skip(1) {
        row = std::array::from_fn(|i| if i + k < 6 { 0.5 * (row[i] + row[i + 1]) } else { row[i] });
        *first = row[0];
        second[5 - k] = row[5 - k];
    }
    (first, second)
}

/// Where between `from` and `to` the polynomial with the Bernstein coefficients `c` there changes sign,
/// which it does between them ([`changes_sign`]).
fn sign_change(mut c: [f64; 6], mut from: f64, mut to: f64) -> f64 {
    for _ in 0..48 {
        let ((first, second), middle) = (halved(&c), 0.5 * (from + to));
        if changes_sign(&first) {
            (c, to) = (first, middle);
        } else {
            (c, from) = (second, middle);
        }
    }
    0.5 * (from + to)
}

/// Where between `from` and `to`, a piece no longer than [`SHORTEST_PIECE`], the polynomial with the
/// Bernstein coefficients `c` there stops falling or rising.
fn turn(mut c: [f64; 6], mut from: f64, mut to: f64) -> f64 {
    let falls = c[1] < c[0];
    for _ in 0..24 {
        let ((first, second), middle) = (halved(&c), 0.5 * (from + to));
        if (first[5] < first[4]) == falls {
            (c, from) = (second, middle);
        } else {
            (c, to) = (first, middle);
        }
    }
    0.5 * (from + to)
}

/// How far `p` is outside what a stroke with a width profile paints straight across from segment `i` of
/// the subpath `segs`, or less than 0 inside it: the least over the points of the segment that `p` is
/// straight across from ([`positions_across`]), or infinity when none is within `full` and `tol`. The nearest
/// point alone does not tell: where a curve bends back, a wide part of it can paint past a narrow one that
/// is nearer. The stroke paints everything straight across from each point of the path out to its width
/// there, `half` times the factor of `p`'s side from `widths`. At an open end, `p` within `tol` past the
/// end counts too. Points past a corner that the stroke's outline decides ([`past_corner`]) are left out.
/// The first tuple tells whether the subpath is closed, whether its corners are tested against the outline
/// and whether the stroke is dashed.
fn gap_across(
    segs: &[PathSeg],
    (closed, cornered, dashed): (bool, bool, bool),
    (half, full, tol): (f64, f64, f64),
    (i, p): (usize, Point),
    widths: &impl Fn((usize, f64)) -> (f64, f64),
    pieces: &std::cell::Cell<usize>,
) -> f64 {
    let seg = &segs[i];
    // An end counts by itself: rounding can put `p` just past both of the curves that meet there.
    let ends = [(0.0, true), (1.0, false)].into_iter().filter_map(|(t, at_start)| {
        let most = if across(segs, closed, i, at_start).is_none() { tol.max(ACROSS) } else { ACROSS };
        (past_end(seg, at_start, p).abs() <= most).then_some(t)
    });
    let between = positions_across(seg, p, pieces);
    let gap_at = |t: f64| {
        let (v, tn) = (p - seg.eval(t), tangent(seg, t));
        let d = v.hypot();
        if d > full + tol {
            return None;
        }
        let (l, r) = widths((i, t));
        let own = if v.dot(Vec2::new(tn.y, -tn.x)) >= 0.0 { l } else { r };
        let gap = d - half * own.max(0.0);
        let outlined = gap <= tol && cornered && past_corner(segs, (closed, dashed), (i, t), p, d);
        (!outlined).then_some(gap)
    };
    ends.chain(between).filter_map(gap_at).fold(f64::INFINITY, f64::min)
}

/// Whether `t`, a position on a segment, is its start (`Some(true)`), its end (`Some(false)`) or
/// between them.
fn end_at(t: f64) -> Option<bool> {
    if t <= 1e-9 { Some(true) } else { (t >= 1.0 - 1e-9).then_some(false) }
}

/// The segment of `segs`, a subpath (`closed`: a closed one), that meets segment `i` at its start
/// (`at_start`) or its end, and whether the two meet at a corner. The one segment of a closed subpath
/// meets itself. `None` at an end of an open subpath.
fn across(segs: &[PathSeg], closed: bool, i: usize, at_start: bool) -> Option<(usize, bool)> {
    let n = segs.len();
    let other = if at_start { (i > 0 || closed).then_some((i + n - 1) % n) } else { (i + 1 < n || closed).then_some((i + 1) % n) }?;
    let (a, b) = if at_start { (other, i) } else { (i, other) };
    Some((other, kink(&segs[a], &segs[b])))
}

/// The other segment of `segs`, a subpath (`closed`: a closed one), that meets segment `i` at a corner
/// at its start (`at_start`) or its end.
fn across_corner(segs: &[PathSeg], closed: bool, i: usize, at_start: bool) -> Option<usize> {
    across(segs, closed, i, at_start).filter(|&(other, corner)| corner && other != i).map(|(other, _)| other)
}

/// Does a stroke reaching up to `side` from `seg` paint nothing past the ends of `seg`, so that a point
/// nearest to one of them and past it is painted by something else? On a curve that bends more tightly
/// ([`gentle`]) the stroke can fold back to there, but not on a straight one with a handle on its end
/// point.
fn stops_square(seg: &PathSeg, side: f64) -> bool {
    matches!(seg, PathSeg::Line(_)) || gentle(seg, side) || is_straight(seg)
}

/// Does `seg` run straight on from its start to its end: do its control points follow one another in one
/// direction, with a handle on an end point adding none?
fn is_straight(seg: &PathSeg) -> bool {
    let c = seg.to_cubic();
    let mut moves = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2].into_iter().filter(|d| d.hypot() > 0.0);
    let Some(first) = moves.next() else { return true };
    moves.all(|d| first.dot(d) > 0.0 && first.cross(d).abs() <= 1e-9 * first.hypot() * d.hypot())
}

/// How many times [`folds_to`] halves a curve.
const FOLD_DEPTH: u32 = 12;

/// Can a stroke reaching up to `side` from `seg` paint within `tol` of `p`, a point past the start
/// (`at_start`) or the end of `seg` and nearest to it there? The stroke paints the points straight across
/// from each point of `seg`, and on a curve that bends more tightly than `side` those can reach back past
/// its ends. A negative `tol` leaves out what the end itself paints straight across from it.
fn folds_to(seg: &PathSeg, at_start: bool, p: Point, side: f64, tol: f64) -> bool {
    !stops_square(seg, side) && piece_folds_to(&seg.to_cubic(), at_start, p, (side + tol.max(0.0), tol), FOLD_DEPTH)
}

/// [`folds_to`] for the piece `c` of the curve, halved up to `depth` times, with `reach` the farthest
/// from `c` that counts. How far a point of `c` is ahead of `p`, along the curve there, says whether it is
/// straight across from `p`: within `tol`. That distance times the speed of the curve is a polynomial, and
/// its Bernstein coefficients bound it. A piece all of which is ahead of `p` or behind it does not paint
/// `p`. One that is wholly within `reach` and passes from ahead to behind does. The shortest pieces count
/// when they pass from ahead to behind within `reach`.
fn piece_folds_to(c: &CubicBez, at_start: bool, p: Point, (reach, tol): (f64, f64), depth: u32) -> bool {
    let hull = Rect::from_points(c.p0, c.p1).union(Rect::from_points(c.p2, c.p3));
    let apart = Vec2::new((hull.x0 - p.x).max(p.x - hull.x1).max(0.0), (hull.y0 - p.y).max(p.y - hull.y1).max(0.0));
    if apart.hypot() > reach {
        return false;
    }
    // At the end of the curve `p` is ahead and the curve behind it.
    let sign = if at_start { 1.0 } else { -1.0 };
    let from = [c.p0, c.p1, c.p2, c.p3].map(|at| (at - p) * sign);
    let moves = [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2];
    let moving = |d: &&Vec2| d.hypot() > 0.0;
    let (Some(first), Some(last)) = (moves.iter().find(moving), moves.iter().rfind(moving)) else { return false };
    let ahead = |i: usize, j: usize| from[i].dot(moves[j]);
    // The curve's cubic from `p` times the quadratic of its direction, a third of its derivative.
    let coefficients = [
        ahead(0, 0),
        (3.0 * ahead(1, 0) + 2.0 * ahead(0, 1)) / 5.0,
        (3.0 * ahead(2, 0) + 6.0 * ahead(1, 1) + ahead(0, 2)) / 10.0,
        (ahead(3, 0) + 6.0 * ahead(2, 1) + 3.0 * ahead(1, 2)) / 10.0,
        (2.0 * ahead(3, 1) + 3.0 * ahead(2, 2)) / 5.0,
        ahead(3, 2),
    ];
    let least = coefficients.into_iter().fold(f64::INFINITY, f64::min);
    let most = coefficients.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let fastest = moves.iter().map(|d| d.hypot()).fold(0.0, f64::max);
    // An end of the piece can be exactly straight across from `p`, so 0 is neither ahead nor behind.
    if least > tol.max(0.0) * fastest || most < -tol.abs() * fastest {
        return false;
    }
    let (a, b) = (from[0].dot(unit(*first)), from[3].dot(unit(*last)));
    let passes = a.min(b) <= tol && a.max(b) >= -tol.abs();
    let farthest = from.iter().map(|v| v.hypot()).fold(0.0, f64::max);
    if passes && farthest <= reach {
        return true;
    }
    if depth == 0 {
        // A piece of a long curve can still run out of `reach`: only the point straight across counts.
        let t = if a == b { 0.5 } else { (a / (a - b)).clamp(0.0, 1.0) };
        return passes && c.eval(t).distance(p) <= reach;
    }
    let (a, b) = c.subdivide();
    piece_folds_to(&a, at_start, p, (reach, tol), depth - 1) || piece_folds_to(&b, at_start, p, (reach, tol), depth - 1)
}

/// Points of `line` straight across from `seg` within `side` of it, up to three for each stretch of `seg`
/// that comes that near: the nearest one, and one on either side of it. Away from the crossings, the nearest
/// one is where the points across from the stretch turn back along the line. It is at the edge of what the
/// stretch paints there, where rounding decides whether [`folds_to`] finds it. The other two are inside.
fn points_across(seg: &PathSeg, line: Line, side: f64) -> Vec<Point> {
    const PIECES: u32 = 32;
    let (along, len) = (unit(line.p1 - line.p0), line.p0.distance(line.p1));
    // How far the line is straight across from the point of `seg` at `t`, and where it is there.
    let across = |t: f64| {
        let (at, tn) = (seg.eval(t), tangent(seg, t));
        let n = Vec2::new(-tn.y, tn.x);
        let out = (line.p0 - at).cross(along) / n.cross(along);
        let p = at + n * out;
        let on_line = out.is_finite() && (0.0..=len).contains(&(p - line.p0).dot(along));
        (if on_line { out.abs() } else { f64::INFINITY }, p)
    };
    let at = |k: u32| f64::from(k) / f64::from(PIECES);
    let steps: Vec<(f64, Point)> = (0..=PIECES).map(|k| across(at(k))).collect();
    let mut points = vec![];
    for (k, &(d, p)) in (0..=PIECES).zip(&steps) {
        let (before, after) = (k.saturating_sub(1), (k + 1).min(PIECES));
        let nearer = |k: u32| steps.get(k as usize).is_some_and(|step| step.0 < d);
        if d.is_infinite() || nearer(before) || nearer(after) {
            continue;
        }
        // The nearest point between the two steps beside this one.
        let (mut best, mut best_t, mut from, mut to) = ((d, p), at(k), at(before), at(after));
        for _ in 0..32 {
            let third = (to - from) / 3.0;
            let (a, b) = (across(from + third), across(to - third));
            for (found, t) in [(a, from + third), (b, to - third)] {
                if found.0 < best.0 {
                    (best, best_t) = (found, t);
                }
            }
            if a.0 < b.0 {
                to -= third;
            } else {
                from += third;
            }
        }
        if best.0 > side {
            continue;
        }
        points.push(best.1);
        // Half as far from the nearest point as a place that is still within `side`.
        let within = |d: f64| d.is_finite() && d <= side;
        for end in [at(before), at(after)] {
            let mut off = end - best_t;
            for _ in 0..32 {
                if within(across(best_t + off).0) {
                    break;
                }
                off /= 2.0;
            }
            let (d, p) = across(best_t + off / 2.0);
            if within(d) {
                points.push(p);
            }
        }
    }
    points
}

/// How far `p` is past the start (`at_start`) or the end of `seg`, along the path.
fn past_end(seg: &PathSeg, at_start: bool, p: Point) -> f64 {
    if at_start { (seg.start() - p).dot(tangent(seg, 0.0)) } else { (p - seg.end()).dot(tangent(seg, 1.0)) }
}

/// Is `p`, whose nearest point on segment `i` of the subpath `segs` (`closed`: a closed one) is at `t`
/// and `d` away, more than `tol` past an end where the path runs on without a corner, and nearer to the
/// segment it runs on along? Then that segment, or the corner or cap after it, says what the stroke
/// paints there. A stroke that reaches `full` at its widest can fold back past the joint on a curve
/// that bends tightly, and then `p` is not past it.
fn past_smooth_joint(segs: &[PathSeg], closed: bool, full: f64, (i, t): (usize, f64), p: Point, (d, tol): (f64, f64)) -> bool {
    let Some(at_start) = end_at(t) else { return false };
    let Some((other, false)) = across(segs, closed, i, at_start) else { return false };
    past_end(&segs[i], at_start, p) > tol
        && stops_square(&segs[i], full)
        && stops_square(&segs[other], full)
        && nearest_on(&segs[other], p).distance_sq.sqrt() < d - 1e-9
}

/// Is `p`, whose nearest point on segment `i` of the subpath `segs` is at `t` and `d` away, past a
/// corner at an end of that segment: past the end itself, or nearer to the segment across the corner?
/// There the join says what the stroke paints and not the segment's own width. Past an open end of the
/// path the cap does. A stroke with dashes (`dashed`) can start or end one square at the corner, so
/// there only the end itself is past it.
fn past_corner(segs: &[PathSeg], (closed, dashed): (bool, bool), (i, t): (usize, f64), p: Point, d: f64) -> bool {
    if !closed && ((i == 0 && t <= 1e-9) || (i + 1 == segs.len() && t >= 1.0 - 1e-9)) {
        return false;
    }
    [true, false].into_iter().any(|at_start| {
        across_corner(segs, closed, i, at_start).is_some_and(|other| {
            let at_end = if at_start { t <= 1e-9 } else { t >= 1.0 - 1e-9 };
            at_end || !dashed && nearest_on(&segs[other], p).distance_sq.sqrt() < d - 1e-9
        })
    })
}

/// Where the corner of a closed path of one curve can change what a stroke with a width profile
/// paints. Elsewhere the width at the nearest point of the curve says what it paints.
struct LoopCorner {
    at: Point,
    /// The two halves of the curve. The first starts and the second ends at the corner.
    halves: [PathSeg; 2],
    /// How far the stroke reaches from the curve at its widest.
    full: f64,
    /// How far the join reaches from the corner.
    join: f64,
    /// The stroke's edges can fold back beside the curve, where it turns too tightly for them. Then
    /// one part of the stroke can paint past another anywhere along the curve.
    folds: bool,
}

impl LoopCorner {
    fn new(st: &StrokeLayer, seg: &PathSeg, full: f64) -> Self {
        let at = seg.start();
        let tip = (st.join == LineJoin::Miter).then(|| miter(at, tangent(seg, 1.0), tangent(seg, 0.0), full, st.miter_limit)).flatten();
        let halves = [seg.subsegment(0.0..0.5), seg.subsegment(0.5..1.0)];
        let quarters = halves.into_iter().flat_map(|half| [half.subsegment(0.0..0.5), half.subsegment(0.5..1.0)]);
        let folds = quarters.into_iter().any(|quarter| !gentle(&quarter, full));
        Self { at, halves, full, join: tip.map_or(full, |[_, tip, _]| at.distance(tip)), folds }
    }

    /// Can the join, or the half of the curve that is farther from `p`, paint within `tol` of `p`?
    /// All either of them paints is inside this area. Where the farther half is nearest at the middle
    /// of the curve, `p` is beside the curve, not at the corner, unless the stroke folds there.
    fn holds(&self, p: Point, tol: f64) -> bool {
        if self.at.distance(p) <= self.join + tol {
            return true;
        }
        let [first, second] = self.halves.map(|half| half.nearest(p, 1e-9));
        if self.folds {
            return first.distance_sq.min(second.distance_sq).sqrt() <= self.full + tol;
        }
        let (farther, at_middle) = if first.distance_sq <= second.distance_sq { (second, second.t <= 1e-9) } else { (first, first.t >= 1.0 - 1e-9) };
        !at_middle && farther.distance_sq.sqrt() <= self.full + tol
    }
}

impl SubpathCtx<'_> {
    fn on_side(&self, p: Point, d: f64) -> bool {
        self.region.is_none_or(|inside| d <= 0.0 || fill_contains(self.bp, self.rule, p) == inside)
    }

    /// Segment-local hit check for `self.segs[i]` at `p` (O(1) with cached prefix arc-lengths).
    fn hits_seg(&self, stroke: &StrokeLayer, i: usize, p: Point, arclen: &mut Option<SubpathArcLen>) -> bool {
        let nr = nearest_point(&self.segs[i], p);
        let d = nr.distance_sq.sqrt();
        if d > self.full {
            return false;
        }
        let al_ref = if self.dash_caps.is_none() && stroke.profile.is_some() {
            Some(&*arclen.get_or_insert_with(|| SubpathArcLen::new(self.segs)))
        } else {
            None
        };
        self.hits_seg_nr(stroke, i, p, nr, d, al_ref)
    }

    fn hits_seg_with(&self, stroke: &StrokeLayer, i: usize, p: Point, al: Option<&SubpathArcLen>) -> bool {
        let nr = nearest_point(&self.segs[i], p);
        let d = nr.distance_sq.sqrt();
        if d > self.full {
            return false;
        }
        self.hits_seg_nr(stroke, i, p, nr, d, al)
    }

    /// Does the stroke paint `p` beside segment `i`: at its nearest point `nr`, `d` away, or at another
    /// one that `p` is straight across from?
    fn hits_seg_nr(&self, stroke: &StrokeLayer, i: usize, p: Point, nr: craft_geom::kurbo::Nearest, d: f64, al: Option<&SubpathArcLen>) -> bool {
        self.hits_nearest(stroke, i, p, nr, d, al) || al.is_some_and(|al| self.gap_across(stroke, i, p, al) <= 0.0 && self.on_side(p, f64::INFINITY))
    }

    /// [`gap_across`] for segment `i`, or infinity where its nearest point to `p` tells what is painted.
    fn gap_across(&self, stroke: &StrokeLayer, i: usize, p: Point, al: &SubpathArcLen) -> f64 {
        let (Some(pieces), Some(pr)) = (self.pieces, &stroke.profile) else { return f64::INFINITY };
        if stops_square(&self.segs[i], self.full) {
            return f64::INFINITY;
        }
        let widths = |at: (usize, f64)| profile_at_prefix(stroke, pr, self.segs, al, self.closed, true, at);
        gap_across(self.segs, (self.closed, self.cornered, self.dashed), (self.half, self.full, 0.0), (i, p), &widths, pieces)
    }

    fn hits_nearest(&self, stroke: &StrokeLayer, i: usize, p: Point, nr: craft_geom::kurbo::Nearest, d: f64, al: Option<&SubpathArcLen>) -> bool {
        if self.dash_caps.is_none() && stroke.stops_before(self.segs, self.closed, self.full, (i, nr.t), p, (d, 0.0)) {
            return false;
        }
        let factor = if self.dash_caps.is_some() {
            self.full / self.half.max(1e-12)
        } else if let (Some(pr), Some(al)) = (&stroke.profile, al) {
            let widths = profile_at_prefix(stroke, pr, self.segs, al, self.closed, self.cornered, (i, nr.t));
            stroke.side_factor(self.segs, (self.closed, self.cornered), (self.full, 0.0), (i, nr.t), p, widths)
        } else {
            1.0
        };
        d <= self.half * factor.max(0.0)
            && self.on_side(p, d)
            && (!self.squared || stroke.paints_at_end(self.segs, self.closed, (i, nr.t), p, self.half, 0.0))
            && !self.past_corner((i, nr.t), p, d)
    }

    /// Does the outline of a corner decide whether the stroke paints `p` ([`past_corner`])?
    fn past_corner(&self, at: (usize, f64), p: Point, d: f64) -> bool {
        self.cornered && d > 0.0 && past_corner(self.segs, (self.closed, self.dashed), at, p, d)
    }
}

/// Map a path-fraction interval `[lo, hi]` into one or two unshifted profile intervals when a
/// closed stroke has a non-zero `profile_start` (`ps`).
fn shifted_ranges(lo: f64, hi: f64, ps: f64) -> [Option<(f64, f64)>; 2] {
    let lo = lo.clamp(0.0, 1.0);
    let hi = hi.clamp(0.0, 1.0);
    if ps == 0.0 || hi < lo {
        return [Some((lo, hi)), None];
    }
    let len = (hi - lo).clamp(0.0, 1.0);
    let mut a = (lo - ps).rem_euclid(1.0);
    if a >= 1.0 - 1e-12 {
        a = 0.0;
    }
    if a + len <= 1.0 + 1e-12 { [Some((a, (a + len).min(1.0))), None] } else { [Some((a, 1.0)), Some((0.0, (a + len - 1.0).clamp(0.0, 1.0)))] }
}

/// Check step discontinuities of `pr` in `[fa, fb]` on segment `i` (including constant-position drags
/// resting directly on a step face), using the same `1e-9` step grouping as `WidthProfile::around`.
fn profile_step_hits_line(
    sub: &SubpathCtx<'_>,
    pr: &WidthProfile,
    ps: f64,
    (i, is_left): (usize, bool),
    (fa, fb): (f64, f64),
    (ya, yb): (f64, f64),
    (qa, qb): (Point, Point),
) -> bool {
    let (f_lo, f_hi) = (fa.min(fb), fa.max(fb));
    let has_span = (fb - fa).abs() > 1e-12;
    let past_corner = |p: Point, d: f64| sub.past_corner((i, nearest_point(&sub.segs[i], p).t), p, d);
    let check_step = |pf: f64, bf: f64, af: f64| {
        let step_w = sub.half * bf.max(af).max(0.0);
        if has_span {
            if pf >= f_lo && pf <= f_hi {
                let lam = ((pf - fa) / (fb - fa)).clamp(0.0, 1.0);
                let pt = qa.lerp(qb, lam);
                let y_at_t = ya + (yb - ya) * lam;
                return y_at_t <= step_w && sub.on_side(pt, y_at_t) && !past_corner(pt, y_at_t);
            }
        } else if (pf - 0.5 * (fa + fb)).abs() <= 1e-12 {
            let (y_near, pt_near) = if ya <= yb { (ya, qa) } else { (yb, qb) };
            return y_near <= step_w && sub.on_side(pt_near, y_near) && !past_corner(pt_near, y_near);
        }
        false
    };
    if sub.closed && ps > 0.0 && ps >= f_lo - 1e-12 && ps <= f_hi + 1e-12 {
        let ((bl, br), (al, ar)) = pr.seam_limits();
        let (bf, af) = if is_left { (bl, al) } else { (br, ar) };
        if (bf - af).abs() > 1e-12 && check_step(ps, bf, af) {
            return true;
        }
    }
    let pts = &pr.points;
    for (r0, r1) in shifted_ranges(f_lo, f_hi, ps).into_iter().flatten() {
        let mut k = pts.partition_point(|q| q.0.clamp(0.0, 1.0) < r0 - 1e-9);
        if k < pts.len() {
            while k > 0 && (pts[k].0 - pts[k - 1].0).abs() <= 1e-9 {
                k -= 1;
            }
        }
        while k < pts.len() {
            let t_step = pts[k].0.clamp(0.0, 1.0);
            if t_step > r1 + 1e-9 {
                break;
            }
            let mut end_k = k;
            while end_k + 1 < pts.len() && (pts[end_k + 1].0 - pts[k].0).abs() <= 1e-9 {
                end_k += 1;
            }
            if end_k > k && !(sub.closed && ps > 0.0 && (t_step <= 1e-9 || t_step >= 1.0 - 1e-9)) {
                let pf = StrokeLayer::shift_path_t(t_step, ps);
                let bf = if is_left { pts[k].1 } else { pts[k].2 };
                let af = if is_left { pts[end_k].1 } else { pts[end_k].2 };
                if check_step(pf, bf, af) {
                    return true;
                }
            }
            k = end_k + 1;
        }
    }
    false
}

fn profile_max_on_range(pr: &WidthProfile, lo: f64, hi: f64) -> f64 {
    let (l0, r0) = pr.at(lo);
    let (l1, r1) = pr.at(hi);
    let mut max_f = l0.max(r0).max(l1.max(r1)).max(0.0);
    let pts = &pr.points;
    let start = pts.partition_point(|q| q.0.clamp(0.0, 1.0) < lo);
    for &(t, l, r) in &pts[start..] {
        let t = t.clamp(0.0, 1.0);
        if t > hi {
            break;
        }
        max_f = max_f.max(l).max(r);
    }
    max_f
}

fn clip_segment_to_rect(a: Point, b: Point, r: Rect) -> Option<(Point, Point)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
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
            if t0 > t1 {
                return None;
            }
        }
    }
    Some((a + d * t0, a + d * t1))
}

fn segment_meets_rect(a: Point, b: Point, r: Rect) -> bool {
    clip_segment_to_rect(a, b, r).is_some()
}

/// How many symbol instances [`crate::Node::has_slanted_stroke_corners`] looks into for one object
/// before it answers yes without looking further.
pub const SLANT_INSTANCES: usize = 4096;

impl crate::Node {
    /// Does a visible stroke of this object, of an object in it or of an object in a symbol
    /// instance's art from `symbols`, placed by `a`, stop at the corners of a segment at a slant
    /// ([`Appearance::has_slanted_stroke_corners`])? The strokes of a group or layer without a
    /// clipping path count along the paths and compound paths in it, which they paint along
    /// ([`crate::Node::painted_by_container`]). Past [`SLANT_INSTANCES`] instances it answers yes.
    pub fn has_slanted_stroke_corners(&self, symbols: &crate::SymbolBoxes, a: craft_geom::Affine) -> bool {
        self.slanted_corners(symbols, a, &std::cell::Cell::new(SLANT_INSTANCES), &[])
    }

    /// [`Self::has_slanted_stroke_corners`] with `left` instances still to look into, and the
    /// appearances of the groups and layers around this object whose strokes paint along it in
    /// `around`.
    fn slanted_corners(&self, symbols: &crate::SymbolBoxes, a: craft_geom::Affine, left: &std::cell::Cell<usize>, around: &[&Appearance]) -> bool {
        if let crate::NodeKind::SymbolInstance { symbol, xf } = &self.kind {
            let Some(l) = left.get().checked_sub(1) else { return true };
            left.set(l);
            return symbols.measure_art(symbol, |art| art.slanted_corners(symbols, a * *xf, left, &[])).unwrap_or(false);
        }
        let slanted = |ap: &Appearance| ap.has_cornered_stroke() && self.stroke_path().is_some_and(|bp| ap.has_slanted_stroke_corners(&bp, a));
        let shaped = matches!(self.kind, crate::NodeKind::Path { .. } | crate::NodeKind::Compound { .. });
        if slanted(&self.appearance) || shaped && around.iter().any(|ap| slanted(ap)) {
            return true;
        }
        let plain =
            matches!(self.kind, crate::NodeKind::Group { clip: false, .. } | crate::NodeKind::Layer { clip: false, .. }) && !self.is_compound_shape();
        let mut inner: Vec<&Appearance> = if plain { around.to_vec() } else { vec![] };
        if plain && self.appearance.has_cornered_stroke() {
            inner.push(&self.appearance);
        }
        self.children().is_some_and(|c| c.iter().any(|c| c.slanted_corners(symbols, a, left, &inner)))
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{PathData, shapes};
    use vectorcraft_color::{Color, ContourCorners, ContourDirection, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    use super::*;
    use crate::{Arrowhead, Document, Node, StrokeAlign, hit};

    fn stroke(width: f64, f: impl FnOnce(&mut StrokeLayer)) -> StrokeLayer {
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), width);
        f(&mut st);
        st
    }

    fn line() -> BezPath {
        shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)).to_bezpath()
    }

    /// A thin triangle whose 22.6° apex at (100, 20) miters about 5 times half the weight out.
    fn triangle() -> BezPath {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.line_to((100.0, 20.0));
        bp.line_to((0.0, 40.0));
        bp.close_path();
        bp
    }

    fn square() -> BezPath {
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath()
    }

    #[test]
    fn a_bigger_arrowhead_grows_the_bounds() {
        let l = line();
        let b = l.bounding_box();
        let at = |scale: f64| {
            stroke(2.0, |s| {
                s.join = LineJoin::Round;
                s.end_arrow = Some(Arrowhead::Triangle);
                s.arrow_scale = (100.0, scale);
            })
        };
        let (small, big) = (at(100.0).bounds_on(&l, b), at(300.0).bounds_on(&l, b));
        // The triangle straddles its path end in Extend mode and ends exactly on it in Tip mode.
        assert_eq!(small, Rect::new(0.0, -4.0, 104.0, 4.0));
        assert_eq!(big, Rect::new(0.0, -12.0, 112.0, 12.0));
        let mut tip = at(300.0);
        tip.arrow_align = ArrowAlign::Tip;
        assert_eq!(tip.bounds_on(&l, b), Rect::new(0.0, -12.0, 100.0, 12.0));
        // The start has no head.
        assert_eq!(at(300.0).head_reach(false), 0.0);
    }

    /// A stroke that names the subpath of its end arrowhead draws, bounds and hits the head there
    /// and not on the path's last subpath.
    #[test]
    fn a_named_end_arrow_subpath_moves_the_head_its_bounds_and_its_hits() {
        let mut two = line();
        two.extend(shapes::line(Point::new(0.0, 50.0), Point::new(60.0, 50.0)).to_bezpath());
        let b = two.bounding_box();
        let st = stroke(2.0, |s| {
            s.end_arrow = Some(Arrowhead::Triangle);
            s.arrow_scale = (100.0, 300.0);
            s.end_arrow_subpath = Some(0);
        });
        let tips: Vec<f64> = crate::arrow::stroke_pieces(&two, &st).heads.iter().map(|h| h.tip.y).collect();
        assert_eq!(tips, vec![0.0]);
        let bounds = st.bounds_on(&two, b);
        assert!((bounds.x1 - 112.0).abs() < 1e-9 && (bounds.y1 - 51.0).abs() < 1e-9, "{bounds:?}");
        assert!(st.hits(&two, FillRule::NonZero, Point::new(110.0, 0.0), 0.1));
        assert!(!st.hits(&two, FillRule::NonZero, Point::new(70.0, 50.0), 0.1));
    }

    /// An open arrow at the start of a line, its tip on the start point: the box ends where the
    /// head's barbs end, with no room left in front of the tip (#10225).
    #[test]
    fn an_open_tip_aligned_arrowhead_adds_no_room_in_front_of_its_tip() {
        let l = line();
        let b = l.bounding_box();
        let st = stroke(1.0, |s| {
            s.start_arrow = Some(Arrowhead::ArrowOpen);
            s.arrow_align = ArrowAlign::Tip;
            s.arrow_scale = (300.0, 100.0);
        });
        let bounds = st.bounds_on(&l, b);
        // The barbs reach back along the line from the tip, and at most the line's weight past it.
        assert!(bounds.x0 <= 0.0 && bounds.x0 >= -st.width, "{bounds:?}");
        assert!(bounds.y0 < -st.width && bounds.y1 > st.width, "the barbs spread wider than the line: {bounds:?}");
        assert_eq!(bounds.x1, b.x1, "the end has no head and a butt cap");
    }

    /// A Tip-aligned arrowhead shortens the line, and the projecting cap sits on the shortened end:
    /// the box takes in that cap's corners, and not the corners a cap on the path's own end would have.
    #[test]
    fn projecting_caps_under_tip_aligned_arrowheads_sit_on_the_shortened_ends() {
        let l = line();
        let b = l.bounding_box();
        let st = stroke(10.0, |s| {
            s.cap = LineCap::Square;
            s.join = LineJoin::Bevel;
            s.end_arrow = Some(Arrowhead::Triangle);
            s.arrow_align = ArrowAlign::Tip;
        });
        let pieces = crate::arrow::stroke_pieces(&l, &st);
        let segs = drawn(pieces.line.elements());
        let [_, (at, dir)] = ends(&segs).unwrap_or_else(|| panic!("the arrowhead covers the whole line"));
        assert!(at.x < 95.0 && (dir.x - 1.0).abs() < 1e-9, "{at:?} {dir:?}");
        let bounds = st.bounds_on(&l, b);
        let n = Vec2::new(-dir.y, dir.x) * 5.0;
        for corner in [at + dir * 5.0 + n, at + dir * 5.0 - n] {
            assert!(bounds.inflate(1e-9, 1e-9).contains(corner), "{corner:?} outside {bounds:?}");
        }
        // Nothing is painted right of the head's tip at x = 100; a cap on the path's own end would
        // reach to x = 105.
        let head = pieces.heads.iter().map(|h| h.outline.bounding_box()).reduce(|a, h| a.union(h));
        assert_eq!(head.map(|h| h.x1), Some(100.0));
        assert_eq!(bounds.x1, 100.0, "{bounds:?}");
        // The start has no head, and its cap projects 5 in front of it.
        assert_eq!(bounds.x0, -5.0, "{bounds:?}");
    }

    /// A closed lone anchor in a path that ends open is painted as a dot at the whole path's reach,
    /// so the box takes it in when a Tip-aligned arrowhead moves the start cap off that anchor.
    #[test]
    fn closed_lone_anchors_keep_their_dot_under_tip_aligned_arrowheads() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p.move_to((0.0, 0.0));
        p.close_path();
        p.move_to((110.0, 0.0));
        p.line_to((120.0, 0.0));
        let st = stroke(10.0, |s| {
            s.cap = LineCap::Square;
            s.join = LineJoin::Bevel;
            s.align = StrokeAlign::Inside;
            s.start_arrow = Some(Arrowhead::Triangle);
            s.arrow_align = ArrowAlign::Tip;
        });
        let bounds = st.bounds_on(&p, p.bounding_box());
        assert_eq!(bounds.x0, -5.0, "the lone anchor's square dot reaches 5 left of it: {bounds:?}");
    }

    #[test]
    fn rectangles_keep_exact_bounds_and_sharp_corners_spike_up_to_the_limit() {
        let sq = square();
        let b = sq.bounding_box();
        let st = stroke(4.0, |_| {});
        assert_eq!(st.bounds_on(&sq, b), b.inflate(2.0, 2.0), "right-angle miters stay in the box");
        // A sharp spike: a thin triangle's apex miters far out unless the limit bevels it.
        let tri = triangle();
        let tb = tri.bounding_box();
        let spiked = st.bounds_on(&tri, tb);
        assert!(spiked.x1 > 100.0 + 10.0, "{spiked:?}");
        let mut low = st.clone();
        low.miter_limit = 2.0;
        assert!(low.bounds_on(&tri, tb).x1 <= 100.0 + 2.0 + 1e-9, "beveled");
        // Projecting caps reach past the ends; inside strokes stay in.
        let l = line();
        let cap = stroke(4.0, |s| s.cap = LineCap::Square).bounds_on(&l, l.bounding_box());
        assert_eq!((cap.x0, cap.x1, cap.y1), (-2.0, 102.0, 2.0));
        assert_eq!(stroke(4.0, |s| s.align = StrokeAlign::Inside).bounds_on(&sq, b), b);
        assert_eq!(stroke(4.0, |s| s.align = StrokeAlign::Outside).bounds_on(&sq, b), b.inflate(4.0, 4.0));
    }

    #[test]
    fn a_bevel_stops_at_the_corners_of_the_segments_it_joins() {
        // A 40 × 100 pt triangle stroked 20 pt: a miter limit of 2 or a bevel join bevels its
        // 22.6° tip at (20, 0), so the stroke reaches 10 · 20 / √10400 pt above it, not 10 pt.
        let mut tri = BezPath::new();
        tri.move_to((0.0, 100.0));
        tri.line_to((20.0, 0.0));
        tri.line_to((40.0, 100.0));
        tri.close_path();
        let tb = tri.bounding_box();
        let (top, side) = (-200.0 / 10400.0_f64.sqrt(), 1000.0 / 10400.0_f64.sqrt());
        let limited = stroke(20.0, |s| s.miter_limit = 2.0);
        let bevel = stroke(20.0, |s| {
            s.join = LineJoin::Bevel;
            s.cap = LineCap::Round;
        });
        let b = limited.bounds_on(&tri, tb);
        assert!((b.y0 - top).abs() < 1e-9, "{b:?}");
        // The limit keeps the base corners' miters, whose tips reach about 12.2 pt left and right.
        assert!(b.x0 < -12.0 && b.x1 > 52.0, "{b:?}");
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        *ap.stroke_mut().unwrap() = bevel.clone();
        let b = ap.stroked_bounds(tb, || tri.clone());
        for (got, want) in [(b.x0, -side), (b.y0, top), (b.x1, 40.0 + side), (b.y1, 110.0)] {
            assert!((got - want).abs() < 1e-9, "{b:?}");
        }
        // Open, the same corner is beveled and the round caps reach the half weight round the ends.
        let chevron = polyline(&[(0.0, 100.0), (20.0, 0.0), (40.0, 100.0)]);
        let b = bevel.bounds_on(&chevron, chevron.bounding_box());
        for (got, want) in [(b.x0, -10.0), (b.y0, top), (b.x1, 50.0), (b.y1, 110.0)] {
            assert!((got - want).abs() < 1e-9, "{b:?}");
        }
        // A round join, and the round caps of dashes, which can end at the tip, reach round it.
        let round = stroke(20.0, |s| s.join = LineJoin::Round);
        assert!((round.bounds_on(&tri, tb).y0 + 10.0).abs() < 1e-9);
        let mut dashed = bevel.clone();
        dashed.dash = Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false });
        assert!((dashed.bounds_on(&chevron, chevron.bounding_box()).y0 + 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_click_past_a_bevel_or_a_butt_end_misses() {
        // 5 pt above the triangle's tip is within the half weight of it, but past the bevel, which
        // reaches about 1.96 pt above it. A round join paints there.
        let mut tri = polyline(&[(0.0, 100.0), (20.0, 0.0), (40.0, 100.0)]);
        tri.close_path();
        let (above, on) = (Point::new(20.0, -5.0), Point::new(20.0, -1.5));
        for join in [LineJoin::Bevel, LineJoin::Miter] {
            let st = stroke(20.0, |s| (s.join, s.miter_limit) = (join, 2.0));
            assert!(!st.hits(&tri, FillRule::NonZero, above, 0.5), "{join:?}");
            assert!(st.hits(&tri, FillRule::NonZero, on, 0.0), "{join:?}");
        }
        assert!(stroke(20.0, |s| s.join = LineJoin::Round).hits(&tri, FillRule::NonZero, above, 0.5));
        // 1.5 pt past a butt end of a 4 pt line misses, and a quarter point within it hits; a round
        // cap paints past it.
        let line = polyline(&[(0.0, 0.0), (0.0, 50.0)]);
        let butt = stroke(4.0, |s| s.cap = LineCap::Butt);
        assert!(!butt.hits(&line, FillRule::NonZero, Point::new(1.0, -1.5), 0.25));
        assert!(butt.hits(&line, FillRule::NonZero, Point::new(1.0, -0.2), 0.25));
        assert!(stroke(4.0, |s| s.cap = LineCap::Round).hits(&line, FillRule::NonZero, Point::new(1.0, -1.5), 0.25));
    }

    #[test]
    fn a_joint_too_shallow_to_bevel_paints_past_both_segments_ends() {
        // The path turns by about 0.57° at (100, -0.5), too little to bevel, so the stroke runs on
        // through the joint: 3.5 pt above it is past the end of both segments and still painted.
        let kink = polyline(&[(0.0, 0.0), (100.0, -0.5), (200.0, 0.0)]);
        let above = Point::new(100.0, -4.0);
        for join in [LineJoin::Bevel, LineJoin::Miter, LineJoin::Round] {
            assert!(stroke(10.0, |s| s.join = join).hits(&kink, FillRule::NonZero, above, 0.0), "{join:?}");
        }
    }

    /// An open path through `points`.
    fn polyline(points: &[(f64, f64)]) -> BezPath {
        let mut bp = BezPath::new();
        for (i, p) in points.iter().enumerate() {
            if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
        }
        bp
    }

    #[test]
    fn butt_caps_stop_at_the_ends_of_an_open_path() {
        let butt = |f: fn(&mut StrokeLayer)| {
            stroke(2.0, |s| {
                s.cap = LineCap::Butt;
                f(s);
            })
        };
        // A vertical line reaches sideways only.
        let v = polyline(&[(50.0, 10.0), (50.0, 60.0)]);
        assert_eq!(butt(|_| {}).bounds_on(&v, v.bounding_box()), Rect::new(49.0, 10.0, 51.0, 60.0));
        // A 3-4-5 diagonal: its corners reach 0.8 pt across x and 0.6 pt across y.
        let d = polyline(&[(0.0, 0.0), (30.0, 40.0)]);
        let b = butt(|_| {}).bounds_on(&d, d.bounding_box());
        for (got, want) in [(b.x0, -0.8), (b.y0, -0.6), (b.x1, 30.8), (b.y1, 40.6)] {
            assert!((got - want).abs() < 1e-9, "{b:?}");
        }
        // The dashes of a butt stroke stop inside the line as well, and an open path ignores the
        // alignment.
        let dashed = butt(|s| s.dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false }));
        assert_eq!(dashed.bounds_on(&v, v.bounding_box()), Rect::new(49.0, 10.0, 51.0, 60.0));
        assert_eq!(butt(|s| s.align = StrokeAlign::Inside).bounds_on(&v, v.bounding_box()), Rect::new(49.0, 10.0, 51.0, 60.0));
        // A round cap reaches half the weight past each end, a square one the corners.
        let round = butt(|s| s.cap = LineCap::Round).bounds_on(&v, v.bounding_box());
        assert_eq!(round, Rect::new(49.0, 9.0, 51.0, 61.0));
        let square = butt(|s| s.cap = LineCap::Square).bounds_on(&v, v.bounding_box());
        assert_eq!(square, Rect::new(49.0, 9.0, 51.0, 61.0));
        // Two strokes union.
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        ap.stroke_mut().unwrap().cap = LineCap::Butt;
        let wide = stroke(10.0, |s| s.cap = LineCap::Round);
        ap.items.push(crate::AppearanceItem::Stroke(wide));
        let vb = v.bounding_box();
        assert_eq!(ap.stroked_bounds(vb, || v.clone()), Rect::new(45.0, 5.0, 55.0, 65.0));
    }

    #[test]
    fn dashed_sharp_stroke_contours_use_conservative_bounds() {
        let path = square();
        let bounds = path.bounding_box();
        let contour = ContourGradient { distance: 5.0, direction: ContourDirection::Outward, corners: ContourCorners::Sharp };
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
        let paint = Paint::Gradient(Box::new(GradientPaint { contour: Some(contour), ..GradientPaint::new(gradient) }));
        let width = 4.0;
        let mut appearance = Appearance::basic(Paint::None, paint, width);
        let stroke = appearance.stroke_mut().unwrap();
        stroke.align = StrokeAlign::Center;
        stroke.join = LineJoin::Round;
        stroke.cap = LineCap::Round;

        let reach = width / 2.0 + contour.distance;
        assert_eq!(appearance.stroked_bounds(bounds, || path.clone()), bounds.inflate(reach, reach));

        appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false });
        let painted = bounds.inflate(width / 2.0, width / 2.0);
        assert_eq!(appearance.stroked_bounds(bounds, || path.clone()), contour.bounds(painted));
    }

    #[test]
    fn a_butt_paths_joins_and_curves_stay_inside_the_box() {
        // A corner in the middle: the round join reaches a full half weight straight down, outside
        // the turn, the ends do not, and a miter reaches its tip.
        let zig = polyline(&[(0.0, 0.0), (20.0, 20.0), (40.0, 0.0)]);
        let round = stroke(4.0, |s| {
            s.cap = LineCap::Butt;
            s.join = LineJoin::Round;
        })
        .bounds_on(&zig, zig.bounding_box());
        assert!((round.y1 - 22.0).abs() < 1e-9, "the round join's reach: {round:?}");
        assert!((round.x0 + 2.0_f64.sqrt()).abs() < 1e-9 && (round.x1 - 40.0 - 2.0_f64.sqrt()).abs() < 1e-9, "the ends' corners: {round:?}");
        // A round join paints its arc on the outer side of a turn too shallow to count as a
        // corner, and nothing where the path goes straight on.
        let round_butt = stroke(4.0, |s| {
            s.cap = LineCap::Butt;
            s.join = LineJoin::Round;
        });
        let shallow = polyline(&[(0.0, 0.25), (50.0, 0.0), (100.0, 0.25)]);
        let b = round_butt.bounds_on(&shallow, shallow.bounding_box());
        assert!((b.y0 + 2.0).abs() < 1e-12, "{b:?}");
        let straight = polyline(&[(0.0, 0.0), (0.1, 0.0), (100.0, 0.0)]);
        assert_eq!(round_butt.bounds_on(&straight, straight.bounding_box()), Rect::new(0.0, -2.0, 100.0, 2.0));
        let miter = stroke(4.0, |s| s.cap = LineCap::Butt).bounds_on(&zig, zig.bounding_box());
        assert!((miter.y1 - (20.0 + 2.0 * 2.0_f64.sqrt())).abs() < 1e-9, "the miter tip: {miter:?}");
        // An arc over the top whose ends leave the page straight down: the top reaches half the
        // weight past the path, and the bottom stops at the ends.
        let mut arc = BezPath::new();
        arc.move_to((0.0, 50.0));
        arc.curve_to((0.0, 22.4), (22.4, 0.0), (50.0, 0.0));
        arc.curve_to((77.6, 0.0), (100.0, 22.4), (100.0, 50.0));
        let b = stroke(4.0, |s| s.cap = LineCap::Butt).bounds_on(&arc, arc.bounding_box());
        assert!((b.y0 + 2.0).abs() < 1e-9 && (b.x0 + 2.0).abs() < 1e-9 && (b.x1 - 102.0).abs() < 1e-9, "{b:?}");
        assert!((b.y1 - 50.0).abs() < 1e-9, "{b:?}");
    }

    #[test]
    fn a_butt_curve_with_a_handle_on_its_end_point_stops_near_that_end() {
        let butt = stroke(2.0, |s| s.cap = LineCap::Butt);
        // A straight curve whose first or last handle sits on its end point measures like a line.
        let mut first = BezPath::new();
        first.move_to((50.0, 10.0));
        first.curve_to((50.0, 10.0), (50.0, 40.0), (50.0, 60.0));
        let mut last = BezPath::new();
        last.move_to((50.0, 10.0));
        last.curve_to((50.0, 20.0), (50.0, 60.0), (50.0, 60.0));
        for bp in [first, last] {
            assert_eq!(butt.bounds_on(&bp, bp.bounding_box()), Rect::new(49.0, 10.0, 51.0, 60.0));
        }
        // A bend that leaves its start straight up from a handle on the start point: the stroke
        // reaches only a little below the start, not half the weight.
        let mut bend = BezPath::new();
        bend.move_to((0.0, 50.0));
        bend.curve_to((0.0, 50.0), (0.0, 0.0), (50.0, 0.0));
        let b = stroke(4.0, |s| s.cap = LineCap::Butt).bounds_on(&bend, bend.bounding_box());
        assert!(b.y1 >= 50.0 && b.y1 < 50.2, "{b:?}");
        assert!((b.x0 + 2.0).abs() < 1e-9 && (b.y0 + 2.0).abs() < 1e-9 && (b.x1 - 50.0).abs() < 1e-9, "{b:?}");
        // Nearly a cusp: the curve turns back at its lowest point, where its tangent is level and
        // the stroke reaches the full half weight below it.
        let (a0, a1, a2) = (1e5 * 81.0 / 256.0, -1e5 * 9.0 / 8.0, 1e5);
        let x = |i: f64| 2e-9 * i / 3.0;
        let mut cusp = BezPath::new();
        cusp.move_to((x(0.0), a0));
        cusp.curve_to((x(1.0), a0 + a1 / 3.0), (x(2.0), a0 + 2.0 * a1 / 3.0 + a2 / 3.0), (x(3.0), a0 + a1 + a2));
        let b = butt.bounds_on(&cusp, cusp.bounding_box());
        assert!(b.y0 <= -1.0 + 1e-6, "{b:?}");
        // A curve far shorter than the weight still reaches half the weight above where its
        // tangent is level.
        let mut tiny = BezPath::new();
        tiny.move_to((0.0, 0.9e-12));
        tiny.curve_to((0.3e-12, -0.5e-12), (1.7e-12, -0.2e-12), (2e-12, 1e-12));
        let b = butt.bounds_on(&tiny, tiny.bounding_box());
        assert!(b.y0 <= -1.0 + 1e-9, "{b:?}");
    }

    #[test]
    fn a_butt_stroke_is_slanted_where_a_segment_starts_or_ends_at_a_slant() {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        ap.stroke_mut().unwrap().cap = LineCap::Butt;
        let id = craft_geom::Affine::IDENTITY;
        assert!(!ap.has_slanted_stroke_corners(&polyline(&[(0.0, 0.0), (0.0, 50.0), (30.0, 50.0)]), id));
        // Square ends, slanted segments in the middle.
        let apex = polyline(&[(0.0, 50.0), (0.0, 40.0), (10.0, 0.0), (20.0, 40.0), (20.0, 50.0)]);
        assert!(ap.has_slanted_stroke_corners(&apex, id));
        // A rotation slants a vertical line.
        let v = polyline(&[(0.0, 0.0), (0.0, 50.0)]);
        assert!(ap.has_slanted_stroke_corners(&v, craft_geom::Affine::rotate(0.3)));
        // With round caps, the miter join still stops at the corners of the slanted segments, on a
        // closed path too; round caps and round joins never do.
        ap.stroke_mut().unwrap().cap = LineCap::Round;
        assert!(ap.has_slanted_stroke_corners(&apex, id));
        let mut tri = polyline(&[(0.0, 100.0), (20.0, 0.0), (40.0, 100.0)]);
        tri.close_path();
        ap.stroke_mut().unwrap().join = LineJoin::Bevel;
        assert!(ap.has_slanted_stroke_corners(&tri, id));
        assert!(!ap.has_slanted_stroke_corners(&square(), id));
        ap.stroke_mut().unwrap().join = LineJoin::Round;
        assert!(!ap.has_slanted_stroke_corners(&apex, id));
        assert!(!ap.has_slanted_stroke_corners(&tri, id));
    }

    #[test]
    fn the_slant_check_looks_into_at_most_4096_symbol_instances() {
        // S0 is a vertical butt line. Each of S1 to S12 holds two instances of the symbol before
        // it, so an instance of S12 holds 8,191 instances and none of them is slanted. Past 4,096
        // the check answers yes.
        let mut d = Document::new(400.0, 400.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        ap.stroke_mut().unwrap().cap = LineCap::Butt;
        let line = Node::path(d.alloc_id(), PathData::from_bezpath(&polyline(&[(0.0, 0.0), (0.0, 10.0)])), ap);
        d.symbols.push(crate::Symbol { dynamic: false, name: "S0".into(), art: std::sync::Arc::new(line) });
        for k in 1..=12 {
            let mut instance = |dx: f64| {
                let xf = craft_geom::Affine::translate((dx, 0.0));
                std::sync::Arc::new(Node::new(d.alloc_id(), crate::NodeKind::SymbolInstance { symbol: format!("S{}", k - 1), xf }))
            };
            let pair = vec![instance(0.0), instance(20.0)];
            let art = Node::group(d.alloc_id(), pair);
            d.symbols.push(crate::Symbol { dynamic: false, name: format!("S{k}"), art: std::sync::Arc::new(art) });
        }
        let top = Node::new(d.alloc_id(), crate::NodeKind::SymbolInstance { symbol: "S12".into(), xf: craft_geom::Affine::IDENTITY });
        let symbols = d.symbol_boxes();
        assert!(top.has_slanted_stroke_corners(&symbols, craft_geom::Affine::IDENTITY));
        assert!(symbols.art_measured() <= SLANT_INSTANCES, "{}", symbols.art_measured());
        // One instance of S1 holds three instances, all looked into.
        let one = Node::new(d.alloc_id(), crate::NodeKind::SymbolInstance { symbol: "S1".into(), xf: craft_geom::Affine::IDENTITY });
        assert!(!one.has_slanted_stroke_corners(&d.symbol_boxes(), craft_geom::Affine::IDENTITY));
    }

    #[test]
    fn a_compound_path_measures_each_of_its_subpaths_by_its_own_ends() {
        // A closed square at the top and an open line below it: only the square reaches past its
        // own edges.
        let mut bp = BezPath::new();
        bp.extend(square().elements().iter().copied());
        bp.move_to((50.0, 150.0));
        bp.line_to((50.0, 200.0));
        let st = stroke(4.0, |s| s.cap = LineCap::Butt);
        assert_eq!(st.bounds_on(&bp, bp.bounding_box()), Rect::new(-2.0, -2.0, 102.0, 200.0));
    }

    #[test]
    fn a_middle_segment_can_set_the_box_of_a_butt_path() {
        // The flat middle segment reaches a full half weight above the path, and the ends' corners
        // reach 10/51 of it below.
        let hat = polyline(&[(0.0, 50.0), (10.0, 0.0), (20.0, 0.0), (30.0, 50.0)]);
        let b = stroke(2.0, |s| {
            s.cap = LineCap::Butt;
            s.join = LineJoin::Bevel;
        })
        .bounds_on(&hat, hat.bounding_box());
        let corner = 10.0 / (10.0_f64 * 10.0 + 50.0 * 50.0).sqrt();
        assert!((b.y0 + 1.0).abs() < 1e-9 && (b.y1 - 50.0 - corner).abs() < 1e-9, "{b:?}");
    }

    /// A closed loop of one curve whose corner at (0, 0) points left: a stroke's miter there is 5/3
    /// times half its weight long.
    fn teardrop() -> BezPath {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.curve_to((40.0, -30.0), (40.0, 30.0), (0.0, 0.0));
        bp.close_path();
        bp
    }

    #[test]
    fn a_closed_path_of_one_curve_reaches_as_far_as_the_miter_at_its_corner() {
        // The same loop between segments without length, as a path of two anchors at one point has.
        let mut padded = BezPath::new();
        padded.move_to((0.0, 0.0));
        padded.line_to((0.0, 0.0));
        padded.extend(teardrop().elements()[1..2].iter().copied());
        padded.line_to((0.0, 0.0));
        padded.close_path();
        let miter = |limit: f64, align: StrokeAlign| stroke(12.0, |s| (s.miter_limit, s.align) = (limit, align));
        let join = |join: LineJoin| stroke(12.0, |s| s.join = join);
        for (name, bp) in [("loop", teardrop()), ("loop beside segments without length", padded)] {
            // A bevel ends at the corners of the curve's two ends, 3/5 of half the weight left.
            for (what, st, left) in [
                ("a limit above the miter", miter(1.7, StrokeAlign::Center), 10.0),
                ("a limit below it", miter(1.6, StrokeAlign::Center), 3.6),
                ("a bevel join", join(LineJoin::Bevel), 3.6),
                ("a round join", join(LineJoin::Round), 6.0),
                ("an outside stroke", miter(1.7, StrokeAlign::Outside), 20.0),
                ("an inside stroke", miter(1.7, StrokeAlign::Inside), 0.0),
            ] {
                let b = st.bounds_on(&bp, bp.bounding_box());
                assert!((b.x0 + left).abs() < 1e-9, "{name}, {what}: {b:?} ends {left} pt left of the corner");
            }
        }
    }

    #[test]
    fn a_closed_path_that_folds_back_along_a_line_has_no_miter() {
        let curve = |a: (f64, f64), b: (f64, f64)| {
            let mut bp = BezPath::new();
            bp.move_to((0.0, 0.0));
            bp.curve_to(a, b, (0.0, 0.0));
            bp.close_path();
            bp
        };
        let mut line = polyline(&[(0.0, 0.0), (40.0, 0.0)]);
        line.close_path();
        for (name, bp) in [
            ("a line out and back", line),
            ("a curve out and back", curve((40.0, 0.0), (40.0, 0.0))),
            ("a curve that runs on through its start", curve((40.0, 0.0), (-40.0, 0.0))),
        ] {
            let at = |join: LineJoin| stroke(12.0, |s| (s.join, s.miter_limit) = (join, 1e6)).bounds_on(&bp, bp.bounding_box());
            assert_eq!(at(LineJoin::Miter), at(LineJoin::Bevel), "{name}");
        }
    }

    #[test]
    fn clicks_hit_the_miter_of_a_closed_path_of_one_curve() {
        let bp = teardrop();
        let (on, past) = (Point::new(-9.0, 0.0), Point::new(-10.5, 0.0));
        let across = |st: &StrokeLayer, x: f64| st.hits_segment(&bp, FillRule::NonZero, Point::new(x, -5.0), Point::new(x, 5.0));
        let miter = stroke(12.0, |s| s.miter_limit = 1.7);
        assert!(miter.hits(&bp, FillRule::NonZero, on, 0.1) && across(&miter, on.x), "in the miter");
        assert!(!miter.hits(&bp, FillRule::NonZero, past, 0.1) && !across(&miter, past.x), "past the miter");
        let (low, round) = (stroke(12.0, |s| s.miter_limit = 1.6), stroke(12.0, |s| s.join = LineJoin::Round));
        for (what, st) in [("beveled by the limit", low), ("a round join", round)] {
            assert!(!st.hits(&bp, FillRule::NonZero, on, 0.1) && !across(&st, on.x), "{what}");
        }
    }

    /// [`teardrop`] four times as large, starting upward, or downward with `up` -1.
    fn large_teardrop(up: f64) -> BezPath {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.curve_to((160.0, -120.0 * up), (160.0, 120.0 * up), (0.0, 0.0));
        bp.close_path();
        bp
    }

    /// A stroke on a loop of one curve that is 20 pt wide each side at one end of the curve and 2 pt
    /// at the other. A click beside the narrow end hits where the wide end paints past it, and a
    /// click farther along misses between the profile's width there and the wide end's.
    #[test]
    fn clicks_hit_the_wide_end_of_a_loop_of_one_curve_past_its_narrow_end() {
        let taper = |a: f64, b: f64| WidthProfile { points: vec![(0.0, a, a), (1.0, b, b)] };
        // The same widths along the path, from a profile that starts halfway along it.
        let halfway = WidthProfile { points: vec![(0.0, 0.55, 0.55), (0.5, 0.1, 0.1), (0.5, 1.0, 1.0), (1.0, 0.55, 0.55)] };
        // The narrow end is the lower side of the loop when `y` is 1.
        for (name, up, profile, start, y) in [
            ("a wide start", 1.0, taper(1.0, 0.1), 0.0, 1.0),
            ("a wide end", 1.0, taper(0.1, 1.0), 0.0, -1.0),
            ("a wide start, reversed path", -1.0, taper(1.0, 0.1), 0.0, -1.0),
            ("a profile start halfway", 1.0, halfway, 0.5, 1.0),
        ] {
            let bp = large_teardrop(up);
            for (align, weight) in [(StrokeAlign::Center, 40.0), (StrokeAlign::Inside, 20.0), (StrokeAlign::Outside, 20.0)] {
                for dash in [None, Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false })] {
                    let what = format!("{name}, {align:?}, dashed {}", dash.is_some());
                    let st = stroke(weight, |s| {
                        (s.align, s.join, s.dash) = (align, LineJoin::Round, dash);
                        (s.profile, s.profile_start) = (Some(profile.clone()), start);
                    });
                    let (inside, outside) = (align != StrokeAlign::Outside, align != StrokeAlign::Inside);
                    for (at, painted) in [
                        // Beside the narrow end, in the loop and out of it, and past the corner.
                        ((12.0, 4.0), inside),
                        ((11.0, 12.5), outside),
                        ((-10.0, 0.0), outside),
                        // 14 pt from the narrow half, where it is 8 pt wide, in the loop and out of it.
                        ((90.0, 19.75), false),
                        ((90.0, 47.75), false),
                    ] {
                        let p = Point::new(at.0, at.1 * y);
                        assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), painted, "{what}: {p:?}");
                        let beside = p + Vec2::new(0.01, 0.0);
                        assert_eq!(st.hits_segment(&bp, FillRule::NonZero, p, beside), painted, "{what}: a short line at {p:?}");
                    }
                }
            }
        }
    }

    /// What `st` paints along `bp`, as a file holds it.
    fn drawn_region(bp: &BezPath, st: &StrokeLayer) -> BezPath {
        crate::stroke_geometry::outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, st).to_bezpath()
    }

    /// Check that `st`, which paints `drawn` along `bp`, paints at `p` when `painted`, and that a click
    /// and a short line there hit just then.
    fn check_drawn_click(bp: &BezPath, (st, drawn): (&StrokeLayer, &BezPath), p: (f64, f64), painted: bool, what: &str) {
        assert_eq!(fill_contains(drawn, FillRule::EvenOdd, p.into()), painted, "{what}: the outline at {p:?}");
        check_click(bp, st, p, painted, what);
    }

    /// Check that the line from `a` to `b` crosses an edge of `drawn`, which `st` paints along `bp`, when
    /// `painted`, and that it hits just then.
    fn check_drawn_line(bp: &BezPath, (st, drawn): (&StrokeLayer, &BezPath), [a, b]: [(f64, f64); 2], painted: bool, what: &str) {
        let line = Line::new(a, b);
        assert_eq!(drawn.segments().any(|s| !s.intersect_line(line).is_empty()), painted, "{what}: the outline along {line:?}");
        assert_eq!(st.hits_segment(bp, FillRule::NonZero, line.p0, line.p1), painted, "{what}: {line:?}");
    }

    /// Where the width steps at a loop's corner, each end keeps its own width up to the corner. The
    /// narrow end's reaches past the curve there, to a side on which the profile has no width.
    #[test]
    fn clicks_hit_the_step_at_the_corner_of_a_loop_of_one_curve() {
        let bp = large_teardrop(1.0);
        let step = WidthProfile { points: vec![(0.0, 0.0, 1.0), (1.0, 0.0, 0.4)] };
        let halfway = WidthProfile { points: vec![(0.0, 0.0, 0.7), (0.5, 0.0, 0.4), (0.5, 0.0, 1.0), (1.0, 0.0, 0.7)] };
        for (name, profile, start) in [("at the profile's ends", step, 0.0), ("in the profile", halfway, 0.5)] {
            let st = stroke(40.0, |s| (s.profile, s.profile_start) = (Some(profile.clone()), start));
            let drawn = drawn_region(&bp, &st);
            let at = (&st, &drawn);
            check_drawn_click(&bp, at, (4.6, -5.2), true, &format!("{name}, in the step"));
            // The second is where the end would paint at the start's width.
            for p in [(8.0, -18.0), (8.0, -8.8), (1.6, -4.0), (14.4, -13.6)] {
                check_drawn_click(&bp, at, p, false, &format!("{name}, beside the step"));
            }
            check_drawn_line(&bp, at, [(-0.2, -1.6), (12.6, -11.2)], true, &format!("{name}, across the step"));
            check_drawn_line(&bp, at, [(-1.4, -3.2), (11.4, -12.8)], false, &format!("{name}, past the step"));

            // As wide, but painted on the outer side of the loop only, where the step has a part.
            let st = stroke(20.0, |s| (s.align, s.profile, s.profile_start) = (StrokeAlign::Outside, Some(profile), start));
            let drawn = drawn_region(&bp, &st);
            let at = (&st, &drawn);
            check_drawn_line(&bp, at, [(6.0, -38.0), (6.0, 0.0)], true, &format!("{name}, through the outer part into the loop"));
            check_drawn_line(&bp, at, [(6.0, -38.0), (6.0, -10.0)], false, &format!("{name}, ending before the outer part"));
            check_drawn_line(&bp, at, [(6.0, -2.0), (6.0, 2.0)], false, &format!("{name}, in the loop"));
        }
    }

    /// Where the width steps at a loop's corner, the wide end paints and hits up to the corner, past the
    /// line that halves it, and no farther than its width: with a thin stroke too, and the same with the
    /// inner lobes of tight turns trimmed.
    #[test]
    fn clicks_hit_the_wide_end_of_a_loop_of_one_curve_up_to_its_corner() {
        let bp = large_teardrop(1.0);
        for (weight, by) in [(4.0, 1.0), (16.0, 4.0)] {
            let st = stroke(weight, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
            for trim in [false, true] {
                crate::stroke_geometry::with_trim_inner_lobes(trim, || {
                    let drawn = drawn_region(&bp, &st);
                    for (x, y, painted) in [(1.5, -0.5, true), (1.25, 0.375, true), (3.2, 0.5, false), (0.5, 1.2, false)] {
                        check_drawn_click(&bp, (&st, &drawn), (x * by, y * by), painted, &format!("{weight} pt, trimming {trim}"));
                    }
                });
            }
        }
    }

    /// Past the corner only the widths of the outer side paint.
    #[test]
    fn clicks_past_the_corner_of_a_loop_of_one_curve_miss_a_stroke_on_its_inner_side() {
        let bp = large_teardrop(1.0);
        for (start, end) in [(0.4, 1.0), (1.0, 0.4)] {
            for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
                let st = stroke(20.0, |s| {
                    s.join = join;
                    s.profile = Some(WidthProfile { points: vec![(0.0, 0.0, start), (1.0, 0.0, end)] });
                });
                for x in [-9.0, -3.0] {
                    let what = format!("{start} to {end}, {join:?}, {x}");
                    assert!(!st.hits(&bp, FillRule::NonZero, Point::new(x, 0.0), 0.1), "{what}");
                    assert!(!st.hits_segment(&bp, FillRule::NonZero, Point::new(x, -1.0), Point::new(x, 1.0)), "{what}: a line");
                }
            }
        }
    }

    /// A `weight` pt stroke on the inner side of a loop only, as wide at both ends of its curve.
    fn even_inner_side(weight: f64) -> StrokeLayer {
        stroke(weight, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 1.0), (0.5, 0.0, 0.9), (1.0, 0.0, 1.0)] }))
    }

    /// Does `st`, a centered stroke with a width profile, paint `p` along `bp` in each of the two outlines
    /// that a click at a corner is tested against: a file's, and the canvas's at 100%? What both paint hits.
    fn outlines_paint(bp: &BezPath, st: &StrokeLayer, p: (f64, f64)) -> [bool; 2] {
        use crate::stroke_geometry::{OUTLINE_TOL, trims_inner_lobes, width_outline};
        let profile = st.profile.as_ref().unwrap();
        let paints = |tol: f64| fill_contains(&width_outline(bp, st.width, profile, st, tol), FillRule::NonZero, p.into());
        [OUTLINE_TOL, if trims_inner_lobes() { OUTLINE_TOL } else { 0.25 }].map(paints)
    }

    /// The inner sides of a thin stroke's two ends, as wide as each other, meet on the line that halves
    /// the corner, so neither paints past the curve. So do those of a 16 pt stroke at 100%, where the
    /// outline is flattened into longer pieces than in a written file, in which they run on.
    #[test]
    fn clicks_at_the_corner_of_a_thin_loop_of_one_curve_miss_past_where_its_ends_meet() {
        let bp = large_teardrop(1.0);
        for (weight, by, runs_on_in_a_file) in [(4.0, 1.0, false), (16.0, 4.0, true)] {
            let st = even_inner_side(weight);
            for (x, y, painted) in [(2.0, 0.0, true), (1.15, 1.3, false), (1.15, -1.3, false)] {
                let p = (x * by, y * by);
                assert_eq!(outlines_paint(&bp, &st, p), [painted || runs_on_in_a_file, painted], "{weight} pt: the outlines at {p:?}");
                check_click(&bp, &st, p, painted, &format!("{weight} pt"));
            }
        }
    }

    /// The stroke bulges 14 pt from the start of the loop, toward the other end of the curve. A line
    /// that crosses the bulge, nearer to that other end all the way, hits.
    #[test]
    fn a_line_hits_the_width_of_the_far_end_of_a_loop_of_one_curve() {
        let bp = large_teardrop(1.0);
        let bump = [(0.0, 0.05), (0.02, 0.05), (0.04, 1.0), (0.06, 0.05), (1.0, 0.05)];
        let st = stroke(28.0, |s| s.profile = Some(WidthProfile { points: bump.map(|(t, w)| (t, w, w)).to_vec() }));
        let (a, b) = (Point::new(20.4, 0.2), Point::new(12.2, 5.9));
        assert!(!st.hits(&bp, FillRule::NonZero, a, 0.0) && !st.hits(&bp, FillRule::NonZero, b, 0.0), "the line starts and ends beside the bulge");
        assert!(st.hits_segment(&bp, FillRule::NonZero, a, b));
    }

    /// Points `by` past the left and right edges of a centered stroke on the curve of `bp`, `t` along
    /// it, from the profile's width there.
    fn past_edges(bp: &BezPath, st: &StrokeLayer, t: f64, by: f64) -> [Point; 2] {
        use craft_geom::kurbo::ParamCurveArclen;
        let seg = drawn(bp.elements())[0];
        let u = seg.subsegment(0.0..t).arclen(ARCLEN_ACCURACY) / seg.arclen(ARCLEN_ACCURACY);
        let (l, r) = st.profile.as_ref().unwrap().at(u);
        let tn = tangent(&seg, t);
        let left = Vec2::new(tn.y, -tn.x);
        [seg.eval(t) + left * (st.width / 2.0 * l + by), seg.eval(t) - left * (st.width / 2.0 * r + by)]
    }

    /// Away from the corner the exact width of a thin stroke counts, at the small click tolerance of a
    /// high zoom: 0.01 pt inside either edge hits, and 0.05 pt outside misses.
    #[test]
    fn clicks_at_the_edges_of_a_thin_loop_of_one_curve_follow_its_exact_width() {
        let bp = large_teardrop(1.0);
        for weight in [1.0, 0.5] {
            for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
                let st = stroke(weight, |s| {
                    s.join = join;
                    s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.3, 0.3)] });
                });
                for i in 1..10 {
                    let t = f64::from(i) / 10.0;
                    let short = |p: Point| st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.001, 0.0));
                    for p in past_edges(&bp, &st, t, -0.01) {
                        assert!(st.hits(&bp, FillRule::NonZero, p, 0.02) && short(p), "{weight} pt, {join:?}, {t}: inside the edge at {p:?}");
                    }
                    for p in past_edges(&bp, &st, t, 0.05) {
                        assert!(!st.hits(&bp, FillRule::NonZero, p, 0.02) && !short(p), "{weight} pt, {join:?}, {t}: outside the edge at {p:?}");
                    }
                }
            }
        }
    }

    /// The edge of the wide end hits all along, on both sides of the line where the narrow end becomes
    /// the nearer one.
    #[test]
    fn clicks_follow_the_edge_of_the_wide_end_past_the_narrow_end_of_a_loop_of_one_curve() {
        let bp = large_teardrop(1.0);
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        let mut nearer_to_the_narrow_end = 0;
        for i in 1..=20 {
            let [_, p] = past_edges(&bp, &st, f64::from(i) / 100.0, -0.05);
            assert!(st.hits(&bp, FillRule::NonZero, p, 0.02), "{i}: {p:?}");
            assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.001, 0.0)), "{i}: a short line at {p:?}");
            nearer_to_the_narrow_end += i32::from(drawn(bp.elements())[0].nearest(p, 1e-9).t > 0.5);
        }
        assert!((1..20).contains(&nearer_to_the_narrow_end), "{nearer_to_the_narrow_end} of 20 points are past the line");
    }

    /// Past the corner a round join hits up to its exact edge.
    #[test]
    fn clicks_hit_a_round_join_of_a_loop_of_one_curve_up_to_its_edge() {
        let bp = large_teardrop(1.0);
        let st = stroke(40.0, |s| {
            s.join = LineJoin::Round;
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.3, 0.3)] });
        });
        for degrees in (-50..=50).step_by(5) {
            let out = -Vec2::from_angle(f64::from(degrees).to_radians());
            let hits = |r: f64| st.hits(&bp, FillRule::NonZero, (out * r).to_point(), 0.02);
            assert!(hits(19.95) && !hits(20.1), "{degrees} degrees");
        }
    }

    /// With the inner lobes of tight turns trimmed, the canvas flattens a stroke as finely as a
    /// written file, and both ends of a 16 pt stroke, as wide as each other, run on through the corner.
    #[test]
    fn clicks_at_the_corner_of_a_loop_of_one_curve_follow_the_trimming_of_inner_lobes() {
        use crate::stroke_geometry::with_trim_inner_lobes;
        let bp = large_teardrop(1.0);
        let st = even_inner_side(16.0);
        for trim in [false, true, false] {
            with_trim_inner_lobes(trim, || {
                let p = (4.6, 5.2);
                assert_eq!(outlines_paint(&bp, &st, p), [true, trim], "the outlines, trimming {trim}");
                check_click(&bp, &st, p, trim, &format!("trimming {trim}"));
            });
        }
    }

    /// Two 200 pt lines at a right angle whose stroke tapers from 20 pt a side at the start to 2 pt at
    /// the end, 11 pt at the corner. Along the second line a click hits up to the width there.
    #[test]
    fn clicks_past_a_corner_follow_the_width_along_the_next_line() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        for (x, y, painted) in [
            // 2.9 pt a side here.
            (202.5, 180.0, true),
            (197.5, 180.0, true),
            (210.0, 180.0, false),
            (190.0, 180.0, false),
            // 9.2 pt a side here, and 19.1 pt on the first line.
            (208.0, 40.0, true),
            (210.5, 40.0, false),
            (189.5, 40.0, false),
            (20.0, 18.5, true),
            (20.0, -20.5, false),
        ] {
            let p = Point::new(x, y);
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), painted, "{p:?}");
            assert_eq!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)), painted, "a short line at {p:?}");
        }
        let line = |y0: f64, y1: f64| st.hits_segment(&bp, FillRule::NonZero, Point::new(206.0, y0), Point::new(206.0, y1));
        assert!(line(60.0, 100.0), "a line beside the wide part");
        assert!(!line(150.0, 220.0), "a line beside the narrow part");
    }

    /// The miter of a corner is as long as the width at that corner makes it.
    #[test]
    fn clicks_miss_past_the_miter_of_a_narrow_corner() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 0.1, 0.1), (1.0, 1.0, 1.0)] }));
        for (x, y, painted) in [(201.5, -1.5, true), (206.0, -6.0, false)] {
            let p = Point::new(x, y);
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), painted, "{p:?}");
            assert_eq!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)), painted, "a short line at {p:?}");
        }
    }

    /// A click tests up to 32 corners of a path against the outline. With more of them in reach it tests
    /// none, and hits as far as the widths at the corners reach along their segments. No corner is
    /// tested where the path has none or the click is out of reach.
    #[test]
    fn a_click_tests_a_limited_number_of_corners() {
        let zigzag = |corners: i32| {
            let points: Vec<(f64, f64)> = (0..corners + 2).map(|i| (f64::from(i) * 10.0, f64::from(i % 2) * 10.0)).collect();
            polyline(&points)
        };
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        let corners = |bp: &BezPath, reaches: bool, away: f64| {
            let segs = drawn(bp.elements());
            st.corners_near(&segs, false, (20.0, 20.0), || SubpathArcLen::new(&segs).lengths(), |_, _| reaches, |_| away).map(|near| near.len())
        };
        assert_eq!(corners(&zigzag(32), true, 0.0), Some(32));
        assert_eq!(corners(&zigzag(33), true, 0.0), None, "more than the limit");
        assert_eq!(corners(&zigzag(100), false, 1000.0), Some(0), "out of reach");
        assert_eq!(corners(&line(), true, 0.0), Some(0), "no corner");
        // Within 20 pt of the first corner, which is painted almost as wide.
        let dense = zigzag(100);
        let (p, far) = (Point::new(10.0, 25.0), Point::new(500.0, 100.0));
        assert!(st.hits(&dense, FillRule::NonZero, p, 1000.0), "a tolerance that takes in every corner");
        assert!(st.hits(&dense, FillRule::NonZero, p, 0.1) && !st.hits(&dense, FillRule::NonZero, far, 0.1));
    }

    /// A closing line far shorter than a point does not take the place of the corner's second side.
    #[test]
    fn clicks_hit_the_corner_beside_a_tiny_closing_line() {
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (1e-13, 0.0)]);
        bp.close_path();
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        assert_eq!(st.shown_in_outline(drawn(bp.elements()), 20.0).len(), 4);
        let p = Point::new(-8.0, -8.0);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)));
    }

    /// A curve that ends where it starts counts as a segment as long as the flattened outline follows it.
    #[test]
    fn a_tiny_loop_counts_as_a_segment_where_the_outline_shows_it() {
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        for (size, shown) in [(0.9, 3), (0.002, 2)] {
            let mut bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
            bp.curve_to((200.0 + size, 0.0), (200.0, size), (200.0, 0.0));
            bp.line_to((200.0, 200.0));
            let segs = drawn(bp.elements());
            assert_eq!(segs.len(), 3);
            crate::stroke_geometry::with_trim_inner_lobes(true, || assert_eq!(st.shown_in_outline(segs, 20.0).len(), shown, "{size}"));
        }
    }

    /// Where a segment past a corner curls back beside the corner's miter, the click on the miter is
    /// still tested against that corner.
    #[test]
    fn the_miter_of_a_corner_holds_beside_a_far_end() {
        let line = |a: (f64, f64), b: (f64, f64)| PathSeg::Line(kurbo::Line::new(a, b));
        let (a, b) = (line((-200.0, 0.0), (0.0, 0.0)), line((0.0, 0.0), (-155.0, 126.0)));
        let spike = miter(a.end(), tangent(&a, 1.0), tangent(&b, 0.0), 20.0, 10.0).map(|[from, tip, to]| [a.end(), from, tip, to]);
        assert!(spike.is_some());
        // 33 pt from the corner and both its segments, and nearer to the segment past the far end.
        let p = Point::new(30.0, -14.0);
        let near = |spike| {
            let next = line((35.0, -5.0), (200.0, -5.0));
            let far = [None, Some(FarEnd { at: next.start(), reach: 28.0, next, other: (a, 20.0) })];
            NearCorner { corner: crate::stroke_geometry::Corner::Joint { segs: [a, b], at: [(0.5, 400.0); 2], closed: false }, spike, far }
        };
        assert!(near(spike).holds(p, 0.1));
        assert!(!near(None).holds(p, 0.1));
    }

    /// The width steps at the corner where a curve ends. The flattened curve is shorter, so the corner
    /// comes before the step and its miter is as wide as the curve's end.
    #[test]
    fn clicks_hit_the_miter_where_the_width_steps_at_the_end_of_a_curve() {
        use craft_geom::kurbo::ParamCurveArclen;
        let mut bp = polyline(&[(0.0, 0.0)]);
        bp.curve_to((60.0, -120.0), (100.0, 0.0), (200.0, 0.0));
        bp.line_to((200.0, 200.0));
        bp.line_to((0.0, 200.0));
        bp.close_path();
        let lens: Vec<f64> = drawn(bp.elements()).iter().map(|seg| seg.arclen(1e-9)).collect();
        let st = stroke(40.0, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 0.1, 0.1), (1.0, 1.0, 1.0)] });
            s.profile_start = lens[0] / lens.iter().sum::<f64>();
        });
        let p = Point::new(215.0, -5.0);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)));
    }

    /// The first dash of a closed path ends square at the corner, 20 pt to each side, also beside the
    /// narrow last side.
    #[test]
    fn clicks_hit_a_dash_that_starts_at_a_corner() {
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        bp.close_path();
        let st = stroke(40.0, |s| {
            s.dash = Some(Dash { pattern: vec![10.0, 10.0], offset: 0.0, align_corners: false });
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] });
        });
        let p = Point::new(3.0, 15.0);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)));
    }

    /// An arrowhead with its tip on the start shortens the line by 80 pt, which makes the stroke wider
    /// at the corner than the whole path's length says. The click is on the miter painted there.
    #[test]
    fn clicks_hit_the_miter_of_a_line_an_arrowhead_shortens() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        let st = stroke(40.0, |s| {
            s.start_arrow = Some(Arrowhead::Triangle);
            s.arrow_align = ArrowAlign::Tip;
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] });
        });
        let p = Point::new(212.5, -12.5);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)));
    }

    /// An arrowhead with its tip on an end shortens the line, and the width profile runs along what is
    /// left: clicks beside the line follow the width drawn there, not the one the whole path would have.
    #[test]
    fn clicks_follow_the_width_profile_of_a_line_an_arrowhead_shortens() {
        let headed = |start: bool| {
            stroke(40.0, |s| {
                let head = Some(Arrowhead::Triangle);
                if start {
                    s.start_arrow = head
                } else {
                    s.end_arrow = head
                }
                s.arrow_align = ArrowAlign::Tip;
                s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] });
            })
        };
        // 80 pt shorter at the start: 7.6 pt a side at (200, 100), and 6.5 along the whole path.
        let corner = polyline(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        check_click(&corner, &headed(true), (207.0, 100.0), true, "wider past a shortened start");
        check_click(&corner, &headed(true), (208.5, 100.0), false, "beside the line past a shortened start");
        // 80 pt shorter at the end: 11 pt a side at (160, 0), and 12.8 along the whole path.
        let straight = polyline(&[(0.0, 0.0), (400.0, 0.0)]);
        check_click(&straight, &headed(false), (160.0, 10.5), true, "on the line before a shortened end");
        check_click(&straight, &headed(false), (160.0, 12.0), false, "narrower before a shortened end");
        for x in [250.0, 399.0] {
            check_click(&straight, &headed(false), (x, 0.0), true, "on the head");
        }
        check_click(&straight, &headed(false), (250.0, 30.0), true, "on the wide part of the head");
    }

    /// The cap of each dash is as wide as the stroke is where the dash ends: a click beside the narrow part of
    /// a tapering line, as far away as the wide part reaches, misses.
    #[test]
    fn clicks_on_dashes_with_caps_follow_the_width_profile() {
        for cap in [LineCap::Round, LineCap::Square] {
            let dashed = |points: Vec<(f64, f64, f64)>, pattern: [f64; 2]| {
                stroke(20.0, |s| {
                    s.cap = cap;
                    s.dash = Some(Dash { pattern: pattern.to_vec(), offset: 0.0, align_corners: false });
                    s.profile = Some(WidthProfile { points });
                })
            };
            let taper = dashed(vec![(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)], [10.0, 10.0]);
            for (p, painted) in [
                ((85.0, 1.0), true),
                ((85.0, 5.0), false),
                ((-5.0, 3.0), true),
                ((-8.0, 8.0), cap == LineCap::Square),
                ((-12.0, 0.0), false),
                ((105.0, 0.0), false),
            ] {
                check_click(&line(), &taper, p, painted, &format!("{cap:?} caps on a taper"));
            }
            // The dash from 30 to 50 ends where the stroke gets ten times as wide, and its cap is narrow.
            let step = dashed(vec![(0.0, 0.1, 0.1), (0.5, 0.1, 0.1), (0.5, 1.0, 1.0), (1.0, 1.0, 1.0)], [20.0, 10.0]);
            for (p, painted) in [((48.0, 5.0), false), ((48.0, 0.5), true), ((70.0, 9.0), true), ((108.0, 3.0), true)] {
                check_click(&line(), &step, p, painted, &format!("{cap:?} caps at a step"));
            }
            // A dash that ends or starts at the step, on its wide side: the cap is wide too, over the narrow side.
            let mut ending = dashed(vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.1, 0.1), (1.0, 0.1, 0.1)], [50.0, 30.0]);
            for (p, painted) in [((55.0, 5.0), true), ((65.0, 5.0), false)] {
                check_click(&line(), &ending, p, painted, &format!("{cap:?} caps past the end of a wide dash"));
            }
            ending.profile = step.profile.clone();
            ending.dash = Some(Dash { pattern: vec![50.0, 50.0], offset: 50.0, align_corners: false });
            for (p, painted) in [((45.0, 5.0), true), ((35.0, 5.0), false)] {
                check_click(&line(), &ending, p, painted, &format!("{cap:?} caps before the start of a wide dash"));
            }
        }
    }

    /// Projecting caps on dashes reach a corner's diagonal from the ends of the dashes, and no farther beside
    /// the line than the stroke. A line whose dashes are too short to draw is solid, with caps on its ends.
    #[test]
    fn projecting_caps_on_dashes_do_not_widen_the_line() {
        let dashed = |pattern: Vec<f64>, align: StrokeAlign| {
            stroke(20.0, |s| {
                (s.cap, s.align) = (LineCap::Square, align);
                s.dash = Some(Dash { pattern, offset: 0.0, align_corners: false });
            })
        };
        for pattern in [vec![10.0, 10.0], vec![1e-9, 1e-9]] {
            let st = dashed(pattern, StrokeAlign::Center);
            for (p, painted) in [((50.0, 9.0), true), ((50.0, 13.0), false), ((-9.0, 9.0), true), ((-13.0, 0.0), false)] {
                check_click(&line(), &st, p, painted, "projecting caps");
            }
        }
        let outside = dashed(vec![10.0, 10.0], StrokeAlign::Outside);
        for (p, painted) in [((50.0, -19.0), true), ((50.0, -25.0), false), ((50.0, 5.0), false)] {
            check_click(&square(), &outside, p, painted, "outside a square");
        }
    }

    /// An inside stroke of a path that ends closed shows the caps of an open subpath's dashes inside the fill
    /// alone. A click beside the line that closes that subpath for the fill hits a cap as close as it is shown.
    #[test]
    fn clicks_find_the_caps_of_dashes_up_to_the_side_they_show_on() {
        // The open subpath ends at (0, 50), and its last cap reaches from there to (10, 40) inside the fill.
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 50.0)]);
        bp.extend(closed_polyline(&[(200.0, 0.0), (300.0, 0.0), (300.0, 100.0)]).iter());
        let st = stroke(10.0, |s| {
            (s.cap, s.align) = (LineCap::Square, StrokeAlign::Inside);
            s.dash = Some(Dash { pattern: vec![10.0, 10.0], offset: 0.0, align_corners: false });
        });
        for (x, painted) in [(8.0, true), (5.0, true), (-0.5, true), (-2.0, false), (-8.0, false)] {
            assert_eq!(st.hits(&bp, FillRule::NonZero, Point::new(x, 44.0), 1.0), painted, "at {x}");
        }
    }

    /// Past the limit on edges tested one by one, the cap of a dash needs a nearby side of the fill that the
    /// stroke is kept on: open lines without an area have none for an inside stroke, and are all outside for
    /// an outside one.
    #[test]
    fn dash_caps_near_many_edges_show_on_the_painted_side_only() {
        let mut bp = BezPath::new();
        for k in 0..9 {
            let y = f64::from(k) / 10.0;
            bp.extend(polyline(&[(0.0, y), (100.0, y)]).elements().iter().copied());
        }
        bp.extend(closed_polyline(&[(200.0, 200.0)]).elements().iter().copied());
        let (p, tol) = (Point::new(-5.0, 1.0), 6.0);
        assert!(edges_near(&bp, p, tol).len() > MOST_EDGES_BESIDE);
        for (align, painted) in [(StrokeAlign::Inside, false), (StrokeAlign::Outside, true)] {
            let st = stroke(10.0, |s| {
                (s.cap, s.align) = (LineCap::Square, align);
                s.dash = Some(Dash { pattern: vec![10.0, 10.0], offset: 0.0, align_corners: false });
            });
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, tol), painted, "{align:?}");
        }
    }

    /// The caps of a stroke's dashes are made once for the pointer moves beside it.
    #[test]
    fn dash_caps_are_kept_between_clicks() {
        let st = stroke(20.0, |s| {
            s.cap = LineCap::Square;
            s.dash = Some(Dash { pattern: vec![10.0, 10.0], offset: 0.0, align_corners: false });
        });
        let builds = || crate::stroke_geometry::DASH_CAP_BUILDS.with(std::cell::Cell::get);
        let before = builds();
        for (x, y) in [(-9.0, 9.0), (-8.0, 8.0), (-7.0, -9.0)] {
            assert!(st.hits(&line(), FillRule::NonZero, Point::new(x, y), 0.1), "({x}, {y})");
        }
        assert_eq!(builds() - before, 1);
    }

    /// The round cap of a wide end that folds back beside a narrow line hits all round, also where the
    /// narrow line is nearer.
    #[test]
    fn clicks_hit_a_round_cap_beside_a_narrow_line() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0), (10.0, 30.0)]);
        let st = stroke(40.0, |s| {
            s.cap = LineCap::Round;
            s.profile = Some(WidthProfile { points: vec![(0.0, 0.1, 0.1), (1.0, 1.0, 1.0)] });
        });
        // 17.9 pt from the end, and 14 pt from the narrow line.
        let p = Point::new(2.0, 14.0);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)));
    }

    /// A wide segment that folds back past the far end of the narrow one before it hits there too,
    /// whether the path runs straight through that far end or turns there.
    #[test]
    fn clicks_hit_a_wide_segment_beside_the_far_end_of_a_narrow_one() {
        let widths = [(0.0, 0.02), (0.34, 0.02), (0.66, 0.2), (1.0, 1.0)];
        let st = stroke(120.0, |s| s.profile = Some(WidthProfile { points: widths.map(|(t, w)| (t, w, w)).to_vec() }));
        // 37 pt from the wide segment, near its end, where it is painted up to 59 pt from it. The path's
        // first segment is the nearest one and is painted 1.2 pt from it.
        let p = Point::new(-5.0, 3.0);
        for start in [(-200.0, 0.0), (-200.0, -40.0)] {
            let bp = polyline(&[start, (0.0, 0.0), (200.0, 0.0), (0.0, 40.0)]);
            assert!(st.hits(&bp, FillRule::NonZero, p, 0.1), "from {start:?}");
            assert!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)), "a short line, from {start:?}");
        }
    }

    /// A closed path of two curves that meet at a right angle at both ends. The stroke is 30 pt a side
    /// where the path starts and 3 pt where it ends, so its width steps at that corner.
    #[test]
    fn clicks_follow_the_step_in_width_of_a_closed_path_of_two_curves() {
        let mut bp = polyline(&[(0.0, 0.0)]);
        bp.curve_to((60.0, -60.0), (140.0, -60.0), (200.0, 0.0));
        bp.curve_to((140.0, 60.0), (60.0, 60.0), (0.0, 0.0));
        bp.close_path();
        let st = stroke(60.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        for (x, y, painted, what) in [
            // 7 pt from the second curve, which is painted under 5 pt from it, and 19 pt from the first.
            (18.4, 7.1, true, "the wide start past the narrow end"),
            (-35.0, 0.0, true, "the miter of the wide start"),
            (-2.8, 11.3, false, "10 pt outside the narrow end"),
            (42.4, 46.5, false, "14 pt outside the second curve"),
        ] {
            let p = Point::new(x, y);
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), painted, "{what}");
            assert_eq!(st.hits_segment(&bp, FillRule::NonZero, p, p + Vec2::new(0.01, 0.0)), painted, "a short line at {what}");
        }
    }

    /// Check that a click at `p`, and a short line there, hit what `st` paints along `bp` when `painted`
    /// and miss it otherwise.
    fn check_click(bp: &BezPath, st: &StrokeLayer, p: (f64, f64), painted: bool, what: &str) {
        let p = Point::from(p);
        assert_eq!(st.hits(bp, FillRule::NonZero, p, 0.1), painted, "{what}: {p:?}");
        assert_eq!(st.hits_segment(bp, FillRule::NonZero, p, p + Vec2::new(0.0, 0.01)), painted, "{what}: a short line at {p:?}");
    }

    fn closed_polyline(points: &[(f64, f64)]) -> BezPath {
        let mut bp = polyline(points);
        bp.close_path();
        bp
    }

    /// A stroke `width` wide with the width factors `left` and `right` all along the path.
    fn sided(width: f64, left: f64, right: f64) -> StrokeLayer {
        stroke(width, |s| s.profile = Some(WidthProfile { points: vec![(0.0, left, right), (1.0, left, right)] }))
    }

    /// A stroke painted 20 pt above a line and not below it. At an anchor in the middle of the line a
    /// click below misses, as it does elsewhere along the line.
    #[test]
    fn clicks_beside_a_smooth_anchor_follow_the_side_they_are_on() {
        for (name, bp, left, right) in [
            ("open", polyline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]), 1.0, 0.0),
            ("two anchors at one point", polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 0.0), (200.0, 0.0)]), 1.0, 0.0),
            ("reversed", polyline(&[(200.0, 0.0), (100.0, 0.0), (0.0, 0.0)]), 0.0, 1.0),
            ("closed", closed_polyline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)]), 1.0, 0.0),
        ] {
            let st = sided(40.0, left, right);
            for (p, painted) in [((100.0, 10.0), false), ((60.0, 10.0), false), ((100.0, -10.0), true), ((60.0, -10.0), true)] {
                check_click(&bp, &st, p, painted, name);
            }
        }
    }

    /// The same where two curves meet smoothly at (100, -20).
    #[test]
    fn clicks_beside_a_smooth_anchor_between_curves_follow_the_side_they_are_on() {
        let mut bp = polyline(&[(0.0, 0.0)]);
        bp.curve_to((35.0, -15.0), (65.0, -20.0), (100.0, -20.0));
        bp.curve_to((135.0, -20.0), (165.0, -15.0), (200.0, 0.0));
        let st = sided(20.0, 1.0, 0.0);
        // Straight beside the anchor, half the click tolerance past the end of the first curve, and half a
        // point past it.
        for x in [100.0, 100.05, 100.5] {
            check_click(&bp, &st, (x, -12.0), false, "below");
            check_click(&bp, &st, (x, -28.0), true, "above");
        }
        // A long line that runs past the anchor on the side without width, and one on the other side.
        let line_hits = |y: f64| st.hits_segment(&bp, FillRule::NonZero, Point::new(80.0, y), Point::new(120.0, y));
        assert!(!line_hits(-12.0), "a long line below");
        assert!(line_hits(-28.0), "a long line above");
    }

    /// Straight beside an open end only the side with a width hits. A butt cap paints nothing past the
    /// end, and a round cap's radius shrinks from the painted side to the other.
    #[test]
    fn clicks_beside_an_open_end_follow_the_side_they_are_on() {
        let bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]);
        for (cap, past) in [(LineCap::Butt, false), (LineCap::Round, true)] {
            let st = StrokeLayer { cap, ..sided(40.0, 1.0, 0.0) };
            for (p, painted) in [((0.0, 10.0), false), ((200.0, 10.0), false), ((0.0, -10.0), true), ((200.0, -10.0), true)] {
                check_click(&bp, &st, p, painted, &format!("beside an end, {cap:?}"));
            }
            for p in [(-3.0, 1.0), (203.0, 1.0), (205.0, -5.0)] {
                check_click(&bp, &st, p, past, &format!("past an end, {cap:?}"));
            }
        }
    }

    /// Past an end but within the click tolerance of it, a click on the side without a width misses a
    /// stroke with butt or round caps, and one on the painted side hits. A brush's art counts at the wider
    /// side there.
    #[test]
    fn clicks_within_the_tolerance_past_an_open_end_follow_the_side_they_are_on() {
        let bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]);
        let butt = sided(40.0, 1.0, 0.0);
        let round = StrokeLayer { cap: LineCap::Round, ..butt.clone() };
        let brush = StrokeLayer { brush: Some("Art".into()), ..butt.clone() };
        for (name, st, other_side) in [("a butt cap", &butt, false), ("a round cap", &round, false), ("a brush", &brush, true)] {
            for (past, tol) in [(0.05, 0.1), (2.0, 3.0)] {
                for x in [-past, 200.0 + past] {
                    let hits = |y: f64| st.hits(&bp, FillRule::NonZero, Point::new(x, y), tol);
                    assert_eq!(hits(10.0), other_side, "{name}: the side without a width, x {x}, tolerance {tol}");
                    assert!(hits(-10.0), "{name}: the painted side, x {x}, tolerance {tol}");
                }
            }
        }
    }

    /// An anchor 2 pt before a corner, in line with it. A click past the bevel misses though it is within
    /// 20 pt of that anchor, and a round join is painted there.
    #[test]
    fn clicks_past_a_bevel_miss_beside_a_smooth_anchor_just_before_the_corner() {
        let points = [(0.0, 0.0), (198.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)];
        let mut back = points;
        back.reverse();
        let (open, reversed, closed) = (polyline(&points[..4]), polyline(&back[1..]), closed_polyline(&points));
        let even = |st: &StrokeLayer| StrokeLayer { profile: sided(1.0, 1.0, 1.0).profile, ..st.clone() };
        let past_bevel = (212.0, -12.0);
        for (name, bp, align, width) in [
            ("open", &open, StrokeAlign::Center, 40.0),
            ("reversed", &reversed, StrokeAlign::Center, 40.0),
            ("closed", &closed, StrokeAlign::Center, 40.0),
            ("closed, outside", &closed, StrokeAlign::Outside, 20.0),
        ] {
            for (join, limit) in [(LineJoin::Bevel, 10.0), (LineJoin::Miter, 1.0)] {
                let plain = stroke(width, |s| (s.align, s.join, s.miter_limit) = (align, join, limit));
                for st in [even(&plain), plain] {
                    let what = format!("{name}, {join:?}, profile {}", st.profile.is_some());
                    check_click(bp, &st, past_bevel, false, &what);
                    for on in [(207.0, -7.0), (199.0, -15.0), (215.0, 2.0)] {
                        check_click(bp, &st, on, true, &what);
                    }
                }
            }
            let round = stroke(width, |s| (s.align, s.join) = (align, LineJoin::Round));
            for st in [even(&round), round] {
                check_click(bp, &st, past_bevel, true, &format!("{name}, round join, profile {}", st.profile.is_some()));
            }
        }
    }

    /// The width drops from 20 pt a side to 2 pt between an anchor and the corner 2 pt after it. A click
    /// past the tip of the narrow miter misses.
    #[test]
    fn clicks_past_a_narrow_miter_miss_beside_a_wide_smooth_anchor() {
        let bp = polyline(&[(0.0, 0.0), (198.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        let widths = [(0.0, 1.0), (0.495, 1.0), (0.5, 0.1), (1.0, 0.1)];
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: widths.map(|(t, w)| (t, w, w)).to_vec() }));
        check_click(&bp, &st, (206.0, -6.0), false, "past the miter");
        check_click(&bp, &st, (199.0, -8.0), true, "beside the narrowing part");
    }

    /// A butt cap stops the stroke at the end of the path, also beside an anchor 2 pt before that end, at
    /// either end of the path and with a width profile.
    #[test]
    fn clicks_past_a_butt_end_miss_beside_a_smooth_anchor_just_before_it() {
        let points = [(0.0, 0.0), (198.0, 0.0), (200.0, 0.0)];
        let mut back = points;
        back.reverse();
        for (name, bp) in [("open", polyline(&points)), ("reversed", polyline(&back))] {
            for profile in [None, sided(1.0, 1.0, 1.0).profile] {
                let what = format!("{name}, profile {}", profile.is_some());
                let capped = |cap| StrokeLayer { cap, profile: profile.clone(), ..stroke(40.0, |_| {}) };
                check_click(&bp, &capped(LineCap::Butt), (212.0, 3.0), false, &format!("a butt cap, {what}"));
                check_click(&bp, &capped(LineCap::Butt), (199.0, 15.0), true, &format!("a butt cap, {what}"));
                check_click(&bp, &capped(LineCap::Round), (212.0, 3.0), true, &format!("a round cap, {what}"));
            }
        }
    }

    /// Past an open end a stroke with a brush reaches as far as it is wide at that end, with an anchor 2 pt
    /// before the end and without one: a stroke as wide all along hits there, and one that narrows to
    /// nothing over the last 2 pt misses. Both ends of the path are tested.
    #[test]
    fn a_brush_reaches_past_an_open_end_by_the_width_there() {
        let narrow_end = vec![(0.0, 1.0, 1.0), (0.99, 1.0, 1.0), (1.0, 0.0, 0.0)];
        let narrow_start = vec![(0.0, 0.0, 0.0), (0.01, 1.0, 1.0), (1.0, 1.0, 1.0)];
        let even = vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)];
        for (name, points) in [("an anchor", &[(0.0, 0.0), (198.0, 0.0), (200.0, 0.0)][..]), ("no anchor", &[(0.0, 0.0), (200.0, 0.0)])] {
            let back: Vec<(f64, f64)> = points.iter().rev().copied().collect();
            for (way, bp, narrow) in [("end", polyline(points), &narrow_end), ("start", polyline(&back), &narrow_start)] {
                for (profile, hits) in [(&even, true), (narrow, false)] {
                    let st = stroke(40.0, |s| {
                        s.profile = Some(WidthProfile { points: profile.clone() });
                        s.brush = Some("Art".into());
                    });
                    check_click(&bp, &st, (212.0, 3.0), hits, &format!("{name}, past the {way}, {profile:?}"));
                }
            }
        }
    }

    /// Past a smooth anchor that is not close to an open end, a stroke with a brush is as wide as the next
    /// segment says: beside a narrow part after a wide one, on an open and a closed path, and past a bevel.
    #[test]
    fn a_brush_does_not_reach_past_a_smooth_anchor_away_from_an_open_end() {
        let brush = |st: StrokeLayer| StrokeLayer { brush: Some("Art".into()), ..st };
        let widths = |narrow: f64| {
            let points = vec![(0.0, 1.0, 1.0), (narrow, 1.0, 1.0), (narrow + 0.001, 0.1, 0.1), (1.0, 0.1, 0.1)];
            brush(stroke(40.0, |s| s.profile = Some(WidthProfile { points })))
        };
        let points = [(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)];
        let closed = closed_polyline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)]);
        for (name, bp, st) in [("open", polyline(&points), widths(0.5)), ("closed", closed, widths(0.125))] {
            check_click(&bp, &st, (112.0, 5.0), false, &format!("beside the narrow part, {name}"));
            check_click(&bp, &st, (90.0, 15.0), true, &format!("beside the wide part, {name}"));
        }
        let corner = polyline(&[(0.0, 0.0), (198.0, 0.0), (200.0, 0.0), (200.0, 200.0)]);
        let bevel = brush(stroke(40.0, |s| s.join = LineJoin::Bevel));
        check_click(&corner, &bevel, (212.0, -12.0), false, "past a bevel");
        check_click(&corner, &bevel, (207.0, -7.0), true, "on a bevel");
    }

    /// A stroke with a width profile stops at the butt end of a curve, for a click, a short line and a long
    /// line across the path past that end. A round cap is painted there, and so is a brush's art.
    #[test]
    fn clicks_past_the_butt_end_of_a_curve_with_a_width_profile_miss() {
        let mut bp = polyline(&[(0.0, 0.0)]);
        bp.curve_to((35.0, -15.0), (65.0, -20.0), (100.0, -20.0));
        let butt = sided(20.0, 1.0, 1.0);
        let round = StrokeLayer { cap: LineCap::Round, ..butt.clone() };
        let brush = StrokeLayer { brush: Some("Art".into()), ..butt.clone() };
        for (name, st, past) in [("a butt cap", &butt, false), ("a round cap", &round, true), ("a brush", &brush, true)] {
            check_click(&bp, st, (106.0, -18.0), past, name);
            check_click(&bp, st, (98.0, -13.0), true, name);
            let across = |x: f64| st.hits_segment(&bp, FillRule::NonZero, Point::new(x, -50.0), Point::new(x, 10.0));
            assert_eq!(across(106.0), past, "{name}: a long line past the end");
            assert!(across(98.0), "{name}: a long line across the end of the curve");
        }
    }

    /// Past the open end of a curve that bends tightly, a stroke with a brush reaches as far as half its
    /// width, with and without a width profile. Where a bevel follows the same curve, clicks past it miss.
    #[test]
    fn a_brush_reaches_past_the_open_end_of_a_tight_curve() {
        let bent = curve([(90.0, -60.0), (90.0, 0.0), (100.0, 0.0), (100.0, 0.0)]);
        let brush = |st: StrokeLayer| StrokeLayer { brush: Some("Art".into()), ..st };
        for profile in [None, sided(1.0, 1.0, 1.0).profile] {
            let what = format!("profile {}", profile.is_some());
            let st = brush(StrokeLayer { profile, ..stroke(40.0, |_| {}) });
            check_click(&bent, &st, (110.0, 10.0), true, &what);
            check_click(&bent, &st, (120.5, 0.0), false, &format!("out of reach, {what}"));
        }
        let mut corner = bent;
        corner.line_to((100.0, -200.0));
        let bevel = brush(stroke(40.0, |s| s.join = LineJoin::Bevel));
        check_click(&corner, &bevel, (112.0, 12.0), false, "past a bevel");
        check_click(&corner, &bevel, (107.0, 7.0), true, "on the bevel");
    }

    fn curve(points: [(f64, f64); 4]) -> BezPath {
        let mut bp = polyline(&points[..1]);
        bp.curve_to(points[1], points[2], points[3]);
        bp
    }

    /// Checks each click of `clicks`, given as (past the end, down) and whether it is painted, at both ends
    /// of a line from (0, 0) to (200, 0), drawn in either direction and turned. `left` and `right` are the
    /// widths of a 40 pt stroke above and below the line.
    fn check_both_ends(cap: LineCap, (left, right): (f64, f64), clicks: &[((f64, f64), bool)]) {
        for (name, bp, sides) in
            [("drawn right", [(0.0, 0.0), (200.0, 0.0)], (left, right)), ("drawn left", [(200.0, 0.0), (0.0, 0.0)], (right, left))]
        {
            for align in [StrokeAlign::Center, StrokeAlign::Inside] {
                let st = StrokeLayer { cap, align, ..sided(40.0, sides.0, sides.1) };
                for turn in [0.0, 0.7] {
                    let turned = craft_geom::Affine::rotate(turn);
                    for &((past, down), painted) in clicks {
                        for x in [-past, 200.0 + past] {
                            let p = turned * Point::new(x, down);
                            check_click(&(turned * polyline(&bp)), &st, (p.x, p.y), painted, &format!("{cap:?}, {name}, {align:?}, turned {turn}"));
                        }
                    }
                }
            }
        }
    }

    /// A butt cap stops the stroke at the end of a curve with a handle on that end point, straight or bent,
    /// with and without a width profile.
    #[test]
    fn clicks_past_the_butt_end_of_a_curve_with_a_handle_on_its_end_miss() {
        let (a, b) = ((0.0, 0.0), (200.0, 0.0));
        for (name, points) in [
            ("a handle on the end", [a, (60.0, 0.0), b, b]),
            ("a handle on the start", [a, a, (140.0, 0.0), b]),
            ("handles on both ends", [a, a, b, b]),
            ("bent, a handle on the end", [a, (60.0, -40.0), b, b]),
            ("bent, a handle on the start", [a, a, (140.0, -40.0), b]),
        ] {
            let bp = curve(points);
            for profile in [None, sided(1.0, 1.0, 1.0).profile] {
                let what = format!("{name}, profile {}", profile.is_some());
                let st = StrokeLayer { profile, ..stroke(40.0, |_| {}) };
                for p in [(-12.0, 3.0), (212.0, 3.0)] {
                    check_click(&bp, &st, p, false, &what);
                    check_click(&bp, &StrokeLayer { cap: LineCap::Round, ..st.clone() }, p, true, &format!("a round cap, {what}"));
                }
                for p in [(3.0, -8.0), (197.0, -8.0)] {
                    check_click(&bp, &st, p, true, &what);
                }
            }
        }
    }

    /// Beside the end of a straight curve with a handle on that end point, only the side with a width hits.
    #[test]
    fn clicks_beside_a_handle_on_an_open_end_follow_the_side_they_are_on() {
        let bp = curve([(0.0, 0.0), (0.0, 0.0), (200.0, 0.0), (200.0, 0.0)]);
        let st = sided(40.0, 1.0, 0.0);
        for x in [0.0, 200.0] {
            check_click(&bp, &st, (x, 10.0), false, "below");
            check_click(&bp, &st, (x, -10.0), true, "above");
        }
    }

    /// A bevel stops the stroke at the corner after a straight curve with a handle on the corner.
    #[test]
    fn clicks_past_a_bevel_miss_beside_a_handle_on_the_corner() {
        let mut bp = curve([(0.0, 0.0), (60.0, 0.0), (200.0, 0.0), (200.0, 0.0)]);
        bp.line_to((200.0, 200.0));
        let st = stroke(40.0, |s| s.join = LineJoin::Bevel);
        check_click(&bp, &st, (212.0, -12.0), false, "past the bevel");
        check_click(&bp, &st, (207.0, -7.0), true, "on the bevel");
    }

    /// The stroke of a curve that bends tightly before a handle on its end point folds out past that end on
    /// one side: 18 pt left of the curve at 0.7 of it is (112.04, -12.67). Clicks hit there, and miss past
    /// the end where nothing is painted.
    #[test]
    fn clicks_hit_a_stroke_that_folds_past_the_butt_end_of_a_bent_curve() {
        let bp = curve([(90.0, -60.0), (90.0, 0.0), (100.0, 0.0), (100.0, 0.0)]);
        for profile in [None, sided(1.0, 1.0, 1.0).profile] {
            let what = format!("profile {}", profile.is_some());
            let st = StrokeLayer { profile, ..stroke(40.0, |_| {}) };
            check_click(&bp, &st, (112.04, -12.67), true, &format!("the fold, {what}"));
            check_click(&bp, &st, (110.0, 10.0), false, &format!("the other side, {what}"));
            check_click(&bp, &st, (112.0, 1.0), false, &format!("straight out, {what}"));
        }
    }

    /// Past a butt end of a curve that bends tightly, clicks miss where no part of the curve is straight
    /// across: behind the parts that run past the click, and just outside the stroke's edge, 0.44 pt from it
    /// at (24, 14).
    #[test]
    fn clicks_past_the_butt_end_of_a_tight_curve_miss_where_it_does_not_fold_to_them() {
        let hairpin = curve([(80.0, 40.0), (0.0, 80.0), (20.0, 0.0), (80.0, 20.0)]);
        let hook = curve([(20.0, 20.0), (30.0, 50.0), (90.0, 100.0), (0.0, 20.0)]);
        for profile in [None, sided(1.0, 1.0, 1.0).profile] {
            let what = format!("profile {}", profile.is_some());
            let st = StrokeLayer { profile, ..stroke(40.0, |_| {}) };
            check_click(&hairpin, &st, (98.0, 33.0), false, &format!("past the start, {what}"));
            check_click(&hairpin, &st, (98.0, 26.0), false, &format!("past the end, {what}"));
            check_click(&hook, &st, (24.0, 14.0), false, &format!("beside the edge, {what}"));
        }
    }

    /// Clicks past a butt end hit where the middle of a symmetric curve is straight across from them, 35 pt
    /// away on a stroke that reaches 36, and where a long curve passes 9.2 pt from its own end on a stroke
    /// that reaches 10.
    #[test]
    fn clicks_past_a_butt_end_hit_where_the_curve_passes_them() {
        let arch = curve([(0.0, 0.0), (0.0, 40.0), (20.0, 40.0), (20.0, 0.0)]);
        let long = curve([(0.0, 0.0), (8000.0, 8000.0), (-8000.0, 8000.0), (10.0, 0.0)]);
        for profile in [None, sided(1.0, 1.0, 1.0).profile] {
            let what = format!("profile {}", profile.is_some());
            let st = |width: f64| StrokeLayer { profile: profile.clone(), ..stroke(width, |_| {}) };
            check_click(&arch, &st(72.0), (10.0, -5.0), true, &format!("under the middle, {what}"));
            check_click(&arch, &st(68.0), (10.0, -5.0), false, &format!("out of reach of the middle, {what}"));
            check_click(&long, &st(20.0), (12.0, -1.0), true, &format!("a long curve, {what}"));
        }
    }

    /// Long lines hit a stroke that folds past the butt end of a tight curve, though the points where they
    /// come nearest to the curve are past that end: 30 pt of the first line are painted, and 3 pt of the
    /// second. A line that stays past both ends misses.
    #[test]
    fn long_lines_hit_a_stroke_that_folds_past_a_butt_end() {
        let hook = curve([(70.0, 30.0), (90.0, 100.0), (70.0, 20.0), (80.0, 20.0)]);
        let cup = curve([(50.0, 90.0), (50.0, 80.0), (80.0, 50.0), (80.0, 80.0)]);
        for profile in [None, sided(1.0, 1.0, 1.0).profile] {
            let hits = |bp: &BezPath, width: f64, a: (f64, f64), b: (f64, f64)| {
                let st = StrokeLayer { profile: profile.clone(), ..stroke(width, |_| {}) };
                st.hits_segment(bp, FillRule::NonZero, a.into(), b.into())
            };
            let what = format!("profile {}", profile.is_some());
            assert!(hits(&hook, 60.0, (64.319, -140.224), (130.678, 152.344)), "{what}: across the hook");
            assert!(hits(&cup, 40.0, (-71.0, 93.0), (229.0, 93.0)), "{what}: across the cup");
            assert!(!hits(&cup, 40.0, (-71.0, 97.0), (229.0, 97.0)), "{what}: past the cup");
        }
    }

    /// The radius of a round cap runs from the width of one side to that of the other: with 20 pt above and
    /// none below it is 15 pt at 45° up, 10 pt straight out and 5 pt at 45° down.
    #[test]
    fn clicks_past_a_round_cap_follow_both_sides_widths() {
        let clicks = [
            ((10.2, -10.2), true),
            ((11.0, -11.0), false),
            ((9.5, 0.0), true),
            ((10.5, 0.0), false),
            ((3.2, 3.2), true),
            ((3.9, 3.9), false),
            ((5.0, 5.0), false),
        ];
        check_both_ends(LineCap::Round, (1.0, 0.0), &clicks);
        // Even sides give a half disc of their width.
        let disc = [((13.9, -13.9), true), ((13.9, 13.9), true), ((14.5, -14.5), false), ((14.5, 14.5), false), ((20.5, 0.0), false)];
        check_both_ends(LineCap::Round, (1.0, 1.0), &disc);
    }

    /// A long line past the end hits where it crosses the round cap, though its point nearest to the end is
    /// not painted, and misses where it stays on the side without a width.
    #[test]
    fn long_lines_past_a_round_cap_follow_both_sides_widths() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let st = StrokeLayer { cap: LineCap::Round, ..sided(40.0, 1.0, 0.0) };
        let hits = |a: (f64, f64), b: (f64, f64)| st.hits_segment(&bp, FillRule::NonZero, a.into(), b.into());
        assert!(!st.hits(&bp, FillRule::NonZero, Point::new(203.6, 3.6), 0.0), "the nearest point");
        assert!(hits((195.0, 12.2), (215.0, -7.8)), "across the cap");
        assert!(!hits((195.0, 10.0), (215.0, 10.0)), "below the cap");
    }

    /// A projecting cap is as wide as the stroke at its end on each side, and half that far out: with 20 pt
    /// above and none below it is 10 pt deep.
    #[test]
    fn clicks_past_a_projecting_cap_follow_both_sides_widths() {
        let clicks = [
            ((8.0, -15.0), true),
            ((9.5, -19.5), true),
            ((8.0, -1.0), true),
            ((8.0, 0.5), false),
            ((8.0, 5.0), false),
            ((10.5, -10.0), false),
            ((5.0, -20.5), false),
        ];
        check_both_ends(LineCap::Square, (1.0, 0.0), &clicks);
        let square = [((19.5, -19.5), true), ((19.5, 19.5), true), ((20.5, 0.0), false), ((5.0, 20.5), false)];
        check_both_ends(LineCap::Square, (1.0, 1.0), &square);
    }

    /// A projecting cap takes the width at its own end, not that of the widest point, and an end without a
    /// width has none.
    #[test]
    fn clicks_past_a_projecting_cap_follow_the_width_at_its_end() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let narrowing = |end: f64| {
            stroke(40.0, |s| {
                s.cap = LineCap::Square;
                s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, end, end)] });
            })
        };
        for (p, painted) in [((-19.5, 19.5), true), ((-20.5, 0.0), false), ((209.5, 9.5), true), ((212.0, 0.0), false), ((205.0, 12.0), false)] {
            check_click(&bp, &narrowing(0.5), p, painted, "half as wide at the end");
        }
        check_click(&bp, &narrowing(0.0), (200.5, 0.0), false, "no width at the end");
        check_click(&bp, &narrowing(0.0), (-19.5, 19.5), true, "no width at the end");
    }

    /// A step in the width just before an end does not set the width of the cap there, and a step at the end
    /// itself gives the cap the width on the path's side of it.
    #[test]
    fn clicks_past_a_cap_beside_a_step_in_width_follow_the_width_at_the_end() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let capped = |cap: LineCap, points: &[(f64, f64)]| {
            let points = points.iter().map(|&(t, w)| (t, w, w)).collect();
            StrokeLayer { cap, ..stroke(40.0, |s| s.profile = Some(WidthProfile { points })) }
        };
        let near = 0.99999995;
        for cap in [LineCap::Round, LineCap::Square] {
            let wide = capped(cap, &[(0.0, 0.0), (near, 0.0), (near, 1.0), (1.0, 1.0)]);
            check_click(&bp, &wide, (210.0, 0.0), true, &format!("{cap:?}, wide after the step"));
            check_click(&bp, &wide, (220.5, 0.0), false, &format!("{cap:?}, past the wide cap"));
            let narrow = capped(cap, &[(0.0, 1.0), (near, 1.0), (near, 0.0), (1.0, 0.0)]);
            check_click(&bp, &narrow, (210.0, 0.0), false, &format!("{cap:?}, narrow after the step"));
            let at_end = capped(cap, &[(0.0, 1.0), (1.0, 1.0), (1.0, 0.0)]);
            check_click(&bp, &at_end, (210.0, 0.0), true, &format!("{cap:?}, a step at the end"));
            let at_start = capped(cap, &[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)]);
            check_click(&bp, &at_start, (-10.0, 0.0), true, &format!("{cap:?}, a step at the start"));
        }
    }

    /// Where the width steps at an end and steps again just beside it, the cap is as wide as the stroke is
    /// drawn between the two steps: half as wide, and 10 pt deep.
    #[test]
    fn clicks_past_a_projecting_cap_follow_the_step_at_its_end() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let near = 5e-10;
        let at_start = vec![(0.0, 1.0, 1.0), (0.0, 0.5, 0.5), (near, 0.5, 0.5), (near, 0.0, 0.0), (1.0, 0.0, 0.0)];
        let at_end = vec![(0.0, 0.0, 0.0), (1.0 - near, 0.0, 0.0), (1.0 - near, 0.5, 0.5), (1.0, 0.5, 0.5), (1.0, 1.0, 1.0)];
        for (points, x, out) in [(at_start, 0.0, -1.0), (at_end, 200.0, 1.0)] {
            let st = stroke(40.0, |s| (s.cap, s.profile) = (LineCap::Square, Some(WidthProfile { points })));
            check_click(&bp, &st, (x + out * 5.0, 0.0), true, "on the cap");
            check_click(&bp, &st, (x + out * 12.0, 0.0), false, "past the cap");
            check_click(&bp, &st, (x + out * 5.0, 12.0), false, "beside the cap");
        }
    }

    /// A line from (0, 0) to x = `end` in a closed rectangle whose right edge is at x = 300. A width on the
    /// left of the path is outside the rectangle, or inside it with `inward`. The rectangle is the `last`
    /// subpath or the first.
    fn line_in_a_rectangle(end: f64, inward: bool, last: bool) -> BezPath {
        let mut corners = [(-100.0, -100.0), (300.0, -100.0), (300.0, 100.0), (-100.0, 100.0)];
        if inward {
            corners.reverse();
        }
        let (line, rectangle) = (polyline(&[(0.0, 0.0), (end, 0.0)]), closed_polyline(&corners));
        let parts = if last { [line, rectangle] } else { [rectangle, line] };
        BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect())
    }

    /// The cap of a line before a closed rectangle is as wide as the renderer draws it, twice as wide for an
    /// inside or outside stroke as on an open path, and stays on that side of the whole path. With 40 pt above
    /// the line and none below, a projecting cap is 20 pt deep. After the rectangle the path ends open, and
    /// the cap is half as wide and on both sides.
    #[test]
    fn caps_of_a_line_beside_a_closed_subpath_follow_the_whole_path() {
        let st = |cap, align, right| StrokeLayer { cap, align, ..sided(40.0, 1.0, right) };
        let (inside, outside) = (st(LineCap::Square, StrokeAlign::Inside, 0.0), st(LineCap::Square, StrokeAlign::Outside, 0.0));
        let far = line_in_a_rectangle(200.0, false, true);
        check_click(&far, &inside, (215.0, -15.0), true, "inside");
        check_click(&far, &inside, (215.0, 5.0), false, "inside, the side without a width");
        check_click(&far, &inside, (222.0, -15.0), false, "inside, past the cap");
        check_click(&far, &outside, (215.0, -15.0), false, "outside, a cap in the rectangle");
        for (st, inward, inner) in [(&inside, false, true), (&outside, true, false)] {
            let near = line_in_a_rectangle(290.0, inward, true);
            check_click(&near, st, (295.0, -30.0), inner, &format!("{:?}, before the edge", st.align));
            check_click(&near, st, (305.0, -30.0), !inner, &format!("{:?}, past the edge", st.align));
        }
        // Even sides give a half disc.
        let round = st(LineCap::Round, StrokeAlign::Inside, 1.0);
        check_click(&far, &round, (215.0, -30.0), true, "a round cap");
        check_click(&far, &round, (215.0, 38.0), false, "past a round cap");
        let open = line_in_a_rectangle(290.0, false, false);
        check_click(&open, &inside, (295.0, -15.0), true, "the line last");
        check_click(&open, &inside, (295.0, -30.0), false, "the line last, past the cap");
    }

    /// A long line hits a cap only on the side of the whole path an aligned stroke paints, and the fill
    /// closes an open subpath with a line of its own: from (0, 100) to (0, 0) here. The cap past (0, 0) is
    /// outside, and the line leaves the fill 1 pt below it, at (0, 21), after its middle.
    #[test]
    fn long_lines_miss_a_cap_past_the_line_that_closes_the_fill() {
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        bp.extend(closed_polyline(&[(500.0, 0.0), (600.0, 0.0), (600.0, 100.0)]).elements().iter().copied());
        let hits = |align| {
            let st = StrokeLayer { cap: LineCap::Square, align, ..sided(20.0, 0.0, 1.0) };
            st.hits_segment(&bp, FillRule::NonZero, Point::new(45.0, 75.0), Point::new(-35.0, -21.0))
        };
        assert!(!hits(StrokeAlign::Inside), "the cap is outside the fill");
        assert!(hits(StrokeAlign::Outside), "the cap of an outside stroke");
    }

    /// A line from (0, 0) to x = `end` beside an open triangle that covers x < 210 around the line's end, up to
    /// the line that closes its fill, which nothing is stroked along. A square far away ends the path closed.
    fn line_across_a_closing_edge(end: f64) -> BezPath {
        line_near_a_closing_edge(0.0, end)
    }

    /// [`line_across_a_closing_edge`] with a line that starts at x = `start`.
    fn line_near_a_closing_edge(start: f64, end: f64) -> BezPath {
        let parts = [
            polyline(&[(start, 0.0), (end, 0.0)]),
            polyline(&[(210.0, -1000.0), (-1000.0, 0.0), (210.0, 1000.0)]),
            closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]),
        ];
        BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect())
    }

    /// Where the edge of the fill cuts the cap of an aligned stroke off, a click just past that edge hits
    /// within the tolerance. The cap covers y from -40 to 0.
    #[test]
    fn clicks_within_the_tolerance_of_a_cap_the_fill_cuts_off_hit() {
        let bp = line_across_a_closing_edge(200.0);
        let st = |align| StrokeLayer { cap: LineCap::Square, align, ..sided(40.0, 1.0, 0.0) };
        for (align, outward) in [(StrokeAlign::Inside, 1.0), (StrokeAlign::Outside, -1.0)] {
            let hits = |past: f64, y: f64| st(align).hits(&bp, FillRule::NonZero, Point::new(210.0 + outward * past, y), 0.1);
            assert!(hits(-0.05, -15.0), "{align:?}: on the cap");
            assert!(hits(0.05, -15.0), "{align:?}: within the tolerance");
            assert!(!hits(0.2, -15.0), "{align:?}: past the tolerance");
            assert!(!hits(0.05, 5.0), "{align:?}: beside the cap");
        }
    }

    /// Where the edge of the fill cuts a stroke off, a click past a corner of what is left hits by its
    /// distance to that corner: (0.06, 0.06) is 0.085 pt away, within a tolerance of 0.1 pt, and (0.08, 0.08)
    /// is 0.113 pt away. The body covers y from -20 to 20 up to x = 210, or up to 209.99 where its butt end
    /// stops just before the edge.
    #[test]
    fn clicks_past_a_corner_the_fill_cuts_follow_their_distance_to_it() {
        let flat = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        for profile in [None, Some(flat)] {
            let what = if profile.is_some() { "with a width profile" } else { "without a width profile" };
            let st = |align| stroke(20.0, |s| (s.cap, s.align, s.profile) = (LineCap::Butt, align, profile.clone()));
            for (align, outward) in [(StrokeAlign::Inside, 1.0), (StrokeAlign::Outside, -1.0)] {
                let bp = line_across_a_closing_edge(400.0);
                let hits = |past: f64, beside: f64| {
                    let y = 20.0 + beside;
                    [y, -y].map(|y| st(align).hits(&bp, FillRule::NonZero, Point::new(210.0 + outward * past, y), 0.1))
                };
                assert_eq!(hits(0.06, 0.06), [true; 2], "{align:?} {what}: within the tolerance of the corner");
                assert_eq!(hits(0.08, 0.08), [false; 2], "{align:?} {what}: past the tolerance of the corner");
                assert_eq!(hits(0.06, -5.0), [true; 2], "{align:?} {what}: beside the body");
                assert_eq!(hits(0.12, -5.0), [false; 2], "{align:?} {what}: past the edge");
            }
            let short = line_across_a_closing_edge(209.99);
            let hits = |x: f64, y: f64| st(StrokeAlign::Inside).hits(&short, FillRule::NonZero, Point::new(x, y), 0.1);
            assert!(hits(210.05, 20.06), "{what}: past the edge and a butt end before it");
            assert!(!hits(210.08, 20.08), "{what}: past the tolerance of a butt end before the edge");
        }
        // A projecting cap beside the closed subpath covers y from -40 to 0.
        let bp = line_across_a_closing_edge(200.0);
        for (align, outward) in [(StrokeAlign::Inside, 1.0), (StrokeAlign::Outside, -1.0)] {
            let st = StrokeLayer { cap: LineCap::Square, join: LineJoin::Round, align, ..sided(40.0, 1.0, 0.0) };
            let hits = |past: f64| st.hits(&bp, FillRule::NonZero, Point::new(210.0 + outward * past, -40.0 - past), 0.1);
            assert!(hits(0.06), "{align:?}: within the tolerance of a cap's corner");
            assert!(!hits(0.08), "{align:?}: past the tolerance of a cap's corner");
        }
    }

    /// What the edge of the fill cuts off entirely does not hit, however near it is to a click on either side
    /// of the edge. The fill ends at x = 210. The projecting cap starts at x = 212 and the body with butt ends
    /// at x = 211.
    #[test]
    fn clicks_near_an_edge_miss_what_it_cuts_off() {
        let wider = WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)] };
        let capped = (line_near_a_closing_edge(211.0, 212.0), LineCap::Square, Some(wider), -30.0);
        let body = (line_near_a_closing_edge(211.0, 251.0), LineCap::Butt, None, -5.0);
        for (bp, cap, profile, y) in [capped, body] {
            for (align, painted) in [(StrokeAlign::Inside, false), (StrokeAlign::Outside, true)] {
                let st = stroke(40.0, |s| (s.cap, s.align, s.profile) = (cap, align, profile.clone()));
                for x in [209.5, 210.5] {
                    assert_eq!(st.hits(&bp, FillRule::NonZero, Point::new(x, y), 3.0), painted, "{cap:?} {align:?}: x = {x}");
                }
            }
        }
    }

    /// Near an edge of the fill a click still finds a short line that lies wholly within its tolerance, on the
    /// side the stroke paints.
    #[test]
    fn clicks_near_an_edge_hit_a_short_line_beside_it() {
        for (align, [start, end]) in [(StrokeAlign::Inside, [207.0, 208.0]), (StrokeAlign::Outside, [212.0, 213.0])] {
            let bp = line_near_a_closing_edge(start, end);
            for cap in [LineCap::Butt, LineCap::Round] {
                let st = stroke(1.0, |s| (s.cap, s.align) = (cap, align));
                for x in [209.5, 210.5] {
                    assert!(st.hits(&bp, FillRule::NonZero, Point::new(x, 0.5), 3.0), "{cap:?} {align:?}: x = {x}");
                }
                assert!(!st.hits(&bp, FillRule::NonZero, Point::new(210.0, 4.0), 3.0), "{cap:?} {align:?}: past the tolerance");
            }
        }
    }

    /// A long line that only touches the painted side hits what the stroke paints there: at a corner of the
    /// fill, and along an edge of it.
    #[test]
    fn long_lines_hit_a_cap_where_they_touch_the_painted_side() {
        let parts = [
            polyline(&[(180.0, 0.0), (200.0, 0.0)]),
            polyline(&[(210.0, 0.0), (0.0, 100.0), (0.0, -100.0)]),
            closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]),
        ];
        let corner = BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect());
        let st = |align| StrokeLayer { cap: LineCap::Square, align, ..sided(40.0, 1.0, 1.0) };
        for angle in [0.0, 0.3, 2.0] {
            let turn = craft_geom::kurbo::Affine::rotate(angle);
            let hits = |bp: &BezPath, align, a: (f64, f64), b: (f64, f64)| {
                st(align).hits_segment(&(turn * bp), FillRule::NonZero, turn * Point::from(a), turn * Point::from(b))
            };
            assert!(hits(&corner, StrokeAlign::Inside, (210.0, -200.0), (210.0, 200.0)), "{angle}: at the corner");
            assert!(!hits(&corner, StrokeAlign::Inside, (211.0, -200.0), (211.0, 200.0)), "{angle}: past the corner");
            let edge = line_across_a_closing_edge(200.0);
            for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
                assert!(hits(&edge, align, (210.0, -100.0), (210.0, 100.0)), "{angle} {align:?}: along the edge");
            }
        }
    }

    /// The parts of a line inside and outside the fill are those whose middles are, for open and closed
    /// subpaths, curves and both fill rules.
    #[test]
    fn the_parts_of_a_line_on_each_side_of_a_fill_follow_the_fill() {
        let mut bp = curve([(0.0, 0.0), (120.0, -90.0), (-40.0, 130.0), (100.0, 40.0)]);
        bp.extend(closed_polyline(&[(10.0, -20.0), (90.0, 0.0), (60.0, 80.0), (20.0, 60.0)]).elements().iter().copied());
        bp.extend(closed_polyline(&[(30.0, 10.0), (30.0, 40.0), (70.0, 40.0), (70.0, 10.0)]).elements().iter().copied());
        let mut parts = 0;
        for k in 0..64_i32 {
            let across = Vec2::from_angle(f64::from(k) * 0.37) * 200.0;
            let at = Point::new(45.0 + f64::from(k % 7) * 3.1, 20.0 + f64::from(k % 5) * 4.3);
            let line = Line::new(at - across, at + across);
            for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                let mut length = 0.0;
                for inside in [true, false] {
                    for part in crate::stroke_geometry::probe_on_side(line, &bp, rule, inside).0 {
                        assert_eq!(fill_contains(&bp, rule, part.p0.midpoint(part.p1)), inside, "{k} {rule:?}: {part:?}");
                        length += (part.p1 - part.p0).hypot();
                        parts += 1;
                    }
                }
                assert!((length - 400.0).abs() < 1e-6, "{k} {rule:?}: {length} of 400 pt");
            }
        }
        assert!(parts > 300, "{parts} parts");
    }

    /// A line that touches a fill at one point finds it there: where a curved edge turns, and at a corner
    /// whose edges both leave the line at a small angle.
    #[test]
    fn a_line_finds_where_it_only_touches_a_fill() {
        let mut bulge = curve([(0.0, -100.0), (280.0, -60.0), (280.0, 60.0), (0.0, 100.0)]);
        bulge.close_path();
        let along = |degrees: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            (210.0 - 100.0 * sin, 100.0 * cos)
        };
        let wedge = closed_polyline(&[(210.0, 0.0), along(3.0), along(6.0)]);
        for (name, bp) in [("a curve", bulge), ("a narrow corner", wedge)] {
            for k in 0..32_i32 {
                let turn = craft_geom::kurbo::Affine::rotate(f64::from(k) * 0.2);
                let found = |x: f64| {
                    let line = turn * Line::new((x, -200.0), (x, 200.0));
                    let (parts, touches) = crate::stroke_geometry::probe_on_side(line, &(turn * &bp), FillRule::NonZero, true);
                    parts.into_iter().map(|part| part.p0).chain(touches).collect::<Vec<_>>()
                };
                let at = turn * Point::new(210.0, 0.0);
                assert!(found(210.0).iter().any(|p| p.distance(at) < 1e-2), "{name} {k}: {:?}", found(210.0));
                assert!(found(211.0).is_empty(), "{name} {k}: past it");
            }
        }
    }

    /// A line that runs half of the probe tolerance beside a short edge of the fill is on that side along the
    /// edge only, whether its middle is beside the edge or not. The edge runs from (210, 0) to (210, 10).
    #[test]
    fn a_long_line_beside_a_short_edge_is_on_its_side_along_the_edge_only() {
        let block = [(200.0, 0.0), (210.0, 0.0), (210.0, 10.0), (200.0, 10.0)];
        let mut hole = closed_polyline(&[(-900.0, -900.0), (900.0, -900.0), (900.0, 900.0), (-900.0, 900.0)]);
        hole.extend(closed_polyline(&block).elements().iter().copied());
        for (name, bp, rule, inside) in [("a block", closed_polyline(&block), FillRule::NonZero, true), ("a hole", hole, FillRule::EvenOdd, false)] {
            for (from, to) in [(-195.0, 205.0), (-20.0, 380.0)] {
                for angle in [0.0, 0.3, 2.0] {
                    let turn = craft_geom::kurbo::Affine::rotate(angle);
                    let x = 210.0 + 0.5 * crate::stroke_geometry::PROBE_TOL;
                    let line = turn * Line::new((x, from), (x, to));
                    let (parts, touches) = crate::stroke_geometry::probe_on_side(line, &(turn * &bp), rule, inside);
                    let what = format!("{name}, {from} to {to}, {angle}: {parts:?} {touches:?}");
                    let [part] = parts[..] else { panic!("{what}") };
                    let ends = [(part.p0, (210.0, 0.0)), (part.p1, (210.0, 10.0))];
                    assert!(ends.into_iter().all(|(p, at)| p.distance(turn * Point::from(at)) < 0.01), "{what}");
                    assert!(touches.is_empty(), "{what}");
                }
            }
        }
    }

    /// An edge shorter than the distance that tells a corner from an edge, just past the start of a long line
    /// or just before its end, is found with its length.
    #[test]
    fn a_short_edge_near_either_probe_end_is_found_along_the_edge() {
        let edge_end = 0.0005;
        let gap = 0.0002;
        let block = closed_polyline(&[(200.0, 0.0), (210.0, 0.0), (210.0, edge_end), (200.0, edge_end)]);
        let x = 210.0 + 0.5 * crate::stroke_geometry::PROBE_TOL;
        for (from, to) in [(-gap, 400.0 - gap), (edge_end + gap - 400.0, edge_end + gap)] {
            let line = Line::new((x, from), (x, to));
            let (parts, _) = crate::stroke_geometry::probe_on_side(line, &block, FillRule::NonZero, true);
            let [part] = parts[..] else { panic!("{from} to {to}: {parts:?}") };
            assert!(part.p0.distance(Point::new(x, 0.0)) < 1e-5, "{from} to {to}: {part:?}");
            assert!(part.p1.distance(Point::new(x, edge_end)) < 1e-5, "{from} to {to}: {part:?}");
        }
    }

    /// A corner of the fill that ends just short of a line is found wherever along the line it is.
    #[test]
    fn a_long_line_finds_a_corner_just_short_of_it() {
        let bp = closed_polyline(&[(210.0, 0.0), (150.0, 40.0), (150.0, -40.0)]);
        for (past, near) in [(0.5, true), (2.0, false)] {
            let x = 210.0 + past * crate::stroke_geometry::PROBE_TOL;
            for (from, to) in [(-200.0, 200.0), (-100.0, 300.0)] {
                let (parts, touches) = crate::stroke_geometry::probe_on_side(Line::new((x, from), (x, to)), &bp, FillRule::NonZero, true);
                let found: Vec<Point> = parts.iter().flat_map(|part| [part.p0, part.p1]).chain(touches).collect();
                assert_eq!(!found.is_empty(), near, "{past}, {from} to {to}: {found:?}");
                assert!(found.iter().all(|p| p.distance(Point::new(210.0, 0.0)) < 0.01), "{past}, {from} to {to}: {found:?}");
            }
        }
    }

    /// A long line just beside a short edge of the fill misses an open subpath of an inside stroke that it
    /// crosses far past that edge, and hits one that the stroke paints beside the edge. The line crosses the
    /// subpath at y = 100, and the body is 20 pt wide on each side of it.
    #[test]
    fn a_long_line_beside_a_short_edge_misses_a_stroke_far_past_it() {
        let st = stroke(20.0, |s| (s.cap, s.align) = (LineCap::Butt, StrokeAlign::Inside));
        for (bottom, painted) in [(10.0, false), (90.0, true)] {
            let mut bp = polyline(&[(180.0, 100.0), (230.0, 100.0)]);
            let block = closed_polyline(&[(200.0, 0.0), (210.0, 0.0), (210.0, bottom), (200.0, bottom)]);
            bp.extend(block.elements().iter().copied());
            let x = 210.0 + 0.5 * crate::stroke_geometry::PROBE_TOL;
            assert_eq!(st.hits_segment(&bp, FillRule::NonZero, Point::new(x, -90.0), Point::new(x, 200.0)), painted, "down to {bottom}");
        }
    }

    /// A cubic that draws a quadratic curve turns where the quadratic one does.
    #[test]
    fn a_raised_quadratic_turns_where_the_quadratic_does() {
        for k in 0..200_i32 {
            let point = |n: i32| Point::new(f64::from((k * 37 + n * 211) % 601), f64::from((k * 53 + n * 389) % 599));
            let quad = craft_geom::kurbo::QuadBez::new(point(1), point(2), point(3));
            let normal = Vec2::from_angle(f64::from(k) * 0.7) * 400.0;
            let turns = |seg| curve_tangent_extrema(seg, normal).into_iter().flatten().filter(|t| (0.001..0.999).contains(t)).collect::<Vec<_>>();
            let (expected, found) = (turns(PathSeg::Quad(quad)), turns(PathSeg::Cubic(quad.raise())));
            assert_eq!(expected.len(), found.len(), "{k}: {expected:?} {found:?}");
            assert!(expected.iter().zip(&found).all(|(a, b)| (a - b).abs() < 1e-9), "{k}: {expected:?} {found:?}");
        }
    }

    /// Near the edges of a fill a click finds what is left of a stroke within its tolerance, and only that:
    /// at a corner between two shapes that overlap, and past an edge that cuts most of a line off.
    #[test]
    fn clicks_near_an_edge_find_what_it_leaves() {
        let hits = |bp: &BezPath, width: f64, align, (x, y): (f64, f64), tol: f64| {
            stroke(width, |s| (s.cap, s.align) = (LineCap::Butt, align)).hits(bp, FillRule::NonZero, Point::new(x, y), tol)
        };
        // One open triangle covers x < 100 around (100, 50) and the other y > 50, both up to the lines that
        // close their fills, which nothing is stroked along.
        let parts = [
            polyline(&[(90.0, 50.0), (130.0, 50.0)]),
            polyline(&[(100.0, -1000.0), (-1000.0, 50.0), (100.0, 1000.0)]),
            polyline(&[(-1000.0, 50.0), (100.0, 2000.0), (1000.0, 50.0)]),
            closed_polyline(&[(3000.0, 3000.0), (3100.0, 3000.0), (3100.0, 3100.0), (3000.0, 3100.0)]),
        ];
        let overlap = BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect());
        assert!(hits(&overlap, 40.0, StrokeAlign::Outside, (99.95, 50.05), 0.1), "in the overlap");
        assert!(!hits(&overlap, 40.0, StrokeAlign::Outside, (99.85, 50.15), 0.1), "farther into the overlap");
        // 1 pt of the line is left, up to x = 210. Its nearest point is 1.12 pt away.
        let stub = line_near_a_closing_edge(209.0, 400.0);
        assert!(hits(&stub, 0.5, StrokeAlign::Inside, (211.0, 1.0), 3.0), "past the edge");
        assert!(!hits(&stub, 0.5, StrokeAlign::Inside, (211.0, 1.0), 1.0), "past the tolerance");
    }

    /// With more edges of the fill near a click than are looked at one by one, its distance to the stroke
    /// decides, but not where the fill cuts off all that is near.
    #[test]
    fn clicks_near_many_edges_go_by_the_distance_to_the_stroke() {
        let mut bp = BezPath::new();
        for i in 0..20 {
            let y = f64::from(i) / 40.0;
            bp.extend(polyline(&[(0.0, y), (250.0, y)]).elements().iter().copied());
        }
        // The fill ends at x = 210.
        bp.extend(line_near_a_closing_edge(0.0, 250.0).elements().iter().copied());
        let st = stroke(1.0, |s| (s.cap, s.align) = (LineCap::Butt, StrokeAlign::Inside));
        for ((x, y), painted) in [((212.0, -2.0), true), ((240.0, 0.2), false)] {
            assert!(edges_near(&bp, Point::new(x, y), 3.0).len() > MOST_EDGES_BESIDE, "({x}, {y})");
            assert_eq!(st.hits(&bp, FillRule::NonZero, Point::new(x, y), 3.0), painted, "({x}, {y})");
        }
    }

    /// Finding the winding along a line looks at each fill edge once, or three times to find where the line only
    /// touches a side, however many edges the line crosses.
    #[test]
    fn a_long_line_is_split_across_many_lines_in_a_few_looks_at_each_edge() {
        let mut bp = BezPath::new();
        for i in 0..500 {
            bp.extend(polyline(&[(0.0, f64::from(i)), (100.0, f64::from(i))]).elements().iter().copied());
        }
        bp.extend(closed_polyline(&[(-100.0, -100.0), (200.0, -100.0), (200.0, 700.0), (-100.0, 700.0)]).elements().iter().copied());
        let edges = crate::stroke_geometry::fill_edges(&bp).count();
        let looked_at = || crate::stroke_geometry::WINDING_EDGES.with(std::cell::Cell::get);
        let line = Line::new((50.0, -50.0), (50.0, 650.0));
        let before = looked_at();
        assert_eq!(crate::stroke_geometry::probe_on_side(line, &bp, FillRule::NonZero, true), (vec![line], vec![]));
        assert_eq!(looked_at() - before, edges);
        let before = looked_at();
        let (outside, touches) = crate::stroke_geometry::probe_on_side(line, &bp, FillRule::NonZero, false);
        assert!(outside.is_empty() && touches.is_empty(), "{outside:?} {touches:?}");
        assert_eq!(looked_at() - before, 3 * edges);
    }

    /// Where a line crosses many edges close to each other, what is between the crossings is looked at once on
    /// each side of the line, and a corner that the line touches there is found.
    #[test]
    fn a_line_across_many_close_lines_looks_between_them_once() {
        let mut lines = BezPath::new();
        for i in 0..500 {
            let y = f64::from(i) * 1e-6;
            lines.extend(polyline(&[(0.0, y), (100.0, y)]).elements().iter().copied());
        }
        let line = Line::new((50.0, -1.0), (50.0, 1.0));
        let looked_at = || crate::stroke_geometry::WINDING_STRETCHES.with(std::cell::Cell::get);
        for (corner, touched) in [(3000.0, false), (50.0, true)] {
            let mut bp = lines.clone();
            bp.extend(closed_polyline(&[(corner, 0.000_25), (corner + 40.0, -40.0), (corner + 40.0, 40.0)]).elements().iter().copied());
            let edges = crate::stroke_geometry::fill_edges(&bp).count();
            let before = looked_at();
            let (parts, touches) = crate::stroke_geometry::probe_on_side(line, &bp, FillRule::NonZero, true);
            let found: Vec<Point> = parts.iter().map(|part| part.p0).chain(touches).collect();
            assert_eq!(!found.is_empty(), touched, "{corner}: {found:?}");
            assert!(found.iter().all(|p| p.distance(Point::new(50.0, 0.000_25)) < 0.01), "{corner}: {found:?}");
            assert!(looked_at() - before <= 2 * (edges + 1), "{corner}: {}", looked_at() - before);
        }
    }

    /// The whole of an open subpath is kept on the side of the path an aligned stroke paints: its body and
    /// its caps, with and without a width profile, and the dot of a subpath without length.
    #[test]
    fn clicks_on_an_open_subpath_miss_on_the_side_of_the_path_an_aligned_stroke_leaves_out() {
        for profile in [None, Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] })] {
            let st = |cap, align| stroke(40.0, |s| (s.cap, s.align, s.profile) = (cap, align, profile.clone()));
            let what = if profile.is_some() { "with a width profile" } else { "without a width profile" };
            for cap in [LineCap::Round, LineCap::Square] {
                let (at_edge, across) = (line_in_a_rectangle(300.0, false, true), line_in_a_rectangle(400.0, false, true));
                let (inside, outside) = (st(cap, StrokeAlign::Inside), st(cap, StrokeAlign::Outside));
                check_click(&at_edge, &inside, (302.0, -5.0), false, &format!("{cap:?} {what}: past the edge"));
                check_click(&at_edge, &inside, (298.0, -5.0), true, &format!("{cap:?} {what}: before the edge"));
                check_click(&across, &inside, (350.0, -5.0), false, &format!("{cap:?} {what}: inside, outside the rectangle"));
                check_click(&across, &inside, (200.0, -5.0), true, &format!("{cap:?} {what}: inside, in the rectangle"));
                check_click(&across, &outside, (350.0, -5.0), true, &format!("{cap:?} {what}: outside, outside the rectangle"));
                check_click(&across, &outside, (200.0, -5.0), false, &format!("{cap:?} {what}: outside, in the rectangle"));
                // Also on the subpath itself and within the tolerance of it.
                for y in [0.0, -0.05] {
                    check_click(&across, &inside, (350.0, y), false, &format!("{cap:?} {what}: inside, on the line outside the rectangle"));
                    check_click(&across, &outside, (200.0, y), false, &format!("{cap:?} {what}: outside, on the line in the rectangle"));
                }
            }
        }
        let mut dot = polyline(&[(200.0, 0.0), (200.0, 0.0)]);
        dot.extend(closed_polyline(&[(-100.0, -100.0), (300.0, -100.0), (300.0, 100.0), (-100.0, 100.0)]).elements().iter().copied());
        for (align, painted) in [(StrokeAlign::Inside, true), (StrokeAlign::Outside, false)] {
            let st = stroke(40.0, |s| (s.cap, s.align) = (LineCap::Round, align));
            check_click(&dot, &st, (205.0, 5.0), painted, "a dot in the rectangle");
        }
    }

    /// A long line hits the part of an open subpath on the painted side of the path, also where it crosses
    /// the subpath and passes nearest to its end on the other side.
    #[test]
    fn long_lines_hit_an_open_subpath_on_the_painted_side_of_the_path() {
        let bp = line_across_a_closing_edge(230.0);
        let hits = |align, a: (f64, f64), b: (f64, f64)| {
            stroke(40.0, |s| (s.cap, s.align) = (LineCap::Round, align)).hits_segment(&bp, FillRule::NonZero, a.into(), b.into())
        };
        // It enters the stroke at (200, -20), leaves the fill at (210, -10) and crosses the subpath at (220, 0).
        let (a, b) = ((190.0, -30.0), (260.0, 40.0));
        assert!(hits(StrokeAlign::Inside, a, b), "inside, across the edge");
        assert!(hits(StrokeAlign::Outside, a, b), "outside, across the edge");
        let (left, right) = (((205.0, -30.0), (205.0, 30.0)), ((215.0, -30.0), (215.0, 30.0)));
        assert!(hits(StrokeAlign::Inside, left.0, left.1) && !hits(StrokeAlign::Inside, right.0, right.1), "inside");
        assert!(!hits(StrokeAlign::Outside, left.0, left.1) && hits(StrokeAlign::Outside, right.0, right.1), "outside");
    }

    /// An open line of three segments that leaves a closed rectangle, with the rectangle `last` or first.
    fn bent_line_across_a_rectangle(last: bool) -> BezPath {
        let line = polyline(&[(0.0, -100.0), (200.0, -100.0), (200.0, 100.0), (500.0, 100.0)]);
        let rectangle = closed_polyline(&[(-200.0, -200.0), (400.0, -200.0), (400.0, 200.0), (-200.0, 200.0)]);
        let parts = if last { [line, rectangle] } else { [rectangle, line] };
        BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect())
    }

    /// Clicks on an inside or outside stroke of an open and a closed subpath give the drawn stroke: 40 pt wide
    /// on one side of the whole path along both subpaths where the closed one ends the path, and 20 pt wide
    /// on both sides of both where the open one does.
    #[test]
    fn clicks_on_aligned_strokes_of_open_and_closed_subpaths_match_the_drawn_stroke() {
        let flat = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let looks =
            [(StrokeAlign::Inside, None), (StrokeAlign::Outside, None), (StrokeAlign::Inside, Some(&flat)), (StrokeAlign::Outside, Some(&flat))];
        for (last, (align, profile)) in [true, false].into_iter().flat_map(|last| looks.map(|look| (last, look))) {
            let bp = bent_line_across_a_rectangle(last);
            let st = stroke(40.0, |s| (s.cap, s.align, s.profile) = (LineCap::Butt, align, profile.cloned()));
            let drawn = crate::stroke_geometry::outline_region(&PathData::from_bezpath(&bp), FillRule::NonZero, &st).to_bezpath();
            let what = format!("{align:?}, the rectangle last: {last}, with a width profile: {}", profile.is_some());
            let (mut painted, mut bare) = (0, 0);
            for (i, j) in (0..45_i32).flat_map(|i| (0..29_i32).map(move |j| (i, j))) {
                let p = Point::new(-250.0 + 17.3 * f64::from(i), -250.0 + 17.9 * f64::from(j));
                // Points near an edge of the drawn stroke are left out.
                if craft_geom::hit::stroke_contains(&drawn, 0.0, 0.6, p) {
                    continue;
                }
                let inside = fill_contains(&drawn, FillRule::NonZero, p);
                *(if inside { &mut painted } else { &mut bare }) += 1;
                check_click(&bp, &st, (p.x, p.y), inside, &what);
            }
            assert!(painted > 50 && bare > 50, "{what}: {painted} painted, {bare} bare");
        }
    }

    /// Long lines and the dots of subpaths without length go by the end of the whole path as well.
    #[test]
    fn long_lines_and_dots_of_aligned_strokes_follow_the_whole_path() {
        for last in [true, false] {
            let bp = line_in_a_rectangle(200.0, false, last);
            let hits = |align, a: (f64, f64), b: (f64, f64)| {
                stroke(40.0, |s| (s.cap, s.align) = (LineCap::Butt, align)).hits_segment(&bp, FillRule::NonZero, a.into(), b.into())
            };
            // Beside the open line, 30 pt from it, and 30 pt outside the closed rectangle.
            assert_eq!(hits(StrokeAlign::Inside, (-50.0, 30.0), (250.0, 30.0)), last, "beside the line, the rectangle last: {last}");
            assert_eq!(hits(StrokeAlign::Outside, (-130.0, -200.0), (-130.0, 200.0)), last, "past the rectangle, which is last: {last}");
            // 10 pt outside the rectangle, where only a centered stroke paints.
            assert_eq!(hits(StrokeAlign::Inside, (-110.0, -200.0), (-110.0, 200.0)), !last, "near the rectangle, which is last: {last}");
        }
        let rectangle = closed_polyline(&[(-100.0, -100.0), (300.0, -100.0), (300.0, 100.0), (-100.0, 100.0)]);
        let dot = |closed: bool| if closed { closed_polyline(&[(200.0, 0.0)]) } else { polyline(&[(200.0, 0.0), (200.0, 0.0)]) };
        let line = polyline(&[(0.0, 50.0), (100.0, 50.0)]);
        let round = |align| stroke(40.0, |s| (s.cap, s.align) = (LineCap::Round, align));
        let joined = |parts: [&BezPath; 3]| BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect());
        // The dot reaches 40 pt inside a path that ends closed, and 20 pt on both sides of one that ends open.
        let closed_end = joined([&line, &dot(false), &rectangle]);
        check_click(&closed_end, &round(StrokeAlign::Inside), (235.0, 0.0), true, "an open dot, the rectangle last");
        let open_end = joined([&rectangle, &dot(true), &line]);
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            check_click(&open_end, &round(align), (215.0, 0.0), true, "a closed dot, the line last");
            check_click(&open_end, &round(align), (235.0, 0.0), false, "past a closed dot, the line last");
        }
        for cap in [LineCap::Round, LineCap::Square] {
            let hits = |bp: &BezPath, align, x| {
                let st = stroke(40.0, |s| (s.cap, s.align) = (cap, align));
                st.hits_segment(bp, FillRule::NonZero, Point::new(x, -50.0), Point::new(x, 50.0))
            };
            assert!(hits(&closed_end, StrokeAlign::Inside, 235.0), "{cap:?}: inside, the rectangle last");
            for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
                assert!(!hits(&open_end, align, 235.0), "{cap:?}, {align:?}: past the dot, the line last");
                assert!(hits(&open_end, align, 215.0), "{cap:?}, {align:?}: at the dot, the line last");
            }
        }
    }

    /// The box of an outside stroke takes in 40 pt around an open line and a closed square where the square ends
    /// the path, and 20 pt where the line does. An inside stroke stays in the path's bounds only where the
    /// square ends the path.
    #[test]
    fn the_box_of_an_aligned_stroke_follows_the_whole_path() {
        let line = polyline(&[(0.0, 0.0), (100.0, 0.0)]);
        let square = closed_polyline(&[(0.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)]);
        for (parts, align, grown) in [
            ([&line, &square], StrokeAlign::Outside, 40.0),
            ([&square, &line], StrokeAlign::Outside, 20.0),
            ([&line, &square], StrokeAlign::Inside, 0.0),
            ([&square, &line], StrokeAlign::Inside, 20.0),
        ] {
            let bp = BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect());
            let bounds = bp.bounding_box();
            let (found, expected) =
                (stroke(40.0, |s| (s.cap, s.align) = (LineCap::Butt, align)).bounds_on(&bp, bounds), bounds.inflate(grown, grown));
            let off = [found.x0 - expected.x0, found.y0 - expected.y0, found.x1 - expected.x1, found.y1 - expected.y1];
            assert!(off.into_iter().map(f64::abs).fold(0.0, f64::max) < 1e-9, "{align:?}, {grown} pt: {found:?}");
        }
    }

    /// A 10 pt stroke with butt caps on the side `align`, with triangles 120 pt long and 120 pt wide on the ends
    /// that `ends` names (start, end). They run on 60 pt past those ends.
    fn with_triangles(align: StrokeAlign, ends: (bool, bool)) -> StrokeLayer {
        stroke(10.0, |s| {
            (s.cap, s.align, s.arrow_scale) = (LineCap::Butt, align, (300.0, 300.0));
            (s.start_arrow, s.end_arrow) = (ends.0.then_some(Arrowhead::Triangle), ends.1.then_some(Arrowhead::Triangle));
        })
    }

    /// The arrowhead of a line that runs 5 pt inside the top edge of a closed rectangle at the end of the path
    /// is cut along that edge. Clicks on an inside or outside stroke hit the part that is left and miss the
    /// rest. The box of an inside stroke stays in the path's bounds, and that of an outside one takes in the head.
    #[test]
    fn clicks_and_boxes_leave_out_the_part_of_an_arrowhead_that_the_fill_cuts_off() {
        let line = polyline(&[(100.0, 0.0), (0.0, 0.0)]);
        let rectangle = closed_polyline(&[(-200.0, -5.0), (300.0, -5.0), (300.0, 200.0), (-200.0, 200.0)]);
        let joined = |parts: [&BezPath; 2]| BezPath::from_vec(parts.iter().flat_map(|part| part.elements().iter().copied()).collect());
        let bp = joined([&line, &rectangle]);
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            let (st, what) = (with_triangles(align, (true, false)), format!("{align:?}"));
            let drawn = crate::stroke_geometry::outline_region(&PathData::from_bezpath(&bp), FillRule::NonZero, &st).to_bezpath();
            let (mut painted, mut bare) = (0, 0);
            // The head's box, x 40 to 160 and y -60 to 60, and past it.
            for (i, j) in (0..20_i32).flat_map(|i| (0..20_i32).map(move |j| (i, j))) {
                let p = Point::new(30.0 + 7.3 * f64::from(i), -70.0 + 7.1 * f64::from(j));
                // Points near an edge of the drawn stroke are left out.
                if craft_geom::hit::stroke_contains(&drawn, 0.0, 0.6, p) {
                    continue;
                }
                let inside = fill_contains(&drawn, FillRule::NonZero, p);
                *(if inside { &mut painted } else { &mut bare }) += 1;
                check_click(&bp, &st, (p.x, p.y), inside, &what);
            }
            assert!(painted > 30 && bare > 100, "{what}: {painted} painted, {bare} bare");
            // A line across the lower half of the head, one across the upper half, and one through both.
            let hits = |a: (f64, f64), b: (f64, f64)| st.hits_segment(&bp, FillRule::NonZero, a.into(), b.into());
            assert_eq!(hits((20.0, 40.0), (180.0, 40.0)), align == StrokeAlign::Inside, "{what}: across the lower half");
            assert_eq!(hits((20.0, -40.0), (180.0, -40.0)), align == StrokeAlign::Outside, "{what}: across the upper half");
            assert!(hits((70.0, -90.0), (70.0, 90.0)), "{what}: through both halves");
            let (bounds, found) = (bp.bounding_box(), st.bounds_on(&bp, bp.bounding_box()));
            if align == StrokeAlign::Inside {
                assert_eq!(found, bounds, "an inside stroke");
            } else {
                assert!((found.y0 + 60.0).abs() < 1e-9, "an outside stroke: {found:?}");
            }
        }
        // Where the line ends the path, its stroke is centered and the whole head is drawn.
        let open_end = joined([&rectangle, &line]);
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            // The end arrow is on the last subpath, which ends at (0, 0), and points to the left.
            let st = with_triangles(align, (false, true));
            for y in [-40.0, 40.0] {
                check_click(&open_end, &st, (50.0, y), true, &format!("{align:?}, the line last"));
            }
            assert!((st.bounds_on(&open_end, open_end.bounding_box()).y0 + 60.0).abs() < 1e-9, "{align:?}, the line last");
        }
    }

    /// A Tip-aligned arrowhead is cut to the stroke's side as well.
    #[test]
    fn clicks_miss_the_part_of_a_tip_aligned_arrowhead_that_the_fill_cuts_off() {
        let mut bp = polyline(&[(200.0, 0.0), (0.0, 0.0)]);
        let rectangle = closed_polyline(&[(-200.0, -5.0), (300.0, -5.0), (300.0, 200.0), (-200.0, 200.0)]);
        bp.extend(rectangle.elements().iter().copied());
        for (align, y) in [(StrokeAlign::Inside, 40.0), (StrokeAlign::Outside, -40.0)] {
            let st = StrokeLayer { arrow_align: ArrowAlign::Tip, ..with_triangles(align, (true, false)) };
            check_click(&bp, &st, (90.0, y), true, &format!("{align:?}: the part that is left"));
            check_click(&bp, &st, (90.0, -y), false, &format!("{align:?}: the part cut off"));
        }
    }

    /// Clicks near an edge of the fill that has no stroke of its own hit the arrowhead cut along it only within
    /// their tolerance of what is left of the head.
    #[test]
    fn clicks_near_an_edge_hit_the_arrowhead_cut_along_it() {
        // The head's tip is at y = -120, and the fill is cut off at y = -90, where the head is 30 pt wide.
        let mut bp = polyline(&[(0.0, -60.0), (0.0, 200.0)]);
        let open = polyline(&[(200.0, -90.0), (200.0, 300.0), (-200.0, 300.0), (-200.0, -90.0)]);
        bp.extend(open.elements().iter().copied());
        // The distant square makes inside alignment apply to the whole path.
        let square = closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]);
        bp.extend(square.elements().iter().copied());
        let st = with_triangles(StrokeAlign::Inside, (true, false));
        for (p, painted) in [
            ((0.0, -89.95), true),
            ((0.0, -90.05), true),
            ((10.0, -90.05), true),
            ((0.0, -90.2), false),
            ((0.0, -110.0), false),
            ((20.0, -90.05), false),
        ] {
            assert_eq!(st.hits(&bp, FillRule::NonZero, Point::from(p), 0.1), painted, "{p:?}");
        }
        // At y = -90 the head spans x = -15 to 15. A line from below hits that span at the edge
        // or 5e-7 pt short of it (PROBE_TOL is 1e-6). A 1 pt gap or x = 20 misses.
        let outside = with_triangles(StrokeAlign::Outside, (true, false));
        for (x, end, painted) in [(0.0, -90.0, true), (0.0, -90.0 + 5e-7, true), (0.0, -89.0, false), (20.0, -90.0, false)] {
            let line = (Point::new(x, -80.0), Point::new(x, end));
            assert_eq!(outside.hits_segment(&bp, FillRule::NonZero, line.0, line.1), painted, "to ({x}, {end})");
        }
    }

    /// Past the limit on edges tested one by one, a hit needs a nearby head and a nearby kept fill side.
    #[test]
    fn clicks_near_many_edges_can_hit_only_the_arrowhead() {
        let mut bp = polyline(&[(0.0, -60.0), (0.0, 200.0)]);
        let open = polyline(&[(200.0, -90.0), (200.0, 300.0), (-200.0, 300.0), (-200.0, -90.0)]);
        for _ in 0..18 {
            bp.extend(open.elements().iter().copied());
        }
        let square = closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]);
        bp.extend(square.elements().iter().copied());
        let st = with_triangles(StrokeAlign::Inside, (true, false));
        let tol = 0.1;
        for (x, painted) in [(0.0, true), (20.0, false)] {
            // The 18 closing edges at y = -90 are 0.05 pt away. The stem ends 30.05 pt away in y,
            // and the other bodies are farther. The head reaches the edge at x = 0, but stays
            // within |x| <= 15.025 throughout the tolerance band in y.
            let p = Point::new(x, -90.05);
            assert!(edges_near(&bp, p, tol).len() > MOST_EDGES_BESIDE);
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, tol), painted, "{p:?}");
        }
        // The coincident fills cancel under EvenOdd, including where the uncut head covers the click.
        assert!(!st.hits(&bp, FillRule::EvenOdd, Point::new(0.0, -90.05), tol));
    }

    /// A custom head whose outline is left open is filled as if it were closed, and clicks hit within their
    /// tolerance of the side that closes it.
    #[test]
    fn clicks_hit_beside_the_open_side_of_a_custom_arrowhead() {
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0)]);
        let rectangle = closed_polyline(&[(-200.0, -200.0), (200.0, -200.0), (200.0, 200.0), (-200.0, 200.0)]);
        bp.extend(rectangle.elements().iter().copied());
        // The tip is at x = -60, and the open side runs along x = 60 from y = -60 to 60.
        let outline = PathData::from_bezpath(&polyline(&[(4.0, 2.0), (0.0, 0.0), (4.0, -2.0)]));
        let mut st = with_triangles(StrokeAlign::Inside, (true, false));
        st.start_arrow = Some(Arrowhead::Custom(std::sync::Arc::new(crate::CustomArrowhead::new("Open".into(), outline))));
        for (x, painted) in [(59.95, true), (60.05, true), (60.2, false)] {
            assert_eq!(st.hits(&bp, FillRule::NonZero, Point::new(x, 40.0), 0.1), painted, "x = {x}");
        }
    }

    /// A custom head without an outline draws nothing.
    #[test]
    fn an_empty_arrowhead_adds_no_hit_past_a_butt_cap() {
        let mut bp = polyline(&[(0.0, 0.0), (100.0, 0.0)]);
        let rectangle = closed_polyline(&[(-200.0, -200.0), (200.0, -200.0), (200.0, 200.0), (-200.0, 200.0)]);
        bp.extend(rectangle.elements().iter().copied());
        let mut st = with_triangles(StrokeAlign::Inside, (true, false));
        let p = Point::new(-1.0, 0.0);
        assert!(st.hits(&bp, FillRule::NonZero, p, 0.1));
        st.start_arrow = Some(Arrowhead::Custom(std::sync::Arc::new(crate::CustomArrowhead::new("Empty".into(), PathData::default()))));
        assert!(!st.hits(&bp, FillRule::NonZero, p, 0.1));
    }

    /// A click near a head of two bars hits the bar that is left where the fill cuts off the other, nearer one,
    /// also when a stem joins the bars into one outline.
    #[test]
    fn clicks_hit_the_bar_that_is_left_past_the_one_the_fill_cuts_off() {
        // The fill is cut off at y = -90, between the bars: one ends at y = -98.75, and the other is 120 pt wide
        // from y = -76.25 on.
        let mut bp = polyline(&[(0.0, -110.0), (0.0, 200.0)]);
        let open = polyline(&[(200.0, -90.0), (200.0, 300.0), (-200.0, 300.0), (-200.0, -90.0)]);
        bp.extend(open.elements().iter().copied());
        let square = closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]);
        bp.extend(square.elements().iter().copied());
        // The tip of a custom head 4 units long, each 30 pt, is at y = -170, so these bars end and begin at the
        // same places.
        let joined = closed_polyline(&[
            (0.0, -2.0),
            (0.0, 2.0),
            (2.375, 2.0),
            (2.375, 0.25),
            (3.125, 0.25),
            (3.125, 2.0),
            (4.0, 2.0),
            (4.0, -2.0),
            (3.125, -2.0),
            (3.125, -0.25),
            (2.375, -0.25),
            (2.375, -2.0),
        ]);
        let joined = crate::CustomArrowhead::new("Joined Bars".into(), PathData::from_bezpath(&joined));
        for (what, head) in [("two bars", Arrowhead::DoubleBar), ("joined bars", Arrowhead::Custom(std::sync::Arc::new(joined)))] {
            let st = StrokeLayer { start_arrow: Some(head), ..with_triangles(StrokeAlign::Inside, (true, false)) };
            let tol = 14.5;
            for (distance, painted) in [(0.99 * tol, true), (1.01 * tol, false)] {
                // Straight out from the middle of a side of the polygon that the tolerance is tested along.
                let p = Point::new(60.0, -76.25) - Vec2::from_angle(101.25_f64.to_radians()) * distance;
                assert_eq!(st.hits(&bp, FillRule::NonZero, p, tol), painted, "{what}: {distance} pt from the bar");
            }
        }
    }

    /// A click just outside the unstroked fill edge still hits the clipped miter spike.
    #[test]
    fn clicks_near_an_edge_hit_the_miter_of_an_inside_stroke() {
        // The V's miter tip is at y = -100.5 before clipping at the fill edge at y = -90.
        let mut bp = polyline(&[(-20.0, 200.0), (0.0, 0.0), (20.0, 200.0)]);
        let open = polyline(&[(200.0, -90.0), (200.0, 300.0), (-200.0, 300.0), (-200.0, -90.0)]);
        bp.extend(open.elements().iter().copied());
        // The distant square makes inside alignment apply to the whole path.
        let square = closed_polyline(&[(2000.0, 2000.0), (2100.0, 2000.0), (2100.0, 2100.0), (2000.0, 2100.0)]);
        bp.extend(square.elements().iter().copied());
        let st = stroke(10.0, |s| (s.align, s.join, s.miter_limit) = (StrokeAlign::Inside, LineJoin::Miter, 12.0));
        for (y, painted) in [(-89.95, true), (-90.05, true), (-90.2, false)] {
            assert_eq!(st.hits(&bp, FillRule::NonZero, Point::new(0.0, y), 0.1), painted, "y = {y}");
        }
    }

    /// A long line is split where it crosses the path once, however many caps are near it.
    #[test]
    fn a_long_line_is_split_by_the_path_once_for_all_caps() {
        let mut bp = BezPath::new();
        for i in 0..20 {
            let y = f64::from(i) / 40.0;
            let part = polyline(&[(220.0, y), (1000.0, 1000.0 + y), (200.0, 1000.0 + y), (200.0, 100.0 + y)]);
            bp.extend(part.elements().iter().copied());
        }
        let around = closed_polyline(&[(-2000.0, -2000.0), (2000.0, -2000.0), (2000.0, 3000.0), (-2000.0, 3000.0)]);
        bp.extend(around.elements().iter().copied());
        let st = StrokeLayer { cap: LineCap::Square, align: StrokeAlign::Outside, ..sided(40.0, 1.0, 0.0) };
        let splits = || crate::stroke_geometry::PROBE_SPLITS.with(std::cell::Cell::get);
        let before = splits();
        assert!(!st.hits_segment(&bp, FillRule::NonZero, Point::new(210.0, -100.0), Point::new(210.0, 200.0)));
        assert_eq!(splits() - before, 1);
    }

    /// Clicks reach the edge of a very large round cap between the points it is drawn through, which are
    /// about 240 pt apart here.
    #[test]
    fn clicks_hit_a_very_large_round_cap_up_to_its_edge() {
        let bp = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let st = StrokeLayer { cap: LineCap::Round, ..sided(40_000.0, 1.0, 0.9) };
        let angle = std::f64::consts::PI * 64.5 / 256.0;
        for (past, painted) in [(-0.05, true), (0.2, false)] {
            let radius = 20_000.0 * (1.0 - 0.1 * 64.5 / 256.0) + past;
            let p = Point::new(200.0 + radius * angle.sin(), -radius * angle.cos());
            assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), painted, "{past} pt past the edge");
        }
    }

    /// Around both ends of a bent path whose sides differ, clicks give the drawn outline of the stroke.
    #[test]
    fn clicks_around_capped_ends_match_the_drawn_outline() {
        let bp = curve([(0.0, 0.0), (60.0, -20.0), (140.0, -20.0), (200.0, 0.0)]);
        let profile = WidthProfile { points: vec![(0.0, 1.0, 0.25), (1.0, 0.4, 0.9)] };
        for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            let st = stroke(40.0, |s| (s.cap, s.profile) = (cap, Some(profile.clone())));
            let drawn = crate::stroke_geometry::width_outline(&bp, st.width, &profile, &st, 0.01);
            let (mut painted, mut bare) = (0, 0);
            for (end, step) in [(0.0, -1.0), (200.0, 1.0)] {
                for (i, j) in (-4..16_i32).flat_map(|i| (-14..15_i32).map(move |j| (i, j))) {
                    let p = Point::new(end + step * 1.7 * f64::from(i), 1.9 * f64::from(j) + 0.3);
                    // Leave out points near the edge: the curves fitted through the outline's points round
                    // the corner where a side meets its cap.
                    if craft_geom::hit::stroke_contains(&drawn, 0.0, 0.6, p) {
                        continue;
                    }
                    let inside = fill_contains(&drawn, FillRule::NonZero, p);
                    *(if inside { &mut painted } else { &mut bare }) += 1;
                    check_click(&bp, &st, (p.x, p.y), inside, &format!("{cap:?}"));
                }
            }
            assert!(painted > 50 && bare > 50, "{cap:?}: {painted} painted, {bare} not");
        }
    }

    /// A stroke 40 pt wide on the inner side of a circle 20 pt across runs over the center and out past
    /// the other side of the circle, and hits there.
    #[test]
    fn clicks_hit_a_stroke_that_runs_across_a_small_circle() {
        let k = 5.5228;
        let mut bp = polyline(&[(10.0, 0.0)]);
        bp.curve_to((10.0, k), (k, 10.0), (0.0, 10.0));
        bp.curve_to((-k, 10.0), (-10.0, k), (-10.0, 0.0));
        bp.curve_to((-10.0, -k), (-k, -10.0), (0.0, -10.0));
        bp.curve_to((k, -10.0), (10.0, -k), (10.0, 0.0));
        bp.close_path();
        check_click(&bp, &sided(80.0, 0.0, 1.0), (14.0, 3.0), true, "past the circle");
    }

    /// A curve that runs down from (0, 0), turns at about y = 100 and runs back up to (60, 0).
    fn hairpin() -> BezPath {
        curve([(0.0, 0.0), (0.0, 133.0), (60.0, 133.0), (60.0, 0.0)])
    }

    /// A stroke 80 pt wide whose width factors (left, right) go from `from` at the start to `to` at the end.
    fn tapered(from: (f64, f64), to: (f64, f64)) -> StrokeLayer {
        stroke(80.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, from.0, from.1), (1.0, to.0, to.1)] }))
    }

    /// The wide arm of a hairpin paints almost 40 pt to its side, past the middle between the arms. Clicks
    /// there hit though the narrow arm, about 6 pt wide on each side, is nearer. Past the wide arm's edge
    /// they miss.
    #[test]
    fn clicks_hit_the_wide_arm_of_a_hairpin_beside_its_narrow_arm() {
        let (wide, narrow) = ((1.0, 1.0), (0.1, 0.1));
        // The start arm runs down, so its left is toward the other arm. The end arm runs up, and its left is
        // toward the first.
        for (name, st, mirrored, painted) in [
            ("wide start", tapered(wide, narrow), false, true),
            ("wide end", tapered(narrow, wide), true, true),
            ("wide start, left side", tapered((1.0, 0.0), (0.1, 0.0)), false, true),
            ("wide start, right side", tapered((0.0, 1.0), (0.0, 0.1)), false, false),
            ("wide end, left side", tapered((0.1, 0.0), (1.0, 0.0)), true, true),
        ] {
            let at = |x: f64, y: f64| (if mirrored { 60.0 - x } else { x }, y);
            check_click(&hairpin(), &st, at(35.0, 10.0), painted, name);
            check_click(&hairpin(), &st, at(37.2, 10.0), painted, name);
            check_click(&hairpin(), &st, at(42.0, 10.0), false, &format!("{name}, past the edge"));
            check_click(&hairpin(), &st, at(35.0, -1.0), false, &format!("{name}, past the butt end"));
        }
    }

    /// Straight beside the wide open end and within the click tolerance past it a click hits, though the
    /// narrow end is nearer.
    #[test]
    fn clicks_at_the_wide_end_of_a_hairpin_follow_the_tolerance() {
        let st = tapered((1.0, 1.0), (0.1, 0.1));
        let hits = |y: f64, tol: f64| st.hits(&hairpin(), FillRule::NonZero, Point::new(35.0, y), tol);
        assert!(hits(0.0, 0.0), "beside the end");
        assert!(hits(-0.5, 1.0), "within the tolerance past it");
        assert!(!hits(-0.5, 0.1), "past the tolerance");
    }

    /// The round cap of the wide end hits all round, also where the narrow end is nearer.
    #[test]
    fn clicks_hit_the_round_cap_of_the_wide_end_of_a_hairpin() {
        let st = StrokeLayer { cap: LineCap::Round, ..tapered((1.0, 1.0), (0.1, 0.1)) };
        // 37.2 and 42.1 pt from the wide end, whose cap reaches 40 pt.
        check_click(&hairpin(), &st, (34.0, -15.0), true, "on the cap");
        check_click(&hairpin(), &st, (37.0, -20.0), false, "past the cap");
        check_click(&hairpin(), &StrokeLayer { cap: LineCap::Butt, ..st }, (34.0, -15.0), false, "a butt end");
    }

    /// A closed path of two hairpins that meet smoothly, wide at (0, 0) and narrow at (60, 0): clicks beside
    /// the wide part hit on both hairpins and straight across from the anchor between them.
    #[test]
    fn clicks_hit_the_wide_side_of_a_smooth_closed_path_beside_its_narrow_side() {
        let mut bp = hairpin();
        bp.curve_to((60.0, -133.0), (0.0, -133.0), (0.0, 0.0));
        bp.close_path();
        let widths = [(0.0, 1.0), (0.5, 0.1), (1.0, 1.0)];
        let st = stroke(80.0, |s| s.profile = Some(WidthProfile { points: widths.map(|(t, w)| (t, w, w)).to_vec() }));
        for y in [-10.0, 0.0, 10.0] {
            check_click(&bp, &st, (35.0, y), true, "beside the wide side");
            check_click(&bp, &st, (42.0, y), false, "past its edge");
        }
        let inside = StrokeLayer { align: StrokeAlign::Inside, width: 40.0, ..st.clone() };
        let outside = StrokeLayer { align: StrokeAlign::Outside, ..inside.clone() };
        check_click(&bp, &inside, (35.0, 10.0), true, "an inside stroke");
        check_click(&bp, &outside, (35.0, 10.0), false, "an outside stroke");
    }

    /// A line that enters only the corner of the wide arm's end, between (36, -5) and (48, 14), hits, though
    /// both its ends miss and the narrow arm is nearer all along it.
    #[test]
    fn a_line_across_the_wide_end_of_a_hairpin_hits() {
        let line_hits = |st: &StrokeLayer| st.hits_segment(&hairpin(), FillRule::NonZero, Point::new(36.0, -5.0), Point::new(48.0, 14.0));
        let st = tapered((1.0, 1.0), (0.1, 0.1));
        for p in [Point::new(36.0, -5.0), Point::new(48.0, 14.0)] {
            assert!(!st.hits(&hairpin(), FillRule::NonZero, p, 0.0), "{p:?}");
        }
        assert!(line_hits(&st), "across the wide end");
        assert!(!line_hits(&tapered((0.0, 1.0), (0.0, 0.1))), "on the side without a width");
    }

    /// All around a hairpin clicks give the drawn outline of its stroke: where it is wide at the start or
    /// at the end, and with a width on one side only.
    #[test]
    fn clicks_around_a_hairpin_match_the_drawn_outline() {
        let bp = hairpin();
        for (from, to) in [((1.0, 1.0), (0.1, 0.1)), ((0.1, 0.1), (1.0, 1.0)), ((1.0, 0.0), (0.1, 0.0)), ((0.0, 0.1), (0.0, 1.0))] {
            let st = tapered(from, to);
            let profile = st.profile.clone().unwrap();
            let drawn =
                crate::stroke_geometry::with_trim_inner_lobes(false, || crate::stroke_geometry::width_outline(&bp, st.width, &profile, &st, 0.01));
            let (mut painted, mut bare) = (0, 0);
            for (i, j) in (0..49_i32).flat_map(|i| (0..44_i32).map(move |j| (i, j))) {
                let p = Point::new(3.1 * f64::from(i) - 44.7, 3.7 * f64::from(j) - 19.8);
                // Leave out points near the edge, where the drawn curves are fitted. Beside and past the ends
                // a click can count the wider of the two sides.
                if craft_geom::hit::stroke_contains(&drawn, 0.0, 0.6, p) {
                    continue;
                }
                let inside = fill_contains(&drawn, FillRule::NonZero, p);
                if inside || p.y > 6.0 {
                    *(if inside { &mut painted } else { &mut bare }) += 1;
                    assert_eq!(st.hits(&bp, FillRule::NonZero, p, 0.1), inside, "{from:?} to {to:?}: {p:?}");
                }
            }
            assert!(painted > 150 && bare > 150, "{from:?} to {to:?}: {painted} painted, {bare} not");
        }
    }

    /// The points of a curve that a click is straight across from: both arms of a hairpin and the far
    /// point of its turn. However the curve bends, few of its pieces are looked at, and none of one with a
    /// coordinate that is not finite or too large to multiply.
    #[test]
    fn the_points_a_click_is_across_from_are_found_in_a_limited_number_of_pieces() {
        let across = |points: [(f64, f64); 4], p: (f64, f64)| {
            let left = std::cell::Cell::new(MOST_PIECES);
            let c = CubicBez::new(points[0], points[1], points[2], points[3]);
            let found = positions_across(&PathSeg::Cubic(c), p.into(), &left);
            (found, MOST_PIECES - left.get())
        };
        let bent = [(0.0, 0.0), (0.0, 133.0), (60.0, 133.0), (60.0, 0.0)];
        let (found, _) = across(bent, (35.0, 10.0));
        assert_eq!(found.len(), 3, "{found:?}");
        let c = CubicBez::new(bent[0], bent[1], bent[2], bent[3]);
        for t in found {
            let along = (Point::new(35.0, 10.0) - c.eval(t)).dot(tangent(&PathSeg::Cubic(c), t));
            assert!(along.abs() <= ACROSS, "{t}: {along}");
        }
        for points in [
            bent,
            [(10.0, 0.0), (10.0, 5.5228), (5.5228, 10.0), (0.0, 10.0)],
            [(0.0, 0.0), (100.0, 100.0), (0.0, 100.0), (100.0, 0.0)],
            [(0.0, 0.0), (0.0, 0.0), (100.0, 0.0), (0.0, 1.0)],
        ] {
            for p in [(0.0, 0.0), (30.0, 90.0), (50.0, 75.0), (50.0, 10.0), (-40.0, 40.0)] {
                let (found, looked_at) = across(points, p);
                assert!((1..=MOST_PIECES_OF_A_CURVE).contains(&looked_at), "{points:?} {p:?}: {looked_at}");
                assert!(found.len() <= 5, "{points:?} {p:?}: {found:?}");
            }
        }
        for far in [1e200, f64::INFINITY, f64::NAN] {
            assert_eq!(across([(0.0, 0.0), (0.0, far), (far, far), (60.0, 0.0)], (35.0, 10.0)), (vec![], 0), "{far}");
        }
    }

    /// At the center of a curve's bend a click is straight across from the curve, though the distance to it
    /// falls on both sides of there or rises on both. It counts, whether a halved piece ends there (0.25) or
    /// not, and hits when the stroke is wide enough there.
    #[test]
    fn a_click_at_the_center_of_a_bend_is_across_from_it() {
        // The parabola y = x² / 3, at x = 3t.
        let bp = curve([(0.0, 0.0), (1.0, 0.0), (2.0, 1.0), (3.0, 3.0)]);
        let seg = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (1.0, 0.0), (2.0, 1.0), (3.0, 3.0)));
        let across = |p: (f64, f64)| positions_across(&seg, p.into(), &std::cell::Cell::new(MOST_PIECES));
        for (t, p) in [(0.25, (-0.1875, 2.0625)), (0.3, (-0.324, 2.31)), (0.7, (-4.116, 5.91))] {
            let found = across(p);
            assert!(found.iter().any(|at| (at - t).abs() < 1e-6), "{t}: {found:?}");
            assert_eq!(across((p.0, p.1 - 1e-3)), Vec::<f64>::new(), "{t}: beside the center");
        }
        // 2.1 pt from the curve at 0.25 and 2.07 pt from its start.
        let share = segment_length(&seg.subsegment(0.0..0.25), ARCLEN_ACCURACY) / segment_length(&seg, ARCLEN_ACCURACY);
        let widths = |at: f64| stroke(6.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 0.1, 0.1), (share, at, at), (1.0, 0.1, 0.1)] }));
        check_click(&bp, &widths(1.0), (-0.1875, 2.0625), true, "wide at the bend");
        check_click(&bp, &widths(0.1), (-0.1875, 2.0625), false, "narrow at the bend");
    }

    /// A path that goes round 4,000 times beside a click: the click stops looking at pieces of its curves at
    /// the limit, and still tells that nothing is painted there.
    #[test]
    fn a_click_looks_at_a_limited_number_of_pieces_of_curves() {
        let mut bp = polyline(&[(0.0, 0.0)]);
        for _ in 0..4000 {
            bp.curve_to((0.0, 133.0), (60.0, 133.0), (60.0, 0.0));
            bp.curve_to((60.0, -133.0), (0.0, -133.0), (0.0, 0.0));
        }
        let widths = [(0.0, 1.0), (1e-4, 0.01), (1.0, 0.01)];
        let st = stroke(80.0, |s| s.profile = Some(WidthProfile { points: widths.map(|(t, w)| (t, w, w)).to_vec() }));
        let before = PIECE_CHECKS.with(std::cell::Cell::get);
        assert!(!st.hits(&bp, FillRule::NonZero, Point::new(42.0, 10.0), 0.1));
        assert_eq!(PIECE_CHECKS.with(std::cell::Cell::get) - before, MOST_PIECES);
    }

    /// Many anchors in line just before a bevel: a click past it misses, and looks at each segment a few
    /// times however many there are.
    #[test]
    fn a_click_looks_at_each_segment_a_limited_number_of_times() {
        for anchors in [50, 200] {
            let step = 10.0 / f64::from(anchors);
            let mut points: Vec<(f64, f64)> = (0..anchors).map(|k| (190.0 + step * f64::from(k), 0.0)).collect();
            points.insert(0, (0.0, 0.0));
            points.extend([(200.0, 0.0), (200.0, 200.0)]);
            let (bp, segments) = (polyline(&points), points.len() - 1);
            let plain = stroke(40.0, |s| s.join = LineJoin::Bevel);
            for st in [StrokeLayer { profile: sided(1.0, 1.0, 1.0).profile, ..plain.clone() }, plain] {
                let what = format!("{anchors} anchors, profile {}", st.profile.is_some());
                let before = SEGMENT_CHECKS.with(std::cell::Cell::get);
                assert!(!st.hits(&bp, FillRule::NonZero, Point::new(212.0, -12.0), 0.1), "{what}");
                let checks = SEGMENT_CHECKS.with(std::cell::Cell::get) - before;
                assert!((segments..=4 * segments).contains(&checks), "{what}: {checks} checks of {segments} segments");
            }
        }
    }

    /// Strokes without a width profile, and dashes with caps, are not tested against their outlines.
    #[test]
    fn only_a_width_profile_outlines_corners() {
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        assert!(st.outlines_corners());
        let dashed = |cap| StrokeLayer { cap, dash: Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false }), ..st.clone() };
        assert!(dashed(LineCap::Butt).outlines_corners());
        assert!(!dashed(LineCap::Round).outlines_corners() && !dashed(LineCap::Square).outlines_corners());
        assert!(!stroke(40.0, |_| {}).outlines_corners());
    }

    /// Only a closed subpath of one curve with a corner, on a stroke with a width profile, is outlined
    /// as a loop.
    #[test]
    fn other_strokes_and_subpaths_are_measured_from_the_nearest_point_of_each_segment() {
        let one = drawn(large_teardrop(1.0).elements());
        let two = [one[0].subsegment(0.0..0.5), one[0].subsegment(0.5..1.0)];
        let mut smooth = BezPath::new();
        smooth.move_to((0.0, 0.0));
        smooth.curve_to((40.0, 0.0), (-40.0, 0.0), (0.0, 0.0));
        smooth.close_path();
        let smooth = drawn(smooth.elements());
        let st = stroke(40.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] }));
        assert_eq!(st.outlined_loop(&one, true), Some(&one[0]));
        for (name, segs, closed) in [("an open curve", &one[..], false), ("two curves", &two[..], true), ("a smooth seam", &smooth[..], true)] {
            assert_eq!(st.outlined_loop(segs, closed), None, "{name}");
        }
        assert_eq!(stroke(40.0, |_| {}).outlined_loop(&one, true), None, "no width profile");
        let capped = StrokeLayer { cap: LineCap::Round, dash: Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false }), ..st };
        assert_eq!(capped.outlined_loop(&one, true), None, "round dashes");
    }

    #[test]
    fn bounds_with_tips_measures_a_butt_line_as_bounds_on_does() {
        let v = polyline(&[(50.0, 10.0), (50.0, 60.0)]);
        let st = stroke(2.0, |s| s.cap = LineCap::Butt);
        assert_eq!(st.bounds_with_tips(&v, v.bounding_box(), None), Rect::new(49.0, 10.0, 51.0, 60.0));
    }

    #[test]
    fn clicks_hit_outside_strokes_on_their_side_only() {
        let sq = square();
        let w = 10.0;
        let st = stroke(w, |s| s.align = StrokeAlign::Outside);
        assert!(st.hits(&sq, FillRule::NonZero, Point::new(-0.8 * w, 50.0), 0.5), "0.8·w outside");
        assert!(!st.hits(&sq, FillRule::NonZero, Point::new(0.8 * w, 50.0), 0.5), "nothing painted inside");
        assert!(st.hits(&sq, FillRule::NonZero, Point::new(0.3, 50.0), 0.5), "on the path");
        let inside = stroke(w, |s| s.align = StrokeAlign::Inside);
        assert!(inside.hits(&sq, FillRule::NonZero, Point::new(0.8 * w, 50.0), 0.5));
        assert!(!inside.hits(&sq, FillRule::NonZero, Point::new(-0.8 * w, 50.0), 0.5));
        // A centred stroke reaches half its weight each side.
        let centre = stroke(w, |_| {});
        assert!(centre.hits(&sq, FillRule::NonZero, Point::new(-4.0, 50.0), 0.5));
        assert!(!centre.hits(&sq, FillRule::NonZero, Point::new(-8.0, 50.0), 0.5));
    }

    #[test]
    fn clicks_follow_the_width_profile() {
        let l = line();
        let lens = stroke(10.0, |s| s.profile = Some(WidthProfile::lens()));
        assert!(lens.hits(&l, FillRule::NonZero, Point::new(50.0, 4.8), 0.1), "the lens's widest point");
        assert!(!lens.hits(&l, FillRule::NonZero, Point::new(5.0, 4.8), 0.1), "its thin end");
        // A profile wider than the weight on one side.
        let wide = stroke(10.0, |s| s.profile = Some(WidthProfile { points: vec![(0.0, 3.0, 1.0), (1.0, 3.0, 1.0)] }));
        // Left of travel (+x, y down) is −y.
        assert!(wide.hits(&l, FillRule::NonZero, Point::new(50.0, -14.0), 0.1));
        assert!(!wide.hits(&l, FillRule::NonZero, Point::new(50.0, 14.0), 0.1));
        assert!(wide.bounds_on(&l, l.bounding_box()).y0 <= -15.0);
    }

    #[test]
    fn clicks_hit_heads_caps_and_spikes() {
        let l = line();
        let head = stroke(2.0, |s| {
            s.end_arrow = Some(Arrowhead::Triangle);
            s.arrow_scale = (100.0, 300.0);
        });
        // The 24 pt head sits past the end in extend mode, 12 pt either side of the line.
        assert!(head.hits(&l, FillRule::NonZero, Point::new(110.0, 6.0), 0.1));
        assert!(!head.hits(&l, FillRule::NonZero, Point::new(50.0, 6.0), 0.1));
        let mut tip = head.clone();
        tip.arrow_align = ArrowAlign::Tip;
        assert!(tip.hits(&l, FillRule::NonZero, Point::new(90.0, 6.0), 0.1) && !tip.hits(&l, FillRule::NonZero, Point::new(130.0, 0.0), 0.1));
        let cap = stroke(10.0, |s| s.cap = LineCap::Square);
        assert!(cap.hits(&l, FillRule::NonZero, Point::new(104.0, 4.5), 0.1), "the cap's corner");
        assert!(!stroke(10.0, |_| {}).hits(&l, FillRule::NonZero, Point::new(104.0, 4.5), 0.1), "a butt end");
        let tri = triangle();
        let spike = stroke(4.0, |_| {});
        assert!(spike.hits(&tri, FillRule::NonZero, Point::new(106.0, 20.0), 0.1), "in the miter spike");
        assert!(!spike.hits(&tri, FillRule::NonZero, Point::new(106.0, 23.0), 0.1));
    }

    #[test]
    fn document_hit_testing_and_visual_bounds_use_the_whole_stroke() {
        let mut d = Document::new(300.0, 300.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap.stroke_mut().unwrap().align = StrokeAlign::Outside;
        let sq = PathData::from_bezpath(&shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)).to_bezpath());
        d.insert(Some(l), 0, Node::path(id, sq, ap)).unwrap();
        let opt = hit::HitOptions { tol: 1.0, ..Default::default() };
        let h = hit::hit_test(&d, Point::new(92.0, 150.0), opt).expect("0.8·w outside the path");
        assert_eq!((h.leaf, h.kind), (id, hit::HitKind::Stroke));
        assert!(hit::hit_test(&d, Point::new(108.0, 150.0), opt).is_none(), "an unfilled interior");
        assert_eq!(d.node(id).unwrap().visual_bounds(), Some(Rect::new(90.0, 90.0, 210.0, 210.0)));
    }

    /// A round cap draws a disc and a projecting cap a square on a subpath that never leaves its
    /// first point, a closed lone anchor or a line to the same point: a click on it hits the path,
    /// and one past it misses. A butt cap draws nothing there.
    #[test]
    fn clicks_hit_the_dot_of_a_lone_anchor() {
        let at = Point::new(150.0, 120.0);
        let mut lone = BezPath::new();
        lone.move_to(at);
        lone.close_path();
        let mut zero = BezPath::new();
        zero.move_to(at);
        zero.line_to(at);
        let (on_edge, corner, past) = (Point::new(154.5, 120.0), Point::new(154.0, 124.0), Point::new(156.0, 120.0));
        for (name, bp) in [("closed lone anchor", &lone), ("zero-length line", &zero)] {
            let round = stroke(10.0, |s| s.cap = LineCap::Round);
            let square = stroke(10.0, |s| s.cap = LineCap::Square);
            assert!(round.hits(bp, FillRule::NonZero, at, 0.1) && round.hits(bp, FillRule::NonZero, on_edge, 0.1), "{name}: round dot");
            assert!(!round.hits(bp, FillRule::NonZero, corner, 0.1) && !round.hits(bp, FillRule::NonZero, past, 0.1), "{name}: past the disc");
            assert!(square.hits(bp, FillRule::NonZero, corner, 0.1), "{name}: the square's corner");
            assert!(!square.hits(bp, FillRule::NonZero, past, 0.1), "{name}: past the square");
            assert!(!stroke(10.0, |_| {}).hits(bp, FillRule::NonZero, on_edge, 0.1), "{name}: a butt cap draws no dot");
        }
        // In a document: a click on the dot of a closed lone anchor hits the path's stroke, and a
        // marquee over the anchor selects it.
        let mut d = Document::new(300.0, 300.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap.stroke_mut().unwrap().cap = LineCap::Round;
        d.insert(Some(l), 0, Node::path(id, PathData::from_bezpath(&lone), ap)).unwrap();
        let opt = hit::HitOptions { tol: 0.5, ..Default::default() };
        let h = hit::hit_test(&d, Point::new(153.5, 121.0), opt).expect("a click on the dot");
        assert_eq!((h.leaf, h.kind), (id, hit::HitKind::Stroke));
        assert!(hit::hit_test(&d, Point::new(157.0, 120.0), opt).is_none(), "past the dot");
        assert_eq!(hit::marquee(&d, Rect::new(140.0, 110.0, 160.0, 130.0), None, false), vec![id]);
    }

    #[test]
    fn hits_segment_catches_centerline_crossing() {
        let bp = shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)).to_bezpath();
        let butt = stroke(10.0, |s| s.cap = LineCap::Butt);
        assert!(
            butt.hits_segment(&bp, FillRule::NonZero, Point::new(40.0, -50.0), Point::new(60.0, 50.0)),
            "diagonal segment crossing the centerline hits a butt-capped stroke"
        );
        assert!(
            !butt.hits_segment(&bp, FillRule::NonZero, Point::new(105.0, -50.0), Point::new(105.0, 50.0)),
            "segment past a butt cap still misses"
        );
    }

    #[test]
    fn hits_segment_finds_shifted_profile_peak_on_closed_path() {
        let sq = PathData::single(craft_geom::SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)],
            true,
        ))
        .to_bezpath();
        let st = stroke(10.0, |s| {
            s.join = LineJoin::Bevel;
            s.cap = LineCap::Butt;
            s.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.10, 0.0, 0.0), (0.12, 1.0, 1.0), (0.14, 0.0, 0.0), (1.0, 0.0, 0.0)] });
            s.profile_start = 0.5;
        });
        assert!(
            st.hits_segment(&sq, FillRule::NonZero, Point::new(20.0, 104.0), Point::new(80.0, 104.0)),
            "segment crossing shifted peak at (52, 104) must hit"
        );

        // Unused duplicate endpoint group at profile 0 is excluded at the shifted seam.
        let dup_end = stroke(10.0, |s| {
            s.join = LineJoin::Bevel;
            s.cap = LineCap::Butt;
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] });
            s.profile_start = 0.125;
        });
        assert!(!dup_end.hits(&sq, FillRule::NonZero, Point::new(50.0, -4.0), 0.1), "unused 0.0 group must not hit");
        assert!(
            !dup_end.hits_segment(&sq, FillRule::NonZero, Point::new(40.0, -4.0), Point::new(60.0, -4.0)),
            "segment along unused 0.0 group must not hit"
        );

        // Perpendicular equal-end query (fa == fb) finds a shifted interior step face.
        let step_shift = stroke(10.0, |s| {
            s.join = LineJoin::Bevel;
            s.cap = LineCap::Butt;
            s.profile =
                Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.0625, 0.0, 0.0), (0.0625, 1.0, 1.0), (0.125, 0.0, 0.0), (1.0, 0.0, 0.0)] });
            s.profile_start = 0.0625;
        });
        assert!(
            step_shift.hits_segment(&sq, FillRule::NonZero, Point::new(50.0, -4.0), Point::new(50.0, -6.0)),
            "equal-end query must hit shifted step face"
        );
    }
}
