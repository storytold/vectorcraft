//! Gradients laid along or across a stroke ([`StrokeGradientMode::Along`] and
//! [`StrokeGradientMode::Across`]).
//!
//! Each subpath becomes a strip of *ribs*: cross-sections through the flattened path that reach
//! past everything the stroke paints there (its width profile, joins, caps and arrowheads). Between
//! two ribs lies a slice painted with a linear piece of the gradient: along, from the first rib's
//! centre to the next one's (padded beyond, so the outside of a turn keeps the colour of the point
//! it turns at); across, from the stroke's left edge to its right edge. Ribs sit on the bisectors
//! of gentle turns, so neighbouring slices meet where both give the same colour; a sharp corner
//! gets a fan of ribs round its outside, painted in the corner's colour.
//!
//! Clipped to the stroke's outline, the slices paint it: the canvas and the SVG and PDF writers
//! fill them ([`gradient_slices`]); Outline Stroke turns the strip into a gradient mesh
//! ([`gradient_meshes`]).

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, VecDeque};

use craft_geom::FillRule;
use kurbo::{BezPath, Point, Shape, Vec2};
use vectorcraft_doc::color::{Gradient, GradientGeom, GradientPaint, Paint};
use vectorcraft_doc::live::{H_DOWN, H_LEFT, H_RIGHT, H_UP};
use vectorcraft_doc::{GradientMesh, LineCap, LineJoin, MeshPoint, StepClusters, StrokeAlign, StrokeGradientMode, StrokeLayer};

use super::dash::{Dashed, dash};
use super::width::{VertexMark, flatten, left, length, split_at_marked};
use super::{aligned_width, arrow, cap_extent, is_closed, segments, stroke_pieces, subpaths, unit};

/// Largest stretch of a rib on a turn's bisector (1 / cos of half the turn, about 74°) before the
/// corner gets a fan of ribs round its outside.
const SHARP: f64 = 1.25;
/// Past this stretch (a turn of about 150°) the inside of a corner is not cut on its bisector,
/// which would reach far back along both sides: the slices either side overlap there instead.
const HAIRPIN: f64 = 4.0;
/// Rows of a mesh across the stroke (more where the gradient has stops).
const MESH_ROWS: usize = 16;
/// The most stops of the gradient [`gradient_meshes`] puts rows or columns at
/// ([`Gradient::fitted`]: past it, the stops that change the colors least are left out).
pub(crate) const MAX_MESH_STOPS: usize = 1024;
/// The most points of one mesh [`gradient_meshes`] makes, unless a single pair of ribs needs more:
/// a subpath with more ribs than leave room for a row at each stop becomes several meshes.
pub(crate) const MAX_MESH_POINTS: usize = 1 << 20;
/// The most of a subpath one column of a mesh along the stroke spans.
const MESH_STEP: f64 = 1.0 / 32.0;
/// The most of a subpath one slice spans while a width profile shapes the across gradient.
const PROFILE_STEP: f64 = 1.0 / 64.0;
/// Flattening tolerance, cover margin and growth (see [`gradient_slices`]) of meshes and written
/// slices (document points).
const SLICE_TOL: f64 = 0.05;
const SLICE_MARGIN: f64 = 0.5;
const SLICE_GROW: f64 = 0.25;

/// A cross-section of the strip a stroke's gradient is laid on.
#[derive(Clone, Copy, Debug)]
struct Rib {
    /// Where it crosses the path.
    c: Point,
    /// Its left and right ends: the strip runs from `l` through `c` to `r`.
    l: Point,
    r: Point,
    /// How far across the stroke `l` and `r` stand: a point `x` left of the path (negative:
    /// right) lies `x / reach` of the way from `c` to the end on its side.
    reach: (f64, f64),
    /// Fraction of the subpath's length at `c`.
    t: f64,
    /// Where the across gradient starts and ends: this far left and right of the path.
    band: (f64, f64),
}

impl Rib {
    /// A rib square to direction `d`, reaching `r` either side of `c`.
    fn square(c: Point, d: Vec2, r: f64, t: f64, band: (f64, f64)) -> Self {
        let n = left(d);
        Rib { c, l: c + n * r, r: c - n * r, reach: (r, r), t, band }
    }
    /// The point `x` left of the path along the rib (negative: right).
    fn at(&self, x: f64) -> Point {
        if x >= 0.0 {
            self.c + (self.l - self.c) * (x / self.reach.0.max(1e-12))
        } else {
            self.c + (self.r - self.c) * (-x / self.reach.1.max(1e-12))
        }
    }
}

/// What lays out the ribs of one stroke.
struct Lay<'a> {
    st: &'a StrokeLayer,
    clusters: Option<StepClusters>,
    /// Half the stroked width ([`aligned_width`]).
    hw: f64,
    /// How far ribs reach past the stroke's edge.
    margin: f64,
    /// How far a strip runs on past the start and end of an open subpath (caps and heads).
    ext: (f64, f64),
}

