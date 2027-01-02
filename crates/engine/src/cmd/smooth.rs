//! Path smoothing for Object › Path › Smooth (`object.path.smooth`).
//!
//! Each subpath (or direct-selected segment run) is smoothed along its arc length with a
//! progressive Gaussian flow and refitted into smooth cubic Béziers:
//! - Level `0` is an exact no-op so opening the Smooth slider leaves artwork untouched.
//! - Low levels remove jitter and micro-kinks while keeping the drawn contour faithful.
//! - Mid levels smoothly relax bumps, waves and sharp corners into clean Bézier curves.
//! - High levels dramatically simplify the silhouette: open curves flatten toward a single
//!   sweeping arc between their fixed endpoints, and closed loops round toward their best-fit
//!   ellipse (preserving the fundamental harmonic so they never collapse toward a point).
//! - Auto-Smooth analyzes the targeted paths' irregularity (high-frequency deviation, sharp
//!   turns and anchor density) and picks an adaptive level in `15..=65`.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, TAU};

use craft_geom::kurbo::{CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveNearest, Point, Vec2};
use craft_geom::{Anchor, AnchorKind, PathData, SubPath};
use craft_pathops::{START_SNAP, SimplifiedPart, fit_cubics, start_nearest_with_anchors};

/// Default level when `object.path.smooth` is called without `level` or `auto`.
pub(crate) const SMOOTH_DEFAULT_LEVEL: f64 = 50.0;

/// Minimum and maximum levels adaptive Auto-Smooth picks.
const AUTO_MIN_LEVEL: f64 = 15.0;
const AUTO_MAX_LEVEL: f64 = 65.0;

/// Corners sharper than this (hairpin turn-backs) are preserved as cuts.
const SMOOTH_CORNER_DEG: f64 = 179.0;

/// Maximum angle (degrees) between a flattened straight segment and its adjacent tangents.
const LINE_JOIN_DEG: f64 = 0.5;

/// Sampling accuracy as a share of refit tolerance.
const SAMPLE_GAP: f64 = 0.005;

/// Sample budgets bounding work on extreme or dense paths.
const MAX_SEGMENT_SAMPLES: usize = 1 << 14;
const MAX_RUN_SAMPLES: usize = 1 << 18;

/// Grid resolution bounds for arc-length Gaussian flow.
const FLOW_GRID_MIN: usize = 256;
const FLOW_GRID_MAX: usize = 1 << 15;
const FLOW_GRID_PER_SPREAD: f64 = 8.0;

/// Segment sampled along a subpath or partial run.
#[derive(Clone, Copy)]
struct Seg {
    c: CubicBez,
    line: bool,
}

impl Seg {
    fn line(p0: Point, p3: Point) -> Self {
        Self { c: CubicBez::new(p0, p0, p3, p3), line: true }
    }
}

/// Clamp slider level to `0..=100`, defaulting non-finite values to [`SMOOTH_DEFAULT_LEVEL`].
fn clamp_level(level: f64) -> f64 {
    if level.is_finite() { level.clamp(0.0, 100.0) } else { SMOOTH_DEFAULT_LEVEL }
}

/// Gaussian flow spread (share of arc length) for an open run at slider `level`.
///
/// Smoothly progressive across `0..=100`: `0` at 0, `~0.009` at 25 (jags smoothed cleanly),
/// `~0.028` at 50 (shaky lines smoothed while keeping their contour), `~0.136` at 75 (strong
/// relaxation) and `0.65` at 100 (dramatic flattening toward a gentle arc between the fixed
/// endpoints).
fn flow_open_amount(level: f64) -> f64 {
    let t = clamp_level(level) / 100.0;
    if t <= 0.0 {
        return 0.0;
    }
    let t2 = t * t;
    let t6 = t2 * t2 * t2;
    let flow = 0.036 * t + 0.614 * t6;
    if flow < 1.0 / FLOW_GRID_MAX as f64 { 0.0 } else { flow }
}

/// Gaussian flow spread (share of perimeter) for a closed loop at slider `level`.
///
/// Scaled relative to open runs because periodic harmonics carry factor `2π` rather than `π`:
/// `0` at 0, `~0.007` at 25, `~0.042` at 50 (rounded polygons/stars), `~0.129` at 75 and
/// `~0.293` at 100 (dramatic convergence to the loop's best-fit ellipse).
fn flow_closed_amount(level: f64) -> f64 {
    0.45 * flow_open_amount(level)
}

/// Longer side of `path`'s bounding box, or `0.0` when empty or non-finite.
fn path_size(path: &PathData) -> f64 {
    let size = path.bounds().map_or(0.0, |b| b.width().max(b.height()));
    if size.is_finite() { size } else { 0.0 }
}

/// Refit tolerance in document units for a path of `size` at slider `level`.
///
/// Ranges from `0.08%` of `size` just above 0 to `0.32%` at 50 and `0.80%` at 100: tight enough
/// that smoothed circles/ellipses refit into 4 clean smooth anchors rather than 2-anchor lozenges,
/// while aggressively collapsing redundant anchors on open waves and noisy paths.
fn refit_tolerance(size: f64, level: f64) -> f64 {
    let t = clamp_level(level) / 100.0;
    if t <= 0.0 || !size.is_finite() || size <= 0.0 {
        return 0.0;
    }
    size * (0.0008 + 0.0022 * t + 0.0050 * t * t)
}

/// Unit vector, or `None` for a vector no longer than `1e-12` or a non-finite one.
pub(super) fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    if len > 1e-12 && len.is_finite() { Some(v / len) } else { None }
}

/// Direction leaving `c.p0`, robust to retracted handles.
fn start_tangent(c: &CubicBez) -> Vec2 {
    unit(c.p1 - c.p0).or_else(|| unit(c.p2 - c.p0)).or_else(|| unit(c.p3 - c.p0)).unwrap_or(Vec2::new(1.0, 0.0))
}

/// Forward direction arriving at `c.p3`, robust to retracted handles.
fn end_tangent(c: &CubicBez) -> Vec2 {
    unit(c.p3 - c.p2).or_else(|| unit(c.p3 - c.p1)).or_else(|| unit(c.p3 - c.p0)).unwrap_or(Vec2::new(1.0, 0.0))
}

