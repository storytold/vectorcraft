//! Matching two closed contours by position, including ones with equal anchor counts.
//!
//! Corners of both contours that lie near each other pair up. Each other anchor pairs with the
//! place on the other contour that lies as far on from one such pair to the next, and that contour
//! is split there. Without corners that pair up, it is the place at the same position round it.
//!
//! The position is the direction from the contour's centroid when both contours run once round
//! theirs without turning back, as a star, a pie and an ellipse do. Otherwise it is the fraction
//! of the contour's length, measured along [`CELLS`] chords to a segment, from the starts where
//! the two lie closest, found by sampling starts and refining the best shift.

use std::f64::consts::TAU;

use craft_geom::AnchorKind;

use super::{Anchor, ParamCurve, Point, SubPath, Vec2, first_near_least};
use crate::live::BlendSplit;

/// Places each segment is sampled at.
const CELLS: usize = 16;

/// How far apart, as a fraction of a turn, two anchors may lie and still pair up.
const JOIN: f64 = 0.01;

/// How far apart, as a fraction of a turn, two corners may lie and still pair up.
const CORNER_REACH: f64 = 0.25;

/// How many times the corners left between pairs are paired again.
const CORNER_ROUNDS: usize = 8;

/// The least turn, in radians, an outline makes at a corner.
const CORNER_TURN: f64 = TAU / 24.0;

/// The least turn, in radians, at a vertex between two straight sides. A regular polygon of
/// [`MAX_ANCHORS`] sides turns by about three times as much at each vertex.
const VERTEX_TURN: f64 = 1e-4;

/// Evenly spaced starts tried before refining the shift when contours are matched by length.
const STARTS: usize = 256;

/// The most anchors a contour may have to be matched by position. Each contour can gain as many
/// anchors as the other has.
pub(super) const MAX_ANCHORS: usize = 20_000;

/// How two closed contours pair up once each is split.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ContourMatch {
    /// Where each contour is split ([`split_contour`]). Both then have the same anchor count.
    pub splits: [Vec<BlendSplit>; 2],
    /// The anchor of the split second contour that pairs with the first contour's first anchor.
    pub start: usize,
}

/// Whether stored `splits` and `start` fit contours of `counts` anchors: both end with the same
/// anchor count, each list runs in order along its contour, and neither the contours nor the lists
/// are longer than [`match_contours`] allows.
pub(super) fn fits(splits: &[Vec<BlendSplit>; 2], start: usize, counts: [usize; 2]) -> bool {
    let [a, b] = [0, 1].map(|side| counts[side].saturating_add(splits[side].len()));
    if counts[0].max(counts[1]) > MAX_ANCHORS || splits[0].len() > counts[1] || splits[1].len() > counts[0] {
        return false;
    }
    let ordered = |side: usize| {
        let list = &splits[side];
        list.iter().all(|s| (s.segment as usize) < counts[side] && (0.0..=1.0).contains(&s.at))
            && list.windows(2).all(|w| (w[0].segment, w[0].at) <= (w[1].segment, w[1].at))
    };
    a == b && start < b && ordered(0) && ordered(1)
}

/// Split closed contour `sp` at `splits`, which run in order along it ([`fits`]).
pub(super) fn split_contour(sp: &mut SubPath, splits: &[BlendSplit]) {
    if splits.is_empty() {
        return;
    }
    let mut out: Vec<Anchor> = Vec::with_capacity(sp.anchors.len() + splits.len());
    let mut rest = splits.iter().peekable();
    // The handle into the next anchor, where a split of the segment before it moved it.
    let mut into = None;
    for (i, a) in sp.anchors.iter().enumerate() {
        out.push(Anchor { h_in: into.take().unwrap_or(a.h_in), ..*a });
        let (c, line) = (sp.segment(i), sp.segment_is_line(i));
        let mut from = None;
        while let Some(s) = rest.next_if(|s| s.segment as usize == i) {
            let start = from.unwrap_or(0.0);
            let at = s.at.clamp(start, 1.0);
            from = Some(at);
            if line {
                out.push(Anchor::corner(c.eval(at)));
                continue;
            }
            let piece = c.subsegment(start..at);
            if let Some(last) = out.last_mut() {
                last.h_out = piece.p1;
            }
            out.push(Anchor { p: piece.p3, h_in: piece.p2, h_out: piece.p3, kind: AnchorKind::Smooth });
        }
        if let Some(from) = from.filter(|_| !line) {
            let piece = c.subsegment(from..1.0);
            if let Some(last) = out.last_mut() {
                last.h_out = piece.p1;
            }
            into = Some(piece.p2);
        }
    }
    if let (Some(h), Some(first)) = (into, out.first_mut()) {
        first.h_in = h;
    }
    *sp = SubPath::new(out, sp.closed);
}

/// Match closed contours `a` and `b`, which run the same way round. With `picked`, their first
/// anchors pair up. `None` when a contour has no size, has coordinates that are not finite, has
/// more than [`MAX_ANCHORS`] anchors, or both contours have the same number of anchors and every
/// anchor is a corner or a polygon vertex ([`Course::all_corners`]). The latter keeps the existing
/// one-to-one corner correspondence.
pub(super) fn match_contours(a: &SubPath, b: &SubPath, picked: bool) -> Option<ContourMatch> {
    if a.anchors.len().max(b.anchors.len()) > MAX_ANCHORS {
        return None;
    }
    let (pa, pb) = (samples(a)?, samples(b)?);
    let (ca, cb, shift) = match (Course::by_angle(a, &pa), Course::by_angle(b, &pb)) {
        (Some(ca), Some(cb)) => (ca, cb, 0.0),
        _ => {
            let (ca, cb) = (Course::by_length(a, &pa)?, Course::by_length(b, &pb)?);
            let shift = if picked { 0.0 } else { closest_shift(&ca, &pa, &cb, &pb) };
            (ca, cb, shift)
        }
    };
    // With a corner at every anchor on both sides, a rotation can pair every corner with a
    // corner. Keep that correspondence for equal-count polygons, including picked starts.
    if ca.len() == cb.len() && ca.all_corners() && cb.all_corners() {
        return None;
    }
    let shift = if picked { cb.anchor(0) - ca.anchor(0) } else { shift };
    Some(Walk::new(ca, cb).run(shift, picked))
}

/// Points along `sp`, [`CELLS`] to a segment from its start, then the contour's end.
fn samples(sp: &SubPath) -> Option<Vec<Point>> {
    let n = sp.segment_count();
    let mut out = Vec::with_capacity(n * CELLS + 1);
    for i in 0..n {
        let c = sp.segment(i);
        out.extend((0..CELLS).map(|k| c.eval(k as f64 / CELLS as f64)));
    }
    out.push(out.first().copied()?);
    out.iter().all(|p| p.x.is_finite() && p.y.is_finite()).then_some(out)
}

/// The middle and the larger side of the box round `pts`, or `None` when they have no size.
fn frame(pts: &[Point]) -> Option<(Point, f64)> {
    let first = pts.first()?;
    let (lo, hi) =
        pts.iter().fold((*first, *first), |(lo, hi), p| (Point::new(lo.x.min(p.x), lo.y.min(p.y)), Point::new(hi.x.max(p.x), hi.y.max(p.y))));
    let size = (hi.x - lo.x).max(hi.y - lo.y);
    (size.is_finite() && size > 0.0).then(|| (lo.midpoint(hi), size))
}