impl Lay<'_> {
    /// Width profile factors `(before, after)` at subpath fraction `t`, accounting for
    /// [`StrokeLayer::profile_start`], closed-seam steps, and carried step coordinates `step_u`.
    fn around(&self, t: f64, closed: bool, step_u: Option<f64>) -> ((f64, f64), (f64, f64)) {
        let Some(p) = &self.st.profile else { return ((1.0, 1.0), (1.0, 1.0)) };
        let ps = if closed { self.st.profile_start_norm() } else { 0.0 };
        let u = if ps > 0.0 {
            let s = (t - ps).rem_euclid(1.0);
            if s >= 1.0 - 1e-9 || s <= 1e-9 { 0.0 } else { s }
        } else if closed && (t <= 1e-9 || t >= 1.0 - 1e-9) {
            0.0
        } else {
            t
        };
        if closed && u == 0.0 {
            p.seam_limits()
        } else if let Some(pair) = step_u.and_then(|su| self.clusters.as_ref()?.at(su)).or_else(|| self.clusters.as_ref()?.at(u)) {
            pair
        } else {
            p.around(u)
        }
    }

    /// How far the stroke reaches either side of the path at fraction `t` of a subpath: its wider
    /// side, just before or just after a step there.
    fn half(&self, t: f64, closed: bool) -> f64 {
        let ((bl, br), (al, ar)) = self.around(t, closed, None);
        self.hw * bl.max(br).max(al).max(ar).max(0.0)
    }

    /// How far a rib at fraction `t` reaches either side of the path to cover the stroke there.
    fn cover(&self, t: f64, closed: bool) -> f64 {
        // A square cap's corners stand √2 of the half-width out from where the dash ends, and a
        // dash can end just past a corner: reach that far, or they paint outside every slice.
        let diag = if self.st.dash.is_some() && self.st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
        self.half(t, closed) * diag + self.margin
    }

    fn signed_profile_pos(ps: f64, t: f64, closed: bool) -> (bool, f64) {
        if !closed {
            return (false, t.clamp(0.0, 1.0));
        }
        let raw = t - ps;
        let signed = raw - raw.round();
        if signed.abs() <= 1e-12 {
            (true, 0.0)
        } else if signed < 0.0 {
            (false, (1.0 + signed).min(1.0 - 1e-12))
        } else {
            (false, signed.max(1e-12))
        }
    }

    fn clip_band(&self, (l, r): (f64, f64), side: Option<bool>) -> (f64, f64) {
        let (l, r) = (self.hw * l.max(0.0), self.hw * r.max(0.0));
        match side {
            None => (l, r),
            Some(true) => (l, 0.0),
            Some(false) => (0.0, r),
        }
    }

    /// Unclipped (left, right) profile factors at an emitted dash endpoint (`outgoing`: true at dash
    /// start, false at end).
    fn endpoint_factors(&self, t: f64, outgoing: bool, closed: bool) -> (f64, f64) {
        let Some(p) = &self.st.profile else {
            return (1.0, 1.0);
        };
        let ps = if closed { self.st.profile_start_norm() } else { 0.0 };
        let (at_seam, u) = Self::signed_profile_pos(ps, t, closed);
        if at_seam {
            let (b, a) = p.seam_limits();
            if outgoing { a } else { b }
        } else if let Some((b, a)) = self.clusters.as_ref().and_then(|c| c.at(u)) {
            if outgoing { a } else { b }
        } else {
            p.at(u)
        }
    }

    /// Raw cap protrusion and Across-clipped `(l, r)` band at an emitted dash endpoint.
    fn endpoint_zone(&self, t: f64, outgoing: bool, closed: bool, side: Option<bool>) -> (f64, (f64, f64)) {
        let f = self.endpoint_factors(t, outgoing, closed);
        let raw = self.clip_band(f, None);
        let band = self.clip_band(f, side);
        let extent = match self.st.cap {
            LineCap::Round => round_cap_extent(raw.0, raw.1),
            cap => cap_extent(cap, raw.0 + raw.1),
        };
        (extent, band)
    }

    /// Incoming and outgoing across bands at fraction `t` of a subpath whose visible side is `side`
    /// (`Some(true)`: left; `None`: both, a centred stroke). They differ at a closed seam or a
    /// discontinuous width step.
    fn bands(&self, t: f64, closed: bool, side: Option<bool>, step_u: Option<f64>) -> ((f64, f64), (f64, f64)) {
        let ((bl, br), (al, ar)) = self.around(t, closed, step_u);
        (self.clip_band((bl, br), side), self.clip_band((al, ar), side))
    }

    /// The across band at fraction `t` of a subpath whose visible side is `side` (`Some(true)`:
    /// left; `None`: both, a centred stroke).
    fn band(&self, t: f64, closed: bool, side: Option<bool>) -> (f64, f64) {
        self.bands(t, closed, side, None).1
    }

    /// The ribs at a turn at `p` from direction `din` to `dout` (unit vectors), reaching `r`
    /// across: one on the bisector, or a fan round the outside of a sharp corner (its miter, or the
    /// box round its round or bevel join).
    fn turn(&self, p: Point, din: Vec2, dout: Vec2, r: f64, t: f64, band: (f64, f64)) -> Vec<Rib> {
        let (nin, nout) = (left(din), left(dout));
        let den = 1.0 + nin.dot(nout);
        let stretch = if den > 1e-12 { (2.0 / den).sqrt() } else { f64::INFINITY };
        if stretch <= SHARP {
            let m = (nin + nout) / den;
            return vec![Rib { c: p, l: p + m * r, r: p - m * r, reach: (r, r), t, band }];
        }
        // `s` is 1 when the outside of the turn is on the left; `out_dir` the outward bisector.
        let s = if dout.dot(nin) > 0.0 { -1.0 } else { 1.0 };
        let sum = nin + nout;
        let out_dir = if sum.hypot() > 1e-9 { unit(sum) * s } else { din };
        let (o1, o2) = (p + nin * (s * r), p + nout * (s * r));
        let mitered = stretch <= std::f64::consts::SQRT_2 || (self.st.join == LineJoin::Miter && stretch <= self.st.miter_limit);
        let outer = if mitered { vec![o1, p + out_dir * (stretch * r), o2] } else { vec![o1, o1 + din * r, o2 - dout * r, o2] };
        let last = outer.len() - 1;
        outer
            .into_iter()
            .enumerate()
            .map(|(k, o)| {
                let (inner, inner_reach) = match k {
                    _ if stretch <= HAIRPIN => (p - out_dir * (stretch * r), r),
                    0 => (p - nin * (s * r), r),
                    _ if k == last => (p - nout * (s * r), r),
                    _ => (p, 0.0),
                };
                let o_reach = o.distance(p);
                if s > 0.0 {
                    Rib { c: p, l: o, r: inner, reach: (o_reach, inner_reach), t, band }
                } else {
                    Rib { c: p, l: inner, r: o, reach: (inner_reach, o_reach), t, band }
                }
            })
            .collect()
    }

    fn step_turn(&self, out: &mut Vec<Rib>, c: (Point, Vec2, Vec2, f64, f64), bands: ((f64, f64), (f64, f64)), keep_after: bool) {
        let (p, din, dout, r, t) = c;
        let (before, after) = bands;
        let pre = self.turn(p, din, dout, r, t, before);
        if pre.len() > 1 {
            // The outline draws the whole join at both before/after widths, so the wider one paints
            // the corner fan; coincident ribs at the ends keep each adjacent straight slice's band.
            let join = (before.0.max(after.0), before.1.max(after.1));
            out.extend(pre.first().copied());
            out.extend(self.turn(p, din, dout, r, t, join));
            if keep_after {
                let post = self.turn(p, din, dout, r, t, after);
                out.extend(post.last().copied());
            }
        } else {
            out.extend(pre);
            if keep_after {
                out.extend(self.turn(p, din, dout, r, t, after));
            }
        }
    }
}

/// Unpainted gap interval `[lo, hi]` along a subpath covered by an emitted dash cap or dot,
/// holding that endpoint's fixed one-sided Across band.
#[derive(Clone, Copy, Debug)]
struct CapZone {
    lo: f64,
    hi: f64,
    band: (f64, f64),
}

fn push_cap_zone(out: &mut Vec<CapZone>, total: f64, closed: bool, lo: f64, hi: f64, band: (f64, f64)) {
    const MIN_ZONE: f64 = 1e-5;
    if band.0 <= 1e-12 && band.1 <= 1e-12 {
        return;
    }
    if !closed {
        let (a, b) = (lo.max(0.0), hi.min(total));
        if b - a > MIN_ZONE {
            out.push(CapZone { lo: a, hi: b, band });
        }
        return;
    }
    let len = (hi - lo).min(total);
    if len <= MIN_ZONE {
        return;
    }
    let a = lo.rem_euclid(total);
    let b = a + len;
    if b <= total + 1e-9 {
        let b = b.min(total);
        if b - a > MIN_ZONE {
            out.push(CapZone { lo: a, hi: b, band });
        }
    } else {
        if total - a > MIN_ZONE {
            out.push(CapZone { lo: a, hi: total, band });
        }
        let tail = (b - total).min(total);
        if tail > MIN_ZONE {
            out.push(CapZone { lo: 0.0, hi: tail, band });
        }
    }
}