/// Turning angle in degrees between two consecutive segments (`0` = smooth, `180` = reversal).
fn turn_deg(a: &Seg, b: &Seg) -> f64 {
    let (ta, tb) = (end_tangent(&a.c), start_tangent(&b.c));
    ta.dot(tb).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Whether `c` lies within `tol` of the straight line between its endpoints.
fn is_straight(c: &CubicBez, tol: f64) -> bool {
    let line = Line::new(c.p0, c.p3);
    [c.p1, c.p2].into_iter().all(|p| line.nearest(p, 1e-9).distance_sq.sqrt() <= tol)
}

/// Whether replacing `c` with a straight line preserves join directions within [`LINE_JOIN_DEG`].
fn line_keeps_joins(c: &CubicBez, arrive: Vec2, leave: Vec2) -> bool {
    let (Some(dir), Some(arrive), Some(leave)) = (unit(c.p3 - c.p0), unit(arrive), unit(leave)) else { return false };
    let min_cos = LINE_JOIN_DEG.to_radians().cos();
    dir.dot(arrive) >= min_cos && dir.dot(leave) >= min_cos
}

/// Largest second-difference magnitude of `c`'s control polygon (bounds deviation of samples).
fn largest_second_difference(c: &CubicBez) -> f64 {
    let d0 = (c.p2 - c.p1) - (c.p1 - c.p0);
    let d1 = (c.p3 - c.p2) - (c.p2 - c.p1);
    d0.hypot().max(d1.hypot())
}

/// Guarded arc length of a cubic segment.
fn cubic_arclen(c: &CubicBez) -> f64 {
    let chord = c.p0.distance(c.p3);
    let poly = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
    if !poly.is_finite() || poly <= 0.0 {
        return 0.0;
    }
    if poly > 1e9 {
        return 0.5 * (chord + poly);
    }
    let len = c.arclen(1e-4);
    if len.is_finite() { len } else { 0.5 * (chord + poly) }
}

/// Number of evenly spaced parameter samples along `c` for refit tolerance `tol`.
fn sample_steps(c: &CubicBez, tol: f64) -> usize {
    let tol = tol.max(1e-6);
    let len = cubic_arclen(c);
    let by_len = ((len / (tol * 0.5)).ceil() as usize).clamp(4, 256);
    if is_straight(c, tol * SAMPLE_GAP * 0.5) {
        return by_len;
    }
    let curved = (0.75 * largest_second_difference(c) / (tol * SAMPLE_GAP)).sqrt().ceil();
    let curved = if curved.is_finite() { curved as usize } else { MAX_SEGMENT_SAMPLES };
    by_len.max(curved).min(MAX_SEGMENT_SAMPLES)
}

/// Append `steps` uniform parameter samples of `c` to `out` (including `t = 0` when `include_first`).
fn sample_cubic(c: &CubicBez, steps: usize, out: &mut Vec<Point>, include_first: bool) {
    let steps = steps.max(1);
    let start = usize::from(!include_first);
    for i in start..=steps {
        out.push(c.eval(i as f64 / steps as f64));
    }
}

/// Cumulative arc lengths along `pts` and total length, if finite.
fn arc_lengths(pts: &[Point]) -> Option<(Vec<f64>, f64)> {
    let mut s = Vec::with_capacity(pts.len());
    let mut total = 0.0;
    for (i, &p) in pts.iter().enumerate() {
        if let Some(prev) = i.checked_sub(1).and_then(|j| pts.get(j)) {
            total += prev.distance(p);
        }
        s.push(total);
    }
    total.is_finite().then_some((s, total))
}

/// Trapezoidal running integral of piecewise-linear `v` at arc lengths `s`.
fn running_integral(s: &[f64], v: &[Vec2]) -> Option<Vec<Vec2>> {
    let mut acc = Vec2::ZERO;
    let mut out = Vec::with_capacity(v.len());
    for (i, &vi) in v.iter().enumerate() {
        if let (Some(j), Some(&si)) = (i.checked_sub(1), s.get(i))
            && let (Some(&sj), Some(&vj)) = (s.get(j), v.get(j))
        {
            acc += (vj + vi) * (0.5 * (si - sj));
            if !acc.is_finite() {
                return None;
            }
        }
        out.push(acc);
    }
    Some(out)
}

/// Evaluate [`running_integral`] at arbitrary arc length `x` inside `[0, total]`.
fn integral_to(s: &[f64], v: &[Vec2], integral: &[Vec2], x: f64) -> Vec2 {
    let n = s.len().min(v.len()).min(integral.len());
    if n == 0 {
        return Vec2::ZERO;
    }
    let j = s.partition_point(|&t| t <= x).saturating_sub(1).min(n - 1);
    let (Some(&sj), Some(&vj), Some(&ij)) = (s.get(j), v.get(j), integral.get(j)) else { return Vec2::ZERO };
    let dx = x - sj;
    let slope = match (s.get(j + 1), v.get(j + 1)) {
        (Some(&sn), Some(&vn)) if sn > sj && j + 1 < n => (vn - vj) / (sn - sj),
        _ => Vec2::ZERO,
    };
    ij + vj * dx + slope * (0.5 * dx * dx)
}

/// Grid step count for a Gaussian flow of spread `flow`.
fn flow_steps(flow: f64) -> usize {
    let m = (FLOW_GRID_PER_SPREAD / flow).ceil();
    if m.is_finite() { (m as usize).clamp(FLOW_GRID_MIN, FLOW_GRID_MAX) } else { FLOW_GRID_MAX }
}

/// Half-kernel of normalized Gaussian weights out to `4 * spread` grid steps.
fn gaussian_taps(spread: f64) -> Vec<f64> {
    let reach = (4.0 * spread).ceil().max(1.0) as usize;
    let mut g: Vec<f64> = (0..=reach)
        .map(|t| {
            let offset = t as f64 / spread;
            (-0.5 * offset * offset).exp()
        })
        .collect();
    let sum: f64 = g.iter().enumerate().map(|(t, w)| if t == 0 { *w } else { 2.0 * w }).sum();
    if sum.is_finite() && sum > 0.0 {
        g.iter_mut().for_each(|w| *w /= sum);
    }
    g
}

/// Arc-length Gaussian flow on an open polyline with fixed endpoints.
///
/// The offset from the straight chord is odd-mirrored past both endpoints so points near the ends
/// smooth symmetrically while both endpoints remain pinned. The `k`-th half-wave attenuates by
/// `exp(-(k π flow)² / 2)`. Returns the smoothed samples and departure/arrival unit tangents.
fn flow_open(pts: &[Point], flow: f64) -> Option<(Vec<Point>, [Option<Vec2>; 2])> {
    let (Some(&a), Some(&b)) = (pts.first(), pts.last()) else { return Some((Vec::new(), [None, None])) };
    if pts.len() < 3 || !flow.is_finite() || flow <= 0.0 {
        return Some((pts.to_vec(), [None, None]));
    }
    let (s, total) = arc_lengths(pts)?;
    if total == 0.0 {
        return Some((pts.to_vec(), [None, None]));
    }
    let chord = (b - a) / total;
    let offset: Vec<Vec2> = pts.iter().zip(&s).map(|(&p, &si)| p - (a + chord * si)).collect();
    if offset.iter().all(|v| v.hypot() <= 4.0 * f64::EPSILON * total) {
        return Some((pts.to_vec(), [unit(chord); 2]));
    }
    let integral = running_integral(&s, &offset)?;
    let m = flow_steps(flow);
    let h = total / m as f64;
    if h == 0.0 {
        return None;
    }
    let mean_at = |k: usize| {
        if k == 0 || k == m {
            return Vec2::ZERO;
        }
        let x = k as f64 * h;
        (integral_to(&s, &offset, &integral, x + 0.5 * h) - integral_to(&s, &offset, &integral, x - 0.5 * h)) / h
    };
    let taps = gaussian_taps(flow * m as f64);
    let means: Vec<Vec2> = (0..=m).map(mean_at).collect();
    if means.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let period = 2 * m as i64;
    let mirrored = |j: i64| -> Vec2 {
        let r = j.rem_euclid(period) as usize;
        if r <= m { means[r] } else { -means[2 * m - r] }
    };
    let smoothed: Vec<Vec2> = (0..=m as i64)
        .map(|k| {
            let mut acc = mirrored(k) * taps.first().copied().unwrap_or(1.0);
            for (t, &w) in taps.iter().enumerate().skip(1) {
                acc += (mirrored(k - t as i64) + mirrored(k + t as i64)) * w;
            }
            acc
        })
        .collect();
    if smoothed.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut out: Vec<Point> = s
        .iter()
        .map(|&si| {
            let x = si / h;
            let k = (x.floor().max(0.0) as usize).min(m - 1);
            a + chord * si + smoothed[k].lerp(smoothed[k + 1], x - k as f64)
        })
        .collect();
    if out.iter().any(|p| !p.is_finite()) {
        return None;
    }
    if let Some(first) = out.first_mut() {
        *first = a;
    }
    if let Some(last) = out.last_mut() {
        *last = b;
    }
    let leave = chord + (smoothed[1] * 4.0 - smoothed[0] * 3.0 - smoothed[2]) / (2.0 * h);
    let arrive = chord + (smoothed[m] * 3.0 - smoothed[m - 1] * 4.0 + smoothed[m - 2]) / (2.0 * h);
    (leave.is_finite() && arrive.is_finite()).then(|| (out, [unit(leave), unit(arrive)]))
}

/// Periodic arc-length Gaussian flow on a closed loop (`pts.last() == pts.first()`).
///
/// The fundamental once-around Fourier harmonic (best-fit ellipse) is restored to full amplitude
/// so higher harmonics relax cleanly without shrinking the loop toward a point.
fn flow_loop(pts: &[Point], flow: f64) -> Option<Vec<Point>> {
    let Some(&origin) = pts.first() else { return Some(Vec::new()) };
    if pts.len() < 4 || !flow.is_finite() || flow <= 0.0 {
        return Some(pts.to_vec());
    }
    let (s, total) = arc_lengths(pts)?;
    if total == 0.0 {
        return Some(pts.to_vec());
    }
    let v: Vec<Vec2> = pts.iter().map(|&p| p - origin).collect();
    let integral = running_integral(&s, &v)?;
    let whole = integral.last().copied().unwrap_or(Vec2::ZERO);
    let round = |x: f64| {
        let turns = (x / total).floor();
        whole * turns + integral_to(&s, &v, &integral, x - turns * total)
    };
    let m = flow_steps(flow);
    let h = total / m as f64;
    if h == 0.0 {
        return None;
    }
    let mean: Vec<Vec2> = (0..m).map(|k| (round((k as f64 + 0.5) * h) - round((k as f64 - 0.5) * h)) / h).collect();
    if mean.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let at = |j: i64| mean[j.rem_euclid(m as i64) as usize];
    let taps = gaussian_taps(flow * m as f64);
    let mut smoothed: Vec<Vec2> = (0..m as i64)
        .map(|k| {
            let mut acc = at(k) * taps.first().copied().unwrap_or(1.0);
            for (t, &w) in taps.iter().enumerate().skip(1) {
                acc += (at(k - t as i64) + at(k + t as i64)) * w;
            }
            acc
        })
        .collect();
    // Restore the once-around (k = 1) harmonic attenuated by the Gaussian so the loop rounds
    // toward its best-fitting ellipse instead of shrinking toward its centroid.
    let angle = |k: usize| TAU * k as f64 / m as f64;
    let kept: f64 = taps.iter().enumerate().map(|(t, &w)| if t == 0 { w } else { 2.0 * w * angle(t).cos() }).sum();
    let (mut cos_acc, mut sin_acc) = (Vec2::ZERO, Vec2::ZERO);
    for (k, &p) in mean.iter().enumerate() {
        cos_acc += p * angle(k).cos();
        sin_acc += p * angle(k).sin();
    }
    let scale = 2.0 / m as f64 * (1.0 - kept);
    for (k, q) in smoothed.iter_mut().enumerate() {
        *q += (cos_acc * angle(k).cos() + sin_acc * angle(k).sin()) * scale;
    }
    if smoothed.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let mut out: Vec<Point> = s
        .iter()
        .map(|&si| {
            let x = si / h;
            let k = (x.floor().max(0.0) as usize).min(m - 1);
            origin + smoothed[k % m].lerp(smoothed[(k + 1) % m], x - k as f64)
        })
        .collect();
    if out.iter().any(|p| !p.is_finite()) {
        return None;
    }
    if let Some(&start) = out.first()
        && let Some(end) = out.last_mut()
    {
        *end = start;
    }
    Some(out)
}

/// Extract segments of `sp`.
fn subpath_segs(sp: &SubPath) -> Vec<Seg> {
    (0..sp.segment_count()).map(|i| Seg { c: sp.segment(i), line: sp.segment_is_line(i) }).collect()
}

/// Sample a slice of segments into a polyline within `MAX_RUN_SAMPLES`.
fn sample_run(segs: &[Seg], tol: f64) -> Option<Vec<Point>> {
    let mut steps_list: Vec<usize> = segs.iter().map(|s| sample_steps(&s.c, tol)).collect();
    let total: usize = steps_list.iter().copied().sum();
    if total > MAX_RUN_SAMPLES {
        let scale = MAX_RUN_SAMPLES as f64 / total as f64;
        for st in &mut steps_list {
            *st = ((*st as f64 * scale).floor() as usize).max(2);
        }
    }
    let mut pts = Vec::with_capacity(steps_list.iter().sum::<usize>() + 1);
    for (k, (seg, steps)) in segs.iter().zip(steps_list).enumerate() {
        sample_cubic(&seg.c, steps, &mut pts, k == 0);
    }
    if pts.iter().any(|p| !p.is_finite()) { None } else { Some(pts) }
}

/// Convert fitted cubics into [`Seg`]s, marking near-straight segments as lines only when joins
/// remain smooth.
fn cubics_to_segs(fitted: &[CubicBez], t0: Vec2, t1: Vec2, closed: bool, tol: f64) -> Vec<Seg> {
    let mut out = Vec::with_capacity(fitted.len());
    let mut arrive = t0;
    for (k, &c) in fitted.iter().enumerate() {
        let leave = match fitted.get(k + 1) {
            Some(next) => start_tangent(next),
            None if closed => out.first().map_or(t1, |s: &Seg| start_tangent(&s.c)),
            None => t1,
        };
        let line = is_straight(&c, tol * 0.02) && line_keeps_joins(&c, arrive, leave);
        arrive = if line { unit(c.p3 - c.p0).unwrap_or(arrive) } else { end_tangent(&c) };
        out.push(if line { Seg::line(c.p0, c.p3) } else { Seg { c, line } });
    }
    out
}

/// Build a [`SubPath`] from consecutive segments.
fn segs_to_subpath(segs: &[Seg], closed: bool) -> Option<SubPath> {
    if segs.is_empty() {
        return None;
    }
    let n = segs.len();
    let mut anchors = Vec::with_capacity(if closed { n } else { n + 1 });
    if closed {
        for i in 0..n {
            let prev = &segs[(i + n - 1) % n];
            let next = &segs[i];
            let p = next.c.p0;
            let h_in = if prev.line { p } else { prev.c.p2 };
            let h_out = if next.line { p } else { next.c.p1 };
            anchors.push(Anchor::with_handles(p, h_in, h_out));
        }
    } else {
        let first = &segs[0];
        let p0 = first.c.p0;
        anchors.push(Anchor::with_handles(p0, p0, if first.line { p0 } else { first.c.p1 }));
        for w in segs.windows(2) {
            let p = w[1].c.p0;
            let h_in = if w[0].line { p } else { w[0].c.p2 };
            let h_out = if w[1].line { p } else { w[1].c.p1 };
            anchors.push(Anchor::with_handles(p, h_in, h_out));
        }
        let last = &segs[n - 1];
        let pe = last.c.p3;
        anchors.push(Anchor::with_handles(pe, if last.line { pe } else { last.c.p2 }, pe));
    }
    Some(SubPath::new(anchors, closed))
}

/// Whether fitted closed segments collapsed to fewer than 2 segments or zero area.
fn loop_is_flat(segs: &[Seg]) -> bool {
    if segs.len() < 2 {
        return true;
    }
    if segs.len() == 2 && segs[0].line && segs[1].line {
        return true;
    }
    false
}

/// Fit a closed smoothed polyline `pts` (`pts.last() == pts.first()`) into smooth cubics, splitting
/// cleanly across the diameter if a single-shot fit would collapse the loop.
fn fit_closed_smoothed(pts: &[Point], tol: f64) -> Vec<Seg> {
    let n = pts.len();
    if n < 4 {
        return Vec::new();
    }
    let seam_tangent = unit(pts[1] - pts[n - 2]).unwrap_or(Vec2::new(1.0, 0.0));
    let fit_tol = (tol * 0.98).max(1e-6);
    let fitted = fit_cubics(pts, seam_tangent, seam_tangent, fit_tol);
    let segs = cubics_to_segs(&fitted, seam_tangent, seam_tangent, true, tol);
    if !loop_is_flat(&segs) {
        return segs;
    }
    // Split at the sample farthest from `pts[0]` and fit the two halves with smooth tangents.
    let ring = n - 1;
    let p0 = pts[0];
    let split = (1..ring).max_by(|&a, &b| pts[a].distance(p0).total_cmp(&pts[b].distance(p0))).unwrap_or(ring / 2);
    let mid_tangent = unit(pts[(split + 1) % ring] - pts[split - 1]).unwrap_or(-seam_tangent);
    let mut half_a = fit_cubics(&pts[..=split], seam_tangent, mid_tangent, fit_tol);
    let half_b = fit_cubics(&pts[split..], mid_tangent, seam_tangent, fit_tol);
    half_a.extend(half_b);
    let segs = cubics_to_segs(&half_a, seam_tangent, seam_tangent, true, tol);
    if !loop_is_flat(&segs) {
        return segs;
    }
    // Fallback: split into quarters along the smoothed loop.
    let q1 = (ring / 4).max(1);
    let q2 = (ring / 2).max(q1 + 1).min(ring - 2);
    let q3 = (3 * ring / 4).max(q2 + 1).min(ring - 1);
    let indices = [0, q1, q2, q3, ring];
    let tangent_at = |idx: usize| {
        let prev = if idx == 0 { ring - 1 } else { idx - 1 };
        let next = if idx >= ring { 1 } else { (idx + 1) % ring };
        unit(pts[next] - pts[prev]).unwrap_or(seam_tangent)
    };
    let mut all = Vec::new();
    for w in indices.windows(2) {
        let piece = &pts[w[0]..=w[1]];
        if piece.len() >= 2 {
            all.extend(fit_cubics(piece, tangent_at(w[0]), tangent_at(w[1]), fit_tol));
        }
    }
    cubics_to_segs(&all, seam_tangent, seam_tangent, true, tol)
}

/// Smooth and refit an open run of segments with flow `flow` and refit tolerance `tol`.
///
/// `fixed_start` and `fixed_end`, when `Some`, constrain the leaving/arriving tangent at that end
/// (used for smooth joins at the boundaries of a partial direct selection); `None` uses the
/// smoothed direction from `flow_open`.
fn smooth_open_run(segs: &[Seg], flow: f64, tol: f64, fixed_start: Option<Vec2>, fixed_end: Option<Vec2>) -> Option<Vec<Seg>> {
    if segs.is_empty() {
        return None;
    }
    let pts = sample_run(segs, tol)?;
    let (smoothed, [d0, d1]) = flow_open(&pts, flow)?;
    let t0 = fixed_start.or(d0).unwrap_or_else(|| start_tangent(&segs[0].c));
    let t1 = fixed_end.or(d1).unwrap_or_else(|| end_tangent(&segs[segs.len() - 1].c));
    let fitted = fit_cubics(&smoothed, t0, t1, (tol * 0.98).max(1e-6));
    if fitted.is_empty() {
        return None;
    }
    Some(cubics_to_segs(&fitted, t0, t1, false, tol))
}

/// Smooth a whole subpath at slider `level` with refit tolerance `tol`.
fn smooth_subpath(sp: &SubPath, level: f64, tol: f64) -> SubPath {
    smooth_subpath_with_origins(sp, level, tol).0
}

/// Smooth a whole subpath at slider `level` with refit tolerance `tol`, returning surviving
/// `(original_anchor, new_anchor)` pairs for endpoints and preserved hairpin turn-backs.
fn smooth_subpath_with_origins(sp: &SubPath, level: f64, tol: f64) -> (SubPath, Vec<(usize, usize)>) {
    let identity = || (sp.clone(), (0..sp.anchors.len()).map(|i| (i, i)).collect());
    let segs = subpath_segs(sp);
    if segs.is_empty() || tol <= 0.0 {
        return identity();
    }
    let n = segs.len();
    if sp.closed {
        let hairpins: Vec<usize> = (0..n).filter(|&i| turn_deg(&segs[(i + n - 1) % n], &segs[i]) > SMOOTH_CORNER_DEG).collect();
        if hairpins.is_empty() {
            let flow = flow_closed_amount(level);
            let Some(pts) = sample_run(&segs, tol) else { return identity() };
            let Some(smoothed) = flow_loop(&pts, flow) else { return identity() };
            let fitted = fit_closed_smoothed(&smoothed, tol);
            let Some(fit) = segs_to_subpath(&fitted, true) else { return identity() };
            let kept = if fit == *sp { (0..sp.anchors.len()).map(|i| (i, i)).collect() } else { Vec::new() };
            return (fit, kept);
        }
        // Cut at hairpin turn-backs and smooth each piece between them as an open run.
        let flow = flow_open_amount(level);
        let mut rotated = segs.clone();
        rotated.rotate_left(hairpins[0]);
        let mut cuts: Vec<usize> = hairpins.iter().map(|&h| (h + n - hairpins[0]) % n).collect();
        cuts.push(n);
        let mut out = Vec::new();
        let mut kept_raw: Vec<(usize, Option<usize>)> = Vec::new();
        for w in cuts.windows(2) {
            kept_raw.push(((hairpins[0] + w[0]) % n, Some(out.len())));
            let piece = &rotated[w[0]..w[1]];
            match smooth_open_run(piece, flow, tol, None, None) {
                Some(fit) => out.extend(fit),
                None => out.extend_from_slice(piece),
            }
        }
        let Some(fit) = segs_to_subpath(&out, true) else { return identity() };
        let mut mapped: Vec<Option<usize>> = kept_raw.iter().map(|&(_, idx)| idx).collect();
        let fit = match sp.anchors.first() {
            Some(a) => start_nearest_with_anchors(fit, a.p, sp, &mut mapped),
            None => fit,
        };
        let kept = if fit == *sp {
            (0..sp.anchors.len()).map(|i| (i, i)).collect()
        } else {
            kept_raw
                .into_iter()
                .zip(mapped)
                .filter_map(|((old, _), new)| {
                    let new = new?;
                    sp.anchors.get(old).zip(fit.anchors.get(new)).is_some_and(|(o, f)| o.p == f.p).then_some((old, new))
                })
                .collect()
        };
        return (fit, kept);
    }
    // Open subpath: cut only at hairpin turn-backs.
    let flow = flow_open_amount(level);
    let mut cuts: Vec<usize> = (1..n).filter(|&i| turn_deg(&segs[i - 1], &segs[i]) > SMOOTH_CORNER_DEG).collect();
    cuts.insert(0, 0);
    cuts.push(n);
    let mut out = Vec::new();
    let mut kept = vec![(0usize, 0usize)];
    for w in cuts.windows(2) {
        let piece = &segs[w[0]..w[1]];
        match smooth_open_run(piece, flow, tol, None, None) {
            Some(fit) => out.extend(fit),
            None => out.extend_from_slice(piece),
        }
        kept.push((w[1], out.len()));
    }
    let Some(mut result) = segs_to_subpath(&out, false) else { return identity() };
    // Guarantee exact open endpoint positions.
    if let (Some(orig_a), Some(new_a)) = (sp.anchors.first(), result.anchors.first_mut()) {
        new_a.p = orig_a.p;
        new_a.h_in = orig_a.p;
    }
    if let (Some(orig_b), Some(new_b)) = (sp.anchors.last(), result.anchors.last_mut()) {
        new_b.p = orig_b.p;
        new_b.h_out = orig_b.p;
    }
    kept.retain(|&(old, new)| sp.anchors.get(old).zip(result.anchors.get(new)).is_some_and(|(o, f)| o.p == f.p));
    (result, kept)
}

/// `a` with its out (`out`) or in handle replaced by `h`, keeping smooth kind only when handles stay aligned.
fn with_handle(a: Anchor, out: bool, h: Point) -> Anchor {
    let (h_in, h_out) = if out { (a.h_in, h) } else { (h, a.h_out) };
    let kind = if a.kind == AnchorKind::Smooth { Anchor::with_handles(a.p, h_in, h_out).kind } else { AnchorKind::Corner };
    Anchor { p: a.p, h_in, h_out, kind }
}

/// Restart a closed subpath near `start` looking only at segments in `within`, splitting a
/// segment when `split` is true. Returns `(subpath, split_segment_index, new_start_index_before_rotate)`.
fn start_near_within(mut sp: SubPath, start: Point, split: bool, within: std::ops::Range<usize>) -> (SubPath, Option<usize>, usize) {
    let n = sp.anchors.len();
    if !sp.closed || n < 2 {
        return (sp, None, 0);
    }
    let within = within.start.min(n)..within.end.min(n);
    if within.is_empty() {
        return (sp, None, 0);
    }
    if let Some((first, _)) = (within.start..=within.end)
        .map(|j| j % n)
        .map(|j| (j, sp.anchors[j].p.distance(start)))
        .filter(|&(_, d)| d.is_finite() && d <= START_SNAP)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        sp.anchors.rotate_left(first);
        return (sp, None, first);
    }
    let best = within
        .clone()
        .filter_map(|i| {
            let c = sp.segment(i);
            let hit = c.nearest(start, 1e-9);
            let d = hit.distance_sq.sqrt();
            (d.is_finite() && hit.t.is_finite()).then_some((i, hit.t, d))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2));
    let Some((i, t, _)) = best else { return (sp, None, 0) };
    let c = sp.segment(i);
    let at = sp.segment_point(i, t);
    let (first, cut) = if at.distance(c.p0) <= START_SNAP {
        (i, None)
    } else if at.distance(c.p3) <= START_SNAP {
        ((i + 1) % n, None)
    } else if split {
        let mid = if sp.segment_is_line(i) {
            Anchor::corner(at)
        } else {
            let (l, r) = (c.subsegment(0.0..t), c.subsegment(t..1.0));
            sp.anchors[i].h_out = l.p1;
            sp.anchors[(i + 1) % n].h_in = r.p2;
            Anchor::with_handles(at, l.p2, r.p1)
        };
        sp.anchors.insert(i + 1, mid);
        (i + 1, Some(i))
    } else {
        let nearest_anchor = (within.start..=within.end)
            .map(|j| j % n)
            .min_by(|&a, &b| sp.anchors[a].p.distance(start).total_cmp(&sp.anchors[b].p.distance(start)))
            .unwrap_or(0);
        (nearest_anchor, None)
    };
    sp.anchors.rotate_left(first);
    (sp, cut, first)
}

