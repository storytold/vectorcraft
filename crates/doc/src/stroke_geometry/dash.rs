//! Dash patterns. Dashes follow the path's arc length, restart on every subpath and join across
//! the start of a closed subpath. A dash of zero length is a [`Dot`]: with a round cap it paints
//! a disc, with a projecting cap a square turned along the path, with a butt cap nothing.
//!
//! Exact dashes keep the pattern's lengths and start `offset` into it. Dashes fitted to corners
//! ([`Dash::align_corners`]) ignore the offset: every run between corners and path ends holds a
//! whole number of periods, stretched or squeezed to fit, starting and ending in the middle of the
//! first dash, so a dash is centred on every corner and on both ends of an open path.

use crate::segment_length::{segment_kink, segment_length, segment_param, segment_part, segment_point, segment_tangent};
use crate::{Dash, LineCap};
use kurbo::{BezPath, ParamCurve, PathSeg, Point, Shape, Vec2};

use super::{ARCLEN_ACCURACY, push_seg, segments, subpaths};

/// More dashes than this (a tiny pattern on a long path) draws the line solid instead.
const MAX_DASHES: f64 = 200_000.0;
/// Pattern entries walked in all (every subpath and every corner restart starts the pattern over, and
/// zero-length entries cost no path length, so a long pattern is walked in full even on a short
/// run); past this the line is drawn solid. About 100x what real art needs.
const MAX_STEPS: f64 = 20_000_000.0;
/// A pattern whose longest entry is shorter than this can't advance along the path (each entry
/// ends within the generator's tolerance of where it starts), so it draws the line solid.
pub const MIN_ENTRY: f64 = 1e-6;
/// A run between corners shorter than this keeps the pattern's own lengths (too short to fit).
const MIN_RUN: f64 = 1e-6;
/// A run shorter than halfway between two counts of periods by this part of a period still takes the
/// larger count, as the halfway run does: lengths that differ only by how coordinates are rounded, in
/// memory or in a file with four decimals, are fitted alike, for periods of a few points or more. As a
/// part of the period it leaves the count alone when a path and its dashes are scaled together.
const TIE: f64 = 1e-4;
/// Arc-length tolerance of the generator.
const EPS: f64 = 1e-9;
/// Dots no farther apart than this are one.
const SAME_DOT: f64 = 1e-6;

/// A zero-length dash: where it sits and the path's direction there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub at: Point,
    pub dir: Vec2,
    /// Fraction of its subpath's length at the dot (where a width profile is read).
    pub t: f64,
    /// Whether the source subpath was closed.
    pub closed: bool,
}

/// A dashed path: the dashes (open subpaths to stroke without a dash pattern) and the dots.
#[derive(Clone, Debug, Default)]
pub struct Dashed {
    pub path: BezPath,
    /// For each dash (subpath of `path`, in order), the fractions of its subpath's length where it
    /// starts and ends. The end passes 1 for a dash running on through the start of a closed path.
    pub spans: Vec<(f64, f64)>,
    /// Whether each dash in `spans` came from a closed source subpath.
    pub span_closed: Vec<bool>,
    pub dots: Vec<Dot>,
    /// Source subpath index for each dash in [`Self::spans`] and each dot in [`Self::dots`].
    pub(crate) span_sub: Vec<usize>,
    pub(crate) dot_sub: Vec<usize>,
}