fn push_wrapped_range(out: &mut Vec<(f64, f64)>, total: f64, closed: bool, lo: f64, hi: f64) {
    if !closed {
        let (a, b) = (lo.max(0.0), hi.min(total));
        if b - a > 1e-9 {
            out.push((a, b));
        }
        return;
    }
    let len = (hi - lo).min(total);
    if len <= 1e-9 {
        return;
    }
    let a = lo.rem_euclid(total);
    let b = a + len;
    if b <= total + 1e-9 {
        out.push((a, b.min(total)));
    } else {
        out.push((a, total));
        out.push((0.0, (b - total).min(total)));
    }
}

#[derive(Clone, Copy, Debug)]
struct OrdF64(f64);

impl PartialEq for OrdF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}

impl Eq for OrdF64 {}

impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Sweep dot intervals across unblocked gaps between `merged` dash/cap blockers in `O((D + B) log D)`,
/// keeping earliest-started gap chunks (`(chunk_lo, hi, dot_idx)`) without duplicate gap allocations.
fn append_dot_zones(
    zones: &mut Vec<CapZone>,
    spans: &[(f64, f64)],
    dots: &[super::dash::Dot],
    lay: &Lay,
    (span0, span_len, total): (f64, f64, f64),
    (closed, side): (bool, Option<bool>),
) {
    let Some(pr) = &lay.st.profile else { return };
    if dots.is_empty() {
        return;
    }
    let s_of = |t: f64| span0 + t * span_len;
    let mut dot_ranges = Vec::new();
    let mut dot_bands: Vec<(f64, f64)> = Vec::with_capacity(dots.len());
    let mut dot_wins: Vec<(f64, f64, usize)> = Vec::with_capacity(dots.len());
    for dot in dots {
        let (l, r) = lay.st.profile_width_at(pr, dot.t, dot.closed);
        let raw = lay.clip_band((l, r), None);
        let band = lay.clip_band((l, r), side);
        let rad = cap_extent(lay.st.cap, raw.0 + raw.1) + lay.margin;
        if rad > 1e-5 && (band.0 > 1e-12 || band.1 > 1e-12) {
            let idx = dot_bands.len();
            dot_bands.push(band);
            dot_ranges.clear();
            let s = s_of(dot.t);
            push_wrapped_range(&mut dot_ranges, total, closed, s - rad, s + rad);
            for &(da, db) in &dot_ranges {
                if db - da > 1e-5 {
                    dot_wins.push((da, db, idx));
                }
            }
        }
    }
    if dot_wins.is_empty() {
        return;
    }
    dot_wins.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
    // Dots must never replace active dash bodies or dash-cap zones.
    let mut blockers: Vec<(f64, f64)> = zones.iter().map(|z| (z.lo, z.hi)).collect();
    for &(a0, a1) in spans {
        push_wrapped_range(&mut blockers, total, closed, s_of(a0), s_of(a1));
    }
    blockers.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(blockers.len());
    for (a, b) in blockers {
        if let Some(last) = merged.last_mut()
            && a <= last.1 + 1e-9
        {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }
    let mut cursor = 0usize;
    let mut late_heap: BinaryHeap<Reverse<(OrdF64, OrdF64, usize)>> = BinaryHeap::new();
    let mut clamped_heap: BinaryHeap<Reverse<(OrdF64, usize)>> = BinaryHeap::new();
    let mut emit_gap = |gap_lo: f64, gap_hi: f64, zones: &mut Vec<CapZone>| {
        while let Some(Reverse((_, db, idx))) = late_heap.pop() {
            if db.0 > gap_lo + 1e-5 {
                clamped_heap.push(Reverse((db, idx)));
            }
        }
        while cursor < dot_wins.len() && dot_wins[cursor].0 <= gap_lo {
            let (_, db, idx) = dot_wins[cursor];
            cursor += 1;
            if db > gap_lo + 1e-5 {
                clamped_heap.push(Reverse((OrdF64(db), idx)));
            }
        }
        let mut x = gap_lo;
        while x < gap_hi - 1e-5 {
            while let Some(&Reverse((db, _))) = clamped_heap.peek() {
                if db.0 <= x + 1e-5 {
                    clamped_heap.pop();
                } else {
                    break;
                }
            }
            if let Some(&Reverse((db, idx))) = clamped_heap.peek() {
                let end = db.0.min(gap_hi);
                if end - x > 1e-5 {
                    zones.push(CapZone { lo: x, hi: end, band: dot_bands[idx] });
                }
                x = end;
                continue;
            }
            while let Some(&Reverse((_, db, _))) = late_heap.peek() {
                if db.0 <= x + 1e-5 {
                    late_heap.pop();
                } else {
                    break;
                }
            }
            while cursor < dot_wins.len() && dot_wins[cursor].0 <= x {
                let (da, db, idx) = dot_wins[cursor];
                cursor += 1;
                if db > x + 1e-5 {
                    late_heap.push(Reverse((OrdF64(da), OrdF64(db), idx)));
                }
            }
            if late_heap.is_empty() {
                while cursor < dot_wins.len() && dot_wins[cursor].1 <= dot_wins[cursor].0 + 1e-5 {
                    cursor += 1;
                }
                if cursor >= dot_wins.len() || dot_wins[cursor].0 >= gap_hi - 1e-5 {
                    break;
                }
                x = x.max(dot_wins[cursor].0);
                while cursor < dot_wins.len() && dot_wins[cursor].0 <= x {
                    let (da, db, idx) = dot_wins[cursor];
                    cursor += 1;
                    if db > x + 1e-5 {
                        late_heap.push(Reverse((OrdF64(da), OrdF64(db), idx)));
                    }
                }
            }
            if let Some(&Reverse((_, db, idx))) = late_heap.peek() {
                let end = db.0.min(gap_hi);
                if end - x > 1e-5 {
                    zones.push(CapZone { lo: x, hi: end, band: dot_bands[idx] });
                }
                x = end;
            } else {
                break;
            }
        }
    };
    let mut prev = 0.0;
    for (ba, bb) in merged {
        if ba - prev > 1e-5 {
            emit_gap(prev, ba.min(total), zones);
        }
        prev = prev.max(bb);
    }
    if total - prev > 1e-5 {
        emit_gap(prev, total, zones);
    }
}

fn cap_zones_for_subpath(
    lay: &Lay,
    dashed: Option<&Dashed>,
    sub_ix: usize,
    (span0, span1, total): (f64, f64, f64),
    closed: bool,
    side: Option<bool>,
) -> Vec<CapZone> {
    let Some(dashed) = dashed else { return vec![] };
    let cap = lay.st.cap;
    let span_len = span1 - span0;
    if cap == LineCap::Butt || total <= 1e-12 || span_len <= 1e-12 {
        return vec![];
    }
    let s0 = dashed.span_sub.partition_point(|&ix| ix < sub_ix);
    let s1 = s0 + dashed.span_sub[s0..].partition_point(|&ix| ix == sub_ix);
    let mut spans: Vec<(f64, f64)> = dashed.spans[s0..s1]
        .iter()
        .zip(&dashed.span_closed[s0..s1])
        .filter(|&(&(a0, a1), &sc)| !(closed && sc && (a1 - a0) >= 1.0 - 1e-12))
        .map(|(&s, _)| s)
        .collect();
    let d0 = dashed.dot_sub.partition_point(|&ix| ix < sub_ix);
    let d1 = d0 + dashed.dot_sub[d0..].partition_point(|&ix| ix == sub_ix);
    let dots = &dashed.dots[d0..d1];
    if spans.is_empty() && dots.is_empty() {
        return vec![];
    }
    let s_of = |t: f64| span0 + t * span_len;
    let mut zones = vec![];
    let split_gap = |t_end: f64, t_start: f64, gap: f64, zones: &mut Vec<CapZone>, s_end: f64, s_start: f64| {
        if gap <= 1e-9 {
            return;
        }
        let (c_end, b_end) = lay.endpoint_zone(t_end, false, closed, side);
        let (c_start, b_start) = lay.endpoint_zone(t_start, true, closed, side);
        let (r_end, r_start) = if c_end + c_start <= gap {
            let slack = gap - c_end - c_start;
            let div = if c_end > 0.0 && c_start > 0.0 { 2.0 } else { 1.0 };
            let re = if c_end > 0.0 { (c_end + lay.margin).min(c_end + slack / div) } else { 0.0 };
            let rs = if c_start > 0.0 { (c_start + lay.margin).min(gap - re) } else { 0.0 };
            (re, rs)
        } else {
            let denom = (c_end + c_start).max(1e-12);
            let re = gap * (c_end / denom);
            (re, gap - re)
        };
        if r_end > 1e-9 {
            push_cap_zone(zones, total, closed, s_end, s_end + r_end, b_end);
        }
        if r_start > 1e-9 {
            push_cap_zone(zones, total, closed, s_start - r_start, s_start, b_start);
        }
    };
    if closed && !spans.is_empty() {
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (i, &(_a0, a1)) in spans.iter().enumerate() {
            let wrap = i + 1 == spans.len();
            let (b0, _) = spans[(i + 1) % spans.len()];
            // Sort spans by start fraction and wrap only on the final pair so merged dashes crossing
            // t=0 keep their true gaps while touching `[d, 0]` spans stay zero-length.
            let next_start = if wrap { b0 + 1.0 } else { b0 };
            let frac = (next_start - a1).clamp(0.0, 1.0);
            let gap = frac * span_len;
            let s_end = s_of(a1);
            split_gap(a1, b0, gap, &mut zones, s_end, s_end + gap);
        }
    } else if !spans.is_empty() {
        let (first0, _) = spans[0];
        let lead = s_of(first0) - span0;
        if lead > 1e-9 {
            let (c, b) = lay.endpoint_zone(first0, true, false, side);
            let r = (c + lay.margin).min(lead);
            push_cap_zone(&mut zones, total, false, s_of(first0) - r, s_of(first0), b);
        }
        for w in spans.windows(2) {
            let gap = (w[1].0 - w[0].1) * span_len;
            split_gap(w[0].1, w[1].0, gap, &mut zones, s_of(w[0].1), s_of(w[1].0));
        }
        let (_, last1) = spans[spans.len() - 1];
        let trail = span1 - s_of(last1);
        if trail > 1e-9 {
            let (c, b) = lay.endpoint_zone(last1, false, false, side);
            let r = (c + lay.margin).min(trail);
            push_cap_zone(&mut zones, total, false, s_of(last1), s_of(last1) + r, b);
        }
    }
    append_dot_zones(&mut zones, &spans, dots, lay, (span0, span_len, total), (closed, side));
    zones.sort_by(|a, b| a.lo.total_cmp(&b.lo).then_with(|| a.hi.total_cmp(&b.hi)));
    // Keep zones strictly non-overlapping for binary-search lookup.
    let mut clean: Vec<CapZone> = Vec::with_capacity(zones.len());
    for mut z in zones {
        if let Some(prev) = clean.last() {
            z.lo = z.lo.max(prev.hi);
        }
        if z.hi - z.lo > 1e-5 {
            clean.push(z);
        }
    }
    clean
}

fn zone_band_at(zones: &[CapZone], s: f64, after: bool, total: f64) -> Option<(f64, f64)> {
    const EPS: f64 = 1e-7;
    if zones.is_empty() {
        return None;
    }
    if after {
        let i = zones.partition_point(|z| z.hi - EPS <= s);
        zones.get(i).filter(|z| s >= z.lo - EPS && s < z.hi - EPS).map(|z| z.band)
    } else {
        if s > total + EPS {
            return None;
        }
        let i = zones.partition_point(|z| z.hi + EPS < s);
        zones.get(i).filter(|z| s > z.lo + EPS && s <= z.hi + EPS).map(|z| z.band)
    }
}

fn vertex_bands(
    lay: &Lay,
    (s, t, step_u): (f64, f64, Option<f64>),
    (closed, total, side): (bool, f64, Option<bool>),
    zones: &[CapZone],
) -> ((f64, f64), (f64, f64)) {
    let (mut b, mut a) = lay.bands(t, closed, side, step_u);
    if !zones.is_empty() {
        if let Some(zb) = zone_band_at(zones, s, false, total) {
            b = zb;
        }
        if let Some(za) = zone_band_at(zones, s, true, total) {
            a = za;
        }
    }
    (b, a)
}

/// The ribs of each subpath of `bp` (filled with `rule`) under stroke `st`, flattened to `tol`,
/// reaching `margin` past what the stroke paints. Fractions `marks` of each subpath get ribs of
/// their own, and no two are more than `max_dt` of it apart.
fn strips(bp: &BezPath, rule: FillRule, st: &StrokeLayer, (tol, margin): (f64, f64), marks: &[f64], max_dt: f64) -> Vec<Vec<Rib>> {
    let closed_path = is_closed(bp);
    let hw = aligned_width(st, closed_path) / 2.0;
    if !(hw > 0.0 && hw.is_finite()) {
        return vec![];
    }
    let heads = (st.head_reach(false), st.head_reach(true));
    // With a tip-aligned arrowhead the stroke's line, and with it the width profile and dashes,
    // stops at the head's inset from the tip (`stroke_pieces`).
    let trims = arrow::trims(st);
    let dashed = (st.gradient_mode == StrokeGradientMode::Across && st.profile.is_some() && st.cap != LineCap::Butt && st.dash.is_some())
        .then(|| {
            let line = if trims != (0.0, 0.0) { Some(stroke_pieces(bp, st).line) } else { None };
            st.dash.as_ref().and_then(|d| dash(line.as_deref().unwrap_or(bp), d))
        })
        .flatten();
    let mut lay = Lay { st, clusters: st.profile.as_ref().map(|p| p.step_clusters()), hw, margin, ext: (0.0, 0.0) };
    // Caps reach as far past the ends as the stroke is wide there.
    let cap = |t: f64| cap_extent(st.cap, 2.0 * lay.half(t, false));
    lay.ext = (cap(0.0).max(heads.0) + margin, cap(1.0).max(heads.1) + margin);
    let subs = subpaths(bp);
    let count = subs.len();
    let mut dash_sub = 0usize;
    let mut out = vec![];
    for (k, (range, closed)) in subs.into_iter().enumerate() {
        let segs = segments(&bp.elements()[range]);
        let flat = flatten(&segs, closed, tol.max(1e-4));
        let side = (st.align != StrokeAlign::Center && closed_path && closed)
            .then(|| band_on_left(bp, rule, &flat.pts, st.align, (4.0 * tol).min(hw / 2.0)));
        // Arrowheads sit on the start of the first subpath and the end of the last one.
        let heads = (if k == 0 { heads.0 } else { 0.0 }, if k + 1 == count { heads.1 } else { 0.0 });
        let trims_k = (if k == 0 { trims.0 } else { 0.0 }, if k + 1 == count { trims.1 } else { 0.0 });
        let kept_in_dash_line = closed || arrow::trim_retains(&segs, trims_k.0, trims_k.1);
        let cur_dash_sub = if kept_in_dash_line {
            let idx = dash_sub;
            dash_sub += 1;
            Some(idx)
        } else {
            None
        };
        let trims = trims_k;
        let ribs = match flat.pts.len() {
            0 => continue,
            // A subpath of no length: a dot (round and projecting caps paint it).
            1 => {
                let (d, b, e) = (Vec2::new(1.0, 0.0), lay.band(0.0, closed, side), lay.ext.0.max(lay.ext.1));
                let r = lay.cover(0.0, closed);
                vec![Rib::square(flat.pts[0] - d * e, d, r, 0.0, b), Rib::square(flat.pts[0] + d * e, d, r, 0.0, b)]
            }
            _ => {
                let total = length(&flat.pts, closed);
                if total <= 1e-12 {
                    continue;
                }
                let span = if closed { (0.0, total) } else { (trims.0.min(total), (total - trims.1).max(trims.0)) };
                let zones = cur_dash_sub
                    .map(|idx| cap_zones_for_subpath(&lay, dashed.as_ref(), idx, (span.0, span.1, total), closed, side))
                    .unwrap_or_default();
                let steps = if max_dt < 1.0 { (1.0 / max_dt).ceil() as usize } else { 1 };
                let ps = if closed { st.profile_start_norm() } else { 0.0 };
                let profile = st
                    .profile
                    .iter()
                    .flat_map(|p| {
                        let clusters = lay.clusters.as_ref();
                        p.points.iter().map(move |q| {
                            let step_u = clusters.and_then(|c| c.at(q.0)).map(|_| q.0);
                            (st.path_t(q.0, closed), VertexMark { seam: false, step_u })
                        })
                    })
                    .chain(std::iter::once((ps, VertexMark::default())).filter(|_| st.profile.is_some() && ps > 0.0));
                let heads = if closed { (0.0, 0.0) } else { heads };
                // Where an arrowhead's reach ends gets a rib of its own, so the ribs that reach
                // across a head run all the way there instead of narrowing towards the next corner
                // from the head's tip, which leaves the corners of its base outside (#5964).
                let head_ends = [heads.0, total - heads.1].into_iter().filter(|&s| s > 0.0 && s < total);
                let zone_ends = zones.iter().flat_map(|z| [z.lo, z.hi]).filter(|&s| s > 0.0 && s < total);
                let at: Vec<(f64, VertexMark)> = marks
                    .iter()
                    .copied()
                    .map(|t| (t, VertexMark::default()))
                    .chain(profile)
                    .chain((1..steps).map(|i| (i as f64 / steps as f64, VertexMark::default())))
                    .map(|(t, m)| (span.0 + (span.1 - span.0) * t, m))
                    .chain(head_ends.map(|s| (s, VertexMark::default())))
                    .chain(zone_ends.map(|s| (s, VertexMark::default())))
                    .collect();
                let ((pts, _, _), vmarks) = split_at_marked(&flat, closed, &at, &segs);
                strip(&lay, &pts, &vmarks, (closed, total, side), heads, span, &zones)
            }
        };
        out.push(ribs);
    }
    out
}

/// Is the visible band of an inside or outside stroke (`align`) on the left of the closed
/// subpath `pts` of `bp`? Probes `off` left of the middle of its longest segment (past where
/// flattening moved it).
fn band_on_left(bp: &BezPath, rule: FillRule, pts: &[Point], align: StrokeAlign, off: f64) -> bool {
    let n = pts.len();
    let Some(i) = (0..n).max_by(|&a, &b| pts[a].distance(pts[(a + 1) % n]).total_cmp(&pts[b].distance(pts[(b + 1) % n]))) else { return true };
    let (a, b) = (pts[i], pts[(i + 1) % n]);
    let probe = a.midpoint(b) + left(unit(b - a)) * off.max(1e-6);
    let w = bp.winding(probe);
    let inside = if rule == FillRule::EvenOdd { w % 2 != 0 } else { w != 0 };
    inside == (align == StrokeAlign::Inside)
}

/// The ribs along one flattened subpath `pts` of length `total` (`heads`: how far arrowheads
/// reach from its start and end). `span` is the stretch of the subpath the width profile is laid
/// along: the whole of it, or what is left between tip-aligned arrowheads.
fn strip(
    lay: &Lay,
    pts: &[Point],
    vmarks: &[VertexMark],
    (closed, total, side): (bool, f64, Option<bool>),
    heads: (f64, f64),
    span: (f64, f64),
    zones: &[CapZone],
) -> Vec<Rib> {
    let n = pts.len();
    let seg_count = if closed { n } else { n - 1 };
    let dir: Vec<Vec2> = (0..seg_count).map(|i| unit(pts[(i + 1) % n] - pts[i])).collect();
    // How far each point is from the next, and along the subpath.
    let seg: Vec<f64> = (0..n).map(|i| pts[i].distance(pts[(i + 1) % n])).collect();
    let along: Vec<f64> = seg
        .iter()
        .scan(0.0, |s, l| {
            let at = *s;
            *s += l;
            Some(at)
        })
        .collect();
    // How far the ribs at point `i` reach: past the stroke there and on its way to the points
    // either side, where it is no wider than at one of the two (each side of a width profile
    // stays between its widths at the points of a span, and its points have points here). The
    // caps and dots of a dashed stroke reach along the path as far as it is wide where they sit,
    // so there the ribs cover the widest the stroke gets that far either way. Not as far as the
    // stroke is wide anywhere: where a stroke crosses or runs close by itself, a narrow part
    // reaching that far would paint over a wide part beside it (#5960). The start of a closed
    // subpath is also its end. Ribs near an arrowhead reach across it.
    // The fraction of the profile at how far `s` is along the subpath: the profile spans `span`.
    let t_at = |s: f64| if span.1 > span.0 { ((s - span.0) / (span.1 - span.0)).clamp(0.0, 1.0) } else { 0.0 };
    let diag = if lay.st.dash.is_some() && lay.st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
    let cover: Vec<f64> = (0..n)
        .map(|i| {
            let (b, a) = vertex_bands(lay, (along[i], t_at(along[i]), vmarks[i].step_u), (closed, total, side), zones);
            let zreach = b.0.max(b.1).max(a.0).max(a.1) * diag + lay.margin;
            lay.cover(t_at(along[i]), closed).max(zreach)
        })
        .collect();
    let window = match lay.st.dash {
        Some(_) if lay.st.profile.is_some() => cap_extent(lay.st.cap, 2.0 * lay.hw * lay.st.profile_max()),
        _ => 0.0,
    };
    let ahead = widest_ahead(&cover, &seg, closed, window);
    // Behind a point is ahead of it on the subpath run backwards.
    let back_seg: Vec<f64> = (0..n).map(|i| seg[(2 * n - 2 - i) % n]).collect();
    let back_cover: Vec<f64> = cover.iter().rev().copied().collect();
    let behind: Vec<f64> = widest_ahead(&back_cover, &back_seg, closed, window).into_iter().rev().collect();
    let reach = |i: usize| {
        let mut r = cover[i].max(ahead[i]).max(behind[i]);
        let s = along[i];
        if heads.0 > 0.0 && s <= heads.0 {
            r = r.max(heads.0 + lay.margin);
        }
        if heads.1 > 0.0 && total - s <= heads.1 {
            r = r.max(heads.1 + lay.margin);
        }
        r
    };
    let mut out = Vec::with_capacity(n + 4);
    if !closed {
        let (d, b) = (dir[0], vertex_bands(lay, (0.0, 0.0, vmarks[0].step_u), (closed, total, side), zones).1);
        out.push(Rib::square(pts[0] - d * lay.ext.0, d, reach(0), 0.0, b));
        out.push(Rib::square(pts[0], d, reach(0), 0.0, b));
    }
    let (first, last) = if closed { (0, n) } else { (1, n - 1) };
    for i in first..last {
        let v = i % n;
        let t = t_at(along[v]);
        let (before, after) = vertex_bands(lay, (along[v], t, vmarks[v].step_u), (closed, total, side), zones);
        let (din, dout) = (dir[(v + seg_count - 1) % seg_count], dir[v % seg_count]);
        if closed && i == 0 {
            let ribs = lay.turn(pts[v], din, dout, reach(v), t, after);
            let skip = ribs.len().saturating_sub(1);
            // A closed subpath starts after the fan of its first corner and ends with it.
            out.extend(ribs.into_iter().skip(skip));
        } else if before != after {
            lay.step_turn(&mut out, (pts[v], din, dout, reach(v), t), (before, after), true);
        } else {
            out.extend(lay.turn(pts[v], din, dout, reach(v), t, after));
        }
    }
    if closed {
        let before = vertex_bands(lay, (total, 1.0, vmarks[0].step_u), (closed, total, side), zones).0;
        let after = vertex_bands(lay, (0.0, 0.0, vmarks[0].step_u), (closed, total, side), zones).1;
        let (din, dout) = (dir[seg_count - 1], dir[0]);
        if before != after {
            lay.step_turn(&mut out, (pts[0], din, dout, reach(0), 1.0), (before, after), false);
        } else {
            out.extend(lay.turn(pts[0], din, dout, reach(0), 1.0, before));
        }
    } else {
        let (d, b) = (dir[seg_count - 1], vertex_bands(lay, (total, 1.0, vmarks[n - 1].step_u), (closed, total, side), zones).0);
        out.push(Rib::square(pts[n - 1], d, reach(n - 1), 1.0, b));
        out.push(Rib::square(pts[n - 1] + d * lay.ext.1, d, reach(n - 1), 1.0, b));
    }
    out
}

/// For each of the points of a subpath, how far the ribs of the points ahead of it reach
/// (`cover`), out to the first point more than `window` along (or the end of an open subpath,
/// or once round a closed one): `seg[i]` is how far point `i` is from the next (past the last,
/// the first when `closed`). Both ends of the window only move forward, so a queue of the
/// points that reach farther than every point after them gives each maximum, and a subpath
/// costs time in proportion to its points however many a window spans.
pub(super) fn widest_ahead(cover: &[f64], seg: &[f64], closed: bool, window: f64) -> Vec<f64> {
    let n = cover.len().min(seg.len());
    if n == 0 {
        return vec![];
    }
    // A closed subpath's points ahead are numbered on round it once more.
    let last = if closed { 2 * n - 1 } else { n - 1 };
    let mut pos = Vec::with_capacity(last + 1);
    let mut s = 0.0;
    for k in 0..=last {
        pos.push(s);
        s += seg[k % n];
    }
    let mut out = Vec::with_capacity(n);
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut next = 1;
    for i in 0..n {
        next = next.max(i + 1);
        let stop = if closed { i + n } else { last };
        let mut past = next > i + 1 && pos[next - 1] - pos[i] > window;
        while !past && next <= stop {
            let r = cover[next % n];
            while queue.back().is_some_and(|&k| cover[k % n] <= r) {
                queue.pop_back();
            }
            queue.push_back(next);
            past = pos[next] - pos[i] > window;
            next += 1;
        }
        while queue.front().is_some_and(|&k| k <= i) {
            queue.pop_front();
        }
        out.push(queue.front().map_or(0.0, |&k| cover[k % n]));
    }
    out
}

/// A piece of a stroke whose gradient runs along or across it ([`gradient_slices`]).
#[derive(Clone, Debug)]
pub struct Slice {
    /// The area it paints (clipped to the stroke's outline).
    pub shape: BezPath,
    /// Its piece of the gradient runs from position `span.0` at `from` to `span.1` at `to`, and
    /// on unchanged past them; one colour when the span is empty.
    pub from: Point,
    pub to: Point,
    pub span: (f64, f64),
}

impl Slice {
    /// The slice's paint: its piece of `unrolled` as a linear gradient placed from `from` to `to`.
    /// `unrolled` is the stroke's gradient as [`Gradient::unrolled`] gives it (unrolled once for
    /// all the slices), so one that repeats or reflects runs its stops that many times along (or
    /// across) the stroke.
    pub fn paint(&self, unrolled: &Gradient) -> Paint {
        let gradient = unrolled.span(self.span.0 as f32, self.span.1 as f32);
        let end = if self.from.distance(self.to) > 1e-9 { self.to } else { self.from + Vec2::new(1.0, 0.0) };
        let geom = GradientGeom { start: self.from, end, aspect: 1.0, focal: None };
        Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), angle: geom.angle_deg(), ..GradientPaint::new(gradient) }))
    }
}

