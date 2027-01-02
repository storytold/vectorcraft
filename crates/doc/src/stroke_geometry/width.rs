//! Variable-width strokes (Width tool / width profiles).
//!
//! A stroke with a [`WidthProfile`] is drawn as a filled outline: each subpath is flattened, and
//! at every sample the left and right offsets `width/2 · factor(t)` (t = fraction of the
//! subpath's length) are placed along the normal. Corners of the path take the stroke's miter,
//! round or bevel join on their outer side (smooth points offset along the curve's normal), open
//! subpaths get butt, round or projecting caps (the round cap blends the two side widths), and
//! closed subpaths become two loops of opposite orientation filled with the non-zero rule. Dashes
//! are pieces of a longer subpath and read the profile where they sit along it ([`outline_spans`]).

use std::cell::OnceCell;
use std::f64::consts::PI;
use std::ops::Range;

use crate::{LineCap, LineJoin, StepClusters, StrokeLayer, WidthProfile};
use craft_pathops::{fit_cubics, fit_cubics_through};
use kurbo::{BezPath, CubicBez, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, Rect, Vec2};

use super::expand::corners_of;
use super::{OUTLINE_TOL, kink, segments, subpaths, tangent, unit};

/// [`super::width_outline`] with inner lobes left out if `trim` is set, and whether any were left
/// out or, without `trim`, painted.
pub(super) fn width_outline(bp: &BezPath, width: f64, profile: &WidthProfile, st: &StrokeLayer, tol: f64, trim: bool) -> (BezPath, bool) {
    outline_spans(bp, (&[], &[]), width, profile, st, tol, trim)
}

/// Outline only flattened segments near `near`, retaining each run's original fractions of its
/// whole subpath for the width profile. `None` means no segments could be omitted.
pub(super) fn width_outline_near(
    bp: &BezPath,
    width: f64,
    profile: &WidthProfile,
    st: &StrokeLayer,
    tol: f64,
    near: Rect,
    trim: bool,
) -> Option<BezPath> {
    let ctx = Ctx::new(width, profile, st, tol, trim);
    let mut out = BezPath::new();
    let mut cut = false;
    for (r, closed) in subpaths(bp) {
        if closed {
            return None;
        }
        let segs = segments(&bp.elements()[r]);
        let flat = ctx.flatten(&segs, closed);
        let n = flat.pts.len();
        if n < 2 {
            continue;
        }
        let count = n - 1;
        let distances = chord_distances(&flat.pts, false);
        let total = distances[count];
        if !total.is_finite() {
            return None;
        }
        let kept: Vec<_> = flat
            .pts
            .windows(2)
            .map(|pair| {
                let (a, b) = (pair[0], pair[1]);
                !(a.x.max(b.x) < near.x0 || a.x.min(b.x) > near.x1 || a.y.max(b.y) < near.y0 || a.y.min(b.y) > near.y1)
            })
            .collect();
        let span = (0.0, 1.0);
        if kept.iter().all(|v| *v) {
            let decided = ctx.decided(&segs, false, span);
            ctx.subpath(&mut out, &flat, &segs, (false, false), span, decided.as_ref().map_or(Lobes::Cutoff, Lobes::Spans));
            continue;
        }
        cut = true;
        if total <= 1e-12 {
            continue;
        }
        let coarse = OnceCell::new();
        let mut end = 0;
        while let Some(skip) = kept[end..].iter().position(|v| *v) {
            let start = end + skip;
            end = start + kept[start..].iter().position(|v| !*v).unwrap_or(count - start);
            let part = flat.open_slice(start..end);
            let decided = ctx.trim.then(|| Decided {
                near: Some((&coarse, (flat.source_at(start, 0.0), flat.source_at(end - 1, 1.0)))),
                ..Decided::new(ctx.clone(), &segs, (false, false), span)
            });
            let fractions = (distances[start] / total, distances[end] / total);
            ctx.subpath(&mut out, &part, &segs, (false, false), fractions, decided.as_ref().map_or(Lobes::Cutoff, Lobes::Spans));
        }
    }
    cut.then_some(out)
}

/// [`width_outline`] of pieces of longer subpaths: subpath `i` of `bp` covers the fractions
/// `spans[i]` of the subpath it was cut from (see [`Dashed::spans`](super::Dashed::spans));
/// subpaths without a span are whole. Reports lobes as [`width_outline`] does.
pub(super) fn outline_spans(
    bp: &BezPath,
    (spans, span_closed): (&[(f64, f64)], &[bool]),
    width: f64,
    profile: &WidthProfile,
    st: &StrokeLayer,
    tol: f64,
    trim: bool,
) -> (BezPath, bool) {
    let ctx = Ctx::new(width, profile, st, tol, trim);
    let mut out = BezPath::new();
    let mut lobes = false;
    for (i, (r, closed)) in subpaths(bp).into_iter().enumerate() {
        let segs = segments(&bp.elements()[r]);
        let flat = ctx.flatten(&segs, closed);
        if flat.pts.len() > 1 {
            let span = spans.get(i).copied().unwrap_or((0.0, 1.0));
            let closed_source = span_closed.get(i).copied().unwrap_or(closed);
            let decided = ctx.decided_source(&segs, closed, closed_source, span);
            let found = ctx.subpath(&mut out, &flat, &segs, (closed, closed_source), span, decided.as_ref().map_or(Lobes::Cutoff, Lobes::Spans));
            lobes |= decided.as_ref().map_or(found, Decided::any);
        }
    }
    (out, lobes)
}

/// The outline of the two segments `segs` of a longer subpath (`closed`: a closed one), with the join
/// the whole subpath's outline has where they meet, `at` a fraction of the subpath's length `total`
/// (1 where a closed one closes). It stops square at the far ends of the two and keeps its inner lobes.
pub(super) fn corner_outline(
    segs: [PathSeg; 2],
    (at, total): (f64, f64),
    closed: bool,
    width: f64,
    profile: &WidthProfile,
    st: &StrokeLayer,
    tol: f64,
) -> BezPath {
    let ctx = Ctx { cap: LineCap::Butt, ..Ctx::new(width, profile, st, tol, false) };
    let flat = ctx.flatten(&segs, false);
    let mut out = BezPath::new();
    let distances = chord_distances(&flat.pts, false);
    let (Some(corner), Some(whole)) = (flat.seg_of.iter().position(|&seg| seg == 1), distances.last()) else { return out };
    // Measured along the flattened pieces, so that the corner is exactly `at`, where the profile can step.
    let before = distances[corner];
    let span = (at - before / total, at + (whole - before) / total);
    ctx.subpath(&mut out, &flat, &segs, (false, closed), span, Lobes::Cutoff);
    out
}

/// Where each of the segments `segs` of a subpath (`closed`: a closed one) starts in the outline that
/// [`corner_outline`] is part of: fractions of the length of the flattened subpath, and that length.
pub(super) fn starts_along(segs: &[PathSeg], closed: bool, width: f64, profile: &WidthProfile, st: &StrokeLayer, tol: f64) -> (Vec<f64>, f64) {
    let flat = Ctx::new(width, profile, st, tol, false).flatten(segs, closed);
    let distances = chord_distances(&flat.pts, closed);
    let total = distances.last().copied().unwrap_or_default().max(1e-12);
    // The flattened pieces follow the segments' order.
    let piece = |seg: usize| flat.seg_of.partition_point(|of| *of < seg);
    ((0..segs.len()).map(|seg| distances.get(piece(seg)).map_or(1.0, |d| d / total)).collect(), total)
}

/// Left normal in y-down space (left of the direction of travel).
pub(super) fn left(t: Vec2) -> Vec2 {
    Vec2::new(t.y, -t.x)
}

/// A flattened subpath: its points, which of them are corners, and the source segment and
/// parameter range that drew each flattened piece (so a sample added between two points can read
/// that piece's tangent instead of the chord's direction).
pub(super) struct Flat {
    pub(super) pts: Vec<Point>,
    pub(super) corner: Vec<bool>,
    pub(super) seg_of: Vec<usize>,
    /// The source segment's parameter range for each flattened piece. Restricting the tangent
    /// search to this range keeps a sample on the branch that drew it when a cubic loops back
    /// near itself.
    pub(super) param: Vec<(f64, f64)>,
}

impl Flat {
    fn open_slice(&self, pieces: Range<usize>) -> Self {
        let points = pieces.start..=pieces.end;
        Self {
            pts: self.pts[points.clone()].to_vec(),
            corner: self.corner[points].to_vec(),
            seg_of: self.seg_of[pieces.clone()].to_vec(),
            param: self.param[pieces].to_vec(),
        }
    }

    fn source_at(&self, piece: usize, t: f64) -> f64 {
        let (seg, (t0, t1)) = self.seg_of.get(piece).copied().zip(self.param.get(piece).copied()).unwrap_or_default();
        seg as f64 + t0 + (t1 - t0) * t
    }
}

/// The flattened points of one subpath (consecutive duplicates removed; a closed one doesn't
/// repeat its start), each marked when it is a corner of the path.
pub(super) fn flatten(segs: &[PathSeg], closed: bool, tol: f64) -> Flat {
    flatten_with_turns(segs, closed, tol, false)
}

fn flatten_with_turns(segs: &[PathSeg], closed: bool, tol: f64, keep_turns: bool) -> Flat {
    let Some(s0) = segs.first() else { return Flat { pts: vec![], corner: vec![], seg_of: vec![], param: vec![] } };
    let mut flat = Flat { pts: vec![s0.start()], corner: vec![false], seg_of: vec![], param: vec![] };
    // The first and last segments that drew something, and the last parameter reached.
    let mut first: Option<&PathSeg> = None;
    let mut prev: Option<&PathSeg> = None;
    let mut last_added: Option<(usize, f64)> = None;
    for (si, seg) in segs.iter().enumerate() {
        let at = flat.pts.len() - 1;
        let before = flat.pts.len();
        let push = |flat: &mut Flat, p: Point| {
            if flat.pts.last().is_none_or(|l| l.distance(p) > 1e-9) {
                flat.pts.push(p);
                flat.corner.push(false);
            }
        };
        match seg {
            PathSeg::Line(l) => push(&mut flat, l.p1),
            // Bounded per curve: a projection can blow a small curve up enough that kurbo sizes
            // an enormous buffer from it.
            _ => {
                craft_geom::flatten([PathEl::MoveTo(seg.start()), seg.as_path_el()], tol, |el| {
                    if let PathEl::LineTo(p) = el {
                        push(&mut flat, p);
                    }
                });
                // A curve that returns to its start can flatten to one point even when
                // its wide offset crosses. Seed the turn before refining the outline.
                if keep_turns && flat.pts.len() == before {
                    for t in [1.0 / 3.0, 2.0 / 3.0, 1.0] {
                        push(&mut flat, seg.eval(t));
                    }
                }
            }
        }
        if flat.pts.len() > before {
            let end = flat.pts.len() - 1;
            flat.seg_of.resize(end, si);
            for slot in flat.seg_of.iter_mut().take(end).skip(at) {
                *slot = si;
            }
            // Find each new point's source parameter, never going backwards. A point is on the
            // curve, so its nearest parameter is exact except at a self-intersection, where the
            // monotone search picks the branch that continues this flattened piece.
            let mut ts = Vec::with_capacity(end - at + 1);
            ts.push(0.0);
            let mut t = 0.0;
            for p in &flat.pts[at + 1..=end] {
                if t >= 1.0 - 1e-12 {
                    t = 1.0;
                } else {
                    let sub = seg.subsegment(t..1.0);
                    let nr = sub.nearest(*p, 1e-9);
                    t = (t + (1.0 - t) * nr.t).clamp(0.0, 1.0);
                }
                ts.push(t);
            }
            flat.param.extend(ts.windows(2).map(|w| (w[0], w[1])));
            last_added = ts.last().map(|t| (si, *t));
            if let Some(p) = prev {
                flat.corner[at] = kink(p, seg);
            }
            first = first.or(Some(seg));
            prev = Some(seg);
        }
    }
    if closed {
        if flat.pts.len() > 1 && flat.pts[0].distance(flat.pts[flat.pts.len() - 1]) <= 1e-9 {
            flat.pts.pop();
            flat.corner.pop();
        }
        // A segment without length, as between two anchors at one point, has no direction.
        if let (Some(a), Some(b)) = (prev, first) {
            flat.corner[0] = kink(a, b);
        }
        // The closing piece comes from the last source segment even when its endpoint is the
        // already-present start point and did not add a flattened point. Keep a tangent (and its
        // whole parameter range) for it.
        flat.seg_of.truncate(flat.pts.len());
        flat.param.truncate(flat.pts.len());
        if flat.seg_of.len() < flat.pts.len() {
            let last = segs.len().saturating_sub(1);
            // A closing curve with interior flattened points has already reached a parameter
            // before its end (the duplicated start point was not added); the missing piece starts
            // where it left off, not at 0.
            let start = match last_added {
                Some((si, t)) if si == last => t,
                _ => 0.0,
            };
            flat.seg_of.resize(flat.pts.len(), last);
            flat.param.resize(flat.pts.len(), (start, 1.0));
        }
    }
    flat
}

/// `flat` with points added where the path turns tighter than `reach`, the farthest a side of the
/// stroke lies from it, so that a side turning around such a point follows its arc to `tol`.
/// Flattened only as closely as the path needs, a turn smaller than the stroke is wide has too few
/// points for the stroke's outline.
fn refine(flat: Flat, segs: &[PathSeg], reach: f64, tol: f64) -> Flat {
    // Only the half that holds a near cusp is cut again and again.
    const MAX_DEPTH: u32 = 30;
    /// The most points added to one flattened piece.
    const MAX_ADDED: usize = 1024;
    let turn = (2.0 * (1.0 - (tol / reach).min(1.0)).acos()).max(PI / 256.0);
    let angle = |seg: &PathSeg, a: f64, b: f64| {
        let (u, v) = (tangent(seg, a), tangent(seg, b));
        u.cross(v).atan2(u.dot(v)).abs()
    };
    // Adds the parameters to have points at between `a` and `b` of `seg`, which turns one way
    // there, to `out`.
    fn split(seg: &PathSeg, (a, b): (f64, f64), reach: f64, turn: f64, tol: f64, depth: u32, out: &mut Vec<f64>) {
        let (p, q) = (seg.eval(a), seg.eval(b));
        let (u, v) = (tangent(seg, a), tangent(seg, b));
        let angle = u.cross(v).atan2(u.dot(v)).abs();
        if depth == 0 || out.len() >= MAX_ADDED {
            return;
        }
        let mid = 0.5 * (a + b);
        let (m, n) = (seg.eval(mid), left(tangent(seg, mid)));
        // How far a side at `reach` swings off the line between its two ends.
        let off = |r: f64| Line::new(p + left(u) * r, q + left(v) * r).nearest(m + n * r, 1e-9).distance_sq.sqrt();
        // A turn with room needs no more points than the path has, which is flattened to `tol`.
        // Very wide or long strokes are followed to a share of their size.
        let near = (2.0 * tol).max(1e-4 * reach).max(1e-3 * p.distance(q));
        if (angle <= turn || p.distance(q) >= reach * angle) && off(reach).max(off(-reach)) <= near {
            return;
        }
        split(seg, (a, mid), reach, turn, tol, depth - 1, out);
        out.push(mid);
        split(seg, (mid, b), reach, turn, tol, depth - 1, out);
    }
    let n = flat.pts.len();
    let mut added = Vec::new();
    let mut out = Flat { pts: Vec::with_capacity(n), corner: Vec::with_capacity(n), seg_of: Vec::with_capacity(n), param: Vec::with_capacity(n) };
    for i in 0..n {
        out.pts.push(flat.pts[i]);
        out.corner.push(flat.corner[i]);
        let (Some(&si), Some(&(a, b))) = (flat.seg_of.get(i), flat.param.get(i)) else { continue };
        added.clear();
        if let Some(seg) = segs.get(si).filter(|s| !matches!(s, PathSeg::Line(_))) {
            // Where the turn changes sides a side of the stroke swings out and back, which the
            // ends of a piece don't show.
            let mut start = a;
            for t in seg.to_cubic().inflections().into_iter().filter(|t| *t > a && *t < b) {
                if angle(seg, start, t).min(angle(seg, t, b)) * reach > tol {
                    split(seg, (start, t), reach, turn, tol, MAX_DEPTH, &mut added);
                    added.push(t);
                    start = t;
                }
            }
            split(seg, (start, b), reach, turn, tol, MAX_DEPTH, &mut added);
            // Points right at a near cusp can lie on one another: each still has its own direction.
            let mut from = a;
            for &t in &added {
                out.seg_of.push(si);
                out.param.push((from, t));
                out.pts.push(seg.eval(t));
                out.corner.push(false);
                from = t;
            }
            out.seg_of.push(si);
            out.param.push((from, b));
        } else {
            out.seg_of.push(si);
            out.param.push((a, b));
        }
    }
    out
}