/// Smooth only the `picked` segment runs of `sp`, leaving all other anchors and segments untouched.
fn smooth_partial_subpath(sp: &SubPath, picked: &[bool], level: f64, tol: f64) -> (SubPath, Vec<usize>, Vec<(usize, usize)>) {
    let m = sp.anchors.len();
    let n = picked.len();
    let flow = flow_open_amount(level);
    // Start a closed walk at an anchor outside any picked run so no run wraps across the walk seam.
    let inside = |a: usize| (sp.closed && a == 0 && picked[n - 1] && picked[0]) || (a > 0 && a < n && picked[a - 1] && picked[a]);
    let start = (0..m).find(|&a| !inside(a)).unwrap_or(0);
    let mut anchors = vec![sp.anchors[start]];
    let mut kept = vec![(start, 0)];
    let mut runs = Vec::new();
    let mut start_run = None;
    let mut k = 0;
    while k < n {
        let j = (start + k) % n;
        if !picked[j] {
            let next = (j + 1) % m;
            if k + 1 < n || !sp.closed {
                kept.push((next, anchors.len()));
                anchors.push(sp.anchors[next]);
            }
            k += 1;
            continue;
        }
        let len = (k..n).take_while(|&i| picked[(start + i) % n]).count();
        let run: Vec<Seg> = (k..k + len).map(|i| (start + i) % n).map(|i| Seg { c: sp.segment(i), line: sp.segment_is_line(i) }).collect();
        let end = (start + k + len) % m;
        let first_idx = anchors.len() - 1;
        let start_anchor = anchors[first_idx];
        let end_anchor = sp.anchors[end];
        // Preserve smooth join tangents at boundaries that were already smooth; let corner
        // boundaries follow the smoothed run direction to avoid boundary hooks.
        let fixed_start = (start_anchor.kind == AnchorKind::Smooth).then(|| unit(start_anchor.p - start_anchor.h_in)).flatten();
        let fixed_end = (end_anchor.kind == AnchorKind::Smooth).then(|| unit(end_anchor.h_out - end_anchor.p)).flatten();
        let fitted = smooth_open_run(&run, flow, tol, fixed_start, fixed_end).unwrap_or_default();
        let keep_original = fitted.is_empty();
        if keep_original {
            kept.extend((1..len).map(|i| ((start + k + i) % m, first_idx + i)));
            anchors.extend((k + 1..k + len).map(|i| sp.anchors[(start + i) % m]));
        } else {
            anchors[first_idx] = with_handle(start_anchor, true, if fitted[0].line { start_anchor.p } else { fitted[0].c.p1 });
            for w in fitted.windows(2) {
                let p = w[1].c.p0;
                let h_in = if w[0].line { p } else { w[0].c.p2 };
                let h_out = if w[1].line { p } else { w[1].c.p1 };
                anchors.push(Anchor::with_handles(p, h_in, h_out));
            }
        }
        let segs = first_idx..first_idx + if keep_original { run.len() } else { fitted.len() };
        if sp.closed
            && let Some(i) = (k + 1..k + len).find(|&i| (start + i) % m == 0)
        {
            start_run = Some((segs.clone(), keep_original.then_some(first_idx + (i - k))));
        }
        runs.extend(segs);
        let end_seg = fitted.last().filter(|_| !keep_original);
        if sp.closed && k + len == n {
            if let Some(s) = end_seg {
                anchors[0] = with_handle(anchors[0], false, if s.line { anchors[0].p } else { s.c.p2 });
            }
        } else {
            kept.push((end, anchors.len()));
            anchors.push(match end_seg {
                Some(s) => with_handle(end_anchor, false, if s.line { end_anchor.p } else { s.c.p2 }),
                None => end_anchor,
            });
        }
        k += len;
    }
    if !sp.closed
        && let Some((old_last, new_last)) = m.checked_sub(1).zip(anchors.len().checked_sub(1))
    {
        kept.retain(|&(old, new)| old != 0 && old != old_last && new != 0 && new != new_last);
        kept.extend([(0, 0), (old_last, new_last)]);
    }
    // Restore the original start anchor position on a closed subpath whose run crossed index 0.
    let Some((within, original_start)) = start_run else { return (SubPath::new(anchors, sp.closed), runs, kept) };
    let (out, cut, first) = if let Some(first) = original_start {
        anchors.rotate_left(first);
        (SubPath::new(anchors, sp.closed), None, first)
    } else {
        let fit = SubPath::new(anchors, sp.closed);
        match sp.anchors.first() {
            Some(a) => start_near_within(fit, a.p, true, within),
            None => (fit, None, 0),
        }
    };
    let len = out.anchors.len();
    if len == 0 {
        return (out, runs, kept);
    }
    let turned = |i: usize| (i + len - first) % len;
    let after_cut = |i: usize| i + usize::from(cut.is_some_and(|c| i > c));
    let runs = runs.into_iter().flat_map(|s| [Some(after_cut(s)), (cut == Some(s)).then(|| s + 1)].into_iter().flatten()).map(turned).collect();
    let mut kept: Vec<_> = kept.into_iter().map(|(old, new)| (old, turned(after_cut(new)))).collect();
    if sp.closed
        && !kept.iter().any(|&(old, new)| old == 0 || new == 0)
        && sp.anchors.first().zip(out.anchors.first()).is_some_and(|(old, new)| old.p.distance(new.p) <= 1e-9)
    {
        kept.push((0, 0));
    }
    (out, runs, kept)
}