/// The centroid of the area polygon `pts` encloses and which way the polygon runs round it, or
/// `None` when it encloses next to nothing.
fn centroid(pts: &[Point], size: f64) -> Option<(Point, f64)> {
    let origin = *pts.first()?;
    let (mut area, mut sum) = (0.0, Vec2::ZERO);
    for w in pts.windows(2) {
        let (p, q) = (w[0] - origin, w[1] - origin);
        let cross = p.cross(q);
        area += cross;
        sum += (p + q) * cross;
    }
    (area.is_finite() && area.abs() > 1e-9 * size * size).then(|| (origin + sum / (3.0 * area), area.signum()))
}

/// The positions along a contour, in turns: they grow along it, by 1 in all.
struct Course<'a> {
    sp: &'a SubPath,
    /// The position of each of the contour's [`samples`].
    at: Vec<f64>,
    /// The point positions are directions from, and which way they turn round it. `None` for
    /// positions by length.
    around: Option<(Point, f64)>,
}

impl<'a> Course<'a> {
    /// Positions as directions from the contour's centroid, or `None` when the contour turns back,
    /// runs through the centroid, or does not run round it exactly once.
    fn by_angle(sp: &'a SubPath, pts: &[Point]) -> Option<Self> {
        let (_, size) = frame(pts)?;
        let (center, way) = centroid(pts, size)?;
        if pts.iter().any(|p| p.distance(center) < 1e-6 * size) {
            return None;
        }
        let first = *pts.first()? - center;
        let start = (way * first.y.atan2(first.x) / TAU).rem_euclid(1.0);
        let mut at = Vec::with_capacity(pts.len());
        at.push(start);
        let mut here = start;
        for w in pts.windows(2) {
            let (p, q) = (w[0] - center, w[1] - center);
            let turn = way * p.cross(q).atan2(p.dot(q)) / TAU;
            if turn < -1e-9 {
                return None;
            }
            here += turn.max(0.0);
            at.push(here);
        }
        ((here - start - 1.0).abs() < 1e-6).then(|| Self::ending(sp, at, start + 1.0, Some((center, way))))
    }

    /// Positions as fractions of the contour's length.
    fn by_length(sp: &'a SubPath, pts: &[Point]) -> Option<Self> {
        let mut at = Vec::with_capacity(pts.len());
        at.push(0.0);
        let mut here = 0.0;
        for w in pts.windows(2) {
            here += w[0].distance(w[1]);
            at.push(here);
        }
        if !(here.is_finite() && here > 0.0) {
            return None;
        }
        at.iter_mut().for_each(|v| *v /= here);
        Some(Self::ending(sp, at, 1.0, None))
    }

    /// The course with positions `at`, none of them past `end`, where the last one lies.
    fn ending(sp: &'a SubPath, mut at: Vec<f64>, end: f64, around: Option<(Point, f64)>) -> Self {
        at.iter_mut().for_each(|v| *v = v.min(end));
        if let Some(last) = at.last_mut() {
            *last = end;
        }
        Self { sp, at, around }
    }

    fn len(&self) -> usize {
        self.sp.anchors.len()
    }

    /// The position of anchor `i`, counting on past the last anchor into the next turn.
    fn anchor(&self, i: usize) -> f64 {
        let n = self.len();
        self.at.get(i % n * CELLS).copied().unwrap_or(0.0) + (i / n) as f64
    }

    /// The parameter on segment `seg` (counting on like [`Self::anchor`]) where the contour is at
    /// position `u`, at one of the segment's ends when `u` is off it.
    fn parameter(&self, seg: usize, u: f64) -> f64 {
        let (n, i) = (self.len(), seg % self.len());
        let u = u - (seg / n) as f64;
        let cells = self.at.get(i * CELLS..=(i + 1) * CELLS).unwrap_or_default();
        let k = cells.partition_point(|&v| v <= u).saturating_sub(1).min(CELLS - 1);
        let (Some(&lo), Some(&hi)) = (cells.get(k), cells.get(k + 1)) else { return 0.0 };
        // The last cell whose start is not past `u` has no length only at the segment's end.
        let within = if hi > lo { ((u - lo) / (hi - lo)).clamp(0.0, 1.0) } else { f64::from(u >= hi) };
        let cell = |f: f64| (k as f64 + f) / CELLS as f64;
        if hi - lo <= 1e-12 || within <= 0.0 || within >= 1.0 {
            return cell(within);
        }
        // The direction turns one way within the cell, and the distance from the cell's start
        // grows along it, so halving finds where the position is `u`.
        let c = self.sp.segment(i);
        let (sin, cos) = self.around.map_or(0.0, |(_, way)| way * u * TAU).sin_cos();
        let (mut before, mut after) = (cell(0.0), cell(1.0));
        let from = c.eval(before);
        let reach = within * from.distance(c.eval(after));
        for _ in 0..48 {
            let mid = 0.5 * (before + after);
            let p = c.eval(mid);
            let short = match self.around {
                Some((center, way)) => way * (p - center).cross(Vec2::new(cos, sin)) > 0.0,
                None => p.distance(from) < reach,
            };
            if short { before = mid } else { after = mid }
        }
        0.5 * (before + after)
    }

    /// Whether the outline turns by more than `least` radians at anchor `i`.
    fn turns_at(&self, i: usize, least: f64) -> bool {
        let n = self.len();
        let direction = |points: [Vec2; 3]| points.into_iter().find(|v| v.hypot2() > 0.0);
        let (c, d) = (self.sp.segment((i + n - 1) % n), self.sp.segment(i));
        let into = direction([c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0]);
        let out = direction([d.p1 - d.p0, d.p2 - d.p0, d.p3 - d.p0]);
        into.zip(out).is_some_and(|(v, w)| v.cross(w).atan2(v.dot(w)).abs() > least)
    }

    /// The anchors where the outline turns by more than [`CORNER_TURN`].
    fn corners(&self) -> Vec<usize> {
        (0..self.len()).filter(|&i| self.turns_at(i, CORNER_TURN)).collect()
    }

    /// Whether every anchor is a corner, or a vertex between two straight sides that turns by more
    /// than [`VERTEX_TURN`].
    fn all_corners(&self) -> bool {
        let n = self.len();
        let straight = |i: usize| self.sp.segment_is_line((i + n - 1) % n) && self.sp.segment_is_line(i);
        (0..n).all(|i| self.turns_at(i, if straight(i) { VERTEX_TURN } else { CORNER_TURN }))
    }
}