/// The distances (and seam/step marks) at which to sample the profile between flattened vertices.
/// `span` maps the subpath onto the profile (see [`outline_spans`]). `bend` is the gap the straight
/// line between samples may leave the width curve, in profile units.
fn profile_marks(ctx: &Ctx, distances: &[f64], points: usize, (closed, closed_source): (bool, bool), span: (f64, f64)) -> Vec<(f64, VertexMark)> {
    let profile = ctx.profile;
    let clusters = &ctx.clusters;
    let profile_start = if closed_source { ctx.profile_start } else { 0.0 };
    let bend = ctx.bend();
    // Start at a midpoint per profile segment: the fit through those keeps a gentle taper smooth
    // with little path data. A stronger bend measures itself finer (see `adaptive_samples`): the
    // straight line between samples must stay within the outline tolerance, as a plain stroke's
    // own flattening does, so the profile's shape does not drift from the one a uniform profile
    // draws.
    const SAMPLES: usize = 2;
    const MAX_SAMPLES: usize = 64;
    let total = distances.last().copied().unwrap_or_default();
    let range = span.1 - span.0;
    if total <= 1e-12 || range <= 1e-12 {
        return Vec::new();
    }
    // Where the profile's points fall along this piece (a span past 1 wraps round a closed path,
    // and a shifted start on a closed path wraps into [span.0, span.1] from both sides).
    let ts: Vec<f64> = if profile_start > 0.0 {
        let is_seam = |t: f64| {
            let r = t - profile_start;
            (r - r.round()).abs() <= 1e-12
        };
        let mut pts: Vec<f64> = profile
            .points
            .iter()
            .map(|p| p.0)
            .chain([0.0, 1.0])
            .flat_map(|t| [t + profile_start - 1.0, t + profile_start, t + profile_start + 1.0])
            .collect();
        pts.sort_by(f64::total_cmp);
        // Never let a nearly coincident knot displace the exact seam mark.
        pts.dedup_by(|later, kept| {
            if (*later - *kept).abs() <= 1e-9 {
                if is_seam(*later) {
                    *kept = *later;
                }
                true
            } else {
                false
            }
        });
        pts
    } else {
        let mut pts: Vec<f64> = profile.points.iter().map(|p| p.0).chain([0.0, 1.0]).flat_map(|t| [t, t + 1.0]).collect();
        pts.sort_by(f64::total_cmp);
        pts.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
        pts
    };
    // A flat profile draws the same straight pieces as before: sample only its points.
    let constant = profile.points.first().is_some_and(|f| profile.points.iter().all(|p| (p.1 - f.1).abs() <= 1e-12 && (p.2 - f.2).abs() <= 1e-12));
    let windows = ts.windows(2).filter(|w| w[1] >= span.0 - 1e-9 && w[0] <= span.1 + 1e-9).count();
    let cap = (4096 / windows.max(1)).max(1);
    // A curved path's flattened points already sample the width along the subpath. On a dense
    // piece the profile's own points are enough; a straight run has only its ends, so it needs
    // the extra samples. This keeps curved, profiled art close to a uniform stroke's size.
    let mut marks = Vec::with_capacity(ts.len() * SAMPLES);
    // Where each flattened point falls on the profile, so a segment can see the points inside it.
    let at: Vec<_> = distances[..points].iter().map(|walked| span.0 + walked / total * range).collect();
    for w in ts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b < span.0 - 1e-9 || a > span.1 + 1e-9 {
            continue;
        }
        let samples = if constant {
            1
        } else {
            // `ts` holds wrapped copies of the profile for a closed seam or shifted start; measure
            // its bend on the unshifted profile segment.
            let mut start = (a - profile_start).rem_euclid(1.0);
            if start >= 1.0 - 1e-9 {
                start = 0.0;
            }
            let end = start + (b - a);
            let want = adaptive_samples(profile, start, end, SAMPLES, MAX_SAMPLES, bend).min(cap);
            // Judge the flattened points inside this profile segment, not the subpath's overall
            // density: a long straight run beside a densely flattened curve has few points of its
            // own, and only they can tell whether the run already follows the width curve.
            if sampled_enough(profile, profile_start, &at, a, b, bend) { 1 } else { want }
        };
        for k in 0..samples {
            marks.push(a + (b - a) * k as f64 / samples as f64);
        }
    }
    if let Some(&last) = ts.last() {
        marks.push(last);
    }
    let whole_closed = closed_source && closed && (span.0 - 0.0).abs() <= 1e-12 && (span.1 - 1.0).abs() <= 1e-12;
    let mut out: Vec<(f64, VertexMark)> = marks
        .into_iter()
        .filter(|&t| whole_closed || (t > span.0 && t < span.1))
        .filter_map(|t| {
            let raw = t - profile_start;
            let seam = closed_source && (raw - raw.round()).abs() <= 1e-12;
            let d = (t - span.0) / range * total;
            if !d.is_finite() {
                return None;
            }
            let step_u = (!seam)
                .then(|| {
                    let mut u = if closed_source { raw.rem_euclid(1.0) } else { t };
                    if closed_source && u >= 1.0 - 1e-12 {
                        u = 0.0;
                    }
                    (!closed_source || (u > 1e-12 && u < 1.0 - 1e-12)).then(|| clusters.at(u).map(|_| u)).flatten()
                })
                .flatten();
            let interior = d > 1e-9 && d < total - 1e-9;
            let dash_inner_step = !closed && (seam || step_u.is_some()) && d > 1e-12 && d < total - 1e-12;
            let keep = interior || dash_inner_step || (whole_closed && seam && d >= -1e-9 && d <= total + 1e-9);
            keep.then_some((d, VertexMark { seam, step_u }))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.seam.cmp(&a.1.seam)).then_with(|| b.1.step_u.is_some().cmp(&a.1.step_u.is_some())));
    out
}

/// How many pieces one profile segment needs so the outline follows the width curve to within
/// `bend` (a gap in width factor; the caller turns the outline tolerance into it). A straight
/// taper is already straight; a visible bend gets progressively more samples, up to `max`.
fn adaptive_samples(profile: &WidthProfile, t0: f64, t1: f64, base: usize, max: usize, bend: f64) -> usize {
    let mut samples = base.max(1);
    while samples < max {
        // One probe in the middle of each piece: how far the curve leaves the straight line
        // between the piece's ends. The more pieces, the closer the line follows the curve, so
        // the loop only stops when the pieces it has are fine enough (or at `max`).
        let step = (t1 - t0) / samples as f64;
        let dev = (0..samples).fold(0.0_f64, |dev, k| dev.max(deviation(profile, t0 + step * k as f64, t0 + step * (k + 1) as f64)));
        if dev <= bend {
            break;
        }
        samples *= 2;
    }
    samples
}

/// How far the width curve leaves the straight line between two profile positions: the widest of
/// its two sides at the span's middle.
fn deviation(profile: &WidthProfile, t0: f64, t1: f64) -> f64 {
    let (la, ra) = profile.at(t0);
    let (lb, rb) = profile.at(t1);
    let (lm, rm) = profile.at((t0 + t1) / 2.0);
    (lm - (la + lb) / 2.0).abs().max((rm - (ra + rb) / 2.0).abs())
}

/// Whether the flattened points inside profile segment `[a, b]` already follow the width curve to
/// within `bend`, so the segment needs no samples of its own. `at` holds each flattened point's
/// profile position. The subpath's overall point density cannot answer this: a long straight run
/// beside a densely flattened curve has few points of its own, and its width must still follow the
/// curve rather than run straight between its ends.
fn sampled_enough(profile: &WidthProfile, profile_start: f64, at: &[f64], a: f64, b: f64, bend: f64) -> bool {
    let first = at.partition_point(|p| *p < a);
    let last = at.partition_point(|p| *p <= b);
    // A segment whose flattened points only sit on its boundaries is a straight run: one probe in
    // the middle cannot see a bend that matches the chord there but leaves it nearer the ends. Let
    // `adaptive_samples` measure it.
    if !at[first..last].iter().any(|&p| p > a + 1e-9 && p < b - 1e-9) {
        return false;
    }
    // A dash crossing a closed seam or a shifted start has a window outside [0, 1], where the
    // widths wrap; probe the positions `densify` measured its samples at. `at` stays unwrapped for
    // selection.
    let mut start = (a - profile_start).rem_euclid(1.0);
    if start >= 1.0 - 1e-9 {
        start = 0.0;
    }
    let shift = a - start;
    let mut from = a - shift;
    for &p in &at[first..last] {
        let p = p - shift;
        if p <= from {
            continue;
        }
        if deviation(profile, from, p) > bend {
            return false;
        }
        from = p;
    }
    deviation(profile, from, b - shift) <= bend
}

/// Length of a flattened subpath (see [`flatten`]).
pub(super) fn length(pts: &[Point], closed: bool) -> f64 {
    let n = pts.len();
    let seg_count = if closed { n } else { n.saturating_sub(1) };
    (0..seg_count).map(|i| pts[i].distance(pts[(i + 1) % n])).sum()
}

fn chord_distances(pts: &[Point], closed: bool) -> Vec<f64> {
    let count = if closed { pts.len() } else { pts.len().saturating_sub(1) };
    let mut distances = Vec::with_capacity(count + 1);
    distances.push(0.0);
    for i in 0..count {
        distances.push(distances[i] + pts[i].distance(pts[(i + 1) % pts.len()]));
    }
    distances
}

/// The points of a subpath, which of them are corners, and the directions the path arrives at and
/// leaves each in: the same one, except at a corner.
type Samples = (Vec<Point>, Vec<bool>, Vec<(Vec2, Vec2)>);

#[derive(Clone, Copy, Default)]
pub(super) struct VertexMark {
    pub(super) seam: bool,
    pub(super) step_u: Option<f64>,
}

struct ProfileSamples {
    samples: Samples,
    marks: Vec<VertexMark>,
    distances: Vec<f64>,
    total: f64,
}

impl ProfileSamples {
    fn new(flat: &Flat, closed: bool, marks: &[(f64, VertexMark)], segs: &[PathSeg], origin: f64, total: f64) -> Self {
        let mut distances = Vec::with_capacity(flat.pts.len() + marks.len());
        let (samples, out_marks) = split_at_marked_from(flat, closed, marks, segs, origin, |d| distances.push(d));
        Self { samples, marks: out_marks, distances, total }
    }
}

/// A flattened subpath (see [`flatten`]) with points added `marks` along it (distances from its
/// start; those on a point or off the subpath are ignored).
#[cfg(test)]
pub(super) fn split_at(flat: &Flat, closed: bool, marks: &[f64], segs: &[PathSeg]) -> Samples {
    let tagged: Vec<(f64, VertexMark)> = marks.iter().copied().map(|d| (d, VertexMark::default())).collect();
    split_at_marked(flat, closed, &tagged, segs).0
}

pub(super) fn split_at_marked(flat: &Flat, closed: bool, marks: &[(f64, VertexMark)], segs: &[PathSeg]) -> (Samples, Vec<VertexMark>) {
    split_at_marked_from(flat, closed, marks, segs, 0.0, |_| {})
}

fn split_at_marked_from(
    flat: &Flat,
    closed: bool,
    marks: &[(f64, VertexMark)],
    segs: &[PathSeg],
    mut acc: f64,
    mut distance: impl FnMut(f64),
) -> (Samples, Vec<VertexMark>) {
    let Flat { pts, corner, seg_of, param } = flat;
    let n = pts.len();
    let seg_count = if closed { n } else { n.saturating_sub(1) };
    // The source's direction at a source parameter. The chord direction is the secant, not the
    // tangent: using it for points added inside a chord jogs the normal at every flatten vertex.
    let source_at = |si: usize, t: f64| -> Vec2 { segs.get(si).map_or(Vec2::new(1.0, 0.0), |seg| tangent(seg, t)) };
    // A point added inside a flattened piece searches only that piece's source parameter range:
    // a looping cubic can pass near itself, and a full-segment nearest would take the other
    // branch's tangent.
    let source_near = |p: Point, i: usize| -> Vec2 {
        let Some(si) = seg_of.get(i).copied() else { return Vec2::new(1.0, 0.0) };
        let Some(seg) = segs.get(si) else { return Vec2::new(1.0, 0.0) };
        let (t0, t1) = param.get(i).copied().unwrap_or((0.0, 1.0));
        if t1 - t0 > 1e-12 {
            let sub = seg.subsegment(t0..t1);
            tangent(seg, t0 + (t1 - t0) * sub.nearest(p, 1e-9).t)
        } else {
            tangent(seg, t0)
        }
    };
    // At a shared point, average the arriving and leaving directions unless it is a corner.
    let dir_at = |i: usize| -> (Vec2, Vec2) {
        let incoming = if i == 0 {
            if closed { seg_of.last().copied().zip(param.last().copied()) } else { None }
        } else {
            seg_of.get(i - 1).copied().zip(param.get(i - 1).copied())
        };
        let outgoing = seg_of.get(i).copied().zip(param.get(i).copied());
        let a = incoming.map(|(si, (_, t))| source_at(si, t));
        let b = outgoing.map(|(si, (t, _))| source_at(si, t));
        match (a, b) {
            (Some(a), Some(b)) if !corner[i] => {
                let sum = a + b;
                let d = if sum.hypot() > 1e-9 { unit(sum) } else { b };
                (d, d)
            }
            (Some(a), Some(b)) => (a, b),
            (None, Some(d)) | (Some(d), None) => (d, d),
            (None, None) => (Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        }
    };
    let mut sorted_marks: Vec<(f64, VertexMark)> = marks.iter().copied().filter(|m| m.0.is_finite()).collect();
    sorted_marks
        .sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.seam.cmp(&a.1.seam)).then_with(|| b.1.step_u.is_some().cmp(&a.1.step_u.is_some())));
    let mut mark_ix = 0usize;
    let mut out =
        (Vec::with_capacity(n + sorted_marks.len()), Vec::with_capacity(n + sorted_marks.len()), Vec::with_capacity(n + sorted_marks.len()));
    let mut out_marks = Vec::with_capacity(n + sorted_marks.len());
    for i in 0..seg_count {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let len = a.distance(b);
        let lo_plain = acc + 1e-9;
        let lo_step = if !closed && i == 0 { acc + 1e-12 } else { lo_plain };
        let mut on_corner = VertexMark::default();
        while mark_ix < sorted_marks.len() {
            let (d, m) = sorted_marks[mark_ix];
            let limit = if m.seam || m.step_u.is_some() { lo_step } else { lo_plain };
            if d > limit {
                break;
            }
            if (d - acc).abs() <= 1e-9 {
                on_corner.seam |= m.seam;
                on_corner.step_u = on_corner.step_u.or(m.step_u);
            }
            mark_ix += 1;
        }
        out.0.push(a);
        out.1.push(corner[i]);
        out.2.push(dir_at(i));
        out_marks.push(on_corner);
        distance(acc);
        let hi_plain = acc + len - 1e-9;
        let hi_step = if !closed && i + 1 == seg_count { acc + len - 1e-12 } else { hi_plain };
        let mut prev_d: Option<f64> = None;
        while mark_ix < sorted_marks.len() {
            let (d, m) = sorted_marks[mark_ix];
            let limit = if m.seam || m.step_u.is_some() { hi_step } else { hi_plain };
            if d >= limit {
                break;
            }
            mark_ix += 1;
            if prev_d.is_some_and(|p| (d - p).abs() <= 1e-9) {
                if let Some(last) = out_marks.last_mut() {
                    last.seam |= m.seam;
                    last.step_u = last.step_u.or(m.step_u);
                }
                continue;
            }
            prev_d = Some(d);
            let p = a.lerp(b, (d - acc) / len);
            out.0.push(p);
            out.1.push(false);
            let dir = source_near(p, i);
            out.2.push((dir, dir));
            out_marks.push(m);
            distance(d);
        }
        acc += len;
    }
    if n > 0 {
        let mut on_end = VertexMark::default();
        while mark_ix < sorted_marks.len() && sorted_marks[mark_ix].0 <= acc + 1e-9 {
            if (sorted_marks[mark_ix].0 - acc).abs() <= 1e-9 {
                let m = sorted_marks[mark_ix].1;
                on_end.seam |= m.seam;
                on_end.step_u = on_end.step_u.or(m.step_u);
            }
            mark_ix += 1;
        }
        if closed {
            out_marks[0].seam |= on_end.seam;
            out_marks[0].step_u = out_marks[0].step_u.or(on_end.step_u);
        } else {
            out.0.push(pts[n - 1]);
            out.1.push(corner[n - 1]);
            out.2.push(dir_at(n - 1));
            out_marks.push(on_end);
            distance(acc);
        }
    }
    (out, out_marks)
}