/// The slices that paint stroke `st` of `bp` (filled with `rule`) when its gradient runs along or
/// across the path (see the module docs): flattened to `tol`, reaching `margin` past the
/// stroke's edge. Clip them to the stroke's outline and fill them in order. With `grow` > 0 each
/// slice reaches that much past its edges into its neighbours, so antialiased edges show no
/// seams: filled so that each replaces what it covers (copy), they paint each point once; filled
/// over each other, only opaque gradients may grow (translucent ones would darken there).
pub fn gradient_slices(bp: &BezPath, rule: FillRule, st: &StrokeLayer, tol: f64, margin: f64, grow: f64) -> Vec<Slice> {
    let across = st.gradient_mode == StrokeGradientMode::Across;
    // A width profile changes the across band along the path: ribs close enough to follow it.
    let max_dt = if across && st.profile.is_some() { PROFILE_STEP } else { 1.0 };
    let mut out = vec![];
    for ribs in strips(bp, rule, st, (tol, margin), &[], max_dt) {
        for w in ribs.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            let shape = polygon(&[a.l, b.l, b.c, b.r, a.r, a.c], grow);
            if shape.elements().is_empty() {
                continue;
            }
            let (from, to, span) = if across {
                let axis = b.c - a.c;
                let n = if axis.hypot() > 1e-9 { left(unit(axis)) } else { unit((a.l - a.r) + (b.l - b.r)) };
                let mid = a.c.midpoint(b.c);
                let (l, r) = ((a.band.0 + b.band.0) / 2.0, (a.band.1 + b.band.1) / 2.0);
                (mid + n * l, mid - n * r, (0.0, 1.0))
            } else {
                (a.c, b.c, (a.t, b.t))
            };
            out.push(Slice { shape, from, to, span });
        }
    }
    out
}