/// How far on along `b` the position of each place on `a` lies, for contours matched by length:
/// the first near-best of [`STARTS`] evenly spaced shifts, refined within one sample step on
/// either side to bring the contours closer together, each centered and scaled to unit size.
fn closest_shift(a: &Course, pa: &[Point], b: &Course, pb: &[Point]) -> f64 {
    let spread = |course: &Course, pts: &[Point]| -> Vec<Vec2> {
        let Some((middle, size)) = frame(pts) else { return vec![] };
        let mut seg = 0;
        (0..STARTS)
            .map(|k| {
                let u = k as f64 / STARTS as f64;
                while seg + 1 < course.len() && course.anchor(seg + 1) <= u {
                    seg += 1;
                }
                (course.sp.segment(seg).eval(course.parameter(seg, u)) - middle) / size
            })
            .collect()
    };
    let (qa, qb) = (spread(a, pa), spread(b, pb));
    let cost = |s: usize| -> f64 { qa.iter().zip(qb.iter().cycle().skip(s)).map(|(p, q)| (*p - *q).hypot2()).sum() };
    let costs: Vec<f64> = (0..STARTS).map(cost).collect();
    let sampled = first_near_least(&costs).unwrap_or(0);
    let mut best = sampled as f64 / STARTS as f64;
    if qa.is_empty() || qb.is_empty() {
        return best;
    }
    let Some((middle, size)) = frame(pb) else { return best };
    let fractional_cost = |shift: f64| -> f64 {
        qa.iter()
            .enumerate()
            .map(|(k, p)| {
                let u = (k as f64 / STARTS as f64 + shift).rem_euclid(1.0);
                let seg = (b.at.partition_point(|&v| v <= u).saturating_sub(1) / CELLS).min(b.len() - 1);
                let q = (b.sp.segment(seg).eval(b.parameter(seg, u)) - middle) / size;
                (*p - q).hypot2()
            })
            .sum()
    };
    let step = 1.0 / STARTS as f64;
    let (mut lo, mut hi) = (best - step, best + step);
    let mut least = costs[sampled];
    for _ in 0..20 {
        let left = lo + (hi - lo) / 3.0;
        let right = hi - (hi - lo) / 3.0;
        let (cl, cr) = (fractional_cost(left), fractional_cost(right));
        for (shift, cost) in [(left, cl), (right, cr)] {
            if cost < least {
                (best, least) = (shift, cost);
            }
        }
        if cl <= cr {
            hi = right;
        } else {
            lo = left;
        }
    }
    best.rem_euclid(1.0)
}

/// Anchors of one contour by position within a turn.
struct Ring(Vec<(f64, usize)>);

impl Ring {
    fn new(course: &Course, shift: f64, anchors: impl IntoIterator<Item = usize>) -> Self {
        let mut ring: Vec<(f64, usize)> = anchors.into_iter().map(|i| ((course.anchor(i) - shift).rem_euclid(1.0), i)).collect();
        ring.sort_by(|x, y| x.0.total_cmp(&y.0));
        Self(ring)
    }

    /// The anchor nearest position `u` and how far off it is. Of two equally near, the one after
    /// `u` when `ahead`, else the one before.
    fn nearest(&self, u: f64, ahead: bool) -> Option<(usize, f64)> {
        let n = self.0.len();
        let u = u.rem_euclid(1.0);
        let i = self.0.partition_point(|e| e.0 < u);
        let next = self.0.get(i.checked_rem(n)?)?;
        let prev = self.0.get((i + n - 1) % n)?;
        let (on, back) = ((next.0 - u).rem_euclid(1.0), (u - prev.0).rem_euclid(1.0));
        let next_wins = if (on - back).abs() <= 1e-6 { ahead } else { on < back };
        Some(if next_wins { (next.1, on) } else { (prev.1, back) })
    }
}

/// What the first contour's first anchor pairs with: an anchor of the second contour, or the split
/// of it at this place in [`Walk::splits`].
#[derive(Clone, Copy)]
enum Partner {
    Anchor(usize),
    Split(usize),
}

/// A part of both contours between two places that pair up: the anchors inside it and the positions
/// of its ends, for each contour. Anchors and positions count on past a contour's last anchor.
struct Span {
    anchors: [std::ops::Range<usize>; 2],
    ends: [(f64, f64); 2],
}

/// Pairs the anchors and splits of two contours, going once round both.
struct Walk<'a> {
    course: [Course<'a>; 2],
    /// The splits of each contour so far, with segments that count on past its last one.
    splits: [Vec<(usize, f64)>; 2],
    first: Partner,
}

impl<'a> Walk<'a> {
    fn new(a: Course<'a>, b: Course<'a>) -> Self {
        Self { course: [a, b], splits: [vec![], vec![]], first: Partner::Anchor(0) }
    }

    /// The anchors of both contours that pair up before any other place, in order along both:
    /// their first anchors when `picked`, then the corners nearest each other, then those nearest
    /// each other among the corners left between two pairs.
    fn knots(&self, shift: f64, picked: bool) -> Vec<(usize, usize)> {
        let [a, b] = &self.course;
        let corners = [a.corners(), b.corners()];
        let mut kept = self.first_knots(&corners, shift, picked);
        for _ in 0..CORNER_ROUNDS {
            let mut more: Vec<(usize, usize)> = self
                .between(&kept)
                .into_iter()
                .flat_map(|(from, to)| self.corners_between(&corners, shift, from, to))
                .map(|(i, j)| (i % a.len(), j % b.len()))
                .collect();
            if more.is_empty() {
                break;
            }
            kept.append(&mut more);
            kept.sort_unstable();
        }
        kept
    }

    /// The pairs `knots` followed round both contours: each with the next, the last with the
    /// first. Anchors count on past a contour's last one.
    fn between(&self, knots: &[(usize, usize)]) -> Vec<((usize, usize), (usize, usize))> {
        let [na, nb] = [0, 1].map(|side: usize| self.course[side].len());
        let Some(&(i, j)) = knots.first() else { return vec![] };
        let onward = knots.iter().map(|&(i1, j1)| (i1, j + (j1 + nb - j) % nb));
        onward.clone().zip(onward.skip(1).chain([(i + na, j + nb)])).collect()
    }

    /// The corners between two neighboring pairs that are each other's nearest, in order.
    fn corners_between(&self, corners: &[Vec<usize>; 2], shift: f64, from: (usize, usize), to: (usize, usize)) -> Vec<(usize, usize)> {
        let [a, b] = &self.course;
        // The corners of a contour after anchor `from` and before `to`, by how far on they lie.
        let inside = |course: &Course, corners: &[usize], from: usize, to: usize| -> Vec<(f64, usize)> {
            let n = course.len();
            let turn = |k: usize| {
                let (low, high) = ((from + 1).saturating_sub(k * n), to.saturating_sub(k * n));
                let range = corners.partition_point(|&c| c < low)..corners.partition_point(|&c| c < high);
                corners.get(range).unwrap_or_default().iter().map(move |c| c + k * n)
            };
            (0..3).flat_map(turn).map(|i| (course.anchor(i) - course.anchor(from), i)).collect()
        };
        let (ca, cb) = (inside(a, &corners[0], from.0, to.0), inside(b, &corners[1], from.1, to.1));
        // The second contour's positions are read from its own pair, which may lie a little on
        // from the first contour's.
        let lead = (b.anchor(from.1) - a.anchor(from.0) - shift + 0.5).rem_euclid(1.0) - 0.5;
        let nearest = |list: &[(f64, usize)], u: f64, ahead: bool| -> Option<(f64, usize)> {
            let i = list.partition_point(|e| e.0 < u);
            match (i.checked_sub(1).and_then(|k| list.get(k)), list.get(i)) {
                (Some(prev), Some(next)) => {
                    let (back, on) = (u - prev.0, next.0 - u);
                    let next_wins = if (on - back).abs() <= 1e-6 { ahead } else { on < back };
                    Some(if next_wins { *next } else { *prev })
                }
                (prev, next) => prev.or(next).copied(),
            }
        };
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for &(u, i) in &ca {
            let Some((v, j)) = nearest(&cb, u - lead, true).filter(|n| (n.0 + lead - u).abs() <= CORNER_REACH) else { continue };
            if nearest(&ca, v + lead, false).is_some_and(|k| k.1 == i) && pairs.last().is_none_or(|last| j > last.1) {
                pairs.push((i, j));
            }
        }
        pairs
    }