/// Where on the source segments each of `pts` lies, as the segment's index plus the curve
/// parameter: `pts` are the points of `flat` with points added inside its pieces ([`split_at_marked`]),
/// and a closed subpath gets one more position for its return to the start. The positions do not
/// depend on the flattening tolerance.
fn source_positions(flat: &Flat, pts: &[Point], closed: bool) -> Vec<f64> {
    let mut pos = Vec::with_capacity(pts.len() + 1);
    // The next point of `flat` to come.
    let mut next = 0;
    for &p in pts {
        if flat.pts.get(next) == Some(&p) {
            pos.push(if next < flat.seg_of.len() { flat.source_at(next, 0.0) } else { flat.source_at(next.saturating_sub(1), 1.0) });
            next += 1;
        } else {
            let piece = next.saturating_sub(1);
            let ends = flat.pts.get(piece).zip(flat.pts.get(next).or(flat.pts.first()));
            let t = ends.map_or(0.0, |(a, b)| if a.distance(*b) > 0.0 { a.distance(p) / a.distance(*b) } else { 0.0 });
            pos.push(flat.source_at(piece, t));
        }
    }
    if closed {
        pos.push(flat.source_at(flat.seg_of.len().saturating_sub(1), 1.0));
    }
    pos
}

/// Which inner lobes [`Ctx::subpath`] leaves out when it trims them.
enum Lobes<'r, 'a> {
    /// Each one whose outline runs backward further than the cutoff.
    Cutoff,
    /// Those that overlap the spans decided on the same side.
    Spans(&'r Decided<'a>),
    /// Record crossing runs on both sides without writing an outline.
    Record(&'r mut [Vec<Lobe>; 2]),
}

struct Lobe {
    from: f64,
    to: f64,
    length: f64,
}

type LobeSpans = [Vec<(f64, f64)>; 2];

/// The spans of a subpath (between [`source_positions`]) whose inner lobes trimming leaves out on
/// its left and right sides, decided on points sampled at [`OUTLINE_TOL`] so that a finer
/// tolerance leaves out the same lobes. Found when first needed.
struct Decided<'a> {
    ctx: Ctx<'a>,
    segs: &'a [PathSeg],
    closed: bool,
    closed_source: bool,
    span: (f64, f64),
    spans: OnceCell<LobeSpans>,
    near: Option<(&'a OnceCell<Coarse>, (f64, f64))>,
}

impl<'a> Decided<'a> {
    fn new(ctx: Ctx<'a>, segs: &'a [PathSeg], (closed, closed_source): (bool, bool), span: (f64, f64)) -> Self {
        Self { ctx: Ctx { tol: OUTLINE_TOL, ..ctx }, segs, closed, closed_source, span, spans: OnceCell::new(), near: None }
    }

    fn spans(&self) -> &LobeSpans {
        self.spans.get_or_init(|| {
            if let Some((coarse, visible)) = self.near {
                let coarse = coarse.get_or_init(|| Coarse::new(&self.ctx, self.segs, self.span));
                return coarse.spans(&self.ctx, self.segs, self.span, visible);
            }
            let mut lobes = [Vec::new(), Vec::new()];
            let flat = self.ctx.flatten(self.segs, self.closed);
            if flat.pts.len() > 1 {
                self.ctx.subpath(&mut BezPath::new(), &flat, self.segs, (self.closed, self.closed_source), self.span, Lobes::Record(&mut lobes));
            }
            trimmed_spans(lobes)
        })
    }

    /// Whether any inner lobe is left out, once a part with a crossing needed the spans. A
    /// subpath whose outline at the finer tolerance has no crossing has no lobe to leave out.
    fn any(&self) -> bool {
        self.spans.get().is_some_and(|spans| spans.iter().any(|side| !side.is_empty()))
    }

    /// Whether the part of side `side` (0 left, 1 right) from `a` to `b` overlaps a span decided
    /// on that side. The spans of a side are in order along the subpath and do not overlap.
    fn overlaps(&self, side: usize, a: f64, b: f64) -> bool {
        let spans = &self.spans()[side];
        spans.get(spans.partition_point(|s| s.1 <= a)).is_some_and(|s| s.0 < b)
    }
}

fn trimmed_spans(lobes: [Vec<Lobe>; 2]) -> LobeSpans {
    lobes.map(|side| side.into_iter().filter(|lobe| lobe.length > OUTLINE_TOL).map(|lobe| (lobe.from, lobe.to)).collect())
}

/// Coarse profile positions and sample distances shared by the visible runs of an open subpath.
struct Coarse {
    flat: Flat,
    positions: Vec<f64>,
    distances: Vec<f64>,
    marks: Vec<(f64, VertexMark)>,
}

impl Coarse {
    fn new(ctx: &Ctx, segs: &[PathSeg], span: (f64, f64)) -> Self {
        let flat = ctx.flatten(segs, false);
        let count = flat.seg_of.len();
        let mut positions: Vec<_> = (0..count).map(|i| flat.source_at(i, 0.0)).collect();
        positions.push(flat.source_at(count.saturating_sub(1), 1.0));
        let distances = chord_distances(&flat.pts, false);
        let marks = profile_marks(ctx, &distances, flat.pts.len(), (false, false), span);
        Self { flat, positions, distances, marks }
    }

    fn spans(&self, ctx: &Ctx, segs: &[PathSeg], span: (f64, f64), (from, to): (f64, f64)) -> LobeSpans {
        let count = self.flat.seg_of.len();
        let mut start = self.positions.partition_point(|p| *p < from).saturating_sub(1);
        let mut end = self.positions.partition_point(|p| *p <= to).min(count);
        if start >= end {
            return [Vec::new(), Vec::new()];
        }
        let mut step = 1;
        loop {
            // Give each edge of the recording window its neighboring chord for tangents and joins.
            let lo = start.saturating_sub(1);
            let hi = (end + 1).min(count);
            let part = self.flat.open_slice(lo..hi);
            let a = self.distances[lo];
            let b = self.distances[hi];
            let first = self.marks.partition_point(|m| m.0 < a - 1e-9);
            let last = self.marks.partition_point(|m| m.0 <= b + 1e-9);
            let total = self.distances[count];
            let samples = ProfileSamples::new(&part, false, &self.marks[first..last], segs, a, total);
            let mut lobes = [Vec::new(), Vec::new()];
            ctx.outline_samples(&mut BezPath::new(), &part, (false, false), span, samples, Lobes::Record(&mut lobes));
            // A lobe can extend beyond the visible run. Follow its crossings to both ends before
            // measuring it against the cutoff, including runs currently shorter than the cutoff.
            for side in &mut lobes {
                side.retain(|lobe| lobe.from < to && lobe.to > from);
            }
            let extends_left = start > 0 && lobes.iter().flatten().any(|lobe| lobe.from <= self.positions[start]);
            let extends_right = end < count && lobes.iter().flatten().any(|lobe| lobe.to >= self.flat.source_at(end - 1, 1.0));
            if !extends_left && !extends_right {
                return trimmed_spans(lobes);
            }
            if extends_left {
                start = start.saturating_sub(step);
            }
            if extends_right {
                end = end.saturating_add(step).min(count);
            }
            step = step.saturating_mul(2);
        }
    }
}

/// What outlines one variable-width stroke.
#[derive(Clone)]
struct Ctx<'a> {
    half: f64,
    profile: &'a WidthProfile,
    clusters: StepClusters,
    profile_start: f64,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f64,
    tol: f64,
    trim: bool,
}

/// What becomes of a part of a side past the crossings of a tight turn ([`Side::finish`]).
#[derive(Clone, Copy, PartialEq)]
enum Past {
    /// It is too short to matter and stays in the side's outline, running backward.
    Stays,
    /// It becomes a contour of its own, painted with the rest of the stroke.
    Painted,
    /// It is left out: the side turns at the crossing and the part is not painted.
    LeftOut,
}

/// One side of a subpath's outline, in the direction of travel.
struct Side {
    /// The outline's points, each marked when it is sharp there.
    pts: Vec<(Point, bool)>,
    /// Each point of the path and where its outline points start in `pts`.
    starts: Vec<(Point, usize)>,
}

impl Side {
    fn new(n: usize) -> Self {
        Self { pts: Vec::with_capacity(n), starts: Vec::with_capacity(n) }
    }

    /// Starts the outline points of the path's next point `p`.
    fn start(&mut self, p: Point) {
        self.starts.push((p, self.pts.len()));
    }

    /// The side's outline points, with the area it covers running backward moved to contours of
    /// its own in `far`. `sign` is 1 for the left side and −1 for the right.
    ///
    /// Between two points of the path the side covers what lies between their two lines out to the
    /// outline. Where the path turns tighter than the stroke is wide those lines cross, and what
    /// lies past the crossing is wound against the rest of the stroke. The side then turns at the
    /// crossing, and the part past it becomes a contour wound like the rest. Its crossings move
    /// up to `tol` toward the path along their outline lines, overlapping within the side's painted
    /// area. `past(from, to, length)` says what becomes of a part: it gets the first and last points
    /// of the path the part lies between and how far its outline runs backward.
    fn finish(
        self,
        closed: bool,
        sign: f64,
        past: &mut dyn FnMut(usize, usize, f64) -> Past,
        tol: f64,
        far: &mut Vec<Vec<(Point, bool)>>,
    ) -> Vec<(Point, bool)> {
        let n = self.starts.len();
        let of = |i: usize| {
            let (p, from) = self.starts[i % n];
            let to = self.starts.get(i % n + 1).map_or(self.pts.len(), |s| s.1);
            (p, &self.pts[from..to])
        };
        let steps = if closed { n } else { n.saturating_sub(1) };
        let mut centers: Vec<Option<Point>> = (0..steps)
            .map(|i| {
                let ((p, a), (q, b)) = (of(i), of(i + 1));
                crossing(p, a.last()?.0, q, b.first()?.0)
            })
            .collect();
        if centers.iter().all(Option::is_none) {
            return self.pts;
        }
        // A part past the crossings runs on through the points with one outline point.
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for i in (0..steps).filter(|i| centers[*i].is_some()) {
            match runs.last_mut() {
                Some(r) if r.1 == i && of(i).1.len() == 1 => r.1 = i + 1,
                _ => runs.push((i, i + 1)),
            }
        }
        // The crossings a line through all of them needs.
        let mut kept = vec![false; steps];
        for (from, to) in runs {
            let mut rim = vec![of(from).1[of(from).1.len() - 1]];
            rim.extend((from + 1..=to).map(|i| of(i).1[0]));
            let past = past(from, to, rim.windows(2).map(|w| w[0].0.distance(w[1].0)).sum::<f64>());
            if past == Past::Stays {
                centers[from..to].fill(None);
                continue;
            }
            let line: Vec<Point> = centers[from..to].iter().flatten().copied().collect();
            kept[from..to].copy_from_slice(&corners_of(&line, tol / 2.0));
            if past == Past::LeftOut {
                continue;
            }
            if let [first, .., last] = rim.as_mut_slice() {
                (first.1, last.1) = (true, true);
            }
            rim.extend(line.into_iter().enumerate().rev().filter(|(i, _)| kept[from + i]).map(|(i, x)| {
                let toward = of(from + i).0 - x;
                let distance = toward.hypot();
                let inset = if distance > 0.0 { toward * (tol / distance).min(1.0) } else { Vec2::ZERO };
                (x + inset, true)
            }));
            if sign > 0.0 {
                rim.reverse();
            }
            far.push(rim);
        }
        let mut out = Vec::with_capacity(self.pts.len() + steps);
        for i in 0..n {
            let before = if i > 0 || closed { centers[(i + steps - 1) % steps] } else { None };
            let after = centers.get(i).copied().flatten();
            let pts = of(i).1;
            // Between two crossings the outline point lies past both.
            if !(before.is_some() && after.is_some() && pts.len() == 1) {
                let at = out.len();
                out.extend_from_slice(pts);
                if before.is_some() {
                    out[at].1 = true;
                }
                if after.is_some()
                    && let Some(last) = out.last_mut()
                {
                    last.1 = true;
                }
            }
            out.extend(after.filter(|_| kept[i]).map(|x| (x, true)));
        }
        out
    }
}

/// Where the line from `p` to `a` crosses the line from `q` to `b`.
fn crossing(p: Point, a: Point, q: Point, b: Point) -> Option<Point> {
    let (u, v, w) = (a - p, b - q, q - p);
    let den = u.cross(v);
    if den == 0.0 {
        return None;
    }
    let (s, t) = (w.cross(v) / den, w.cross(u) / den);
    ((0.0..1.0).contains(&s) && (0.0..1.0).contains(&t)).then(|| p + u * s)
}

/// Which of the widths at a point of the path [`Ctx::join`] draws a side at.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    /// The only one: the width does not step there.
    None,
    /// The one before a step, which the segment that ends there has.
    Before,
    /// The one after a step, which the segment that starts there has.
    After,
}

/// A vertex of a flattened subpath: where it is, the directions in and out, whether it is a corner
/// of the path (else a smooth point) and, at a corner, how long the segments either side are along
/// their inner sides.
struct Vertex {
    p: Point,
    a: Vec2,
    b: Vec2,
    /// The smooth tangent: the source curve's direction at this sample, or the average of its
    /// arriving and leaving directions at a smooth join. A smooth point offsets along this
    /// normal, not the chord bisector; otherwise the chord normal inside each flattened piece and
    /// the bisector at each flatten vertex alternate and the edge is scalloped.
    n: Vec2,
    la: f64,
    lb: f64,
    corner: bool,
}

impl<'a> Ctx<'a> {
    fn new(width: f64, profile: &'a WidthProfile, st: &StrokeLayer, tol: f64, trim: bool) -> Self {
        Self {
            half: width / 2.0,
            profile,
            clusters: profile.step_clusters(),
            profile_start: st.profile_start_norm(),
            cap: st.cap,
            join: st.join,
            miter_limit: st.miter_limit,
            tol: tol.max(1e-4),
            trim,
        }
    }

    /// Resolve tight turns even in coarse outlines, while honoring finer drawing tolerances.
    fn sample_tol(&self) -> f64 {
        if self.trim { self.tol.min(OUTLINE_TOL) } else { self.tol }
    }

    /// The points of one subpath, as closely as its stroke needs them ([`flatten`], [`refine`]).
    fn flatten(&self, segs: &[PathSeg], closed: bool) -> Flat {
        let tol = self.sample_tol();
        // No points means unit width; explicit zero factors still mean zero reach.
        let factor = if self.profile.points.is_empty() { 1.0 } else { self.profile.points.iter().flat_map(|p| [p.1, p.2]).fold(0.0, f64::max) };
        let reach = self.half * factor;
        let refine_turns = reach > 0.0 && reach.is_finite();
        let flat = flatten_with_turns(segs, closed, tol, self.trim && refine_turns);
        if refine_turns && flat.pts.len() > 1 { refine(flat, segs, reach, tol) } else { flat }
    }