/// Build an identity `SimplifiedPart` when no smoothing occurs (level 0 or zero-size path).
fn identity_part(path: &PathData, segments: Option<&BTreeSet<(usize, usize)>>) -> SimplifiedPart {
    let segs = match segments {
        Some(picked) => picked.iter().copied().filter(|&(si, i)| path.subpaths.get(si).is_some_and(|sp| i < sp.segment_count())).collect(),
        None => path.subpaths.iter().enumerate().flat_map(|(si, sp)| (0..sp.segment_count()).map(move |i| (si, i))).collect(),
    };
    let anchors = path.anchors().map(|(si, ai, _)| ((si, ai), (si, ai))).collect();
    SimplifiedPart { path: path.clone(), segments: segs, anchors }
}

/// Smooth whole subpaths of `path` at slider `level` (`0..=100`).
///
/// Level `0` returns `path` unchanged.
pub(crate) fn smooth_level(path: &PathData, level: f64) -> PathData {
    let level = clamp_level(level);
    if level <= 0.0 {
        return path.clone();
    }
    let tol = refit_tolerance(path_size(path), level);
    if tol <= 0.0 {
        return path.clone();
    }
    let subpaths = path.subpaths.iter().map(|sp| smooth_subpath(sp, level, tol)).collect();
    PathData::new(subpaths)
}