    /// The first anchors when `picked`, then the corners of both contours that are each other's
    /// nearest all the way round.
    fn first_knots(&self, corners: &[Vec<usize>; 2], shift: f64, picked: bool) -> Vec<(usize, usize)> {
        let [a, b] = &self.course;
        let (ra, rb) = (Ring::new(a, 0.0, corners[0].iter().copied()), Ring::new(b, shift, corners[1].iter().copied()));
        let mut found: Vec<(usize, usize)> = picked.then_some((0, 0)).into_iter().collect();
        let mut pairs: Vec<(usize, usize)> =
            ra.0.iter()
                .filter_map(|&(u, i)| {
                    let (j, off) = rb.nearest(u, true)?;
                    let back = ra.nearest(b.anchor(j) - shift, false)?;
                    (off <= CORNER_REACH && back.0 == i).then_some((i, j))
                })
                .collect();
        pairs.sort_unstable();
        found.extend(pairs);
        // Both contours must meet the pairs in the same order.
        let mut kept: Vec<(usize, usize)> = Vec::with_capacity(found.len());
        for (i, j) in found {
            let on = |j: usize, from: usize| (j + b.len() - from) % b.len();
            if kept.first().zip(kept.last()).is_none_or(|(first, last)| i > last.0 && on(j, first.1) > on(last.1, first.1)) {
                kept.push((i, j));
            }
        }
        kept
    }

    fn run(mut self, shift: f64, picked: bool) -> ContourMatch {
        let knots = self.knots(shift, picked);
        if let Some(&(i, j)) = knots.first() {
            if i == 0 {
                self.first = Partner::Anchor(j);
            }
            for (from, to) in self.between(&knots) {
                let [a, b] = &self.course;
                let ends = [(a.anchor(from.0), a.anchor(to.0)), (b.anchor(from.1), b.anchor(to.1))];
                self.span(Span { anchors: [from.0 + 1..to.0, from.1 + 1..to.1], ends }, false);
            }
        } else {
            let [na, nb] = [0, 1].map(|side: usize| self.course[side].len());
            let (ua, ub) = (self.course[0].anchor(0), self.course[1].anchor(0));
            let (ra, rb) = (Ring::new(&self.course[0], 0.0, 0..na), Ring::new(&self.course[1], shift, 0..nb));
            let mutual = |j: usize| ra.nearest(self.course[1].anchor(j) - shift, false).is_some_and(|n| n.0 == 0);
            let near = rb.nearest(ua, true).filter(|n| n.1 <= JOIN && mutual(n.0));
            let (at, inside) = if let Some((j, _)) = near {
                // The first anchor pairs with an anchor that may lie a little off its position.
                // The others still count from the position itself.
                self.first = Partner::Anchor(j);
                let off = (ua + shift - self.course[1].anchor(j) + 0.5).rem_euclid(1.0) - 0.5;
                (self.course[1].anchor(j) + off, j + 1..j + nb)
            } else {
                // The first anchor pairs with a place between two anchors of the second contour.
                let at = ub + (ua + shift - ub).rem_euclid(1.0);
                let seg = (1..nb).take_while(|&j| self.course[1].anchor(j) <= at).last().unwrap_or(0);
                self.split(1, seg, at);
                self.first = Partner::Split(0);
                (at, seg + 1..seg + nb + 1)
            };
            self.span(Span { anchors: [1..na, inside], ends: [(ua, ua + 1.0), (at, at + 1.0)] }, true);
        }
        self.finish()
    }

    /// Split contour `side` on segment `seg` at position `u`, no earlier than its last split.
    fn split(&mut self, side: usize, seg: usize, u: f64) {
        let t = self.course[side].parameter(seg, u);
        let last = self.splits[side].last().filter(|s| s.0 == seg).map_or(0.0, |s| s.1);
        self.splits[side].push((seg, t.max(last)));
    }

    /// Pair the anchors inside a span, in order: two within [`JOIN`] of each other that are each
    /// other's nearest, else the earlier one with a split of the other contour. When `cyclic`,
    /// anchors across the ends of the span also count as neighbors.
    fn span(&mut self, span: Span, cyclic: bool) {
        let Span { anchors, ends } = span;
        let size = ends.iter().map(|e| e.1 - e.0).fold(0.0, f64::max);
        // How far through the span anchor `i` lies, by its place in order on a contour that does
        // not move on there. On a full turn, keep positions beyond the ends for the neighbors.
        let through = |side: usize, i: usize, course: &Course| -> Option<f64> {
            let ((lo, hi), range) = (ends[side], &anchors[side]);
            (cyclic || range.contains(&i)).then(|| {
                if hi - lo > 1e-12 {
                    let f = (course.anchor(i) - lo) / (hi - lo);
                    if cyclic { f } else { f.clamp(0.0, 1.0) }
                } else {
                    (i + 1 - range.start) as f64 / (range.len() + 1) as f64
                }
            })
        };
        // Compare both neighbors, including those already passed. As on a ring, ties across the
        // target favor the anchor after it on the second contour and before it on the first.
        let nearest = |side: usize, i: usize, here: f64, target: f64, course: &Course| {
            [i - 1, i + 1].into_iter().all(|k| {
                through(side, k, course).is_none_or(|n| {
                    let (off, other) = ((here - target).abs(), (n - target).abs());
                    if (here < target) != (n < target) && (off - other).abs() <= 1e-6 { (here > n) == (side == 1) } else { off <= other }
                })
            })
        };
        let place = |side: usize, f: f64| ends[side].0 + (ends[side].1 - ends[side].0) * f;
        let (mut i, mut j) = (anchors[0].start, anchors[1].start);
        loop {
            let fa = through(0, i, &self.course[0]).filter(|_| anchors[0].contains(&i));
            let fb = through(1, j, &self.course[1]).filter(|_| anchors[1].contains(&j));
            let from_a = match (fa, fb) {
                (None, None) => return,
                (Some(a), Some(b)) => {
                    let off = (a - b).abs();
                    if off * size <= JOIN && nearest(0, i, a, b, &self.course[0]) && nearest(1, j, b, a, &self.course[1]) {
                        if i == self.course[0].len() {
                            self.first = Partner::Anchor(j);
                        }
                        (i, j) = (i + 1, j + 1);
                        continue;
                    }
                    (a <= b).then_some(a)
                }
                (a, None) => a,
                (None, _) => None,
            };
            if let Some(a) = from_a {
                if i == self.course[0].len() {
                    self.first = Partner::Split(self.splits[1].len());
                }
                self.split(1, j - 1, place(1, a));
                i += 1;
            } else if let Some(b) = fb {
                self.split(0, i - 1, place(0, b));
                j += 1;
            }
        }
    }

    /// The splits in order from each contour's first anchor, and where the first contour's first
    /// anchor pairs on the second.
    fn finish(self) -> ContourMatch {
        // Splits past a contour's last segment lie on its first ones.
        let wrapped = |side: usize| {
            let (n, list) = (self.course[side].len(), &self.splits[side]);
            let past = list.partition_point(|s| s.0 < n);
            let (on, round) = list.split_at(past);
            let mut splits: Vec<BlendSplit> = Vec::with_capacity(list.len());
            for &(seg, at) in round.iter().chain(on) {
                let segment = u32::try_from(seg % n).unwrap_or(u32::MAX);
                // The two ends of the walk can meet on one segment, a rounding error out of order.
                let last = splits.last().filter(|s| s.segment == segment).map_or(0.0, |s| s.at);
                splits.push(BlendSplit { segment, at: at.max(last) });
            }
            (splits, past)
        };
        let ((a, _), (b, past)) = (wrapped(0), wrapped(1));
        let nb = self.course[1].len();
        let start = match self.first {
            Partner::Anchor(j) => j % nb + b.iter().filter(|s| (s.segment as usize) < j % nb).count(),
            Partner::Split(k) => {
                let place = if k < past { b.len() - past + k } else { k - past };
                self.splits[1].get(k).map_or(0, |s| s.0 % nb + 1 + place)
            }
        };
        ContourMatch { splits: [a, b], start }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::PathPair;
    use craft_geom::{Affine, PathData, Rect, shapes};

    fn disk(cx: f64, r: f64) -> Rect {
        Rect::new(cx - r, -r, cx + r, r)
    }

    /// The direction of `p` from `center`, in degrees counterclockwise on screen from the right.
    fn direction(p: Point, center: Point) -> f64 {
        (center.y - p.y).atan2(p.x - center.x).to_degrees()
    }

    /// The angle between two directions, from 0 to 180 degrees.
    fn between(a: f64, b: f64) -> f64 {
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d)
    }