    /// The lobes left out of the subpath of `segs` (covering `span` of the subpath it was cut
    /// from), or `None` when the outline is not trimmed or is sampled at [`OUTLINE_TOL`] anyway.
    fn decided<'s>(&self, segs: &'s [PathSeg], closed: bool, span: (f64, f64)) -> Option<Decided<'s>>
    where
        'a: 's,
    {
        self.decided_source(segs, closed, closed, span)
    }

    fn decided_source<'s>(&self, segs: &'s [PathSeg], closed: bool, closed_source: bool, span: (f64, f64)) -> Option<Decided<'s>>
    where
        'a: 's,
    {
        (self.trim && self.tol < OUTLINE_TOL).then(|| Decided::new(self.clone(), segs, (closed, closed_source), span))
    }

    fn bend(&self) -> f64 {
        // The flattened edge and its cubic fit are already within `tol`, so a width bend that
        // strays further would show as a dent or a bulge that the plain stroke does not have.
        self.sample_tol().max(1e-9) / self.half.max(1e-12)
    }

    /// Append the subpath's outline and report whether any inner lobes were left out or, without
    /// trimming, painted.
    fn subpath(&self, out: &mut BezPath, flat: &Flat, segs: &[PathSeg], closed_flags: (bool, bool), span: (f64, f64), lobes_by: Lobes) -> bool {
        let closed = closed_flags.0;
        let distances = chord_distances(&flat.pts, closed);
        let marks = profile_marks(self, &distances, flat.pts.len(), closed_flags, span);
        let samples = ProfileSamples::new(flat, closed, &marks, segs, 0.0, distances.last().copied().unwrap_or_default());
        self.outline_samples(out, flat, closed_flags, span, samples, lobes_by)
    }

    fn outline_samples(
        &self,
        out: &mut BezPath,
        flat: &Flat,
        (closed, closed_source): (bool, bool),
        span: (f64, f64),
        samples: ProfileSamples,
        mut lobes_by: Lobes,
    ) -> bool {
        let ProfileSamples { samples: (pts, corner, dirs), marks, distances, total } = samples;
        let start = if closed_source { self.profile_start } else { 0.0 };
        let n = pts.len();
        if n < 2 || total <= 1e-12 {
            return false;
        }
        let seg_count = if closed { n } else { n - 1 };
        let seg_dir: Vec<Vec2> = (0..seg_count)
            .map(|i| {
                let v = pts[(i + 1) % n] - pts[i];
                // Two points on one another ([`refine`]) have no chord.
                if v.hypot() > 1e-9 { unit(v) } else { dirs[i].1 }
            })
            .collect();
        // Left and right offsets just before and just after `d` along this piece (they differ
        // at a discontinuous point).
        let width_at = |idx: usize, d: f64| {
            let is_endpoint = !closed && (idx == 0 || idx + 1 == n);
            let t = span.0 + (span.1 - span.0) * d / total;
            let (at_seam, u) = if closed_source {
                let raw = t - start;
                let signed = raw - raw.round();
                let at_seam = (closed && start == 0.0 && idx == 0) || marks[idx].seam || (is_endpoint && signed.abs() <= 1e-12);
                let u = if at_seam {
                    0.0
                } else if signed < 0.0 {
                    (1.0 + signed).min(1.0 - 1e-12)
                } else {
                    signed.max(1e-12)
                };
                (at_seam, u)
            } else {
                (false, t.clamp(0.0, 1.0))
            };
            // A closed path joins its own start and end: a profile with different widths there
            // is a step, not a stretch across the seam. Non-coincident endpoints and shifted
            // seams stay strictly on their own side, while merged interior step marks carry `step_u`.
            let step_u = marks[idx].step_u.unwrap_or(u);
            let interior_step = !closed_source || (step_u > 1e-12 && step_u < 1.0 - 1e-12);
            let (b, a) = if at_seam {
                self.profile.seam_limits()
            } else if let Some(pair) = interior_step.then(|| self.clusters.at(step_u)).flatten() {
                pair
            } else {
                let v = self.profile.at(u);
                (v, v)
            };
            let side = |(l, r): (f64, f64)| (self.half * l.max(0.0), self.half * r.max(0.0));
            (side(b), side(a))
        };
        let (mut l, mut r) = (Side::new(n), Side::new(n));
        // A butt cap makes the side end at a corner, and so does a round cap where the side has no
        // width: it is a point there. Square caps and other round caps stay tangent to the side.
        let end_sharp = |w: f64| match self.cap {
            LineCap::Butt => true,
            LineCap::Round => w <= 0.0,
            LineCap::Square => false,
        };
        for (i, &p) in pts.iter().enumerate() {
            let ((wl_b, wr_b), (wl_a, wr_a)) = width_at(i, distances[i]);
            l.start(p);
            r.start(p);
            let (lpts, rpts) = (&mut l.pts, &mut r.pts);
            if !closed && (i == 0 || i == n - 1) {
                let nm = left(dirs[i].1);
                let (wl, wr) = if i == 0 { (wl_a, wr_a) } else { (wl_b, wr_b) };
                lpts.push((p + nm * wl, end_sharp(wl)));
                rpts.push((p - nm * wr, end_sharp(wr)));
                continue;
            }
            let ip = if i == 0 { seg_count - 1 } else { i - 1 };
            // A corner's join meets the sides of the curves that end there, which the flattened
            // pieces' own directions only come near.
            let (a, b) = if corner[i] { dirs[i] } else { (seg_dir[ip], seg_dir[i]) };
            // How long the piece from point `i` is on the inner side of its own turn.
            let room = |i: usize| {
                let (u, v) = (dirs[i].1, dirs[(i + 1) % n].0);
                pts[i].distance(pts[(i + 1) % n]) - wl_b.max(wl_a).max(wr_b).max(wr_a) * u.cross(v).atan2(u.dot(v)).abs()
            };
            let (la, lb) = if corner[i] { (room(ip), room(i)) } else { (0.0, 0.0) };
            let v = Vertex { p, a, b, n: dirs[i].1, la, lb, corner: corner[i] };
            // A step: the side goes straight out (or in) from the width before to the one after.
            // Both ends of that straight piece are corners: the run before it must not round
            // into the step.
            let (step_l, step_r) = (wl_a != wl_b, wr_a != wr_b);
            let before = |step: bool| if step { Step::Before } else { Step::None };
            self.join(lpts, &v, wl_b, 1.0, before(step_l));
            self.join(rpts, &v, wr_b, -1.0, before(step_r));
            if step_l {
                self.join(lpts, &v, wl_a, 1.0, Step::After);
            }
            if step_r {
                self.join(rpts, &v, wr_a, -1.0, Step::After);
            }
        }
        let mut far = Vec::new();
        let mut left_out = false;
        let pos = if matches!(lobes_by, Lobes::Cutoff) { Vec::new() } else { source_positions(flat, &pts, closed) };
        let at = |i: usize| pos.get(i).copied().unwrap_or_default();
        let record = matches!(lobes_by, Lobes::Record(_));
        // What becomes of the part of side `side` (0 left, 1 right) between points `from` and `to`
        // whose outline runs backward by `length`. One that trimming keeps is painted as it is
        // without trimming: running backward, it would leave a hole in the stroke.
        let mut past = |side: usize, from: usize, to: usize, length: f64| {
            let trimmed = match &mut lobes_by {
                Lobes::Cutoff => self.trim && length > OUTLINE_TOL,
                Lobes::Spans(decided) => decided.overlaps(side, at(from), at(to)),
                Lobes::Record(lobes) => {
                    lobes[side].push(Lobe { from: at(from), to: at(to), length });
                    return Past::Stays;
                }
            };
            if trimmed {
                left_out = true;
                Past::LeftOut
            } else if length > self.tol {
                Past::Painted
            } else {
                Past::Stays
            }
        };
        let lpts = l.finish(closed, 1.0, &mut |from, to, length| past(0, from, to, length), self.tol, &mut far);
        let rpts = r.finish(closed, -1.0, &mut |from, to, length| past(1, from, to, length), self.tol, &mut far);
        if record {
            return false;
        }
        // The parts past the crossings are the inner lobes of tight turns.
        let lobes = if self.trim { left_out } else { !far.is_empty() };
        for rim in far {
            polygon(out, rim.into_iter(), self.tol);
        }
        if closed {
            polygon(out, lpts.into_iter(), self.tol);
            polygon(out, rpts.into_iter().rev(), self.tol);
            return lobes;
        }
        let (t0, t1) = (dirs[0].1, dirs[n - 1].0);
        let ((wl0, wr0), (wl1, wr1)) = (width_at(0, distances[0]).1, width_at(n - 1, distances[n - 1]).0);
        let mut ring = lpts;
        // End cap: from the left side around the end to the right side.
        cap_points(&mut ring, pts[n - 1], left(t1), t1, wl1, wr1, self.cap, self.tol);
        ring.extend(rpts.into_iter().rev());
        // Start cap: from the right side around the start back to the left side.
        cap_points(&mut ring, pts[0], -left(t0), -t0, wr0, wl0, self.cap, self.tol);
        polygon(out, ring.into_iter(), self.tol);
        lobes
    }

    /// The offset points at `v` on one side (`side` 1: left, −1: right), `w` from the path. A
    /// smooth point follows the vertex normal, the offset of the curve itself; a corner takes the
    /// join on its outer side and the inner miter point (or a detour through the vertex when that
    /// would overshoot a segment, or where the width steps) on its inner side.
    ///
    /// Each point says whether the outline is sharp there: a path corner, a miter tip, a width
    /// step or a butt cap end. Only those break the smooth fitting; a rapid width change makes
    /// the offset turn sharply, but it is not a corner and must not be fitted as one.
    fn join(&self, pts: &mut Vec<(Point, bool)>, v: &Vertex, w: f64, side: f64, at_step: Step) {
        let step = at_step != Step::None;
        let (na, nb) = (left(v.a) * side, left(v.b) * side);
        let mid = na + nb;
        // Cosine of half the turn; the miter point is `w / c` out along `mid`.
        let c = mid.hypot() / 2.0;
        if w <= 0.0 {
            pts.push((v.p, true));
            return;
        }
        let miter = if c > 1e-9 { Some(v.p + mid * (w / (2.0 * c * c))) } else { None };
        // The offset of the smooth path itself is at `w` along the path normal. The polyline
        // miter (`w / c`) is the offset of the flattened segments, not of the curve: at a tight
        // curve it spiked every sample outward and left a scalloped edge. The source curve's
        // tangent is the smooth normal; a corner uses its two directions for the join.
        let smooth = v.p + left(v.n) * (w * side);
        if v.b.dot(na) <= 0.0 {
            // Outer side: the path turns away from it.
            if !v.corner {
                // A smooth point has no join: its offset is along the path normal.
                pts.push((smooth, step));
            } else {
                let excess = if c > 1e-9 { w * (1.0 / c - 1.0) } else { f64::INFINITY };
                match (self.join, miter) {
                    (join, Some(m)) if excess <= self.tol || (join == LineJoin::Miter && 1.0 / c <= self.miter_limit) => {
                        // The miter alone stands for the ends of both segments' own offsets, which
                        // lie in line with it, unless one is so short that its offset may turn
                        // back before it gets there. At a step only one of the two segments is
                        // `w` wide, and the side runs from the one miter straight to the other.
                        // The end of the other segment's offset at `w` lies off that line, and
                        // how long the pieces beside the corner are does not add it.
                        let short = w * (1.0 - c * c).sqrt() / c > v.la.min(v.lb);
                        if short && at_step != Step::After {
                            pts.push((v.p + na * w, true));
                        }
                        pts.push((m, true));
                        if short && at_step != Step::Before {
                            pts.push((v.p + nb * w, true));
                        }
                    }
                    (LineJoin::Miter | LineJoin::Bevel, _) => pts.extend([(v.p + na * w, true), (v.p + nb * w, true)]),
                    (LineJoin::Round, _) => self.arc(pts, v, na, nb, w, step),
                }
            }
        } else if c <= 1e-9 {
            // A reversal has no inner miter; go through the vertex. That is a notch in the
            // outline, so it stays sharp: fitting a curve through it would loop.
            pts.extend([(v.p + na * w, true), (v.p, true), (v.p + nb * w, true)]);
        } else if !v.corner {
            // A smooth point's inner offset follows its normal too. Where that runs backward,
            // `Side::finish` cuts it at the centers the path turns around.
            pts.push((smooth, step));
        } else if step {
            // Where the width steps, each segment keeps its own width up to the vertex, and the side
            // turns there. The two miter points lie apart, and whether the segments are long enough
            // for them depends on the tolerance.
            if at_step == Step::Before {
                pts.extend([(v.p + na * w, true), (v.p, true)]);
            } else {
                pts.push((v.p + nb * w, true));
            }
        } else if w * (1.0 - c * c).sqrt() * (1.0 / c).max(2.0 * c) <= v.la.min(v.lb) {
            // A corner's inner offset is its miter while each segment is long enough to cover what
            // that cuts off the other: the miter point and the end of the other's own offset.
            pts.push((miter.unwrap_or(v.p), true));
        } else {
            // The inner offset of a corner cuts through the vertex; keep that notch sharp.
            pts.extend([(v.p + na * w, true), (v.p, true), (v.p + nb * w, true)]);
        }
    }

    /// A round join from `na` to `nb` (unit normals) at radius `w` around `v`; a full reversal
    /// rounds through the direction of travel. `sharp` marks a step at the join's ends.
    fn arc(&self, pts: &mut Vec<(Point, bool)>, v: &Vertex, na: Vec2, nb: Vec2, w: f64, sharp: bool) {
        let phi =
            if (na + nb).hypot() < 1e-9 { if Vec2::new(-na.y, na.x).dot(v.a) > 0.0 { PI } else { -PI } } else { na.cross(nb).atan2(na.dot(nb)) };
        let step = 2.0 * (1.0 - (self.tol / w).min(1.0)).acos();
        let steps = ((phi.abs() / step.max(1e-3)).ceil() as usize).clamp(1, 256);
        for k in 0..=steps {
            let (s, c) = (phi * k as f64 / steps as f64).sin_cos();
            pts.push((v.p + Vec2::new(na.x * c - na.y * s, na.x * s + na.y * c) * w, sharp));
        }
    }
}

/// Cap points between `c + u·r0` and `c − u·r1`, bulging towards `v`.
#[allow(clippy::too_many_arguments)]
fn cap_points(ring: &mut Vec<(Point, bool)>, c: Point, u: Vec2, v: Vec2, r0: f64, r1: f64, cap: LineCap, tol: f64) {
    match cap {
        LineCap::Butt => {}
        LineCap::Square => {
            let h = (r0 + r1) / 2.0;
            ring.push((c + u * r0 + v * h, true));
            ring.push((c - u * r1 + v * h, true));
        }
        LineCap::Round => {
            // Enough steps that the cap's facets stay within `tol`, as a round join does.
            let r = r0.max(r1).max(1e-9);
            let step = 2.0 * (1.0 - (tol / r).min(1.0)).acos();
            let steps = ((PI / step.max(1e-6)).ceil() as usize).clamp(8, 256);
            for k in 1..steps {
                let a = PI * k as f64 / steps as f64;
                ring.push((c + round_cap_offset(u, v, r0, r1, a), false));
            }
        }
    }
}

/// The outline of the cap that a stroke of varying width has at the open end `at` of its path, which
/// leaves the path along the unit vector `out`. The stroke is `first` wide on the left of `out` and
/// `last` on its right. The curve of a round cap is fitted through its points as in the stroke's
/// outline. `None` for a butt cap and where the stroke has no width.
pub(crate) fn end_cap(at: Point, out: Vec2, (first, last): (f64, f64), cap: LineCap) -> Option<BezPath> {
    let across = first + last;
    if cap == LineCap::Butt || !across.is_finite() || across <= 0.0 {
        return None;
    }
    let side = left(out);
    let mut ring = vec![(at + side * first, true)];
    cap_points(&mut ring, at, side, out, first, last, cap, OUTLINE_TOL);
    ring.push((at - side * last, true));
    let mut outline = BezPath::new();
    polygon(&mut outline, ring.into_iter(), OUTLINE_TOL);
    Some(outline)
}