/// Smooth whole subpaths of `path` at slider `level`, tracking surviving anchor origins.
pub(crate) fn smooth_level_with_origin(path: &PathData, level: f64) -> SimplifiedPart {
    let level = clamp_level(level);
    let tol = refit_tolerance(path_size(path), level);
    if level <= 0.0 || tol <= 0.0 {
        return identity_part(path, None);
    }
    let mut subpaths = Vec::with_capacity(path.subpaths.len());
    let mut anchors = BTreeMap::new();
    let mut segments = BTreeSet::new();
    for (si, sp) in path.subpaths.iter().enumerate() {
        let (fit, kept) = smooth_subpath_with_origins(sp, level, tol);
        anchors.extend(kept.into_iter().map(|(old, new)| ((si, old), (si, new))));
        segments.extend((0..fit.segment_count()).map(|seg| (si, seg)));
        subpaths.push(fit);
    }
    SimplifiedPart { path: PathData::new(subpaths), segments, anchors }
}

/// Smooth only the direct-selected `segments` of `path` at slider `level`.
///
/// Level `0` leaves the path untouched and preserves the selected segments.
pub(crate) fn smooth_part(path: &PathData, segments: &BTreeSet<(usize, usize)>, level: f64) -> SimplifiedPart {
    let level = clamp_level(level);
    let tol = refit_tolerance(path_size(path), level);
    if level <= 0.0 || tol <= 0.0 {
        return identity_part(path, Some(segments));
    }
    let mut runs = BTreeSet::new();
    let mut anchors = BTreeMap::new();
    let mut subpaths = Vec::with_capacity(path.subpaths.len());
    for (si, sp) in path.subpaths.iter().enumerate() {
        let n = sp.segment_count();
        let picked: Vec<bool> = (0..n).map(|i| segments.contains(&(si, i))).collect();
        let ni = subpaths.len();
        if !picked.contains(&true) {
            anchors.extend((0..sp.anchors.len()).map(|ai| ((si, ai), (ni, ai))));
            subpaths.push(sp.clone());
        } else if !picked.contains(&false) {
            let (fit, kept) = smooth_subpath_with_origins(sp, level, tol);
            anchors.extend(kept.into_iter().map(|(old, new)| ((si, old), (ni, new))));
            runs.extend((0..fit.segment_count()).map(|i| (ni, i)));
            subpaths.push(fit);
        } else {
            let (fit, segs, kept) = smooth_partial_subpath(sp, &picked, level, tol);
            runs.extend(segs.into_iter().map(|i| (ni, i)));
            anchors.extend(kept.into_iter().map(|(old, new)| ((si, old), (ni, new))));
            subpaths.push(fit);
        }
    }
    SimplifiedPart { path: PathData::new(subpaths), segments: runs, anchors }
}