    fn polygon(center: Point, radii: &[f64], first: f64) -> PathData {
        let step = TAU / radii.len() as f64;
        let at = |(i, r): (usize, &f64)| center + Vec2::from_angle(first.to_radians() + i as f64 * step) * *r;
        PathData::single(SubPath::polyline(&radii.iter().enumerate().map(at).collect::<Vec<_>>(), true))
    }

    fn star(center: Point, first: f64) -> PathData {
        polygon(center, &[100.0, 40.0].repeat(5), first)
    }

    /// Whether the outline of closed path `p` crosses itself.
    fn crosses_itself(p: &PathData) -> bool {
        let pts = samples(&p.subpaths[0]).unwrap();
        let n = pts.len() - 1;
        let side = |a: Point, b: Point, c: Point| (b - a).cross(c - a);
        let cross = |i: usize, j: usize| {
            let (a, b, c, d) = (pts[i], pts[i + 1], pts[j], pts[j + 1]);
            side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
        };
        (0..n).any(|i| (i + 2..n).any(|j| cross(i, j)))
    }

    fn assert_steps_do_not_cross(pair: &PathPair, name: &str) {
        for t in [0.25, 0.5, 0.75] {
            assert!(!crosses_itself(&pair.at(t)), "{name}: the step at {t} crosses itself");
        }
    }

    /// Every anchor of a pie blended to a circle moves to a place in nearly its own direction, and
    /// the pie's center to the middle of its mouth, wherever the mouth lies against the circle's
    /// anchors and whichever shape comes first.
    #[test]
    fn a_pie_blended_to_a_circle_keeps_its_mouth_in_place() {
        let circle = shapes::ellipse(disk(400.0, 80.0));
        for (start, end, mouth) in [(30.0, 330.0, 0.0), (200.0, 160.0, 180.0), (75.0, 15.0, 45.0), (120.0, 60.0, 90.0)] {
            let pie = shapes::ellipse_pie(disk(0.0, 100.0), start, end);
            for pie_first in [true, false] {
                let name = format!("pie {start} to {end}, first: {pie_first}");
                let pair = if pie_first { PathPair::new(&pie, &circle, (None, None)) } else { PathPair::new(&circle, &pie, (None, None)) };
                let (p, c) = if pie_first { (&pair.a[0], &pair.b[0]) } else { (&pair.b[0], &pair.a[0]) };
                assert_eq!(p.anchors.len(), c.anchors.len(), "{name}");
                let mut centers = 0;
                for (x, y) in p.anchors.iter().zip(&c.anchors) {
                    let on_circle = direction(y.p, Point::new(400.0, 0.0));
                    if x.p.to_vec2().hypot() < 1e-6 {
                        centers += 1;
                        assert!(between(on_circle, mouth) < 1.0, "{name}: the center goes to {on_circle}");
                    } else if (x.p.to_vec2().hypot() - 100.0).abs() < 1.0 {
                        let on_pie = direction(x.p, Point::ZERO);
                        assert!(between(on_circle, on_pie) < 12.0, "{name}: {on_pie} goes to {on_circle}");
                    }
                }
                assert_eq!(centers, 1, "{name}");
                assert_steps_do_not_cross(&pair, &name);
            }
        }
    }

    /// A semicircle has as many drawn anchors as a circle, but its diameter ends and
    /// the middle of its mouth occupy different angular positions around its area centroid.
    #[test]
    fn equal_count_semicircle_blends_without_pulling_its_mouth_sideways() {
        let radius = 100.0;
        let circle = shapes::ellipse(disk(0.0, radius));
        for start in [45.0_f64, 0.0] {
            let pie = shapes::ellipse_pie(disk(0.0, radius), start, start + 180.0);
            let mouth = Vec2::new(start.to_radians().sin(), start.to_radians().cos());
            assert_eq!(pie.subpaths[0].anchors.len(), 4);
            assert_eq!(circle.subpaths[0].anchors.len(), 4);
            assert!(pie.subpaths[0].closed && circle.subpaths[0].closed);
            let ends: Vec<_> = pie.subpaths[0]
                .anchors
                .iter()
                .filter(|a| a.p.to_vec2().hypot() > 0.9 * radius && a.p.to_vec2().dot(mouth).abs() < 1e-6)
                .map(|a| a.p)
                .collect();
            assert_eq!(ends.len(), 2, "the fixture has two diameter ends");
            for first in 0..4 {
                let (mut pie, mut circle) = (pie.clone(), circle.clone());
                pie.subpaths[0].anchors.rotate_left(first);
                circle.subpaths[0].anchors.rotate_left((first + 1) % 4);
                for pie_first in [true, false] {
                    let name = format!("semicircle at {start}, start {first}, pie first {pie_first}");
                    let pair = if pie_first { PathPair::new(&pie, &circle, (None, None)) } else { PathPair::new(&circle, &pie, (None, None)) };
                    let key = pair.at(if pie_first { 0.0 } else { 1.0 });
                    let index = |p: Point| key.subpaths[0].anchors.iter().position(|a| a.p.distance(p) < 1e-6).unwrap();
                    let middle = index(Point::ZERO);
                    let tips = [index(ends[0]), index(ends[1])];
                    for toward_circle in [0.25, 0.5, 0.75] {
                        let step = pair.at(if pie_first { toward_circle } else { 1.0 - toward_circle });
                        let anchors = &step.subpaths[0].anchors;
                        let p = anchors[middle].p.to_vec2();
                        // Both keys are symmetric about the mouth axis. Its middle should
                        // move along that axis as the circle fills the missing half.
                        assert!(p.cross(mouth).abs() < 0.05 * radius * toward_circle, "{name}: mouth moves sideways at {toward_circle}: {p:?}");
                        assert!(p.dot(mouth) > 0.9 * radius * toward_circle, "{name}: mouth opens outward");
                        // The diameter ends lie toward the mouth from the pie's area centroid.
                        // Their corresponding circle points should make substantial progress
                        // into the missing half, rather than pulling one side around the arc.
                        for tip in tips {
                            assert!(
                                anchors[tip].p.to_vec2().dot(mouth) > 0.15 * radius * toward_circle,
                                "{name}: diameter end at {toward_circle}: {:?}",
                                anchors[tip].p
                            );
                        }
                        assert!(!crosses_itself(&step), "{name}: crossing at {toward_circle}");
                    }
                }
            }
        }
    }