fn round_cap_offset(side: Vec2, outward: Vec2, first: f64, last: f64, angle: f64) -> Vec2 {
    let radius = first + (last - first) * (angle / PI);
    let (sin, cos) = angle.sin_cos();
    (side * cos + outward * sin) * radius
}

/// Offset of the round cap point farthest along a direction. The unit cap frame starts
/// at `side * first`, extends along `outward`, and ends at `-side * last`.
pub fn round_cap_support(side: Vec2, outward: Vec2, first: f64, last: f64, direction: Vec2) -> Vec2 {
    let across = direction.dot(side);
    let forward = direction.dot(outward);
    if first == last {
        let offset = side * across + outward * forward.max(0.0);
        let length = offset.hypot();
        return if length > 0.0 { offset / length * first } else { Vec2::ZERO };
    }
    let peak = forward.atan2(across);
    let peak = if peak < -PI / 2.0 { peak + 2.0 * PI } else { peak };
    // On the positive projection interval the cosine and the nonnegative linear radius
    // are both log-concave, so their product has a single maximum.
    let mut low = (peak - PI / 2.0).max(0.0);
    let mut high = (peak + PI / 2.0).min(PI);
    let slope = (last - first) / PI;
    for _ in 0..48 {
        let angle = low.midpoint(high);
        let (sin, cos) = angle.sin_cos();
        let derivative = slope * (across * cos + forward * sin) + (first + slope * angle) * (forward * cos - across * sin);
        if derivative > 0.0 {
            low = angle;
        } else {
            high = angle;
        }
    }
    [side * first, -side * last, round_cap_offset(side, outward, first, last, low.midpoint(high))]
        .into_iter()
        .max_by(|a, b| a.dot(direction).total_cmp(&b.dot(direction)))
        .unwrap_or_default()
}

/// Append `pts` as a closed contour (a width outline's ring or loop), through a smooth run's
/// points as cubic curves. Sampled as line segments, a curved, wide stroke shows the facets of
/// its offset whenever it is magnified; the cubics keep it smooth. A run whose points are
/// collinear stays a line, and the points marked sharp — caps, miter joins, width steps and path
/// corners — stay sharp. A rapid width change turns the offset sharply without being a corner:
/// marking corners here rather than measuring turns keeps that turn smooth.
fn polygon(out: &mut BezPath, pts: impl Iterator<Item = (Point, bool)>, tol: f64) {
    let mut ring: Vec<(Point, bool)> = Vec::new();
    for (p, sharp) in pts {
        if !p.x.is_finite() || !p.y.is_finite() {
            return;
        }
        if let Some(last) = ring.last_mut()
            && last.0.distance(p) <= 1e-9
        {
            last.1 |= sharp;
            continue;
        }
        ring.push((p, sharp));
    }
    if ring.len() > 1
        && ring[0].0.distance(ring[ring.len() - 1].0) <= 1e-9
        && let Some(last) = ring.pop()
    {
        ring[0].1 |= last.1;
    }
    let n = ring.len();
    if n == 0 {
        return;
    }
    if n < 3 {
        out.move_to(ring[0].0);
        if n == 2 {
            out.line_to(ring[1].0);
        }
        out.close_path();
        return;
    }
    // Start at a sharp point when there is one, so no run has to wrap: `smooth_run` starts from
    // whichever point is current, and starting anywhere else would bridge over the skipped arc.
    match ring.iter().position(|&(_, sharp)| sharp) {
        None => {
            // A smooth closed loop: fit across the seam, so it doesn't start with a kink.
            let pts: Vec<Point> = ring.iter().map(|&(p, _)| p).collect();
            out.move_to(pts[0]);
            smooth_run(out, &pts, true, tol);
        }
        Some(first) => {
            out.move_to(ring[first].0);
            // From each sharp point to the next; the sharp points themselves stay sharp.
            let mut i = first;
            loop {
                let mut j = (i + 1) % n;
                while !ring[j].1 {
                    j = (j + 1) % n;
                }
                // A contour with a single sharp point comes back to it: the run is the whole
                // loop, fitted non-cyclically so that point stays sharp.
                let steps = if j == i { n } else { (j + n - i) % n };
                if steps == 1 {
                    out.line_to(ring[j].0);
                } else {
                    let run: Vec<Point> = (0..=steps).map(|k| ring[(i + k) % n].0).collect();
                    smooth_run(out, &run, false, tol);
                }
                if j == first {
                    break;
                }
                i = j;
            }
        }
    }
    out.close_path();
}

/// The derivative of the run at each point, in points per point of chord length. Each coordinate
/// is a shape-preserving cubic Hermite (Fritsch–Carlson): between two points it stays within their
/// coordinate range, so a cubic through a fast width pinch cannot bulge past the pinch and cross
/// the other side, and it has a flat slope at a local extremum. A Catmull–Rom tangent (the secant
/// across the neighbours) does neither: it overshoots a V and, with the uneven sample spacing of a
/// flattened path, leaves a scalloped edge.
fn tangents(run: &[Point], cyclic: bool) -> Vec<Vec2> {
    let n = run.len();
    let segs = if cyclic { n } else { n.saturating_sub(1) };
    let mut h = vec![0.0; segs];
    for (i, hi) in h.iter_mut().enumerate() {
        *hi = run[i].distance(run[(i + 1) % n]);
    }
    let slope = |d0: f64, d1: f64, h0: f64, h1: f64| {
        if d0 * d1 <= 0.0 {
            return 0.0;
        }
        let (w0, w1) = (2.0 * h1 + h0, h1 + 2.0 * h0);
        let m = (w0 + w1) / (w0 / d0 + w1 / d1);
        if m.is_finite() { m } else { 0.0 }
    };
    // The one-sided slope of a run's end uses its two end secants, instead of only the last one.
    // A coarse sample then still leaves the end of a profile curve with the right slope.
    let end_slope = |d0: f64, d1: f64, h0: f64, h1: f64| {
        if d0 * d1 <= 0.0 || h0 + h1 <= 1e-12 {
            return 0.0;
        }
        let m = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        if m.is_finite() && m * d0 > 0.0 {
            let cap = 3.0 * d0.abs();
            m.clamp(-cap, cap)
        } else {
            0.0
        }
    };
    let delta = |i: usize| -> Vec2 {
        let hi = h[i % segs];
        if hi > 1e-12 { (run[(i + 1) % n] - run[i % n]) / hi } else { Vec2::ZERO }
    };
    let mut out = vec![Vec2::ZERO; n];
    for (i, m) in out.iter_mut().enumerate() {
        let (d0, d1) = (delta((i + n - 1) % n), delta(i % segs));
        let (h0, h1) = (h[(i + n - 1) % segs], h[i % segs]);
        if h0 <= 1e-12 || h1 <= 1e-12 {
            *m = if h1 > 1e-12 { d1 } else { d0 };
        } else if cyclic || (i > 0 && i + 1 < n) {
            *m = Vec2::new(slope(d0.x, d1.x, h0, h1), slope(d0.y, d1.y, h0, h1));
        } else if i == 0 {
            *m = if n >= 3 {
                let (a, b) = (delta(0), delta(1));
                Vec2::new(end_slope(a.x, b.x, h[0], h[1]), end_slope(a.y, b.y, h[0], h[1]))
            } else {
                d1
            };
        } else {
            *m = if n >= 3 {
                let (a, b) = (delta(n - 2), delta(n - 3));
                Vec2::new(end_slope(a.x, b.x, h[n - 2], h[n - 3]), end_slope(a.y, b.y, h[n - 2], h[n - 3]))
            } else {
                d0
            };
        }
        // A shape-preserving slope is flat in a coordinate at that coordinate's local extremum.
        // Where both are extrema at one sample (a loop or a pinch in the sampled edge) the flat
        // tangent would make a line and a kink; the secant across the sample keeps the curve C1
        // there, and the extremum itself is what trims the loop later.
        if m.hypot() <= 1e-12 {
            let prev = if cyclic || i > 0 { run[(i + n - 1) % n] } else { run[i] };
            let next = if cyclic || i + 1 < n { run[(i + 1) % n] } else { run[i] };
            let sec = next - prev;
            if sec.hypot() > 1e-12 {
                *m = sec.normalize();
            }
        }
    }
    out
}

/// Append a run of points as a fitted chain of cubics (or one line when they are collinear).
///
/// A cubic through every flattened point, as this used to emit, keeps the outline smooth but puts
/// three coordinates per point into the file; a small, thin stroke then exports several times the
/// path data of the same stroke without a profile. Fit a chain within the outline tolerance
/// instead: the result is still G1 continuous and stays within `tol` of the sampled edge, but a
/// smooth side is a few cubics rather than one per flatten step. Profile bends that need finer
/// detail produce more cubics; straight runs stay lines.
fn smooth_run(out: &mut BezPath, run: &[Point], cyclic: bool, tol: f64) {
    let n = run.len();
    if n < 2 {
        return;
    }
    if !cyclic && is_straight(run, tol) {
        out.line_to(run[n - 1]);
        return;
    }
    let tans = tangents(run, cyclic);
    let tol = tol.max(1e-6);
    // A short run is one or two profile features, not flattened path detail. Fitting it loosely
    // enough to save path data can let a handle cross the narrow side of a V; keep the
    // shape-preserving per-point cubics there.
    let segs = if cyclic { n } else { n - 1 };
    if n <= 3 {
        for i in 0..segs {
            let j = (i + 1) % n;
            let h = run[i].distance(run[j]);
            let (m0, m1) = (tans[i] * (h / 3.0), tans[j] * (h / 3.0));
            if m0.hypot() <= 1e-12 || m1.hypot() <= 1e-12 {
                out.line_to(run[j]);
                continue;
            }
            for c in keep_near(vec![CubicBez::new(run[i], run[i] + m0, run[j] - m1, run[j])], &[run[i], run[j]], tol) {
                out.curve_to(c.p1, c.p2, c.p3);
            }
        }
        return;
    }
    let unit_or = |v: Vec2, fallback: Vec2| {
        let len = v.hypot();
        if len > 1e-12 {
            v / len
        } else {
            let len = fallback.hypot();
            if len > 1e-12 { fallback / len } else { Vec2::new(1.0, 0.0) }
        }
    };
    let t0 = unit_or(tans[0], run[1] - run[0]);
    let (pts, t0, t1) = if cyclic {
        // Fit the seam too: the fit starts and arrives with the same tangent, so closing the
        // contour adds no kink.
        let mut pts = Vec::with_capacity(n + 1);
        pts.extend_from_slice(run);
        pts.push(run[0]);
        (pts, t0, t0)
    } else {
        (run.to_vec(), t0, unit_or(tans[n - 1], run[n - 1] - run[n - 2]))
    };
    // Fit to the flattening tolerance: the samples lie on the outline's own curve, so the fit
    // follows that curve between them rather than the chords through them, and the outline is as
    // close to the ideal offset as a plain stroke's flattened edge is. A tighter fit added many
    // cubics along a strong width wave without a visible gain.
    let cubics = keep_near(fit_cubics_through(&pts, t0, t1, tol), &pts, tol);
    if cubics.is_empty() {
        out.line_to(run[n - 1]);
        return;
    }
    for c in cubics {
        out.curve_to(c.p1, c.p2, c.p3);
    }
}

/// `cubics`, fitted one after another through `pts`, with those that swing out between the points
/// fitted again within `tol` of the lines between them. The first fit is measured at the points
/// alone, and where a straight side, with few points, meets the dense points of a round cap or join,
/// a curve can go far from the side between them.
fn keep_near(cubics: Vec<CubicBez>, pts: &[Point], tol: f64) -> Vec<CubicBez> {
    let mut out = Vec::with_capacity(cubics.len());
    let mut start = 0;
    for c in &cubics {
        let Some(end) = (start + 1..pts.len()).find(|&i| pts[i] == c.p3) else { return cubics };
        if swings_out(c, pts, start..end, tol) {
            let (t0, t1) = (unit(c.p1 - c.p0), unit(c.p3 - c.p2));
            out.extend(fit_cubics(&pts[start..=end], t0, t1, tol));
        } else {
            out.push(*c);
        }
        start = end;
    }
    out
}

/// Whether `c`, fitted through the points at both ends of the lines `lines` of `pts`, leaves those lines
/// by more than the outline does. The outline is within a few `tol` of them, by the flattening and by
/// the profile's samples ([`profile_marks`]). It is farther where the number of samples has reached its
/// limit, as on a stroke magnified a lot: about as far as an arc that turns as the lines do.
fn swings_out(c: &CubicBez, pts: &[Point], lines: Range<usize>, tol: f64) -> bool {
    const SAMPLES: usize = 16;
    let line = |i: usize| pts[i + 1] - pts[i];
    let reach = |i: usize| {
        if i == 0 || i + 2 >= pts.len() {
            return 4.0 * tol;
        }
        let (before, along, after) = (line(i - 1), line(i), line(i + 1));
        // An arc has points evenly along it, unlike a straight side beside a cap.
        let even = before.hypot().min(after.hypot()) * 4.0 >= along.hypot();
        let turn = |a: Vec2, b: Vec2| a.cross(b).atan2(a.dot(b)).abs();
        // An arc that turns by `t` along a chord is an eighth of `t` times the chord from it.
        let arc = if even { along.hypot() * turn(before, along).min(turn(along, after)) / 4.0 } else { 0.0 };
        arc.max(4.0 * tol)
    };
    // The samples go along the lines, so the line a sample is near is at or soon after the last one.
    let mut at = lines.start;
    (1..SAMPLES).map(|k| c.eval(k as f64 / SAMPLES as f64)).any(|p| {
        let near = |i: &usize| Line::new(pts[*i], pts[*i + 1]).nearest(p, 1e-9).distance_sq <= reach(*i).powi(2);
        let found = (at..lines.end).chain(lines.start..at).find(near);
        at = found.unwrap_or(at);
        found.is_none()
    })
}