/// The closed polygon through `pts`, each edge moved out by `grow` (mitred, at most 4 × `grow`
/// out at a corner). Repeated points and spikes are dropped; empty when no area is left.
fn polygon(pts: &[Point], grow: f64) -> BezPath {
    let mut v: Vec<Point> = pts.to_vec();
    // Drop repeated points and spikes (there and straight back), which have no outward side.
    loop {
        let n = v.len();
        let same = |a: Point, b: Point| a.distance(b) <= 1e-9;
        let Some(i) = (0..n).find(|&i| n > 2 && (same(v[i], v[(i + 1) % n]) || same(v[(i + n - 1) % n], v[(i + 1) % n]))) else { break };
        v.remove(i);
    }
    let mut out = BezPath::new();
    if v.len() < 3 {
        return out;
    }
    let n = v.len();
    if grow > 0.0 {
        let area: f64 = (0..n).map(|i| v[i].to_vec2().cross(v[(i + 1) % n].to_vec2())).sum();
        let side = if area >= 0.0 { 1.0 } else { -1.0 };
        let normal = |i: usize| {
            let d = unit(v[(i + 1) % n] - v[i]);
            Vec2::new(d.y, -d.x) * side
        };
        v = (0..n)
            .map(|i| {
                let (n1, n2) = (normal((i + n - 1) % n), normal(i));
                let den = 1.0 + n1.dot(n2);
                let m = if den > 1e-9 { (n1 + n2) / den } else { n1 };
                let m = if m.hypot() > 4.0 { m * (4.0 / m.hypot()) } else { m };
                v[i] + m * grow
            })
            .collect();
    }
    out.move_to(v[0]);
    for p in &v[1..] {
        out.line_to(*p);
    }
    out.close_path();
    out
}