    /// Centered squares grow into circles without collapsing or crossing, including when
    /// their corners already face the circle's anchors.
    #[test]
    fn equal_count_squares_blend_to_circles_without_collapsing() {
        let circle = shapes::ellipse(disk(0.0, 100.0));
        for first in [0.0, 45.0] {
            let square = polygon(Point::ZERO, &[100.0; 4], first);
            assert_eq!(square.subpaths[0].anchors.len(), 4);
            assert_eq!(circle.subpaths[0].anchors.len(), 4);
            let square_area = square.subpaths[0].area().abs();
            let circle_area = circle.subpaths[0].area().abs();
            for square_first in [true, false] {
                let pair = if square_first { PathPair::new(&square, &circle, (None, None)) } else { PathPair::new(&circle, &square, (None, None)) };
                for t in [0.25, 0.5, 0.75] {
                    let step = pair.at(t);
                    let area = step.subpaths[0].area().abs();
                    assert!(area > 0.9 * square_area && area < circle_area, "square at {first}, t {t}: area {area}");
                    assert!(!crosses_itself(&step), "square at {first}, t {t}");
                    if first == 0.0 {
                        // Both outlines already reach the same four cardinal extrema.
                        let bounds = step.bounds().unwrap();
                        let key_bounds = circle.bounds().unwrap();
                        assert!(bounds.width() > 0.99 * key_bounds.width() && bounds.height() > 0.99 * key_bounds.height());
                    }
                }
            }
        }
    }