#[cfg(test)]
thread_local! {
    /// Dash constructions on this thread.
    pub(super) static DASH_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// About how many dashes [`dash`] cuts `bp` into with the pattern `d`, without making them; 0 for a
/// line it leaves solid.
pub fn dash_count(bp: &BezPath, d: &Dash) -> usize {
    Layout::of(bp, d).map_or(0, |l| l.dashes(d.offset))
}

/// Apply dash pattern `d` to `bp`. `None` when the pattern is invalid (a negative or non-finite
/// entry, as in SVG and PDF) or has no positive length (the line is solid), or is too fine to draw,
/// or `bp` has a coordinate that is not finite (then the line is drawn solid too).
pub fn dash(bp: &BezPath, d: &Dash) -> Option<Dashed> {
    dash_kept(bp, d, &|_| true)
}

/// [`dash`] with only the dashes and dots on the segments of `bp` that `keep` accepts. The pattern
/// runs along every segment as in [`dash`], so a kept dash lies where [`dash`] puts it: a dash
/// running onto a segment left out ends where that segment starts and goes on from where the next
/// kept segment starts. Segments left out still count toward the limit on the number of dashes.
pub fn dash_kept(bp: &BezPath, d: &Dash, keep: &dyn Fn(&PathSeg) -> bool) -> Option<Dashed> {
    #[cfg(test)]
    DASH_BUILDS.with(|builds| builds.set(builds.get() + 1));
    let Layout { pat, period, plans } = Layout::of(bp, d)?;
    // Where an exact pattern starts: `offset` into it.
    let mut off = d.offset.rem_euclid(period);
    let mut ix0 = 0;
    #[allow(clippy::while_float, reason = "`off` is less than the sum of the entries, so about one round of them uses it up")]
    while off > pat[ix0] {
        off -= pat[ix0];
        ix0 = (ix0 + 1) % pat.len();
    }
    let phase = Phase { ix: ix0, rem: pat[ix0] - off, on: ix0 % 2 == 0 };
    let mut out = Dashed::default();
    // The estimates above trust the fitted scales; this counts the pattern entries actually walked,
    // so entries that fit down to nothing can't keep a subpath looping.
    let mut budget = MAX_STEPS as usize;
    for (sub_ix, plan) in plans.iter().enumerate() {
        if !dash_subpath(&mut out, plan, &pat, phase, keep, &mut budget) {
            return None;
        }
        out.span_sub.resize(out.spans.len(), sub_ix);
        out.dot_sub.resize(out.dots.len(), sub_ix);
    }
    Some(out)
}

/// How a pattern runs along a path.
struct Layout {
    /// The pattern's entries, a dash first and an even number of them.
    pat: Vec<f64>,
    /// Their sum.
    period: f64,
    /// Each subpath's part.
    plans: Vec<Plan>,
}

impl Layout {
    /// How `d` runs along `bp`; `None` for a line that is drawn solid ([`dash`]).
    fn of(bp: &BezPath, d: &Dash) -> Option<Self> {
        if d.pattern.iter().any(|v| !v.is_finite() || *v < 0.0) || !d.offset.is_finite() {
            return None;
        }
        let mut pat = d.pattern.clone();
        if !pat.iter().any(|v| *v > MIN_ENTRY) {
            return None;
        }
        // An odd pattern repeats with dashes and gaps swapped (as in SVG and PDF).
        if pat.len() % 2 == 1 {
            pat.extend_from_within(..);
        }
        let period: f64 = pat.iter().sum();
        // Finite entries can still sum to infinity, which has no phase for the pattern's offset.
        if !period.is_finite() {
            return None;
        }
        // A segment without a finite length has no place in the pattern.
        if !bp.is_finite() {
            return None;
        }
        let plans = subpaths(bp)
            .into_iter()
            .map(|(r, closed)| {
                let segs = segments(&bp.elements()[r]);
                let lens = segs.iter().map(|s| segment_length(s, ARCLEN_ACCURACY)).collect();
                if d.align_corners { Plan::fitted(segs, lens, closed, period) } else { Plan::exact(segs, lens, closed, period) }
            })
            .collect();
        let layout = Self { pat, period, plans };
        let restarts = |p: &Plan| p.restart.iter().filter(|r| **r).count() as f64;
        let steps: f64 = layout.plans.iter().map(|p| (p.periods.ceil().max(1.0) + restarts(p)) * layout.pat.len() as f64).sum();
        (layout.entries() <= MAX_DASHES && steps <= MAX_STEPS).then_some(layout)
    }

    /// About how many of the pattern's entries, dashes and gaps, the path holds.
    fn entries(&self) -> f64 {
        self.plans.iter().map(|p| p.periods).sum::<f64>() * self.pat.len() as f64
    }

    /// How many dashes and dots the path holds, give or take one for each subpath. An exact pattern
    /// starts `offset` into it.
    fn dashes(&self, offset: f64) -> usize {
        // Where each dash of a period starts and ends. Dots in one place are one ([`push_dot`]), also
        // the last of a period and the first of the next.
        let (mut starts, mut ends) = (Vec::with_capacity(self.pat.len() / 2), Vec::with_capacity(self.pat.len() / 2));
        let (mut at, mut last_dot) = (0.0, None);
        let first_dot: f64 = self.pat.as_chunks::<2>().0.iter().take_while(|[dash, _]| *dash > 0.0).flatten().sum();
        for [dash, gap] in self.pat.as_chunks::<2>().0 {
            let dot = *dash <= 0.0;
            let again = dot && (last_dot.is_some_and(|dot| at - dot <= SAME_DOT) || (at > first_dot && first_dot + self.period - at <= SAME_DOT));
            if !again {
                starts.push(at);
                ends.push(at + dash);
                last_dot = if dot { Some(at) } else { last_dot };
            }
            at += dash + gap;
        }
        // How many dashes start before `x`, a place along the repeated pattern, and whether it lies
        // past the start of one, within it.
        let before = |x: f64| {
            let whole = (x / self.period).floor().max(0.0);
            let x = x - whole * self.period;
            let started = starts.partition_point(|s| *s < x);
            let within = started > 0 && ends[started - 1] > x;
            ((whole as usize).saturating_mul(starts.len()).saturating_add(started), within)
        };
        let mut count = 0usize;
        for plan in &self.plans {
            let (mut i, mut joins) = (0, false);
            while i < plan.segs.len() {
                let j = (i + 1..plan.segs.len()).find(|&j| plan.restart[j]).unwrap_or(plan.segs.len());
                let from = if plan.restart[i] { self.pat[0] / 2.0 } else { offset.rem_euclid(self.period) };
                let run: f64 = plan.lens[i..j].iter().sum();
                let (first, starts_within) = before(from);
                let (last, ends_within) = before(from + run / plan.scale[i] - EPS);
                count = count.saturating_add(last.saturating_sub(first));
                // A dash runs on into the next run between corners, and through the start of a closed
                // subpath.
                if i == 0 {
                    count = count.saturating_add(usize::from(starts_within));
                    joins = plan.closed && (starts_within || starts.contains(&from));
                }
                if j == plan.segs.len() && joins && ends_within {
                    count = count.saturating_sub(1);
                }
                i = j;
            }
        }
        count
    }
}

/// How the pattern runs along one subpath.
struct Plan {
    segs: Vec<PathSeg>,
    lens: Vec<f64>,
    closed: bool,
    /// The pattern's scale on each segment (1 for exact dashes).
    scale: Vec<f64>,
    /// Segments that start a run between corners: the pattern restarts there in the middle of its
    /// first dash (fitted dashes only).
    restart: Vec<bool>,
    /// Arc length from the subpath's start to the start of `segs` (a fitted closed subpath starts
    /// at its first corner).
    shift: f64,
    /// Periods of the pattern drawn.
    periods: f64,
}

impl Plan {
    fn exact(segs: Vec<PathSeg>, lens: Vec<f64>, closed: bool, period: f64) -> Self {
        let n = segs.len();
        let periods = lens.iter().sum::<f64>() / period;
        Plan { segs, lens, closed, scale: vec![1.0; n], restart: vec![false; n], shift: 0.0, periods }
    }

    fn fitted(mut segs: Vec<PathSeg>, mut lens: Vec<f64>, closed: bool, period: f64) -> Self {
        let n = segs.len();
        // A subpath with no segments (a lone moveto) has no runs to fit.
        if n == 0 {
            return Self::exact(segs, lens, closed, period);
        }
        // Corners: where segments with length meet at a kink (zero-length ones have no direction).
        let live: Vec<usize> = (0..n).filter(|&i| lens[i] > EPS).collect();
        let mut corners: Vec<usize> = live.windows(2).filter(|w| segment_kink(&segs[w[0]], &segs[w[1]])).map(|w| w[1]).collect();
        let mut rot = 0;
        if closed && let (Some(&first), Some(&last)) = (live.first(), live.last()) {
            if segment_kink(&segs[last], &segs[first]) {
                corners.insert(0, first);
            }
            // Start at a corner so that no run crosses the start point.
            rot = corners.first().copied().unwrap_or(0);
        }
        segs.rotate_left(rot);
        lens.rotate_left(rot);
        let shift = lens[n - rot..].iter().sum();
        let mut restart = vec![false; n];
        restart[0] = true;
        for c in corners {
            restart[(c + n - rot) % n] = true;
        }
        let (mut scale, mut periods) = (vec![1.0; n], 0.0);
        let mut i = 0;
        while i < n {
            let j = (i + 1..n).find(|&j| restart[j]).unwrap_or(n);
            let run: f64 = lens[i..j].iter().sum();
            if run > MIN_RUN {
                let k = (run / period + TIE).round().max(1.0);
                scale[i..j].fill(run / (k * period));
                periods += k;
            } else {
                periods += run / period;
            }
            i = j;
        }
        Plan { segs, lens, closed, scale, restart, shift, periods }
    }
}

/// Position in the pattern: entry index, length left in it, and whether it is a dash.
#[derive(Clone, Copy)]
struct Phase {
    ix: usize,
    rem: f64,
    on: bool,
}

/// A dash being collected: its segments and where it starts and ends along its plan.
#[derive(Default)]
struct Piece {
    segs: Vec<PathSeg>,
    start: f64,
    end: f64,
}

impl Piece {
    fn push(&mut self, seg: PathSeg, at: f64) {
        if self.segs.is_empty() {
            self.start = at;
        }
        self.segs.push(seg);
    }
}

/// Dash one subpath; `false` when `budget` (pattern entries left to walk, shared by all subpaths) runs out.
fn dash_subpath(out: &mut Dashed, plan: &Plan, pat: &[f64], mut ph: Phase, keep: &dyn Fn(&PathSeg) -> bool, budget: &mut usize) -> bool {
    let first_dot = out.dots.len();
    let total: f64 = plan.lens.iter().sum();
    // Fraction of the subpath's length at `x` along the plan.
    let frac = |x: f64| {
        if total <= 0.0 {
            return 0.0;
        }
        let f = (x + plan.shift) / total;
        if f > 1.0 { f - 1.0 } else { f }
    };
    let mut dashes: Vec<Piece> = vec![];
    let mut cur = Piece::default();
    let (mut cuts, mut acc, mut starts_on, mut left_out) = (0, 0.0, false, false);
    for (i, (seg, &len)) in plan.segs.iter().zip(&plan.lens).enumerate() {
        let k = plan.scale[i];
        if plan.restart[i] {
            // The dash running into a corner goes on past it; a dot there ends it.
            if pat[0] <= 0.0 && !cur.segs.is_empty() {
                cur.end = acc;
                dashes.push(std::mem::take(&mut cur));
            }
            ph = Phase { ix: 0, rem: pat[0] * k / 2.0, on: true };
        }
        // A segment left out ends the dash running onto it; the pattern still advances along it.
        let kept = keep(seg);
        if !kept {
            left_out = true;
            if !cur.segs.is_empty() {
                cur.end = acc;
                dashes.push(std::mem::take(&mut cur));
            }
        }
        if i == 0 {
            starts_on = kept && ph.on && ph.rem > 0.0;
        }
        let mut s = 0.0;
        loop {
            let left = len - s;
            if ph.rem > left + EPS {
                if kept && ph.on && left > EPS {
                    cur.push(sub(seg, len, s, len), acc + s);
                }
                ph.rem -= left;
                break;
            }
            let end = (s + ph.rem).min(len);
            if kept && ph.on {
                if pat[ph.ix] > 0.0 {
                    if end > s {
                        cur.push(sub(seg, len, s, end), acc + s);
                    }
                    if !cur.segs.is_empty() {
                        cur.end = acc + end;
                        dashes.push(std::mem::take(&mut cur));
                    }
                } else {
                    let t = param(seg, len, end);
                    push_dot(
                        out,
                        first_dot,
                        Dot { at: segment_point(seg, t), dir: segment_tangent(seg, t), t: frac(acc + end), closed: plan.closed },
                    );
                }
            }
            let Some(rest) = budget.checked_sub(1) else { return false };
            *budget = rest;
            cuts += 1;
            s = end;
            ph.ix = (ph.ix + 1) % pat.len();
            ph.rem = pat[ph.ix] * k;
            ph.on = !ph.on;
        }
        acc += len;
    }
    // A fitted open path whose pattern starts with a dot ends on one, whatever the rounding.
    if !plan.closed
        && plan.restart.first().copied().unwrap_or(false)
        && pat[0] <= 0.0
        && let Some(seg) = plan.segs.last()
        && keep(seg)
    {
        push_dot(out, first_dot, Dot { at: seg.end(), dir: segment_tangent(seg, 1.0), t: 1.0, closed: false });
    }
    let ends_on = !cur.segs.is_empty();
    if ends_on {
        cur.end = total;
        dashes.push(cur);
    }
    if plan.closed {
        if cuts == 0 && ends_on && !left_out {
            // One dash all the way round: keep it closed so the start gets a join, not caps.
            let d = dashes.pop().unwrap_or_default();
            write(&mut out.path, &d.segs);
            out.path.close_path();
            out.spans.push((frac(0.0), frac(0.0) + 1.0));
            out.span_closed.push(true);
            return true;
        }
        if starts_on && ends_on && dashes.len() > 1 {
            // The dash running through the start point is one dash.
            let mut last = dashes.pop().unwrap_or_default();
            last.segs.append(&mut dashes[0].segs);
            dashes[0] = Piece { segs: last.segs, start: last.start, end: dashes[0].end + total };
        }
        // A dot on the start point is reached again at the end.
        if out.dots.len() > first_dot + 1 && out.dots[first_dot].at.distance(out.dots[out.dots.len() - 1].at) < 1e-6 {
            out.dots.pop();
        }
    }
    for d in &dashes {
        write(&mut out.path, &d.segs);
        let t0 = frac(d.start);
        out.spans.push((t0, if total > 0.0 { t0 + (d.end - d.start) / total } else { t0 }));
        out.span_closed.push(plan.closed);
    }
    true
}

/// Add `dot` unless the subpath's last dot (from index `first`) is already there: a run ending on
/// a dot meets the next one starting on it.
fn push_dot(out: &mut Dashed, first: usize, dot: Dot) {
    if out.dots[first..].last().is_none_or(|d| d.at.distance(dot.at) > SAME_DOT) {
        out.dots.push(dot);
    }
}

fn write(out: &mut BezPath, segs: &[PathSeg]) {
    let Some(first) = segs.first() else { return };
    out.move_to(first.start());
    for s in segs {
        push_seg(out, s);
    }
}

/// Curve parameter at arc length `s` along `seg` (of total length `len`).
fn param(seg: &PathSeg, len: f64, s: f64) -> f64 {
    segment_param(seg, len, s, ARCLEN_ACCURACY)
}

/// The part of `seg` between arc lengths `s0` and `s1`.
fn sub(seg: &PathSeg, len: f64, s0: f64, s1: f64) -> PathSeg {
    segment_part(seg, param(seg, len, s0)..param(seg, len, s1))
}

/// Outlines of `dots` for a stroke of `width` with `cap`: discs (round), squares turned along the
/// path (projecting) or nothing (butt). Each outline winds like kurbo's stroke outlines, so a dot
/// touching a dash doesn't cancel it under the non-zero rule.
pub fn dot_outline(dots: &[Dot], width: f64, cap: LineCap, tol: f64) -> BezPath {
    let mut out = BezPath::new();
    let r = width / 2.0;
    if r <= 0.0 {
        return out;
    }
    for d in dots {
        match cap {
            LineCap::Butt => {}
            LineCap::Round => out.extend(kurbo::Circle::new(d.at, r).path_elements(tol)),
            LineCap::Square => {
                let (u, n) = (d.dir * r, Vec2::new(-d.dir.y, d.dir.x) * r);
                out.move_to(d.at - u - n);
                out.line_to(d.at + u - n);
                out.line_to(d.at + u + n);
                out.line_to(d.at - u + n);
                out.close_path();
            }
        }
    }
    out
}