/// What a writer paints for a stroke whose gradient runs along or across it.
#[derive(Clone, Debug)]
pub struct WrittenSlices {
    /// The outlines the stroke is written as, as one path (non-zero rule) to clip the slices.
    pub clip: BezPath,
    /// The slices in paint order, each with its piece of the gradient.
    pub slices: Vec<(BezPath, Paint)>,
}

/// How a file writer paints stroke `st` of `bp` (filled with `rule`) when its gradient runs along
/// or across it ([`StrokeLayer::path_gradient`]), given the filled outlines it writes for the
/// stroke ([`for_writer`](super::for_writer)): [`gradient_slices`] clipped to them. Where the
/// gradient is opaque the slices overlap a little, so viewers that antialias every shape show no
/// seams. `None` without such a gradient.
pub fn written_slices(bp: &BezPath, rule: FillRule, st: &StrokeLayer, outlines: &[BezPath]) -> Option<WrittenSlices> {
    let g = &st.path_gradient()?.gradient;
    let clip = match outlines {
        [one] => one.clone(),
        _ => craft_pathops::stroke_region(outlines).to_bezpath(),
    };
    let grow = if g.stops.iter().all(|s| s.opacity >= 1.0) { SLICE_GROW } else { 0.0 };
    let unrolled = g.unrolled();
    let slices = gradient_slices(bp, rule, st, SLICE_TOL, SLICE_MARGIN, grow)
        .into_iter()
        .map(|s| {
            let paint = s.paint(&unrolled);
            (s.shape, paint)
        })
        .collect();
    Some(WrittenSlices { clip, slices })
}