/// Are the run's points within the flattening tolerance of its chord?
fn is_straight(run: &[Point], tol: f64) -> bool {
    let (a, b) = (run[0], run[run.len() - 1]);
    let d = b - a;
    let l = d.hypot();
    if l <= 1e-12 {
        return false;
    }
    run.iter().all(|p| (d.cross(*p - a) / l).abs() <= tol.max(1e-6) * 0.25)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    use crate::stroke_geometry::width_outline;

    fn line() -> BezPath {
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        b.line_to((100.0, 0.0));
        b
    }

    fn area(b: &BezPath) -> f64 {
        b.area().abs()
    }

    fn capped(cap: LineCap) -> StrokeLayer {
        let mut st = StrokeLayer::new(vectorcraft_color::Paint::None, 10.0);
        st.cap = cap;
        st
    }

    #[test]
    fn profile_lobe_detection_uses_the_same_cutoff_at_each_scale() {
        let arc = BezPath::from_svg("M.1 0 C.1 .05523 .05523 .1 0 .1 C-.05523 .1 -.1 .05523 -.1 0 C-.1 -.05523 -.05523 -.1 0 -.1").unwrap();
        let st = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 0.3);
        let profile = WidthProfile::default();
        for (path, width, expected) in [(&arc, 0.3, true), (&arc, 0.1, false), (&BezPath::new(), 0.3, false)] {
            for tol in [0.001, OUTLINE_TOL, 1.0] {
                let (_, lobes) = super::width_outline(path, width, &profile, &st, tol, true);
                assert_eq!(lobes, expected, "width {width}, tolerance {tol}");
            }
        }
    }

    #[test]
    fn trimming_preserves_a_small_loop_with_a_wide_profile() {
        let path = BezPath::from_svg("M0 0 C.002 0 0 .002 0 0").unwrap();
        let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.25, 1.25)] };
        let st = capped(LineCap::Butt);
        let segs = segments(path.elements());
        assert_eq!(flatten(&segs, false, OUTLINE_TOL).pts.len(), 1);
        assert!(flatten(&segs, false, 0.0001).pts.len() > 1);

        for tol in [0.0001, 0.001, OUTLINE_TOL, 1.0] {
            let (outline, trimmed) = super::width_outline(&path, 0.2, &profile, &st, tol, true);
            assert!(trimmed && !outline.elements().is_empty(), "tolerance {tol}");
        }
    }

    #[test]
    fn profile_lobes_are_decided_alike_at_fine_tolerances() {
        // Half circles of growing radius at widths around it: tight turns whose lobes are just
        // above or below the cutoff.
        let st = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 0.3);
        let profiles = [WidthProfile::default(), WidthProfile { points: vec![(0.0, 0.2, 0.2), (0.5, 1.0, 1.0), (1.0, 0.2, 0.2)] }];
        let mut differ = Vec::new();
        let mut found = [0, 0];
        for (i, profile) in profiles.iter().enumerate() {
            for k in 0..200 {
                let r = 0.02 + 0.002 * f64::from(k);
                let c = r * 0.5523;
                // Every other path leads in with shallow curves, whose flattened length differs
                // at each tolerance.
                let lead = if k % 2 == 0 {
                    format!("M{r} 0")
                } else {
                    let x = |j: i32| r - 160.0 + f64::from(j);
                    let waves: String = (0..40).map(|j| format!(" C{} -1 {} -1 {} 0", x(4 * j + 1), x(4 * j + 3), x(4 * j + 4))).collect();
                    format!("M{} 0{waves}", x(0))
                };
                let path = BezPath::from_svg(&format!("{lead} C{r} {c} {c} {r} 0 {r} C-{c} {r} -{r} {c} -{r} 0")).unwrap();
                for width in [0.05, 0.1, 0.2, 0.3, 0.5] {
                    let lobes = |tol: f64| super::width_outline(&path, width, profile, &st, tol, true).1;
                    let expected = lobes(OUTLINE_TOL);
                    found[usize::from(expected)] += 1;
                    for tol in [0.0001, 0.0005, 0.001, 0.003, 0.1, 1.0] {
                        if lobes(tol) != expected {
                            differ.push(format!("profile {i}, radius {r:.3}, width {width}, tolerance {tol}"));
                        }
                    }
                }
            }
        }
        assert!(found[0] > 0 && found[1] > 0, "{found:?}");
        assert!(differ.is_empty(), "{} differ: {:?}", differ.len(), &differ[..differ.len().min(10)]);
    }

    #[test]
    fn cropped_lobe_decisions_include_crossings_outside_the_visible_run() {
        let path = BezPath::from_svg(
            "M0.1 0 C0.1 0.05523 0.05523 0.1 0 0.1 C-0.05523 0.1 -0.1 0.05523 -0.1 0 L20.1 0 \
             C20.1 0.05523 20.05523 0.1 20 0.1 C19.94477 0.1 19.9 0.05523 19.9 0",
        )
        .unwrap();
        let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.45, 0.5, 0.9), (1.0, 1.0, 1.0)] };
        let st = capped(LineCap::Butt);
        let ctx = Ctx::new(0.6, &profile, &st, 0.0001, true);
        let segs = segments(path.elements());
        let span = (0.0, 1.0);
        let visible = (0.25, 0.35);
        let full = ctx.decided(&segs, false, span).unwrap();
        let expected = (*full.spans()).clone().map(|mut side| {
            side.retain(|&(from, to)| from < visible.1 && to > visible.0);
            side
        });
        assert!(expected.iter().flatten().any(|&(from, to)| from < visible.0 && to > visible.1));
        assert!(full.spans().iter().flatten().any(|&(from, _)| from >= 3.0));

        let coarse = OnceCell::new();
        let mut cropped = ctx.decided(&segs, false, span).unwrap();
        cropped.near = Some((&coarse, visible));
        assert_eq!(cropped.spans(), &expected);
    }

    #[test]
    fn cropped_outline_trims_a_short_piece_of_a_long_lobe_at_each_tolerance() {
        let arc = BezPath::from_svg("M.1 0 C.1 .05523 .05523 .1 0 .1 C-.05523 .1 -.1 .05523 -.1 0 C-.1 -.05523 -.05523 -.1 0 -.1").unwrap();
        let profile = WidthProfile::default();
        let st = capped(LineCap::Butt);
        let width = 0.22;
        let near = Rect::new(0.08, 0.0, 0.11, 0.02);
        let lobe = Point::new(-0.005, -0.0005);
        assert!(super::width_outline(&arc, width, &profile, &st, OUTLINE_TOL, true).1);

        for tol in [0.0001, OUTLINE_TOL, 1.0] {
            let untrimmed = width_outline_near(&arc, width, &profile, &st, tol, near, false).unwrap();
            let trimmed = width_outline_near(&arc, width, &profile, &st, tol, near, true).unwrap();
            assert_ne!(untrimmed.winding(lobe), 0, "tolerance {tol}");
            assert_eq!(trimmed.winding(lobe), 0, "tolerance {tol}");
            assert_ne!(trimmed.winding(Point::new(0.12, 0.012)), 0, "tolerance {tol}");
        }
    }

    /// Curves along three quarters of a circle of radius `r` around the origin, from the point right
    /// of it through those below and left of it to the one above.
    fn three_quarter_arc(r: f64) -> BezPath {
        let c = 0.5523 * r;
        BezPath::from_svg(&format!("M{r} 0 C{r} {c} {c} {r} 0 {r} C-{c} {r} -{r} {c} -{r} 0 C-{r} -{c} -{c} -{r} 0 -{r}")).unwrap()
    }

    /// The inner side of these strokes runs backward by at most 0.0083, which is too short to trim.
    /// Outlined finely, the lobe is painted as it is with trimming off.
    #[test]
    fn a_lobe_too_short_to_trim_is_painted_at_a_fine_tolerance() {
        let arc = three_quarter_arc(0.002);
        let st = capped(LineCap::Butt);
        let uniform = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let taper = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.9, 0.9)] };
        for profile in [&uniform, &taper] {
            // The lobe is on the right side of one path and the left side of the other.
            for path in [&arc, &arc.reverse_subpaths()] {
                let (swept, found) = super::width_outline(path, 0.0075, profile, &st, 0.0001, false);
                let (trimmed, left_out) = super::width_outline(path, 0.0075, profile, &st, 0.0001, true);
                assert!(found && !left_out, "the stroke has a lobe, which stays");
                assert_eq!(trimmed, swept);
                // Between the center and the arc, where the lobe lies over the rest of the stroke.
                for p in [Point::new(0.0007, 0.0007), Point::new(-0.0007, -0.0007)] {
                    assert_ne!(trimmed.winding(p), 0, "{p:?} is painted");
                }
            }
        }
    }

    #[test]
    fn a_cropped_lobe_too_short_to_trim_is_painted_at_a_fine_tolerance() {
        let mut path = three_quarter_arc(0.002);
        path.line_to((1.0, -0.002));
        path.line_to((2.0, -0.002));
        let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let st = capped(LineCap::Butt);
        let near = Rect::new(-0.01, -0.01, 0.01, 0.01);
        let outline = |trim: bool| width_outline_near(&path, 0.0075, &profile, &st, 0.0001, near, trim).unwrap();
        let trimmed = outline(true);
        assert_eq!(trimmed, outline(false));
        assert_ne!(trimmed.winding(Point::new(-0.0007, -0.0007)), 0);
    }

    /// Around arcs of radius 0.006 and 0.0185, the inner side of a stroke 0.04 wide runs backward
    /// by 0.066 and 0.007. Trimming leaves out only the first lobe.
    #[test]
    fn trimming_one_lobe_of_a_subpath_keeps_a_shorter_one() {
        let (tight, wide) = (0.006, 0.0185);
        let mut path = three_quarter_arc(tight);
        // On to the top of the second circle, and around it from there.
        path.line_to((0.2, -tight));
        let turn = kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2);
        path.extend((kurbo::Affine::translate((0.2, wide - tight)) * turn * three_quarter_arc(wide)).iter().skip(1));
        let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let st = capped(LineCap::Butt);
        let contours = |trim: bool| {
            let (outline, lobes) = super::width_outline(&path, 0.04, &profile, &st, 0.0001, trim);
            assert!(lobes);
            subpaths(&outline).into_iter().map(|(r, _)| outline.elements()[r].to_vec()).collect::<Vec<_>>()
        };
        let (swept, trimmed) = (contours(false), contours(true));
        assert_eq!((swept.len(), trimmed.len()), (3, 2), "the outline and its lobes");
        assert_eq!(trimmed[0], swept[1], "the lobe of the wide arc stays");
    }

    #[test]
    fn decided_lobes_match_only_overlapping_parts_of_their_own_side() {
        let profile = WidthProfile::default();
        let st = StrokeLayer::new(vectorcraft_color::Paint::None, 1.0);
        let ctx = Ctx::new(1.0, &profile, &st, 0.001, true);
        let Some(decided) = ctx.decided(&[], false, (0.0, 1.0)) else { panic!("a fine trimmed outline decides at the cutoff") };
        assert!(decided.spans.set([vec![(0.1, 0.2), (0.5, 0.6)], vec![]]).is_ok());
        assert!(decided.overlaps(0, 0.15, 0.3) && decided.overlaps(0, 0.55, 0.58) && decided.overlaps(0, 0.0, 1.0));
        // A part that only touches a span, lies between spans or is on the other side.
        assert!(!decided.overlaps(0, 0.2, 0.3) && !decided.overlaps(0, 0.0, 0.1) && !decided.overlaps(0, 0.3, 0.4));
        assert!(!decided.overlaps(1, 0.15, 0.3));
        assert!(Ctx::new(1.0, &profile, &st, OUTLINE_TOL, true).decided(&[], false, (0.0, 1.0)).is_none());
        assert!(Ctx::new(1.0, &profile, &st, 0.001, false).decided(&[], false, (0.0, 1.0)).is_none());
    }

    #[test]
    fn trimming_preserves_fine_profile_sampling_on_shallow_curves() {
        let curve = BezPath::from_svg("M0 0 Q50 .008 100 0").unwrap();
        let st = capped(LineCap::Butt);
        let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let fine = 0.0001;
        let (untrimmed, _) = super::width_outline(&curve, 0.02, &profile, &st, fine, false);
        let (trimmed, lobes) = super::width_outline(&curve, 0.02, &profile, &st, fine, true);
        let (coarse, _) = super::width_outline(&curve, 0.02, &profile, &st, OUTLINE_TOL, true);
        assert!(!lobes);
        assert!(untrimmed.bounding_box().y1 - coarse.bounding_box().y1 > 10.0 * fine);
        assert!((trimmed.bounding_box().y1 - untrimmed.bounding_box().y1).abs() <= fine);
    }

    #[test]
    fn empty_profile_refines_like_unit_profile() {
        // The centerline is shallow, but its wide offsets need finer samples.
        let mut curve = BezPath::new();
        curve.move_to((0.0, 0.0));
        curve.curve_to((0.0, 0.04), (100.0, 0.04), (100.0, 0.0));
        let empty = WidthProfile { points: vec![] };
        let unit = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let st = capped(LineCap::Butt);
        let expected = width_outline(&curve, 2000.0, &unit, &st, 0.05);
        assert!(!expected.elements().is_empty());
        assert_eq!(width_outline(&curve, 2000.0, &empty, &st, 0.05), expected);
    }

    #[test]
    fn zero_profile_does_not_refine_and_empty_paths_stay_empty() {
        let mut curve = BezPath::new();
        curve.move_to((0.0, 0.0));
        curve.curve_to((0.0, 0.04), (100.0, 0.04), (100.0, 0.0));
        let zero = WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        let st = capped(LineCap::Butt);
        let segs = segments(curve.elements());
        let ctx = Ctx::new(2000.0, &zero, &st, 0.05, false);
        assert_eq!(ctx.flatten(&segs, false).pts, flatten(&segs, false, 0.05).pts);
        let empty = WidthProfile { points: vec![] };
        assert!(width_outline(&BezPath::new(), 2000.0, &empty, &st, 0.05).elements().is_empty());
        for width in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            assert_eq!(Ctx::new(width, &empty, &st, 0.05, false).flatten(&segs, false).pts, flatten(&segs, false, 0.05).pts);
        }
    }

    #[test]
    fn uniform_profile_matches_a_plain_stroke() {
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        assert!((area(&width_outline(&line(), 10.0, &p, &capped(LineCap::Butt), 0.01)) - 1000.0).abs() < 1e-6);
        let round = area(&width_outline(&line(), 10.0, &p, &capped(LineCap::Round), 0.01));
        let want = 1000.0 + std::f64::consts::PI * 25.0;
        assert!((round - want).abs() / want < 0.01, "{round} vs {want}");
        assert!((area(&width_outline(&line(), 10.0, &p, &capped(LineCap::Square), 0.01)) - 1100.0).abs() < 1e-6);
    }

    /// How far `outline` gets from `path`.
    fn reach(outline: &BezPath, path: &BezPath) -> f64 {
        let near = |p: Point| path.segments().map(|s| s.nearest(p, 1e-9).distance_sq).fold(f64::MAX, f64::min).sqrt();
        assert!(outline.segments().count() > 2, "{outline:?}");
        outline.segments().flat_map(|s| (0..=20).map(move |k| s.eval(f64::from(k) / 20.0))).map(near).fold(0.0, f64::max)
    }

    #[test]
    fn a_round_cap_on_a_tapered_end_adds_no_more_than_the_width_there() {
        for id in ["taperEnd", "taperStart", "lens", "teardrop"] {
            let points = WidthProfile::preset(id).unwrap().points;
            for width in [0.5, 1.0, 10.0] {
                let p = WidthProfile { points: points.clone() };
                let outline = |cap| width_outline(&line(), width, &p, &capped(cap), 0.01);
                let (butt, round) = (outline(LineCap::Butt), outline(LineCap::Round));
                assert!(reach(&round, &line()) <= width / 2.0 + 0.05, "{id} {width}: {}", reach(&round, &line()));
                // Only the end with a width gets a half circle. Each side can be a few tolerances off.
                let half_circles = if id.starts_with("taper") { PI * width * width / 8.0 } else { 0.0 };
                assert!((area(&round) - area(&butt) - half_circles).abs() < 4.0, "{id} {width}: {} {}", area(&round), area(&butt));
            }
        }
        // Narrow at the end, but not a point.
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.02, 0.02)] };
        let round = width_outline(&line(), 1.0, &p, &capped(LineCap::Round), 0.01);
        assert!(reach(&round, &line()) <= 0.55, "{}", reach(&round, &line()));
    }

    /// A two-point profile is a straight taper, whichever cap the side starts at and whatever is at its
    /// other end: a point, or a corner.
    #[test]
    fn a_tapered_side_is_straight_with_every_cap() {
        let bent = BezPath::from_svg("M0 0L100 0L100 100").unwrap();
        for (path, length) in [(line(), 100.0), (bent, 200.0)] {
            for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
                let st = StrokeLayer { join: LineJoin::Round, ..capped(cap) };
                let outline = width_outline(&path, 14.0, &WidthProfile::taper_end(), &st, 0.01);
                for x in [10.0, 30.0, 50.0, 70.0, 85.0] {
                    let half = 7.0 * (1.0 - x / length);
                    for side in [-1.0, 1.0] {
                        // The inner side of a corner ends at its miter point, a little off the taper.
                        let painted = |away: f64| outline.winding(Point::new(x, side * (half + away))) != 0;
                        assert!(painted(-0.2) && !painted(0.2), "{length} {cap:?} at {x}, side {side}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_round_join_on_a_tapered_stroke_does_not_swell() {
        let path = BezPath::from_svg("M20 30L50 80L80 30").unwrap();
        for id in ["taperEnd", "lens", "wave"] {
            let p = WidthProfile { points: WidthProfile::preset(id).unwrap().points };
            for cap in [LineCap::Butt, LineCap::Round] {
                let st = StrokeLayer { join: LineJoin::Round, ..capped(cap) };
                let reach = reach(&width_outline(&path, 1.0, &p, &st, 0.01), &path);
                assert!(reach <= 0.55, "{id} {cap:?}: {reach}");
            }
        }
    }

    /// The lens eases up to full width and back down (a smooth bump covering seven twelfths of the
    /// full width); a one-sided profile keeps its side at zero and stays on the other.
    #[test]
    fn lens_profile_is_a_smooth_bump_and_one_sided_profiles_stay_on_their_side() {
        let a = area(&width_outline(&line(), 10.0, &WidthProfile::lens(), &capped(LineCap::Butt), 0.01));
        // Within a couple of square points over the bump's 200 pt of edge: the sampled chords and
        // the cubic fit each stay within the outline tolerance (0.01) of the curve, so about
        // 200 × 0.01 of area either side is expected and invisible.
        assert!((a - 1000.0 * 7.0 / 12.0).abs() < 2.0, "{a}");
        let one = WidthProfile { points: vec![(0.0, 1.0, 0.0), (1.0, 1.0, 0.0)] };
        let o = width_outline(&line(), 10.0, &one, &capped(LineCap::Butt), 0.01);
        assert!((area(&o) - 500.0).abs() < 1e-6);
        let bb = o.bounding_box();
        // Travelling +x, the left side is up (negative y).
        assert!(bb.y0 < -4.99 && bb.y1 <= 1e-9, "{bb:?}");
    }

    #[test]
    fn a_discontinuous_point_steps_the_width() {
        // 5 pt either side for the first half, 10 pt for the second: a step at the middle.
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)] };
        let o = width_outline(&line(), 10.0, &p, &capped(LineCap::Butt), 0.01);
        assert!((area(&o) - 1500.0).abs() < 1e-6, "{}", area(&o));
        // No ramp: just before the middle the outline is still 5 pt from the line.
        assert!(!o.contains(kurbo::Point::new(49.0, -6.0)) && o.contains(kurbo::Point::new(51.0, -6.0)));
        // A step at a corner of a polyline renders too.
        let mut l = line();
        l.line_to((100.0, 100.0));
        let a = area(&width_outline(&l, 10.0, &p, &capped(LineCap::Butt), 0.01));
        assert!(a.is_finite() && (a - 3000.0).abs() < 150.0, "{a}");
    }

    #[test]
    fn a_closed_path_steps_where_its_profile_ends_differ() {
        let mut sq = BezPath::new();
        sq.move_to((0.0, 0.0));
        sq.line_to((100.0, 0.0));
        sq.line_to((100.0, 100.0));
        sq.line_to((0.0, 100.0));
        sq.close_path();
        // 5 pt at the seam's start, 10 pt at its end: the ring must step between them, not
        // stretch the last width point round the corner.
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 2.0, 2.0)] };
        let o = width_outline(&sq, 10.0, &p, &capped(LineCap::Butt), 0.01);
        let at = |p: Point, x: f64, y: f64| (p.x - x).abs() < 1e-9 && (p.y - y).abs() < 1e-9;
        let step = o.elements().windows(2).any(|w| match (w[0], w[1]) {
            (PathEl::MoveTo(a), PathEl::LineTo(b)) | (PathEl::LineTo(a), PathEl::LineTo(b)) => {
                at(a, -10.0, -10.0) && at(b, -5.0, -5.0) || at(a, -5.0, -5.0) && at(b, -10.0, -10.0)
            }
            _ => false,
        });
        assert!(step, "{o:?}");
    }

    /// Where the width steps at a mitered corner, the outline runs from the tip of the one miter straight
    /// to the tip of the other, however finely the profile is sampled beside the corner. The triangle's
    /// left side is 6 pt wide where the path starts, at (10, 10), and 3.6 pt where it ends there, so the
    /// tips are at (4, 2.32) and (6.4, 5.39).
    #[test]
    fn a_step_at_a_mitered_corner_paints_alike_at_each_tolerance() {
        let triangle = |second: (f64, f64), third: (f64, f64)| {
            let mut bp = BezPath::new();
            bp.move_to((10.0, 10.0));
            bp.line_to(second);
            bp.line_to(third);
            bp.close_path();
            bp
        };
        let forward = WidthProfile { points: vec![(0.0, 2.0, 0.5), (0.6, 0.8, 1.6), (1.0, 1.2, 0.3)] };
        let backward = WidthProfile { points: vec![(0.0, 0.3, 1.2), (0.4, 1.6, 0.8), (1.0, 0.5, 2.0)] };
        let mut st = capped(LineCap::Butt);
        (st.join, st.miter_limit) = (LineJoin::Miter, 10.0);
        for (way, bp, profile) in
            [("forward", triangle((90.0, 30.0), (10.0, 50.0)), forward), ("backward", triangle((10.0, 50.0), (90.0, 30.0)), backward)]
        {
            for tol in [0.001, OUTLINE_TOL, 0.1, 0.25] {
                let o = width_outline(&bp, 6.0, &profile, &st, tol);
                // 1.8 pt past the line between the tips, beside the end that is 3.6 pt wide.
                assert!(!o.contains(Point::new(4.371, 5.608)), "{way}, tolerance {tol}: painted past the step");
                assert!(o.contains(Point::new(6.0, 4.0)), "{way}, tolerance {tol}: the miter of the wide end is painted");
            }
        }
    }

    /// Where the width steps at a corner, the inner side paints alike however finely the path is sampled:
    /// each end keeps its own width up to the corner. At the corner of a loop, the 8 pt end covers a point
    /// past the line halving the corner. So does the 20 pt end of a square, whose other end is 4 pt wide
    /// and whose width follows a curve of its own.
    #[test]
    fn the_inner_side_of_a_stepped_corner_paints_alike_at_each_tolerance() {
        let loop_ = BezPath::from_svg("M0 0 C160 -120 160 120 0 0 Z").unwrap();
        let taper = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] };
        let square = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 Z").unwrap();
        let wavy = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 0.3, 0.3), (1.0, 0.2, 0.2)] };
        let st = capped(LineCap::Butt);
        for trim in [false, true] {
            for tol in [0.0001, 0.001, OUTLINE_TOL, 0.1, 0.25] {
                let what = format!("trimmed {trim}, tolerance {tol}");
                let looped = super::width_outline(&loop_, 16.0, &taper, &st, tol, trim).0;
                assert!(looped.contains(Point::new(5.0, 1.5)), "loop, {what}");
                let squared = super::width_outline(&square, 40.0, &wavy, &st, tol, trim).0;
                let painted = [(10.0, 15.0), (2.0, 30.0), (10.0, 25.0)].map(|(x, y)| squared.contains(Point::new(x, y)));
                assert_eq!(painted, [true, true, false], "square, {what}");
            }
        }
    }

    #[test]
    fn added_samples_follow_the_curve_not_the_flattened_chord() {
        // A cubic with a tight S: its chords are far from its tangents. A sample inserted inside a
        // chord must take the curve's direction there; the chord's direction is what made a wide
        // profile scallop at every flatten vertex.
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        b.curve_to((0.0, 120.0), (120.0, -120.0), (120.0, 0.0));
        let segs = segments(b.elements());
        let flat = flatten(&segs, false, 2.0);
        assert!(flat.pts.len() >= 3);
        let mut marks = vec![];
        let mut acc = 0.0;
        for i in 0..flat.pts.len() - 1 {
            let len = flat.pts[i].distance(flat.pts[i + 1]);
            marks.push(acc + len / 2.0);
            acc += len;
        }
        let (all, _, dirs) = split_at(&flat, false, &marks, &segs);
        assert!(all.len() > flat.pts.len());
        let seg = segs[0];
        for (p, (_, d)) in all.iter().zip(&dirs) {
            let want = tangent(&seg, seg.nearest(*p, 1e-9).t);
            assert!(d.dot(want) > 0.999, "{d:?} vs {want:?} at {p:?}");
        }
    }

    #[test]
    fn a_wiggly_profile_on_a_curve_fits_without_kinks() {
        // A rapid width change turns the offset sharply; that is not a path corner, so the
        // outline must stay tangent-continuous through it (the old turn-angle test did not).
        let c = kurbo::Circle::new((0.0, 0.0), 50.0).to_path(1e-3);
        let p = WidthProfile {
            points: vec![(0.0, 1.0, 1.0), (0.15, 3.0, 0.4), (0.3, 0.2, 2.8), (0.5, 2.5, 0.3), (0.7, 0.4, 2.2), (0.85, 2.0, 0.5), (1.0, 1.0, 1.0)],
        };
        let o = width_outline(&c, 10.0, &p, &capped(LineCap::Butt), 0.01);
        let mut cursor = None;
        let mut prev: Option<Vec2> = None;
        let mut kinks = 0;
        let mut check = |a: Vec2, b: Vec2| {
            let (la, lb) = (a.hypot(), b.hypot());
            if la > 1e-9 && lb > 1e-9 && (a.dot(b) <= 0.0 || a.cross(b).abs() / (la * lb) > 1e-6) {
                kinks += 1;
            }
        };
        for el in o.elements() {
            match el {
                PathEl::MoveTo(p) => {
                    cursor = Some(*p);
                    prev = None;
                }
                PathEl::LineTo(p) => {
                    if let Some(q) = cursor {
                        let d = *p - q;
                        if let Some(a) = prev {
                            check(a, d);
                        }
                        prev = Some(d);
                    }
                    cursor = Some(*p);
                }
                PathEl::CurveTo(a, b, p) => {
                    if let Some(q) = cursor {
                        let d = if a.distance(q) > 1e-9 { *a - q } else { *b - q };
                        if let Some(prev) = prev {
                            check(prev, d);
                        }
                        prev = Some(if p.distance(*b) > 1e-9 { *p - *b } else { *p - *a });
                    }
                    cursor = Some(*p);
                }
                PathEl::QuadTo(_, _) | PathEl::ClosePath => {}
            }
        }
        assert_eq!(kinks, 0, "{o:?}");
    }

    #[test]
    fn closed_paths_make_a_ring() {
        let mut sq = BezPath::new();
        sq.move_to((0.0, 0.0));
        sq.line_to((100.0, 0.0));
        sq.line_to((100.0, 100.0));
        sq.line_to((0.0, 100.0));
        sq.close_path();
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let a = area(&width_outline(&sq, 10.0, &p, &capped(LineCap::Butt), 0.01));
        assert!((a - (110.0 * 110.0 - 90.0 * 90.0)).abs() < 1e-6, "{a}");
    }

    /// Two anchors at one point have a segment without length between them. Where a closed path
    /// starts, only the segments that draw decide whether it has a corner.
    #[test]
    fn a_closed_path_has_a_corner_at_its_start_where_the_segments_that_draw_meet_at_one() {
        // One curve that leaves along +x and comes back along -y, and two that go straight on.
        for (curves, corner) in [("C80 0 0 80 0 0", true), ("C0 -40 60 -40 60 0 C60 40 0 40 0 0", false)] {
            for path in [format!("M0 0 {curves} Z"), format!("M0 0 {curves} L0 0 Z"), format!("M0 0 L0 0 {curves} L1e-10 0 Z")] {
                let bp = BezPath::from_svg(&path).unwrap();
                let flat = flatten(&segments(bp.elements()), true, OUTLINE_TOL);
                assert!(flat.pts.len() > 2, "{path}");
                assert_eq!(flat.corner[0], corner, "{path}");
            }
        }
    }

    #[test]
    fn a_loop_of_one_curve_that_leaves_along_x_has_the_join_at_its_corner() {
        // The outside of the corner is up and to the left, and its miter ends at (-5, -5).
        let bp = BezPath::from_svg("M0 0 C80 0 0 80 0 0 L0 0 Z").unwrap();
        let uniform = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        for (join, mitered) in [(LineJoin::Miter, true), (LineJoin::Bevel, false)] {
            let mut st = capped(LineCap::Butt);
            st.join = join;
            let o = width_outline(&bp, 10.0, &uniform, &st, 0.01);
            assert_eq!(o.contains(Point::new(-4.6, -4.6)), mitered, "{join:?}: {o:?}");
        }
        // With a gradient across the stroke, a slice covers the miter.
        let mut st = capped(LineCap::Butt);
        st.gradient_mode = crate::StrokeGradientMode::Across;
        let slices = crate::stroke_geometry::gradient_slices(&bp, craft_geom::FillRule::NonZero, &st, 0.01, 0.5, 0.0);
        assert!(slices.iter().any(|s| s.shape.contains(Point::new(-4.6, -4.1))), "{slices:?}");
    }

    #[test]
    fn curves_are_offset_by_the_profile() {
        // A circle of radius 50 with a uniform 10 pt stroke: ring area 2π·50·10.
        let c = kurbo::Circle::new((0.0, 0.0), 50.0).to_path(1e-4);
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let a = area(&width_outline(&c, 10.0, &p, &capped(LineCap::Butt), 0.001));
        let want = 2.0 * std::f64::consts::PI * 50.0 * 10.0;
        assert!((a - want).abs() / want < 0.01, "{a} vs {want}");
    }

    /// On a closed path with a smooth seam the outline is alike on both sides of its widest place,
    /// the start of the path on one side included.
    #[test]
    fn a_smooth_seam_draws_no_pinch_at_the_start() {
        let c = kurbo::Circle::new((0.0, 0.0), 50.0).to_path(1e-4);
        let mut points = vec![(0.0, 1.0, 1.0), (0.1, 4.0, 4.0), (0.6, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let o = width_outline(&c, 10.0, &WidthProfile { points }, &capped(LineCap::Butt), 0.001);
        // How far out the ring reaches at `t` of the way round.
        let reach = |t: f64| {
            let dir = kurbo::Vec2::from_angle(t * std::f64::consts::TAU);
            let (mut lo, mut hi) = (50.0, 90.0);
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                if o.contains((dir * mid).to_point()) { lo = mid } else { hi = mid }
            }
            lo
        };
        for d in [0.05, 0.1, 0.11, 0.2, 0.3] {
            let (before, after) = (reach(0.1 - d), reach(0.1 + d));
            assert!((before - after).abs() < 0.1, "{before} and {after} at {d}");
        }
    }

    #[test]
    fn a_uniform_circle_narrower_than_its_stroke_has_no_hole() {
        // Half-width 15 on a radius-5 circle: the inner offset crosses the centre. The constant
        // stroke still covers the centre, so the outline must not leave a hole there.
        let c = kurbo::Circle::new((0.0, 0.0), 5.0).to_path(1e-3);
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let o = width_outline(&c, 30.0, &p, &capped(LineCap::Butt), 0.01);
        assert!(o.contains(Point::new(0.0, 0.0)), "{o:?}");
    }

    #[test]
    fn a_quick_width_change_does_not_overshoot_its_samples() {
        // Width falls to a point and comes back, unevenly on either side: the fitted edge must not
        // dip past the point (that crossed the other edge and left a scalloped neck).
        let mut run = vec![Point::new(0.0, 0.0), Point::new(10.0, -1.0), Point::new(20.0, -0.3)];
        let (mut a, mut b) = (BezPath::new(), BezPath::new());
        a.move_to(run[0]);
        b.move_to(run[0]);
        smooth_run(&mut a, &run, false, 0.0);
        // Reverse the same points: the fit must stay inside the V from either direction too.
        run.reverse();
        smooth_run(&mut b, &run, false, 0.0);
        for path in [a, b] {
            let mut start = Point::ZERO;
            for el in path.elements() {
                match el {
                    PathEl::MoveTo(p) => start = *p,
                    PathEl::CurveTo(c1, c2, p) => {
                        for c in [c1, c2] {
                            assert!(c.y >= -1.0 - 1e-9, "{c:?} in {path:?}");
                            assert!(c.y <= start.y.max(p.y) + 1e-9, "{c:?} in {path:?}");
                        }
                        start = *p;
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn added_samples_stay_on_their_flattened_branch() {
        // This cubic loops back near itself. At a coarse tolerance a chord midpoint can be closer
        // to the other branch; a full-segment nearest would then take that branch's tangent and
        // spike the offset. Each inserted sample must use the parameter range of its own piece.
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        b.curve_to((150.0, 100.0), (-50.0, 100.0), (100.0, 0.0));
        let segs = segments(b.elements());
        let seg = segs[0];
        let flat = flatten(&segs, false, 2.0);
        let mut acc = 0.0;
        let mut divergent = 0;
        for i in 0..flat.pts.len() - 1 {
            let len = flat.pts[i].distance(flat.pts[i + 1]);
            if len <= 1e-12 {
                continue;
            }
            let (t0, t1) = flat.param[i];
            let sub = seg.subsegment(t0..t1);
            for k in 1..16 {
                let (out, _, dirs) = split_at(&flat, false, &[acc + len * k as f64 / 16.0], &segs);
                assert!(out.len() >= i + 2, "no sample inserted in piece {i}");
                let p = out[i + 1];
                let want = tangent(&seg, t0 + (t1 - t0) * sub.nearest(p, 1e-9).t);
                assert!(dirs[i + 1].1.dot(want) > 0.999, "piece {i}, k {k}: {:?} vs {want:?}", dirs[i + 1]);
                let full = tangent(&seg, seg.nearest(p, 1e-9).t);
                if full.dot(want) < 0.9 {
                    divergent += 1;
                }
            }
            acc += len;
        }
        assert!(divergent > 0, "the fixture did not cross the other branch");
    }

    #[test]
    fn a_coarse_wide_circle_keeps_its_offset() {
        // A wide stroke flattened coarsely: offsetting each flattened segment by its miter
        // (`w / cos(θ/2)`) scalloped the circle outward at every sample. Smooth points follow the
        // curve's normal instead, so the ring is the annulus between radii 10 and 30.
        let c = kurbo::Circle::new((0.0, 0.0), 20.0).to_path(0.5);
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let a = area(&width_outline(&c, 20.0, &p, &capped(LineCap::Butt), 0.5));
        let want = std::f64::consts::PI * (30.0 * 30.0 - 10.0 * 10.0);
        assert!((a - want).abs() / want < 0.01, "{a} vs {want}");
    }

    /// A long straight run beside a densely flattened curve still follows the profile across the
    /// run: the subpath's overall point count must not stand in for the points the run itself has.
    #[test]
    fn a_long_run_beside_a_dense_curve_keeps_the_profiles_shape() {
        // One 200 pt line whose second half is 128 collinear pieces: the same geometry as the
        // two-segment line, with most of the flattened points on the second half. The lens peaks
        // at the join, so a straight chord across either half would sit at 2.5 pt half way along
        // it rather than the 3.125 the profile has there.
        let mut dense = BezPath::new();
        dense.move_to((0.0, 0.0));
        for i in 1..=128 {
            dense.line_to((100.0 + 100.0 * i as f64 / 128.0, 0.0));
        }
        let mut sparse = BezPath::new();
        sparse.move_to((0.0, 0.0));
        sparse.line_to((200.0, 0.0));
        let p = WidthProfile::lens();
        let dense = width_outline(&dense, 10.0, &p, &capped(LineCap::Butt), 0.01);
        let sparse = width_outline(&sparse, 10.0, &p, &capped(LineCap::Butt), 0.01);
        // The extra collinear points may not change the outline.
        let (a, b) = (area(&dense), area(&sparse));
        assert!((a - b).abs() < 2.0, "{a} vs {b}");
        assert!((b - 10.0 * 200.0 * 7.0 / 12.0).abs() < 2.0, "{b}");
        // ... and the edge at a quarter of the way along each half sits at the lens's width.
        for x in [50.0, 150.0] {
            assert!(dense.contains(Point::new(x, -3.0)), "{x}: {dense:?}");
            assert!(!dense.contains(Point::new(x, -3.4)), "{x}: no extra samples: {dense:?}");
        }
    }

    /// A profile segment whose flattened points only sit on its boundaries is a straight run: the
    /// sampler measures it, rather than accepting it on a midpoint that happens to match the chord.
    #[test]
    fn a_bend_that_matches_the_chords_midpoint_still_gets_samples() {
        // Flat at 1, then a smooth rise to 2, with collinear vertices exactly on the rise's
        // boundaries: through the rising segment the curve matches its chord at the middle and
        // sits below it at a quarter of the way, so one midpoint probe would leave the edge
        // 0.47 pt out at the quarter.
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        b.line_to((25.0, 0.0));
        b.line_to((75.0, 0.0));
        b.line_to((100.0, 0.0));
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.75, 2.0, 2.0), (1.0, 2.0, 2.0)] };
        let o = width_outline(&b, 10.0, &p, &capped(LineCap::Butt), 0.01);
        // At a quarter of the way through the rise the width is 1.15625, so that edge is 5.78 pt
        // from the path; a chord from 1 to 2 would put it at 6.25.
        assert!(!o.contains(Point::new(37.5, -6.0)), "{o:?}");
        assert!(o.contains(Point::new(37.5, -5.5)), "{o:?}");
    }

    /// A window past the seam of a closed path probes the widths it actually wraps to: the
    /// flattened points of a dash tail sit before the seam.
    #[test]
    fn a_window_past_the_seam_measures_the_wrapped_widths() {
        let profile = WidthProfile::lens();
        // A dash from 0.9 to 1.1 of the subpath, its flattened points ending at 1.1: `[1.0, 1.5]`
        // is the wrapped half of the profile's first segment.
        let at = [0.9, 0.95, 1.0, 1.05, 1.1];
        assert!(!sampled_enough(&profile, 0.0, &at, 1.0, 1.5, 0.002), "the wrapped width bends");
    }

    #[test]
    fn profiled_outlines_stay_compact() {
        // A smooth profile is fitted with cubics, so it must not turn every profile sample into
        // exported path data. The wave genuinely bends four times around this small circle, so it
        // takes more cubics than the plain annulus; a fit to every sample would take several times
        // as many again.
        let circle = kurbo::Circle::new((0.0, 0.0), 5.0).to_path(0.01);
        let count = |points| {
            let p = WidthProfile { points };
            width_outline(&circle, 5.0, &p, &capped(LineCap::Butt), 0.01).elements().len()
        };
        let uniform = count(vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)]);
        let lens = count(WidthProfile::lens().points);
        let wave = count(vec![(0.0, 0.3, 0.3), (0.25, 1.0, 1.0), (0.5, 0.3, 0.3), (0.75, 1.0, 1.0), (1.0, 0.3, 0.3)]);
        assert!(lens <= uniform * 3 / 2, "lens {lens} vs uniform {uniform}");
        assert!(wave <= uniform * 3, "wave {wave} vs uniform {uniform}");
    }

    #[test]
    fn shifted_profile_start_rotates_outline_and_wraps_dashes() {
        let mut sq = BezPath::new();
        sq.move_to((0.0, 0.0));
        sq.line_to((100.0, 0.0));
        sq.line_to((100.0, 100.0));
        sq.line_to((0.0, 100.0));
        sq.close_path();

        let mut st = capped(LineCap::Butt);
        st.profile = Some(WidthProfile::lens());
        st.profile_start = 0.25;
        let out = width_outline(&sq, 10.0, st.profile.as_ref().unwrap(), &st, 0.01);
        // Peak (profile t = 0.5) now sits at subpath t = 0.75 (0, 100), not t = 0.5 (100, 100).
        // Start/seam (profile t = 0) now sits at subpath t = 0.25 (100, 0) where width is 0.
        assert!(out.contains(Point::new(-3.5, 100.0)), "peak outer edge at shifted 0.75: {out:?}");
        assert!(!out.contains(Point::new(103.5, 0.0)), "zero width at shifted start 0.25: {out:?}");

        // Dashed stroke with Taper Start and shifted profile_start steps cleanly at t = 0.25.
        let mut dashed = st.clone();
        dashed.profile = Some(WidthProfile::taper_start());
        dashed.dash = Some(crate::Dash { pattern: vec![300.0, 100.0], offset: 350.0, ..Default::default() });
        let dash_out = super::super::line_outline(&sq, &dashed, 10.0, 0.01);
        // With offset 350 on a 400 pt square, the dash runs s = 50..350 (t = 0.125..0.875), crossing t = 0.25 (100, 0).
        // Just before t = 0.25 (at x = 95, y = 0) width approaches 1.0 (half = 5 pt); just after (x = 100, y = 5) it starts near 0.
        assert!(dash_out.contains(Point::new(95.0, -4.0)), "wide tail before shifted seam: {dash_out:?}");
        assert!(!dash_out.contains(Point::new(104.0, 5.0)), "tapered start after shifted seam: {dash_out:?}");

        // A dot on the shifted seam takes the widths drawn either side of it, not an unused end point.
        let mut dotted = capped(LineCap::Round);
        dotted.dash = Some(crate::Dash { pattern: vec![0.0, 400.0], offset: 350.0, ..Default::default() });
        dotted.profile_start = 0.125;
        let dot_at = |points: Vec<(f64, f64, f64)>| {
            let mut st = dotted.clone();
            st.profile = Some(WidthProfile { points });
            super::super::line_outline(&sq, &st, 10.0, 0.01).contains(Point::new(50.0, -3.0))
        };
        assert!(!dot_at(vec![(0.0, 1.0, 1.0), (0.0, 0.0, 0.0), (1.0, 0.0, 0.0)]), "no dot from the unused first width");
        assert!(dot_at(vec![(0.0, 0.0, 0.0), (0.0, 1.0, 1.0), (1.0, 1.0, 1.0)]), "a wide outgoing seam still draws its dot");
        assert!(dot_at(vec![(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)]), "a wide incoming seam still draws its dot");
        assert!(!dot_at(vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 1.0)]), "no dot from the unused last width");

        // Dash starting 2e-7 pt before the shifted seam keeps its full ~5 pt start cap (does not snap).
        let mut before_seam = capped(LineCap::Round);
        before_seam.profile = Some(WidthProfile::taper_start());
        before_seam.profile_start = 0.125;
        before_seam.dash = Some(crate::Dash { pattern: vec![50.0, 350.0], offset: 350.0000002, ..Default::default() });
        let out_before = super::super::line_outline(&sq, &before_seam, 10.0, 0.01);
        assert!(out_before.contains(Point::new(47.0, 0.0)), "start cap 2e-7 pt before seam must keep ~5 pt radius: {out_before:?}");

        // Dash ending 2e-7 pt after the shifted seam keeps ~0 pt end cap (does not snap back).
        let mut after_seam = capped(LineCap::Round);
        after_seam.profile = Some(WidthProfile::taper_start());
        after_seam.profile_start = 0.125;
        after_seam.dash = Some(crate::Dash { pattern: vec![50.0000002, 349.9999998], offset: 0.0, ..Default::default() });
        let out_after = super::super::line_outline(&sq, &after_seam, 10.0, 0.01);
        assert!(!out_after.contains(Point::new(52.0, 0.0)), "end cap 2e-7 pt after seam must use ~0 pt outgoing width: {out_after:?}");

        // Valid knot 5e-10 before 1.0 does not erase the exact shifted seam step at (50, 0).
        let mut near_knot = capped(LineCap::Butt);
        near_knot.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.9999999995, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        near_knot.profile_start = 0.125;
        let out_knot = super::super::line_outline(&sq, &near_knot, 10.0, 0.01);
        assert!(out_knot.contains(Point::new(49.0, -4.0)), "incoming step face before (50, 0) preserved: {out_knot:?}");
        assert!(!out_knot.contains(Point::new(51.0, -4.0)), "outgoing zero side after (50, 0) preserved: {out_knot:?}");

        // A dot 2e-7 pt after the shifted seam keeps the narrow outgoing side (~0 radius), not the 5 pt incoming width.
        let mut dot_past_seam = capped(LineCap::Round);
        dot_past_seam.profile = Some(WidthProfile::taper_start());
        dot_past_seam.profile_start = 0.125;
        dot_past_seam.dash = Some(crate::Dash { pattern: vec![0.0, 400.0], offset: 349.9999998, ..Default::default() });
        let out_dot_past = super::super::line_outline(&sq, &dot_past_seam, 10.0, 0.01);
        assert!(!out_dot_past.contains(Point::new(50.0, -1.0)), "dot 2e-7 pt past seam stays on narrow side: {out_dot_past:?}");

        // Shifted seam 2e-9 pt before corner (0.25 - 5e-12) does not falsely tag the corner as a second seam.
        let mut near_corner = capped(LineCap::Butt);
        near_corner.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (1.0, 1.0, 1.0)] });
        near_corner.profile_start = 0.25 - 5e-12;
        let out_near_corner = width_outline(&sq, 10.0, near_corner.profile.as_ref().unwrap(), &near_corner, 0.01);
        assert!(out_near_corner.contains(Point::new(98.0, -3.5)), "wide incoming face reaches up to seam: {out_near_corner:?}");
        assert!(!out_near_corner.contains(Point::new(103.5, 2.0)), "corner past seam stays on zero outgoing side: {out_near_corner:?}");
        assert!(
            WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5 - 4e-10, 1.0, 1.0), (0.5 + 4e-10, 0.0, 0.0), (1.0, 0.0, 0.0)] }
                .step_clusters()
                .at(0.5)
                .is_some()
        );

        // Shifted seam 6e-10 pt past first vertex (profile_start = 1.5e-12) still steps at (0, 0).
        let mut tiny_shift = capped(LineCap::Butt);
        tiny_shift.profile = Some(WidthProfile::taper_start());
        tiny_shift.profile_start = 1.5e-12;
        let out_tiny_shift = width_outline(&sq, 10.0, tiny_shift.profile.as_ref().unwrap(), &tiny_shift, 0.01);
        assert!(out_tiny_shift.contains(Point::new(-3.0, 5.0)), "incoming wide side before (0, 0) preserved: {out_tiny_shift:?}");
        assert!(!out_tiny_shift.contains(Point::new(5.0, -3.0)), "outgoing zero side after (0, 0) preserved: {out_tiny_shift:?}");

        // Interior step at 0.5 stays sharp when a collinear vertex sits at 0.5 - 5e-10 on a 1 pt line.
        let mut col_line = BezPath::new();
        col_line.move_to((0.0, 0.0));
        col_line.line_to((0.5 - 5e-10, 0.0));
        col_line.line_to((1.0, 0.0));
        let step_open = capped(LineCap::Butt);
        let step_prof = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        let out_col = width_outline(&col_line, 10.0, &step_prof, &step_open, 0.01);
        assert!(!out_col.contains(Point::new(0.75, -2.0)), "after step at 0.5 stays zero width despite collinear vertex at 0.5 - 5e-10: {out_col:?}");

        // Closed dash dot at t = 0 with profile_start = 0 (e.g. after reversing) uses seam_limits() (5 pt radius).
        let mut rev_dot = capped(LineCap::Round);
        rev_dot.profile = Some(WidthProfile::taper_start());
        rev_dot.profile_start = 0.0;
        rev_dot.dash = Some(crate::Dash { pattern: vec![0.0, 400.0], offset: 0.0, ..Default::default() });
        let out_rev_dot = super::super::line_outline(&sq, &rev_dot, 10.0, 0.01);
        assert!(out_rev_dot.contains(Point::new(0.0, -3.5)), "closed dot at t=0 keeps 5 pt seam radius: {out_rev_dot:?}");

        // Dash starting 6e-10 pt before shifted seam keeps full start cap and still steps down to zero after x=50.
        let mut tiny_before = capped(LineCap::Round);
        tiny_before.profile = Some(WidthProfile::taper_start());
        tiny_before.profile_start = 0.125;
        tiny_before.dash = Some(crate::Dash { pattern: vec![50.0, 350.0], offset: 350.0000000006, ..Default::default() });
        let out_tiny_before = super::super::line_outline(&sq, &tiny_before, 10.0, 0.01);
        assert!(out_tiny_before.contains(Point::new(47.0, 0.0)), "start cap 6e-10 pt before seam keeps 5 pt radius");
        assert!(!out_tiny_before.contains(Point::new(75.0, -2.0)), "dash body past seam drops to zero width instead of ramping");
    }
}