/// Measure irregularity `(score in 0..=1, weight)` for one run of segments (`closed` if a full loop).
fn run_irregularity(segs: &[Seg], closed: bool) -> Option<(f64, f64)> {
    let n = segs.len();
    if n == 0 {
        return None;
    }
    // Sample up to ~192 points across the run.
    let per_seg = (192usize / n).clamp(2, 32);
    let mut pts = Vec::with_capacity(n * per_seg + 1);
    for (k, seg) in segs.iter().enumerate() {
        sample_cubic(&seg.c, per_seg, &mut pts, k == 0);
    }
    if pts.len() < 3 || pts.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &p in &pts {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    let size = (max_x - min_x).max(max_y - min_y);
    if !size.is_finite() || size <= 1e-6 {
        return None;
    }
    let (_, total_len) = arc_lengths(&pts)?;
    if total_len <= 1e-6 {
        return None;
    }
    // Signal 1: RMS high-frequency deviation from a light reference Gaussian flow.
    let reference = if closed { flow_loop(&pts, 0.02) } else { flow_open(&pts, 0.04).map(|(p, _)| p) }?;
    let mse = pts.iter().zip(&reference).map(|(a, b)| a.distance_squared(*b)).sum::<f64>() / pts.len() as f64;
    let rms = mse.sqrt();
    let wobble = (rms / (0.02 * size)).clamp(0.0, 1.0);

    // Signal 2: Sharp interior turning angles (kinks above ~10 degrees).
    let join_count = if closed { n } else { n.saturating_sub(1) };
    let mut excess_rad = 0.0;
    let mut kink_count = 0usize;
    for j in 0..join_count {
        let a = &segs[j];
        let b = &segs[(j + 1) % n];
        let turn = turn_deg(a, b).to_radians();
        if turn > 0.175 {
            excess_rad += turn - 0.175;
            kink_count += 1;
        }
    }
    let kink_mag = (excess_rad / (3.0 * PI)).clamp(0.0, 1.0);
    let kink_frac = if join_count > 0 { kink_count as f64 / join_count as f64 } else { 0.0 };
    let kinkiness = (0.65 * kink_mag + 0.35 * kink_frac).clamp(0.0, 1.0);

    // Signal 3: Anchor density excess (only boosts score when wobble or kinks are present).
    let anchor_count = if closed { n } else { n + 1 };
    let density = (anchor_count.saturating_sub(4) as f64 / 64.0).clamp(0.0, 1.0);

    let score = (0.48 * wobble + 0.42 * kinkiness + 0.10 * density * wobble.max(kinkiness)).clamp(0.0, 1.0);
    Some((score, total_len))
}

/// Analyze one path (or its direct-selected segment runs) and accumulate `(weighted_score, weight)`.
fn analyze_path(path: &PathData, picked: Option<&BTreeSet<(usize, usize)>>, acc: &mut (f64, f64)) {
    for (si, sp) in path.subpaths.iter().enumerate() {
        let n = sp.segment_count();
        if n == 0 {
            continue;
        }
        let Some(picked_set) = picked else {
            let segs = subpath_segs(sp);
            if let Some((score, w)) = run_irregularity(&segs, sp.closed) {
                acc.0 += score * w;
                acc.1 += w;
            }
            continue;
        };
        let mask: Vec<bool> = (0..n).map(|i| picked_set.contains(&(si, i))).collect();
        if !mask.contains(&true) {
            continue;
        }
        if !mask.contains(&false) {
            let segs = subpath_segs(sp);
            if let Some((score, w)) = run_irregularity(&segs, sp.closed) {
                acc.0 += score * w;
                acc.1 += w;
            }
            continue;
        }
        let m = sp.anchors.len();
        let inside = |a: usize| (sp.closed && a == 0 && mask[n - 1] && mask[0]) || (a > 0 && a < n && mask[a - 1] && mask[a]);
        let start = (0..m).find(|&a| !inside(a)).unwrap_or(0);
        let mut k = 0;
        while k < n {
            let j = (start + k) % n;
            if !mask[j] {
                k += 1;
                continue;
            }
            let len = (k..n).take_while(|&i| mask[(start + i) % n]).count();
            let segs: Vec<Seg> = (k..k + len).map(|i| (start + i) % n).map(|i| Seg { c: sp.segment(i), line: sp.segment_is_line(i) }).collect();
            if let Some((score, w)) = run_irregularity(&segs, false) {
                acc.0 += score * w;
                acc.1 += w;
            }
            k += len;
        }
    }
}

/// Compute the adaptive Auto-Smooth level (`15..=65`) for a slice of `(path, selected_segments)`.
pub(crate) fn adaptive_auto_level<'a>(targets: impl IntoIterator<Item = (&'a PathData, Option<BTreeSet<(usize, usize)>>)>) -> f64 {
    let mut acc = (0.0, 0.0);
    for (path, picked) in targets {
        analyze_path(path, picked.as_ref(), &mut acc);
    }
    if acc.1 <= 0.0 || !acc.0.is_finite() {
        return SMOOTH_DEFAULT_LEVEL;
    }
    let score = (acc.0 / acc.1).clamp(0.0, 1.0);
    (AUTO_MIN_LEVEL + (AUTO_MAX_LEVEL - AUTO_MIN_LEVEL) * score).round().clamp(AUTO_MIN_LEVEL, AUTO_MAX_LEVEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formula of a cubic misses these sides by a rounding error at many places on them.
    #[test]
    fn a_start_put_on_a_straight_side_is_exactly_on_it() {
        let corners = [(100.1, 57.3), (501.3, 57.3), (501.3, 882.7), (100.1, 882.7)].map(Point::from);
        let frame = SubPath::polyline(&corners, true);
        for (side, from) in corners.into_iter().enumerate() {
            let to = corners[(side + 1) % 4];
            for k in 1..20 {
                let near = from.lerp(to, f64::from(k) / 20.0);
                let (out, cut, first) = start_near_within(frame.clone(), near, true, 0..4);
                assert_eq!((out.anchors.len(), cut, first), (5, Some(side), side + 1));
                let at = out.anchors[0].p;
                assert!(at.distance(near) < 1e-3, "{at:?} for {near:?}");
                assert!(if from.x == to.x { at.x == from.x } else { at.y == from.y }, "{at:?} on side {side}");
            }
        }
    }
}