/// How far before and after a sharp step between two colors (two stops at one offset, as a
/// gradient that repeats has where one run meets the next) [`mesh_marks`] puts a mesh row or
/// column, as a fraction of the gradient's length.
const STEP_GAP: f64 = 1e-4;

/// Where along gradient `g` (0 to 1) Outline Stroke's mesh puts a row or column for its stops
/// ([`Gradient::expanded_stops`]): at each stop, and for two stops at one offset (a sharp step,
/// or where a reflecting gradient turns back) also [`STEP_GAP`] before and after it, so the mesh
/// takes the color on each side.
fn mesh_marks(g: &Gradient) -> Vec<f64> {
    let offsets: Vec<f64> = g.expanded_stops().iter().map(|s| f64::from(s.0)).collect();
    let shared = |i: usize| {
        let t = offsets.get(i).copied().unwrap_or(0.0);
        let near = |j: Option<usize>| j.and_then(|j| offsets.get(j)).is_some_and(|&u| (u - t).abs() < 1e-6);
        near(i.checked_sub(1)) || near(i.checked_add(1))
    };
    let mut out = Vec::with_capacity(offsets.len() + 2);
    for (i, &t) in offsets.iter().enumerate() {
        out.push(t);
        if shared(i) {
            out.extend([(t - STEP_GAP).max(0.0), (t + STEP_GAP).min(1.0)]);
        }
    }
    out
}

/// Maximum longitudinal reach of a linearly interpolated round cap (`cap_points`) from widths `r0`, `r1`.
fn round_cap_extent(r0: f64, r1: f64) -> f64 {
    let (m, n) = (r0.max(r1).max(0.0), r0.min(r1).max(0.0));
    if m <= 0.0 || (m - n).abs() <= 1e-12 {
        return m;
    }
    let (mut lo, mut hi) = (0.0_f64, 0.5_f64);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let a = std::f64::consts::PI * mid;
        let deriv = (n - m) * a.sin() + std::f64::consts::PI * ((1.0 - mid) * m + mid * n) * a.cos();
        if deriv >= 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = 0.5 * (lo + hi);
    ((1.0 - t) * m + t * n) * (std::f64::consts::PI * t).sin()
}

fn dedup_us(mut us: Vec<f64>) -> Vec<f64> {
    us.sort_by(f64::total_cmp);
    us.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    us
}