    /// Polygons with the same number of sides keep one anchor per vertex however slightly each
    /// vertex turns. A vertex of a 24-sided one turns by exactly [`CORNER_TURN`].
    #[test]
    fn equal_count_polygons_keep_their_vertices() {
        for sides in [5, 23, 24, 30, 200] {
            let half_side = 180.0 / sides as f64;
            let a = polygon(Point::ZERO, &vec![100.0; sides], 0.0);
            let b = polygon(Point::new(400.0, 0.0), &vec![80.0; sides], half_side);
            assert_eq!(match_contours(&a.subpaths[0], &b.subpaths[0], false), None, "{sides} sides");
            let pair = PathPair::new(&a, &b, (None, None));
            assert_eq!((pair.a[0].anchors.len(), pair.b[0].anchors.len()), (sides, sides), "{sides} sides");
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                let off = between(direction(x.p, Point::ZERO), direction(y.p, Point::new(400.0, 0.0)));
                assert!(off < half_side + 1e-6, "{sides} sides: a vertex turns by {off}");
            }
        }
        // An anchor part way along a side is no vertex, so it goes to a place of its own.
        let mut square = polygon(Point::ZERO, &[100.0; 4], 45.0);
        square.subpaths[0].insert_anchor(0, 0.5);
        let pentagon = polygon(Point::new(400.0, 0.0), &[80.0; 5], 0.0);
        assert!(match_contours(&square.subpaths[0], &pentagon.subpaths[0], false).is_some());
    }

    #[test]
    fn equal_count_picked_starts_pair_in_intermediate_steps() {
        let pie = shapes::ellipse_pie(disk(0.0, 100.0), 0.0, 180.0);
        let circle = shapes::ellipse(disk(400.0, 80.0));
        assert_eq!(pie.subpaths[0].anchors.len(), 4);
        assert_eq!(circle.subpaths[0].anchors.len(), 4);
        for picks in [(Some(2), Some(1)), (None, Some(2)), (Some(3), None)] {
            let pair = PathPair::new(&pie, &circle, picks);
            let a = pie.subpaths[0].anchors[picks.0.unwrap_or(0)].p;
            let b = circle.subpaths[0].anchors[picks.1.unwrap_or(0)].p;
            for t in [0.25, 0.5, 0.75] {
                let step = pair.at(t);
                assert!(step.subpaths[0].anchors[0].p.distance(a.lerp(b, t)) < 1e-6, "picked starts {picks:?} at {t}");
            }
        }
    }

    /// Two pies with a different number of arc pieces pair center to center and edge to edge.
    #[test]
    fn pies_of_different_spans_pair_their_mouths() {
        let (a, b) = (shapes::ellipse_pie(disk(0.0, 100.0), 30.0, 330.0), shapes::ellipse_pie(disk(400.0, 100.0), 80.0, 300.0));
        assert_ne!(a.subpaths[0].anchors.len(), b.subpaths[0].anchors.len());
        let pair = PathPair::new(&a, &b, (None, None));
        let (last_a, last_b) = (a.subpaths[0].anchors.len() - 1, b.subpaths[0].anchors.len() - 1);
        for (i, j) in [(0, 0), (1, 1), (last_a, last_b)] {
            let (from, to) = (a.subpaths[0].anchors[i].p, b.subpaths[0].anchors[j].p);
            let got = pair.a[0].anchors.iter().position(|x| x.p.distance(from) < 1e-9).map(|k| pair.b[0].anchors[k].p);
            assert!(got.is_some_and(|p| p.distance(to) < 1e-9), "anchor {i} goes to {got:?}, not {to:?}");
        }
        assert_steps_do_not_cross(&pair, "pies");
    }

    /// A star's points move straight out to a circle, not round it.
    #[test]
    fn a_star_blended_to_a_circle_does_not_turn() {
        let center = Point::new(400.0, 0.0);
        for first in [0.0, 17.0, 40.0] {
            let pair = PathPair::new(&star(Point::ZERO, first), &shapes::ellipse(disk(400.0, 80.0)), (None, None));
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                let off = between(direction(x.p, Point::ZERO), direction(y.p, center));
                assert!(off < 360.0 * JOIN + 1e-6, "star at {first}: an anchor turns by {off}");
            }
            assert_steps_do_not_cross(&pair, "star");
        }
    }

    /// The four corners of a square go to the nearest corners of a hexagon, whose other two meet
    /// the square's sides. The hexagon gains no anchors.
    #[test]
    fn corners_pair_with_the_nearest_corners() {
        let square = polygon(Point::ZERO, &[100.0; 4], 45.0);
        let hexagon = polygon(Point::new(400.0, 0.0), &[90.0; 6], 0.0);
        let m = match_contours(&square.subpaths[0], &hexagon.subpaths[0], false).unwrap();
        assert_eq!(m.splits[0].iter().map(|s| s.segment).collect::<Vec<_>>(), [1, 3]);
        assert!(m.splits[0].iter().all(|s| (s.at - 0.5).abs() < 1e-6), "{:?}", m.splits[0]);
        assert!(m.splits[1].is_empty());
        assert_eq!(m.start, 1);
    }

    /// A rectangle blended to a pie: steps stay simple outlines.
    #[test]
    fn a_rectangle_blended_to_a_pie_does_not_cross_itself() {
        let pie = shapes::ellipse_pie(disk(300.0, 100.0), 30.0, 330.0);
        for (w, h) in [(80.0, 80.0), (200.0, 40.0), (30.0, 160.0)] {
            let pair = PathPair::new(&shapes::rectangle(Rect::new(0.0, 0.0, w, h)), &pie, (None, None));
            assert_steps_do_not_cross(&pair, &format!("{w} by {h}"));
        }
    }

    /// A picked anchor pairs with the other key's picked anchor, or its first one, and the other
    /// anchors keep their distance round both outlines from there.
    #[test]
    fn picked_anchors_pair_up() {
        let (a, b) = (star(Point::ZERO, 0.0), shapes::ellipse(disk(400.0, 80.0)));
        let (pa, pb) = (&a.subpaths[0].anchors, &b.subpaths[0].anchors);
        for picks in [(Some(4), Some(3)), (None, Some(1)), (Some(6), None)] {
            let pair = PathPair::new(&a, &b, picks);
            let (x, y) = (&pair.a[0].anchors, &pair.b[0].anchors);
            assert!(x[0].p.distance(pa[picks.0.unwrap_or(0)].p) < 1e-9 && y[0].p.distance(pb[picks.1.unwrap_or(0)].p) < 1e-9, "{picks:?}");
            let turned = |i: usize| direction(x[i].p, Point::ZERO) - direction(y[i].p, Point::new(400.0, 0.0));
            for i in 1..x.len() {
                assert!(between(turned(i), turned(0)) < 360.0 * JOIN + 1e-6, "{picks:?}: anchor {i}");
            }
        }
    }

    /// The letter C as a polygon, which is not seen whole from any one point.
    fn letter_c() -> SubPath {
        let pts = [(0.0, 0.0), (90.0, 0.0), (90.0, 20.0), (20.0, 20.0), (20.0, 100.0), (90.0, 100.0), (90.0, 120.0), (0.0, 120.0)];
        SubPath::polyline(&pts.map(|(x, y)| Point::new(x, y)), true)
    }

    /// A contour that turns back round its centroid is matched by length: an outline blended to
    /// itself moved, with an extra anchor and another start, or drawn the other way round, only
    /// moves.
    #[test]
    fn an_outline_that_turns_back_matches_its_own_copy() {
        let c = letter_c();
        assert!(Course::by_angle(&c, &samples(&c).unwrap()).is_none());
        for (start, reversed) in [(0, false), (3, false), (6, false), (2, true)] {
            let mut copy = c.clone();
            copy.insert_anchor(4, 0.3);
            copy.anchors.rotate_left(start);
            if reversed {
                copy.reverse();
            }
            let moved = PathData::single(copy).transformed(Affine::translate((300.0, 10.0)));
            let pair = PathPair::new(&PathData::single(c.clone()), &moved, (None, None));
            assert_eq!(pair.a[0].anchors.len(), 9, "start {start}: only the extra anchor is added");
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                assert!((y.p - x.p - Vec2::new(300.0, 10.0)).hypot() < 1e-6, "start {start}: {:?} goes to {:?}", x.p, y.p);
            }
        }
    }

    /// A rounded C with no corners keeps its places when blended to a copy with an extra anchor.
    #[test]
    fn a_smooth_outline_that_turns_back_matches_its_own_copy() {
        let polygon = letter_c();
        let n = polygon.anchors.len();
        let mut anchors = Vec::new();
        for i in 0..n {
            let p = polygon.anchors[i].p;
            let before = p.lerp(polygon.anchors[(i + n - 1) % n].p, 0.2);
            let after = p.lerp(polygon.anchors[(i + 1) % n].p, 0.2);
            anchors.push(Anchor { p: before, h_in: before, h_out: before.lerp(p, 2.0 / 3.0), kind: AnchorKind::Smooth });
            anchors.push(Anchor { p: after, h_in: after.lerp(p, 2.0 / 3.0), h_out: after, kind: AnchorKind::Smooth });
        }
        let c = SubPath::new(anchors, true);
        let mut copy = c.clone();
        // Split a straight segment so that the sampled contour length stays the same.
        let extra = copy.insert_anchor(1, 0.37);
        copy.anchors[extra].kind = AnchorKind::Smooth;
        for sp in [&c, &copy] {
            let pts = samples(sp).unwrap();
            assert!(Course::by_angle(sp, &pts).is_none());
            assert!(Course::by_length(sp, &pts).unwrap().corners().is_empty());
        }
        for start in [1, 3, 6, 11] {
            let mut copy = copy.clone();
            copy.anchors.rotate_left(start);
            let moved = PathData::single(copy).transformed(Affine::translate((300.0, 10.0)));
            let pair = PathPair::new(&PathData::single(c.clone()), &moved, (None, None));
            assert_eq!(pair.a[0].anchors.len(), c.anchors.len() + 1);
            assert_eq!(pair.b[0].anchors.len(), pair.a[0].anchors.len());
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                let off = (y.p - x.p - Vec2::new(300.0, 10.0)).hypot();
                assert!(off < 0.01, "start {start}: a place is off by {off} pt, expected less than 0.01 pt");
            }
        }
    }

    /// Scaling both contours keeps their match.
    #[test]
    fn a_scaled_pair_matches_the_same_way() {
        let pairs = [
            (shapes::ellipse_pie(disk(0.0, 100.0), 75.0, 15.0), shapes::ellipse(disk(400.0, 80.0))),
            (PathData::single(letter_c()), shapes::ellipse_pie(disk(400.0, 80.0), 30.0, 330.0)),
        ];
        for (a, b) in pairs {
            let at = |k: f64| {
                let [a, b] = [&a, &b].map(|p| p.transformed(Affine::translate((7.3, -2.1)) * Affine::scale(k)));
                match_contours(&a.subpaths[0], &b.subpaths[0], false).unwrap()
            };
            let want = at(1.0);
            for k in [0.004, 0.37, 1.9, 700.0] {
                let got = at(k);
                assert_eq!(got.start, want.start, "scale {k}");
                for (g, w) in got.splits.iter().flatten().zip(want.splits.iter().flatten()) {
                    assert!(g.segment == w.segment && (g.at - w.at).abs() < 1e-6, "scale {k}: {g:?} against {w:?}");
                }
            }
        }
    }

    /// Splitting a contour leaves its outline where it was, also where two splits share a place or
    /// lie at a segment's end.
    #[test]
    fn splits_keep_the_outline() {
        let circle = shapes::ellipse(disk(0.0, 100.0)).subpaths[0].clone();
        let split = |segment, at| BlendSplit { segment, at };
        let splits = [split(0, 0.0), split(1, 0.25), split(1, 0.25), split(1, 0.8), split(3, 1.0)];
        let mut sp = circle.clone();
        split_contour(&mut sp, &splits);
        assert_eq!(sp.anchors.len(), 9);
        for (at, s) in [1, 3, 4, 5, 8].into_iter().zip(&splits) {
            assert!(sp.anchors[at].p.distance(circle.segment(s.segment as usize).eval(s.at)) < 1e-9, "anchor {at}");
        }
        for i in 0..9 {
            for k in 0..=8 {
                let r = sp.segment(i).eval(k as f64 / 8.0).to_vec2().hypot();
                assert!((r - 100.0).abs() < 0.05, "segment {i} leaves the circle: {r}");
            }
        }
    }

    /// Several splits of one straight side lie where each is measured along the whole side.
    #[test]
    fn several_splits_of_a_straight_side_lie_where_they_are_measured() {
        let square = polygon(Point::ZERO, &[100.0; 4], 45.0).subpaths[0].clone();
        let mut sp = square.clone();
        let splits = [0.25, 0.5, 0.75].map(|at| BlendSplit { segment: 3, at });
        split_contour(&mut sp, &splits);
        for (a, s) in sp.anchors.iter().skip(4).zip(&splits) {
            assert!(a.p.distance(square.segment(3).eval(s.at)) < 1e-9, "{:?}", a.p);
        }
        let ring = shapes::ellipse_with_anchors(disk(400.0, 80.0), 16);
        let pair = PathPair::new(&PathData::single(square), &ring, (None, None));
        for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
            let off = between(direction(x.p, Point::ZERO), direction(y.p, Point::new(400.0, 0.0)));
            assert!(off < 360.0 * JOIN + 1e-6, "{:?} turns by {off}", x.p);
        }
    }

    /// Stored splits are used only up to the counts a fresh match can have.
    #[test]
    fn stored_splits_past_the_limits_do_not_fit() {
        let split = |count: usize| vec![BlendSplit { segment: 0, at: 0.5 }; count];
        assert!(fits(&[split(3), split(4)], 0, [5, 4]));
        assert!(!fits(&[split(5), split(6)], 0, [5, 4]), "more splits than the other contour has anchors");
        assert!(!fits(&[split(0), split(1)], 0, [MAX_ANCHORS + 1, MAX_ANCHORS]));
    }

    /// A contour with too many anchors, with no size, or with a coordinate that is not a number is
    /// not matched by position, and its blend still pairs every anchor.
    #[test]
    fn contours_that_cannot_be_matched_by_position_still_blend() {
        let square = polygon(Point::ZERO, &[100.0; 4], 45.0);
        let many = polygon(Point::ZERO, &vec![100.0; MAX_ANCHORS + 1], 0.0);
        let line = PathData::single(SubPath::polyline(&[Point::ZERO, Point::ZERO, Point::ZERO], true));
        let mut bad = polygon(Point::ZERO, &[100.0; 3], 0.0);
        bad.subpaths[0].anchors[1].p.x = f64::NAN;
        for (name, other) in [("many", many), ("no size", line), ("not a number", bad)] {
            assert_eq!(match_contours(&square.subpaths[0], &other.subpaths[0], false), None, "{name}");
            let pair = PathPair::new(&square, &other, (None, None));
            let most = other.subpaths[0].anchors.len().max(4);
            assert_eq!((pair.a[0].anchors.len(), pair.b[0].anchors.len()), (most, most), "{name}");
        }
    }

    /// A figure eight encloses no area on balance and is matched by length.
    #[test]
    fn a_contour_without_area_is_matched_by_length() {
        let eight = [(0.0, 0.0), (100.0, 100.0), (100.0, 0.0), (0.0, 100.0)].map(|(x, y)| Point::new(x, y));
        let eight = PathData::single(SubPath::polyline(&eight, true));
        let pts = samples(&eight.subpaths[0]).unwrap();
        assert!(Course::by_angle(&eight.subpaths[0], &pts).is_none() && Course::by_length(&eight.subpaths[0], &pts).is_some());
        let mut copy = eight.clone();
        copy.subpaths[0].insert_anchor(1, 0.4);
        let pair = PathPair::new(&eight, &copy.transformed(Affine::translate((300.0, 0.0))), (None, None));
        assert_eq!(pair.a[0].anchors.len(), 5);
        for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
            assert!((y.p - x.p - Vec2::new(300.0, 0.0)).hypot() < 1e-6, "{:?} goes to {:?}", x.p, y.p);
        }
    }

    /// Which anchor either contour starts from does not change which places pair up.
    #[test]
    fn the_first_anchors_do_not_change_the_pairs() {
        // An anchor close before one that both circles have.
        let mut close = shapes::ellipse(disk(0.0, 100.0));
        close.subpaths[0].insert_anchor(1, 0.97);
        // Both circles have an extra anchor after a shared anchor, but the two extra anchors
        // are not each other's nearest. Another anchor of the second circle makes the counts differ.
        let mut clustered = [shapes::ellipse(disk(0.0, 100.0)), shapes::ellipse(disk(400.0, 80.0))];
        clustered[1].subpaths[0].insert_anchor(2, 0.5);
        clustered[0].subpaths[0].insert_anchor(1, 0.012);
        clustered[1].subpaths[0].insert_anchor(1, 0.034);
        let [a, b] = clustered;
        let shapes = [
            (close, shapes::ellipse(disk(400.0, 80.0))),
            (a, b),
            (star(Point::ZERO, 17.0), shapes::ellipse(disk(400.0, 80.0))),
            (polygon(Point::ZERO, &[100.0; 4], 45.0), polygon(Point::new(400.0, 0.0), &[90.0; 7], 5.0)),
        ];
        for (a, b) in shapes {
            let places = |i: usize, j: usize| {
                let (mut a, mut b) = (a.clone(), b.clone());
                a.subpaths[0].anchors.rotate_left(i);
                b.subpaths[0].anchors.rotate_left(j);
                let pair = PathPair::new(&a, &b, (None, None));
                assert_eq!(pair.a[0].anchors[0].p, a.subpaths[0].anchors[0].p, "the first key keeps its start");
                pair.a[0].anchors.iter().zip(&pair.b[0].anchors).map(|(x, y)| (x.p, y.p)).collect::<Vec<_>>()
            };
            let want = places(0, 0);
            for i in 0..a.subpaths[0].anchors.len() {
                for j in 0..b.subpaths[0].anchors.len() {
                    let got = places(i, j);
                    assert_eq!(got.len(), want.len(), "starts {i} and {j}");
                    for (p, q) in &want {
                        let off = got.iter().map(|(x, y)| x.distance(*p) + y.distance(*q)).fold(f64::MAX, f64::min);
                        assert!(off < 1e-6, "starts {i} and {j}: a place moves by {off}");
                    }
                }
            }
        }
    }

    /// Anchors that share a place on one contour each get a place of their own on the other,
    /// between their neighbors' and in order.
    #[test]
    fn anchors_that_share_a_place_pair_in_order() {
        let mut a = polygon(Point::ZERO, &[100.0; 4], 45.0);
        let corner = a.subpaths[0].anchors[1];
        a.subpaths[0].anchors.insert(1, corner);
        a.subpaths[0].anchors.insert(1, corner);
        let b = polygon(Point::new(400.0, 0.0), &[90.0; 4], 45.0);
        for pair in [PathPair::new(&a, &b, (None, None)), PathPair::new(&b, &a, (None, None))] {
            assert_eq!((pair.a[0].anchors.len(), pair.b[0].anchors.len()), (6, 6));
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                let [x, y] = [x, y].map(|p| direction(p.p, Point::new(if p.p.x > 200.0 { 400.0 } else { 0.0 }, 0.0)));
                assert!(between(x, y) < 1e-6, "{x} goes to {y}");
            }
        }
    }

    /// An oval drawn with two anchors goes to a circle of four without turning, whichever way
    /// either is drawn.
    #[test]
    fn a_two_anchor_oval_is_matched_too() {
        let oval = shapes::ellipse_with_anchors(disk(0.0, 100.0), 2);
        let mut circle = shapes::ellipse(disk(400.0, 80.0));
        circle.subpaths[0].anchors.rotate_left(1);
        for reversed in [false, true] {
            if reversed {
                circle.subpaths[0].reverse();
            }
            let pair = PathPair::new(&oval, &circle, (None, None));
            for (x, y) in pair.a[0].anchors.iter().zip(&pair.b[0].anchors) {
                let off = between(direction(x.p, Point::ZERO), direction(y.p, Point::new(400.0, 0.0)));
                assert!(off < 1.0, "reversed: {reversed}: an anchor turns by {off}");
            }
        }
    }

    /// A contour with too many anchors to match by position keeps its start and direction against
    /// an oval of two anchors, whichever way it is drawn.
    #[test]
    fn a_two_anchor_oval_leaves_an_oversized_contour_as_drawn() {
        let oval = shapes::ellipse_with_anchors(disk(0.0, 100.0), 2);
        let mut many = polygon(Point::new(400.0, 0.0), &vec![80.0; MAX_ANCHORS + 1], 0.0);
        for reversed in [false, true] {
            if reversed {
                many.subpaths[0].reverse();
            }
            let pair = PathPair::new(&oval, &many, (None, None));
            assert!(pair.b[0].anchors.iter().map(|x| x.p).eq(many.subpaths[0].anchors.iter().map(|x| x.p)), "reversed: {reversed}");
        }
    }
}