fn shared_stop_marks(g: &Gradient) -> Vec<f64> {
    let offsets: Vec<f64> = g.expanded_stops().iter().map(|s| f64::from(s.0)).collect();
    let shared = |i: usize| {
        let t = offsets.get(i).copied().unwrap_or(0.0);
        let near = |j: Option<usize>| j.and_then(|j| offsets.get(j)).is_some_and(|&u| (u - t).abs() < 1e-6);
        near(i.checked_sub(1)) || near(i.checked_add(1))
    };
    let mut out = vec![0.0, 1.0];
    for (i, &t) in offsets.iter().enumerate() {
        if shared(i) {
            out.extend([(t - STEP_GAP).max(0.0), t, (t + STEP_GAP).min(1.0)]);
        }
    }
    dedup_us(out)
}

fn fit_across_gradient(g: &Gradient, max_us: usize) -> (std::borrow::Cow<'_, Gradient>, Vec<f64>) {
    let full_fit = g.fitted(MAX_MESH_STOPS);
    let full_marks = mesh_marks(&full_fit);
    let full_us = dedup_us((0..=MESH_ROWS).map(|i| i as f64 / MESH_ROWS as f64).chain(full_marks.iter().copied()).collect());
    if full_us.len() <= max_us {
        return (full_fit, full_us);
    }
    // Preserve repeat boundaries and hard color edges: if their required rows already exceed
    // `max_us`, keep `full_fit` and let `rib_pieces` split the strip across bounded meshes.
    if shared_stop_marks(&full_fit).len() > max_us {
        return (full_fit, full_us);
    }
    let mut stop_budget = MAX_MESH_STOPS;
    let (fitted, stop_us) = loop {
        let fitted = g.fitted(stop_budget);
        let us = dedup_us([0.0, 1.0].into_iter().chain(mesh_marks(&fitted)).collect());
        if us.len() <= max_us || stop_budget <= 2 {
            break (fitted, us);
        }
        stop_budget = (stop_budget / 2).max(2);
    };
    let extra = max_us.saturating_sub(stop_us.len());
    for rows in (1..=MESH_ROWS.min(extra + 1)).rev() {
        let combined = dedup_us((0..=rows).map(|i| i as f64 / rows as f64).chain(stop_us.iter().copied()).collect());
        if combined.len() <= max_us {
            return (fitted, combined);
        }
    }
    (fitted, stop_us)
}

/// Outline Stroke of stroke `st` of `bp` (filled with `rule`) whose gradient `g` runs along or
/// across it: a gradient mesh per subpath over all the stroke can paint there (clip it to the
/// stroke's outline), coloured as [`gradient_slices`] paint it. The gradient's stops are fitted to
/// [`MAX_MESH_STOPS`], and a subpath whose mesh would hold more than [`MAX_MESH_POINTS`] points is
/// split into meshes of fewer ribs ([`rib_pieces`]).
pub fn gradient_meshes(bp: &BezPath, rule: FillRule, st: &StrokeLayer, g: &Gradient) -> Vec<GradientMesh> {
    let across = st.gradient_mode == StrokeGradientMode::Across;
    // Along: a column at each stop (colours are linear between columns), close enough to look smooth.
    let fitted_along = (!across).then(|| g.fitted(MAX_MESH_STOPS));
    let marks: Vec<f64> = fitted_along.as_deref().map(mesh_marks).unwrap_or_default();
    let max_dt = match (across, st.profile.is_some()) {
        (false, _) => MESH_STEP,
        (true, true) => PROFILE_STEP,
        (true, false) => 1.0,
    };
    let raw_strips: Vec<Vec<Rib>> =
        strips(bp, rule, st, (SLICE_TOL, SLICE_MARGIN), &marks, max_dt).into_iter().filter(|ribs| ribs.len() > 1).collect();
    // Fit and sample the same gradient; keep repeat/hard-stop rows intact (multi-mesh splitting
    // bounds each mesh when required rows exceed single-mesh room).
    let fitted_across;
    let (g_ref, us): (&Gradient, Vec<f64>) = if across {
        let total_ribs: usize = raw_strips.iter().map(Vec::len).sum();
        let max_row_pts = (MAX_MESH_POINTS.saturating_sub(1) / total_ribs.max(1)).max(4);
        let max_us = max_row_pts.saturating_sub(2).max(2);
        let (fit, us) = fit_across_gradient(g, max_us);
        fitted_across = fit;
        (&*fitted_across, us)
    } else {
        (fitted_along.as_deref().unwrap_or(g), vec![0.5])
    };
    let us = &us;
    let color = |t: f64| g_ref.sample_keep_model(t.clamp(0.0, 1.0) as f32);
    // A mesh is a point for each row (and its two edges) on each rib: a strip with more ribs than
    // that leaves room for is split into meshes of fewer ribs.
    let row_count = us.len() + 2;
    let per_mesh = MAX_MESH_POINTS / row_count;
    raw_strips
        .into_iter()
        .flat_map(|ribs| rib_pieces(ribs.len(), per_mesh).into_iter().map(move |r| ribs.get(r).unwrap_or_default().to_vec()))
        .map(|ribs| {
            let (rows, cols) = (us.len() + 1, ribs.len() - 1);
            // Each level across: a point on each rib and the gradient position there.
            let level = |row: usize, rib: &Rib| -> (Point, f64) {
                let t = |u: f64| if across { u } else { rib.t };
                match row {
                    0 => (rib.l, t(0.0)),
                    _ if row == rows => (rib.r, t(1.0)),
                    _ if across => {
                        let (l, r) = rib.band;
                        (rib.at(l - us[row - 1] * (l + r)), us[row - 1])
                    }
                    _ => (rib.c, rib.t),
                }
            };
            let level = &level;
            let pos: Vec<Point> = (0..=rows).flat_map(|row| ribs.iter().map(move |rib| level(row, rib).0)).collect();
            let at = |row: usize, col: usize| pos[row * (cols + 1) + col];
            let mut points = Vec::with_capacity(pos.len());
            for row in 0..=rows {
                for (col, rib) in ribs.iter().enumerate() {
                    let p = at(row, col);
                    let toward = |o: Option<Point>| o.map_or(Vec2::ZERO, |o| (o - p) / 3.0);
                    let mut handles = [Vec2::ZERO; 4];
                    handles[H_RIGHT] = toward((col < cols).then(|| at(row, col + 1)));
                    handles[H_LEFT] = toward(col.checked_sub(1).map(|c| at(row, c)));
                    handles[H_DOWN] = toward((row < rows).then(|| at(row + 1, col)));
                    handles[H_UP] = toward(row.checked_sub(1).map(|r| at(r, col)));
                    let (color, opacity) = color(level(row, rib).1);
                    points.push(MeshPoint::new(p, color, opacity, handles));
                }
            }
            GradientMesh { rows: rows as u32, cols: cols as u32, points }
        })
        .collect()
}

/// The ribs (index ranges of `n`, at least two) of each mesh [`gradient_meshes`] makes of a strip:
/// at most `per_mesh` ribs each (at least two), each starting on the last rib of the one before,
/// so the meshes meet without a gap.
pub(crate) fn rib_pieces(n: usize, per_mesh: usize) -> Vec<std::ops::Range<usize>> {
    let per_mesh = per_mesh.max(2);
    (0..n.saturating_sub(1)).step_by(per_mesh - 1).map(|start| start..(start + per_mesh).min(n)).collect()
}
