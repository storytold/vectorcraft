use std::borrow::Cow;

use super::{Deserialize, Serialize};

/// Variable-width profile: (position 0..1 along the path, left width factor, right width factor),
/// in order along the path. Two points at the same position make a discontinuous point: the
/// first is the width just before it, the second the width just after it (a step).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidthProfile {
    pub points: Vec<(f64, f64, f64)>,
}

#[derive(Clone, Copy, Debug)]
struct StepCluster {
    lo: f64,
    hi: f64,
    before: (f64, f64),
    after: (f64, f64),
}

/// Pre-indexed step clusters for `O(log C)` lookup across dense profiles.
#[derive(Clone, Debug, Default)]
pub struct StepClusters {
    clusters: Vec<StepCluster>,
}

impl StepClusters {
    /// Return the outer `(before, after)` limits of the step cluster covering `u` (within `1e-12`).
    pub fn at(&self, u: f64) -> Option<((f64, f64), (f64, f64))> {
        let i = self.clusters.partition_point(|c| c.hi < u - 1e-12);
        let c = self.clusters.get(i).filter(|c| c.lo <= u + 1e-12 && c.hi >= u - 1e-12)?;
        if let Some(next) = self.clusters.get(i + 1).filter(|n| n.lo <= u + 1e-12 && n.hi >= u - 1e-12) {
            let d_cur = (u - 0.5 * (c.lo + c.hi)).abs();
            let d_next = (u - 0.5 * (next.lo + next.hi)).abs();
            if d_next < d_cur {
                return Some((next.before, next.after));
            }
        }
        Some((c.before, c.after))
    }
}

/// A built-in width profile (the Stroke panel's Profile list).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfilePreset {
    /// Stable id used by `stroke.set {profile}`.
    pub id: &'static str,
    /// Menu label.
    pub label: &'static str,
    /// (t, left, right) width points.
    pub points: &'static [(f64, f64, f64)],
}

impl WidthProfile {
    /// (left, right) width factors at `t`: a smooth curve through the points ([`Self::at_points`]).
    pub fn at(&self, t: f64) -> (f64, f64) {
        Self::at_points(&self.points, t)
    }
    /// [`Self::at`] of a profile's points (a preset's or a saved profile's).
    ///
    /// Each side runs through its points on a cubic Hermite curve, its slope at each one the
    /// weighted harmonic mean of the secants either side (Fritsch–Carlson). That is C1 continuous
    /// and monotone between points, so it never overshoots them, a point eases into its neighbours
    /// instead of making a corner, and moving one reshapes the curve as far as its neighbours'
    /// neighbours (their slopes depend on it). The ends of a run take the span's own slope, so a
    /// two-point profile stays a straight taper. Two points at one `t` are still a step: each run
    /// either side ends independently at it.
    ///
    /// A profile with a smooth seam ([`Self::smooth_seam`]) is read as one closed loop instead:
    /// the run wraps from its last point before the seam pair to its first point after it, and
    /// the seam pair only records the loop's widths at the start.
    pub fn at_points(p: &[(f64, f64, f64)], t: f64) -> (f64, f64) {
        if p.is_empty() {
            return (1.0, 1.0);
        }
        if let Some(ends) = smooth_seam_of(p) {
            return loop_at(p, ends, t.clamp(0.0, 1.0));
        }
        if t <= p[0].0 {
            return (p[0].1, p[0].2);
        }
        // (Positions go forward; found in log time, so a long profile read from a file is cheap to ask.)
        let i = p.partition_point(|q| q.0 < t);
        match i.checked_sub(1) {
            Some(j) if i < p.len() => span_at(p, j, t),
            _ => p.last().map_or((1.0, 1.0), |l| (l.1, l.2)),
        }
    }
    /// The built-in profiles, in menu order. "uniform" is the plain stroke (no profile).
    pub const PRESETS: [ProfilePreset; 7] = [
        ProfilePreset { id: "uniform", label: "Uniform", points: &[(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] },
        ProfilePreset { id: "lens", label: "Lens", points: &[(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)] },
        ProfilePreset { id: "taperStart", label: "Taper Start", points: &[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)] },
        ProfilePreset { id: "taperEnd", label: "Taper End", points: &[(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)] },
        // Full width at both ends, pinched to a quarter in the middle.
        ProfilePreset { id: "pinch", label: "Pinch", points: &[(0.0, 1.0, 1.0), (0.5, 0.25, 0.25), (1.0, 1.0, 1.0)] },
        // A round head a fifth of the way along, then a long taper to the end.
        ProfilePreset { id: "teardrop", label: "Teardrop", points: &[(0.0, 0.0, 0.0), (0.2, 1.0, 1.0), (1.0, 0.0, 0.0)] },
        // Two swells between narrow necks.
        ProfilePreset { id: "wave", label: "Wave", points: &[(0.0, 0.3, 0.3), (0.25, 1.0, 1.0), (0.5, 0.3, 0.3), (0.75, 1.0, 1.0), (1.0, 0.3, 0.3)] },
    ];
    /// The widest the stroke gets, as a multiple of its weight, 1 for a profile without points.
    /// Each side's smooth curve stays between the widths of the two points of each span
    /// ([`Self::at_points`]), but the two sides needn't peak together, so a span counts its wider
    /// left and its wider right.
    pub fn widest(&self) -> f64 {
        let p = &self.points;
        if p.is_empty() {
            return 1.0;
        }
        let total = |l: f64, r: f64| (l.max(0.0) + r.max(0.0)) / 2.0;
        let spans = p.windows(2).map(|w| total(w[0].1.max(w[1].1), w[0].2.max(w[1].2)));
        p.iter().map(|&(_, l, r)| total(l, r)).chain(spans).fold(0.0, f64::max)
    }

    /// Positions `t` in `[lo, hi]` where the derivative `dw/dt` of the `left` (or right) side of
    /// this profile equals `target_slope`, plus every interior span boundary in `[lo, hi]`.
    pub(crate) fn slope_roots(&self, left: bool, lo: f64, hi: f64, target_slope: f64) -> Vec<f64> {
        let p = &self.points;
        let mut out = vec![lo, hi];
        if p.len() < 2 || !target_slope.is_finite() {
            return out;
        }
        let v: fn(&(f64, f64, f64)) -> f64 = if left { |q| q.1 } else { |q| q.2 };
        // A smooth seam: the spans of the loop, the one across the start read on both sides of it.
        if let Some((a, b)) = smooth_seam_of(p) {
            let inner = &p[a + 1..b];
            let count = |at: usize| isize::try_from(at).unwrap_or(0);
            // From the span `lo` is in (-1: the one across the start) to the one `hi` is in.
            for k in count(inner.partition_point(|q| q.0 < lo)) - 1..count(inner.partition_point(|q| q.0 <= hi)) {
                let window = [k - 1, k, k + 1, k + 2].map(|i| looped(p, (a, b), i));
                span_slope_roots(&window, 1, v, (lo, hi, target_slope), &mut out);
            }
            return out;
        }
        let start = p.partition_point(|q| q.0 < lo).saturating_sub(1);
        for j in start..p.len().saturating_sub(1) {
            if p[j].0 > hi {
                break;
            }
            span_slope_roots(p, j, v, (lo, hi, target_slope), &mut out);
        }
        out
    }
    /// The built-in profile with this id.
    pub fn preset(id: &str) -> Option<Self> {
        Self::PRESETS.iter().find(|p| p.id == id).map(|p| Self { points: p.points.to_vec() })
    }
    /// The id of the built-in profile these points match, if any.
    pub fn preset_id(&self) -> Option<&'static str> {
        Self::PRESETS.iter().find(|p| p.points == self.points.as_slice()).map(|p| p.id)
    }
    /// The id of a stroke's profile: "uniform" without one, "custom" when it matches no preset.
    pub fn id_of(p: Option<&Self>) -> &'static str {
        p.map_or(Some("uniform"), Self::preset_id).unwrap_or("custom")
    }
    /// The lens profile (thin ends, full width in the middle).
    pub fn lens() -> Self {
        Self::preset("lens").unwrap_or_default()
    }
    pub fn taper_end() -> Self {
        Self::preset("taperEnd").unwrap_or_default()
    }
    pub fn taper_start() -> Self {
        Self::preset("taperStart").unwrap_or_default()
    }
    /// The two points at the seam of a closed path: the first point, at 0, and the last, at 1, each
    /// the only point within `1e-6` of its place. On a closed path both sit where it starts and
    /// ends. None when the profile has no such pair.
    pub fn seam(&self) -> Option<(usize, usize)> {
        seam_of(&self.points)
    }
    /// [`Self::seam`] of a profile's points, when it matches: the two points have the same widths,
    /// so on a closed path they make no step. → those (left, right) factors.
    pub fn matched_seam(points: &[(f64, f64, f64)]) -> Option<(f64, f64)> {
        let (a, b) = seam_of(points)?;
        let (p, q) = (points[a], points[b]);
        (p.1 == q.1 && p.2 == q.2).then_some((p.1, p.2))
    }
    /// Whether the seam pair ([`Self::seam`]) has the stroke's own weight on both sides of both
    /// points, as on a path whose seam is not smooth when its first width point is added.
    pub fn seam_is_weight(&self) -> bool {
        self.seam().is_some_and(|(a, b)| [self.points[a], self.points[b]].iter().all(|q| q.1 == 1.0 && q.2 == 1.0))
    }
    /// Whether the profile runs round a closed path as one loop: its seam pair (the first point,
    /// at 0, and the last, at 1) has the same widths, and those are the widths the closed curve
    /// through the other points has at the start ([`Self::snap_seam`]). [`Self::at`] then reads
    /// that closed curve everywhere, so the width and its slope run on across the start. That is
    /// the seam the Width tool keeps on a closed path whose start is smooth.
    pub fn smooth_seam(&self) -> bool {
        Self::has_smooth_seam(&self.points)
    }
    /// [`Self::smooth_seam`] of a profile's points.
    pub fn has_smooth_seam(points: &[(f64, f64, f64)]) -> bool {
        smooth_seam_of(points).is_some()
    }
    /// Whether every point has the same widths.
    pub fn is_even(&self) -> bool {
        self.points.windows(2).all(|q| q[0].1 == q[1].1 && q[0].2 == q[1].2)
    }
    /// Give both points of the seam pair ([`Self::seam`]) the widths the closed curve through the
    /// other points has at the start, so [`Self::smooth_seam`] holds. With one other point that
    /// curve is flat at its widths. Without a seam pair or another point, the points stay as they
    /// are.
    pub fn snap_seam(points: &mut [(f64, f64, f64)]) {
        let Some((a, b)) = seam_of(points).filter(|(a, b)| a + 1 < *b) else { return };
        let (l, r) = loop_at(points, (a, b), 0.0);
        if !(l.is_finite() && r.is_finite()) {
            return;
        }
        for i in [a, b] {
            (points[i].1, points[i].2) = (l, r);
        }
    }
    /// How far inside the start of a closed path a width point at the start itself sits on a
    /// profile with a smooth seam ([`Self::off_seam`]).
    pub const SEAM_INSET: f64 = 1e-4;
    /// Where a width point at `t` goes on a profile with a smooth seam: at least
    /// [`Self::SEAM_INSET`] from 0 and 1 (from 1 itself, to just past the start), so it is a point
    /// of the loop and the seam pair only follows the curve past it.
    pub fn off_seam(t: f64) -> f64 {
        if t >= 1.0 - NEAR { Self::SEAM_INSET } else { t.clamp(Self::SEAM_INSET, 1.0 - Self::SEAM_INSET) }
    }
    /// [`Self::off_seam`] for a width point put on this profile at `t`. Where another point already
    /// is there (within `1e-6`, the seam pair aside), that point's own place, however near the start.
    pub fn place_off_seam(&self, t: f64) -> f64 {
        let inner = self.seam().and_then(|(a, b)| self.points.get(a + 1..b)).unwrap_or_default();
        inner.iter().map(|q| q.0).find(|at| (at - t).abs() <= NEAR).unwrap_or_else(|| Self::off_seam(t))
    }
    /// Keep a matched seam pair on a closed path at the same width. A direct assignment sets both
    /// entries to the given factors. Otherwise, combine the adjoining adjustments to both entries
    /// relative to `before`, the shared factors before the edit. Leave non-finite factors for the
    /// caller to reject.
    pub fn rejoin_seam(points: &mut [(f64, f64, f64)], before: (f64, f64), assigned: Option<(f64, f64)>) {
        let Some((a, b)) = seam_of(points) else { return };
        let (p, q) = (points[a], points[b]);
        let both = |x: f64, y: f64, old: f64| {
            if y == old {
                return x;
            }
            if x == old {
                return y;
            }
            let v = if old > 1e-9 { x * (y / old) } else { x + y - old };
            if v.is_finite() { v.max(0.0) } else { v }
        };
        let joined = assigned.unwrap_or_else(|| (both(p.1, q.1, before.0), both(p.2, q.2, before.1)));
        for i in [a, b] {
            (points[i].1, points[i].2) = joined;
        }
    }
    /// The (left, right) limits at a closed path's seam: `(incoming_to_1, outgoing_from_0)`.
    /// Unlike [`Self::around`], an interior step near `0` or `1` (within `1e-7`) is not treated
    /// as a seam step: only knots actually at the boundary (`<= 1e-12` or `>= 1.0 - 1e-12`) can
    /// step at the seam.
    pub fn seam_limits(&self) -> ((f64, f64), (f64, f64)) {
        let p = &self.points;
        let Some(first) = p.first() else { return ((1.0, 1.0), (1.0, 1.0)) };
        let i1 = p.partition_point(|q| q.0 < 1.0 - 1e-12).min(p.len() - 1);
        let k0 = p.partition_point(|q| q.0 <= 1e-12);
        let o0 = if k0 > 0 { p[k0 - 1] } else { *first };
        ((p[i1].1, p[i1].2), (o0.1, o0.2))
    }
    /// Rotate this profile into path coordinates for a closed subpath whose profile starts at
    /// `start` (`0..1`): path `0` and `1` sit at profile coordinate `1 - start` with matched knots,
    /// and the profile's own `0`/`1` seam (`seam_limits`) lands at path `start`. A profile with a
    /// smooth seam ([`Self::smooth_seam`]) has no step or knot to land there and stays a loop.
    pub fn shifted_by(&self, start: f64) -> Self {
        let ps = super::normalize_profile_start(start);
        if ps == 0.0 || self.points.is_empty() {
            return self.clone();
        }
        // A loop has no ends to keep: its points turn round it and the seam pair follows the curve
        // at the new start, so every width stays as it was.
        if let Some((a, b)) = smooth_seam_of(&self.points) {
            let inner = &self.points[a + 1..b];
            let mut cut = inner.partition_point(|q| q.0 < 1.0 - ps - NEAR);
            // Both halves of a step stay together, after the new start.
            while cut > 0 && inner.get(cut).is_some_and(|q| q.0 - inner[cut - 1].0 <= STEP) {
                cut -= 1;
            }
            let after = inner[cut..].iter().map(|&(t, l, r)| (t - (1.0 - ps), l, r));
            let before = inner[..cut].iter().map(|&(t, l, r)| (t + ps, l, r));
            let mut points = vec![(0.0, 1.0, 1.0)];
            points.extend(after.chain(before));
            points.push((1.0, 1.0, 1.0));
            clear_start(&mut points);
            Self::snap_seam(&mut points);
            return Self { points };
        }
        const CUT_SAMPLES: usize = 32;
        let seam = 1.0 - ps;
        let other_spans = self.points.windows(2).filter(|w| w[1].0 - w[0].0 > 1e-9 && !(w[0].0 < seam - 1e-12 && w[1].0 > seam + 1e-12)).count();
        let other_budget = 256_usize.saturating_sub(self.points.len());
        let other_samples = 1 + other_budget.checked_div(other_spans).unwrap_or(0).min(7);
        let mut pts: Vec<(f64, (f64, f64))> = Vec::with_capacity(self.points.len() + CUT_SAMPLES + other_budget);
        for (idx, &(t, l, r)) in self.points.iter().enumerate() {
            pts.push((t, (l, r)));
            if let Some(&(next_t, _, _)) = self.points.get(idx + 1)
                && next_t - t > 1e-9
            {
                let is_cut = t < seam - 1e-12 && next_t > seam + 1e-12;
                let samples = if is_cut { CUT_SAMPLES } else { other_samples };
                for k in 1..samples {
                    let f = t + (next_t - t) * k as f64 / samples as f64;
                    pts.push((f, self.at(f)));
                }
            }
        }
        let i = pts.partition_point(|q| q.0 < seam - 1e-12);
        let j = pts.partition_point(|q| q.0 <= seam + 1e-12).max(i);
        let (before_s, after_s) = match pts.get(i..j) {
            Some([p, .., q]) => (p.1, q.1),
            Some([p]) => (p.1, p.1),
            _ => (self.at(seam), self.at(seam)),
        };
        let (before_seam, after_seam) = self.seam_limits();
        let mut out = Vec::with_capacity(pts.len() + 4);
        out.push((0.0, after_s.0, after_s.1));
        for &(t, (l, r)) in pts.get(j..).unwrap_or_default() {
            if t < 1.0 - 1e-12 {
                out.push(((t - seam).clamp(0.0, 1.0), l, r));
            }
        }
        out.push((ps, before_seam.0, before_seam.1));
        out.push((ps, after_seam.0, after_seam.1));
        for &(t, (l, r)) in pts.get(..i).unwrap_or_default() {
            if t > 1e-12 {
                out.push(((t + ps).clamp(0.0, 1.0), l, r));
            }
        }
        out.push((1.0, before_s.0, before_s.1));
        Self { points: out }
    }
    /// Split this profile at `t` (`0..=1`) for an open subpath cut there, preserving the
    /// original width points, cut boundary width(s) (including any step at `t`), and adding
    /// minimal interior samples only where a curved span would otherwise deviate from `self`.
    /// Returns an error if a steep span cannot be refined within tolerance.
    pub fn split_at(&self, t: f64) -> Result<(Self, Self), &'static str> {
        let p = &self.points;
        if p.is_empty() {
            return Ok((Self::default(), Self::default()));
        }
        let cut = t.clamp(0.0, 1.0);
        let (before, after, left_end, right_start) = split_limits(self, cut);
        let left = if cut <= 1e-12 {
            vec![(0.0, before.0, before.1), (1.0, before.0, before.1)]
        } else {
            let mut pts: Vec<(f64, f64, f64)> = p[..left_end].iter().map(|&(q, l, r)| ((q / cut).clamp(0.0, 1.0), l, r)).collect();
            if pts.is_empty() {
                let start = self.at(0.0);
                pts.push((0.0, start.0, start.1));
            }
            pts.push((1.0, before.0, before.1));
            refine_profile(self, |x| x * cut, pts)?
        };
        let right = if cut >= 1.0 - 1e-12 {
            vec![(0.0, after.0, after.1), (1.0, after.0, after.1)]
        } else {
            let rest = 1.0 - cut;
            let mut pts = Vec::with_capacity(p.len() - right_start + 2);
            pts.push((0.0, after.0, after.1));
            pts.extend(p[right_start..].iter().map(|&(q, l, r)| (((q - cut) / rest).clamp(0.0, 1.0), l, r)));
            if pts.len() == 1 {
                pts.push((1.0, after.0, after.1));
            }
            refine_profile(self, |x| cut + x * rest, pts)?
        };
        Ok((Self { points: left }, Self { points: right }))
    }
    /// Rotate this profile for a closed subpath opened at arc-length fraction `cut_path_t`
    /// (`0..=1`), given its previous `profile_start`, so every width point stays at its old
    /// position on the newly open path (with `profile_start` reset to `0.0`). Keeps the
    /// original width points, cut boundary width(s), and old seam point(s), adding minimal
    /// interior samples only where a curved span would otherwise deviate from `self`.
    /// Returns an error if a steep span cannot be refined within tolerance.
    pub fn rotated_to_open(&self, cut_path_t: f64, profile_start: f64) -> Result<Self, &'static str> {
        let p = &self.points;
        if p.is_empty() {
            return Ok(self.clone());
        }
        let start = super::normalize_profile_start(profile_start);
        let u = (cut_path_t - start).rem_euclid(1.0);
        if u <= 1e-12 || u >= 1.0 - 1e-12 {
            return Ok(self.clone());
        }
        let (before_u, after_u, left_end, right_start) = split_limits(self, u);
        let (before_seam, after_seam) = self.seam_limits();
        let seam_t = (1.0 - u).clamp(0.0, 1.0);
        let mut out = Vec::with_capacity(p.len() + 4);
        out.push((0.0, after_u.0, after_u.1));
        for &(q, l, r) in &p[right_start..] {
            if q < 1.0 - 1e-12 {
                out.push(((q - u).clamp(0.0, 1.0), l, r));
            }
        }
        out.push((seam_t, before_seam.0, before_seam.1));
        if before_seam != after_seam {
            out.push((seam_t, after_seam.0, after_seam.1));
        }
        for &(q, l, r) in &p[..left_end] {
            if q > 1e-12 {
                out.push(((q + seam_t).clamp(0.0, 1.0), l, r));
            }
        }
        out.push((1.0, before_u.0, before_u.1));
        Ok(Self { points: refine_profile(self, |x| if x < seam_t { x + u } else { x - seam_t }, out)? })
    }
    /// Pre-index all step clusters (`<= 1e-9` consecutive knot spacing) once in `O(N)` so repeated
    /// lookups over dense profiles run in `O(log C)` without rescanning clusters.
    pub fn step_clusters(&self) -> StepClusters {
        Self::clusters_of(&self.points)
    }
    /// The (left, right) factors just before and just after `u` as the stroke's outline of an open path
    /// draws them: the limits of the step [`Self::step_clusters`] has at `u`, or the width there. Unlike
    /// [`Self::around`] it does not count a step near `u`. Only the points around `u` are read.
    pub fn drawn_around(&self, u: f64) -> ((f64, f64), (f64, f64)) {
        let p = &self.points;
        let mut from = p.partition_point(|q| q.0 < u).saturating_sub(1);
        while from > 0 && (p[from].0 - p[from - 1].0).abs() <= 1e-9 {
            from -= 1;
        }
        let mut to = p.partition_point(|q| q.0 < u);
        while to < p.len() && (to == 0 || p[to].0 <= u + 1e-12 || (p[to].0 - p[to - 1].0).abs() <= 1e-9) {
            to += 1;
        }
        Self::clusters_of(&p[from..to]).at(u).unwrap_or_else(|| {
            let v = self.at(u);
            (v, v)
        })
    }
    /// [`Self::step_clusters`] of the points `pts`.
    fn clusters_of(pts: &[(f64, f64, f64)]) -> StepClusters {
        let mut clusters = Vec::new();
        let mut i = 0;
        while i < pts.len() {
            let mut end = i;
            while end + 1 < pts.len() && (pts[end + 1].0 - pts[end].0).abs() <= 1e-9 {
                end += 1;
            }
            if end > i {
                let mut exact = false;
                let mut k = i;
                while k <= end {
                    let t = pts[k].0;
                    let mut m = k + 1;
                    while m <= end && (pts[m].0 - t).abs() <= 1e-12 {
                        m += 1;
                    }
                    if m - k > 1 {
                        exact = true;
                        clusters.push(StepCluster { lo: t, hi: t, before: (pts[k].1, pts[k].2), after: (pts[m - 1].1, pts[m - 1].2) });
                    }
                    k = m;
                }
                if !exact {
                    clusters.push(StepCluster { lo: pts[i].0, hi: pts[end].0, before: (pts[i].1, pts[i].2), after: (pts[end].1, pts[end].2) });
                }
            }
            i = end + 1;
        }
        StepClusters { clusters }
    }
    /// The (left, right) factors just before and just after `t`: they differ only at a
    /// discontinuous point (two points at `t`, within `1e-7`).
    pub fn around(&self, t: f64) -> ((f64, f64), (f64, f64)) {
        let p = &self.points;
        // The same distance test below, so a point exactly 1e-7 before `t` is never skipped by rounding.
        let i = p.partition_point(|q| q.0 < t && (q.0 - t).abs() > 1e-7);
        if let Some(first) = p.get(i).filter(|q| (q.0 - t).abs() <= 1e-7) {
            let j = i + p[i..].partition_point(|q| q.0 - first.0 <= 1e-9) - 1;
            if j > i {
                return ((first.1, first.2), (p[j].1, p[j].2));
            }
        }
        let v = self.at(t);
        (v, v)
    }
}

/// Pen pressure recorded along a stroke (the Paintbrush with a graphics tablet): (position 0..1
/// along the path, pressure 0..1) samples in order, positions measured as a [`WidthProfile`]'s
/// are. The pen's tilt and an airbrush pen's finger wheel are kept the same way
/// ([`StrokeLayer::tilt`], [`StrokeLayer::wheel`]). Brushes with Pressure, Tilt or Stylus Wheel
/// variation read them; everything else ignores them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PressureProfile {
    pub points: Vec<(f64, f64)>,
}

impl PressureProfile {
    /// The pressure of a stroke drawn without one (a mouse, or a path the brush was applied to):
    /// half way, so a Pressure brush draws its own value there.
    pub const MID: f64 = 0.5;
    /// The most samples a stroke keeps (after simplifying them).
    pub const MAX_POINTS: usize = 512;
    /// How far (in pressure) simplifying may move the recorded curve.
    const TOLERANCE: f64 = 0.01;

    /// The pressure at `t` (0..1), linear between samples; [`Self::MID`] without any.
    pub fn at(&self, t: f64) -> f64 {
        // Position quantization can put an interior sample on the final endpoint.
        // The last reading is the actual end of the stroke.
        let v = if t >= 1.0 { self.points.last().map(|point| point.1) } else { interpolated(&self.points, t) };
        let v = v.unwrap_or(Self::MID);
        if v.is_finite() { v.clamp(0.0, 1.0) } else { Self::MID }
    }

    /// A profile from (position, pressure) samples in order along the stroke: values are clamped
    /// into 0..1 (non-finite ones dropped), the curve is simplified to within 1 % and kept to
    /// [`Self::MAX_POINTS`]. `None` without a sample.
    pub fn from_samples(samples: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let pts: Vec<(f64, f64)> =
            samples.into_iter().filter(|(t, p)| t.is_finite() && p.is_finite()).map(|(t, p)| (t.clamp(0.0, 1.0), p.clamp(0.0, 1.0))).collect();
        simplified(pts, Self::TOLERANCE).map(|points| Self { points })
    }

    /// Smooth the pressure over a distance along the stroke, preserving the readings at its
    /// two ends. The radius is a fraction of the stroke length. Integrate the linear segments
    /// rather than averaging sample values, so an uneven pen event rate does not bias the width.
    pub fn smoothed(&self, radius: f64) -> Self {
        if !radius.is_finite() || radius <= 0.0 || self.points.len() < 3 {
            return self.clone();
        }
        let radius = radius.min(1.0);
        if radius < f64::EPSILON {
            return self.clone();
        }
        let points = &self.points;
        let mut area = Vec::with_capacity(points.len());
        area.push(points[0].0 * points[0].1);
        for pair in points.windows(2) {
            let [(a, p), (b, q)] = pair else { continue };
            let next = area.last().copied().unwrap_or_default() + (b - a) * (p + q) * 0.5;
            area.push(next);
        }
        let integral = |t: f64| {
            let i = points.partition_point(|&(at, _)| at <= t);
            if i == 0 {
                return t * points[0].1;
            }
            let (at, value) = points[i - 1];
            let end = points.get(i).map_or(value, |&(next, after)| value + (after - value) * ((t - at) / (next - at)));
            area[i - 1] + (t - at) * (value + end) * 0.5
        };
        // The window begins and ends on each knot at these positions. Sampling them preserves
        // the transition around a narrow pressure peak as well as its smoothed centre.
        let mut positions = vec![0.0, 1.0];
        positions.extend(points.iter().flat_map(|&(t, _)| [t, (t - radius).max(0.0), (t + radius).min(1.0)]));
        positions.sort_by(f64::total_cmp);
        positions.dedup();
        // Between window transitions the mean can curve. Sample interior positions before
        // simplifying, including when the window is shortened near an endpoint.
        let positions = positions
            .windows(2)
            .flat_map(|pair| {
                let (a, b) = (pair[0], pair[1]);
                [a, a + (b - a) * 0.25, a + (b - a) * 0.5, a + (b - a) * 0.75]
            })
            .chain(std::iter::once(1.0));
        let values = positions.map(|t| {
            if t == 0.0 || t == 1.0 {
                return (t, self.at(t));
            }
            let left = (t - radius).max(0.0);
            let right = (t + radius).min(1.0);
            (t, (integral(right) - integral(left)) / (right - left))
        });
        let Some(mut smooth) = Self::from_samples(values) else { return self.clone() };
        // Simplification quantizes recorded values; the actual two endpoint readings survive.
        if let Some(first) = smooth.points.first_mut() {
            first.1 = self.at(0.0);
        }
        if let Some(last) = smooth.points.last_mut() {
            last.1 = self.at(1.0);
        }
        smooth
    }

    /// The pressure of a path `old_len` long (`old`; None: drawn without pressure) continued at its
    /// end by a stroke `added_len` long (`added`). None when neither has pressure.
    pub fn extended(old: Option<&Self>, old_len: f64, added: Option<&Self>, added_len: f64) -> Option<Self> {
        match extended_points(old.map(|p| p.points.as_slice()), old_len, added.map(|p| p.points.as_slice()), added_len, Self::MID)? {
            Cow::Borrowed(points) => Some(Self { points: points.to_vec() }),
            Cow::Owned(points) => Self::from_samples(points),
        }
    }

    /// The pressure of the path reversed.
    pub fn reversed(&self) -> Self {
        Self { points: reversed_points(&self.points) }
    }

    /// A light–heavy–light stroke, for previews of pressure-sensitive brushes.
    pub fn sample() -> Self {
        Self { points: vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)] }
    }
}

/// A pen angle recorded along a stroke (the Paintbrush with a tablet that reads it): (position 0..1
/// along the path, degrees) samples in order, positions measured as a [`PressureProfile`]'s are.
/// Raw angles are joined the shorter way round as they are recorded. Samples store running
/// degrees, which can pass ±180° and retain whole turns when interpolated.
/// Calligraphic and Scatter brushes with Bearing or Rotation variation read it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AngleProfile {
    pub points: Vec<(f64, f64)>,
}

impl AngleProfile {
    /// How far (in degrees) simplifying may move the recorded curve.
    const TOLERANCE: f64 = 1.0;

    /// The angle at `t` (0..1), linear between samples, in degrees above −180 up to 180; 0
    /// without any samples.
    pub fn at(&self, t: f64) -> f64 {
        let v = interpolated(&self.points, t).unwrap_or(0.0);
        if v.is_finite() { craft_geom::normalize_deg(v) } else { 0.0 }
    }

    /// The angle at `t` (0..1) as [`Self::at`] reads it, but in the samples' own running degrees,
    /// so the whole turns the curve makes along the stroke are kept; 0 without any samples.
    pub fn unwrapped_at(&self, t: f64) -> f64 {
        let v = interpolated(&self.points, t).unwrap_or(0.0);
        if v.is_finite() { v } else { 0.0 }
    }

    /// How far a pen angle turns from `from` to `to`, in degrees, the shorter way round. Half a turn
    /// goes counter-clockwise (180°), also where rounding makes it a little less or more.
    pub fn turn(from: f64, to: f64) -> f64 {
        let turn = craft_geom::normalize_deg(to - from);
        if turn.abs() > 180.0 - 1e-9 { 180.0 } else { turn }
    }

    /// A profile from (position, degrees) samples in order along the stroke: non-finite ones are
    /// dropped, each sample is joined to the one before it the shorter way round ([`Self::turn`]),
    /// and the curve is simplified to within 1° and kept to [`PressureProfile::MAX_POINTS`]. `None`
    /// without a sample.
    pub fn from_samples(samples: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let mut prev: Option<f64> = None;
        let pts: Vec<(f64, f64)> = samples
            .into_iter()
            .filter(|(t, a)| t.is_finite() && a.is_finite())
            .map(|(t, a)| {
                // Whole turns are added to the sample itself, so the sums' rounding does not move one
                // at ±180°, where a brush's value jumps.
                let raw = craft_geom::normalize_deg(a);
                let a = prev.map_or(raw, |p| raw + 360.0 * ((p + Self::turn(p, raw) - raw) / 360.0).round());
                prev = Some(a);
                (t.clamp(0.0, 1.0), a)
            })
            .collect();
        simplified(pts, Self::TOLERANCE).map(|points| Self { points })
    }

    /// A profile from (position, running degrees) samples in stroke order. Drop non-finite
    /// samples, clamp positions to 0..1 and simplify with a 1° tolerance and a limit of
    /// [`PressureProfile::MAX_POINTS`], keeping whole turns between samples.
    /// Returns `None` without a sample.
    pub(crate) fn from_unwrapped_samples(samples: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let pts = samples.into_iter().filter(|(t, a)| t.is_finite() && a.is_finite()).map(|(t, a)| (t.clamp(0.0, 1.0), a)).collect();
        simplified(pts, Self::TOLERANCE).map(|points| Self { points })
    }

    /// The angle of a path `old_len` long (`old`; None: drawn without it, 0°) continued at its end
    /// by a stroke `added_len` long (`added`). None when neither has one. Each part keeps the turns
    /// it recorded, more than half a turn between two samples included; the added part is moved by
    /// whole turns so that it starts the shorter way round from where the old part ends.
    pub fn extended(old: Option<&Self>, old_len: f64, added: Option<&Self>, added_len: f64) -> Option<Self> {
        let end = old.map_or(Some(0.0), |o| o.points.last().map(|p| p.1));
        let added = added.map(|a| {
            let shift = match (end, a.points.first()) {
                (Some(end), Some(&(_, start))) => end + Self::turn(end, start) - start,
                _ => 0.0,
            };
            Self { points: a.points.iter().map(|&(t, v)| (t, v + shift)).collect() }
        });
        match extended_points(old.map(|p| p.points.as_slice()), old_len, added.as_ref().map(|p| p.points.as_slice()), added_len, 0.0)? {
            Cow::Borrowed(points) => Some(Self { points: points.to_vec() }),
            Cow::Owned(points) => Self::from_unwrapped_samples(points),
        }
    }

    /// The angle along the path reversed (the angles stay as they were on the page).
    pub fn reversed(&self) -> Self {
        Self { points: reversed_points(&self.points) }
    }

    /// One turn through every angle along the stroke, for previews of brushes that vary with one.
    pub fn sample() -> Self {
        Self { points: vec![(0.0, -179.0), (1.0, 179.0)] }
    }
}

/// How close a width point is to 0 or 1 to share that place ([`WidthProfile::seam`]).
const NEAR: f64 = 1e-6;

/// [`WidthProfile::seam`] of a profile's points.
fn seam_of(p: &[(f64, f64, f64)]) -> Option<(usize, usize)> {
    let last = p.len().checked_sub(1).filter(|l| *l > 0)?;
    let alone_at = |i: usize, t: f64| (p[i].0 - t).abs() <= NEAR && !p.iter().enumerate().any(|(j, q)| j != i && (q.0 - p[i].0).abs() <= NEAR);
    (alone_at(0, 0.0) && alone_at(last, 1.0)).then_some((0, last))
}

/// How close two width points' positions are to make a step ([`WidthProfile::around`]).
const STEP: f64 = 1e-7;

/// Move the points after the first one that lie within [`NEAR`] of the start just inside it, half
/// way to the next point or [`WidthProfile::SEAM_INSET`] if that is nearer. Points keep their
/// order. Two points of a step stay one, and points farther apart than a step stay so, which may
/// move the points after them on a little.
fn clear_start(points: &mut [(f64, f64, f64)]) {
    let Some((_, rest)) = points.split_first_mut() else { return };
    let Some(first) = rest.first().map(|q| q.0).filter(|t| *t <= NEAR) else { return };
    let next = rest.iter().map(|q| q.0).find(|t| *t > NEAR).unwrap_or(1.0);
    // Never as near the start as `NEAR`, where the point would share the seam pair's place.
    let inset = WidthProfile::SEAM_INSET.min(next / 2.0).max(1.5 * NEAR);
    let (mut from, mut to) = (first, inset);
    for q in rest {
        let gap = q.0 - from;
        from = q.0;
        to = q.0.max(to + gap.min(2.0 * STEP));
        q.0 = to;
    }
}

/// [`WidthProfile::at_points`] at `t` on the span of `p` from point `j` to point `j + 1`.
fn span_at(p: &[(f64, f64, f64)], j: usize, t: f64) -> (f64, f64) {
    let (Some(a), Some(b)) = (p.get(j), p.get(j + 1)) else { return (1.0, 1.0) };
    let h = b.0 - a.0;
    let u = (t - a.0) / h.max(1e-9);
    let linear = (a.1 + (b.1 - a.1) * u, a.2 + (b.2 - a.2) * u);
    if h <= STEP {
        return linear;
    }
    let side = |v: fn(&(f64, f64, f64)) -> f64, straight: f64| {
        let y = hermite(v(a), v(b), tangent(p, j, v) * h, tangent(p, j + 1, v) * h, u);
        // Widths read from a file may be huge: where the curve overflows, the straight line.
        if y.is_finite() { y } else { straight }
    };
    (side(|q| q.1, linear.0), side(|q| q.2, linear.1))
}

/// [`WidthProfile::slope_roots`] on the span of `p` from point `j` to point `j + 1`: pushes onto
/// `out` the span's ends inside `(lo, hi)` and the positions in `[lo, hi]` where side `v`'s slope
/// is `target_slope`.
fn span_slope_roots(p: &[(f64, f64, f64)], j: usize, v: fn(&(f64, f64, f64)) -> f64, (lo, hi, target_slope): (f64, f64, f64), out: &mut Vec<f64>) {
    let (Some(&a), Some(&b)) = (p.get(j), p.get(j + 1)) else { return };
    if a.0 > hi || b.0 < lo {
        return;
    }
    if a.0 > lo && a.0 < hi {
        out.push(a.0);
    }
    if b.0 > lo && b.0 < hi {
        out.push(b.0);
    }
    let h = b.0 - a.0;
    if h <= STEP {
        return;
    }
    let (y0, y1) = (v(&a), v(&b));
    let (m0, m1) = (tangent(p, j, v) * h, tangent(p, j + 1, v) * h);
    let qa = 6.0 * (y0 - y1) + 3.0 * (m0 + m1);
    let qb = -6.0 * (y0 - y1) - 4.0 * m0 - 2.0 * m1;
    let qc = m0 - target_slope * h;
    let push_u = |u: f64, out: &mut Vec<f64>| {
        if u.is_finite() && (0.0..=1.0).contains(&u) {
            let t = a.0 + u * h;
            if t >= lo - 1e-12 && t <= hi + 1e-12 {
                out.push(t.clamp(lo, hi));
            }
        }
    };
    if qa.abs() <= 1e-12 {
        if qb.abs() > 1e-12 {
            push_u(-qc / qb, out);
        }
    } else {
        let disc = qb * qb - 4.0 * qa * qc;
        if disc >= 0.0 {
            let s = disc.sqrt();
            push_u((-qb - s) / (2.0 * qa), out);
            push_u((-qb + s) / (2.0 * qa), out);
        }
    }
}

/// The seam pair of `p` ([`seam_of`]) when the profile has a smooth seam
/// ([`WidthProfile::smooth_seam`]): matched, with the widths of the loop through the other points
/// at the start (within `1e-9` of the larger width, or of 1). Takes constant time, since
/// [`WidthProfile::at_points`] asks it on every read.
fn smooth_seam_of(p: &[(f64, f64, f64)]) -> Option<(usize, usize)> {
    let last = p.len().checked_sub(1).filter(|l| *l >= 2)?;
    // The points are in order, so the seam pair is alone at its place when its neighbors are not near it.
    let (s, e) = (p[0], p[last]);
    let alone = s.0.abs() <= NEAR && (e.0 - 1.0).abs() <= NEAR && p[1].0 - s.0 > NEAR && e.0 - p[last - 1].0 > NEAR;
    if !alone || s.1 != e.1 || s.2 != e.2 {
        return None;
    }
    let k = isize::try_from(last - 1).unwrap_or(isize::MAX) - 1;
    let (l, r) = loop_span_at(p, (0, last), k, 1.0);
    let near = |x: f64, y: f64| (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0);
    (near(s.1, l) && near(s.2, r)).then_some((0, last))
}

/// Point `k` of the loop through the points of `p` between seam pair `ends` (`a + 1..b`, at
/// least one), counted on round the loop either way: each turn adds 1 to the position.
fn looped(p: &[(f64, f64, f64)], (a, b): (usize, usize), k: isize) -> (f64, f64, f64) {
    let n = isize::try_from(b - a - 1).unwrap_or(isize::MAX).max(1);
    let q = p[a + 1 + usize::try_from(k.rem_euclid(n)).unwrap_or(0)];
    (q.0 + k.div_euclid(n) as f64, q.1, q.2)
}

/// [`WidthProfile::at_points`] at `t` (`0..=1`) on the closed loop through the points of `p`
/// between seam pair `ends`, leaving the seam pair out: the curve runs from the last of those
/// points across the start to the first, with every slope taken from its neighbors round the loop.
fn loop_at(p: &[(f64, f64, f64)], (a, b): (usize, usize), t: f64) -> (f64, f64) {
    let Some(inner) = p.get(a + 1..b).filter(|i| !i.is_empty()) else { return (1.0, 1.0) };
    // Up to the first point, `t` is read a turn on, past the last one. At a step it is the width
    // before the step, as in [`WidthProfile::at_points`].
    let t = if t <= inner[0].0 { t + 1.0 } else { t };
    let k = isize::try_from(inner.partition_point(|q| q.0 < t)).unwrap_or(isize::MAX) - 1;
    loop_span_at(p, (a, b), k, t)
}

/// Read the loop at `t` on the span starting at loop point `k`.
fn loop_span_at(p: &[(f64, f64, f64)], ends: (usize, usize), k: isize, t: f64) -> (f64, f64) {
    let window = [k - 1, k, k + 1, k + 2].map(|i| looped(p, ends, i));
    span_at(&window, 1, t)
}

/// Expand the consecutive `<= 1e-9` knot run containing `idx` and return `(before, after, left_end, right_start)`.
/// Exact-duplicate sub-clusters (`<= 1e-12`) supply boundary limits only when covering `u`, picking
/// the nearest covering one; otherwise off-cut exact steps stay on their own piece and an uncovered
/// cut samples `profile.at(u)`. Runs without exact steps keep the whole run.
fn cluster_at(profile: &WidthProfile, idx: usize, u: f64) -> ((f64, f64), (f64, f64), usize, usize) {
    let p = &profile.points;
    let mut lo = idx;
    while lo > 0 && (p[lo].0 - p[lo - 1].0).abs() <= 1e-9 {
        lo -= 1;
    }
    let mut hi = idx;
    while hi + 1 < p.len() && (p[hi + 1].0 - p[hi].0).abs() <= 1e-9 {
        hi += 1;
    }
    let mut has_exact = false;
    let mut best_exact: Option<(usize, usize, f64)> = None;
    let mut k = lo;
    while k <= hi {
        let t = p[k].0;
        let mut m = k + 1;
        while m <= hi && (p[m].0 - t).abs() <= 1e-12 {
            m += 1;
        }
        if m - k > 1 {
            has_exact = true;
            let d = (u - t).abs();
            if d <= 1e-12 && best_exact.is_none_or(|(_, _, bd)| d < bd) {
                best_exact = Some((k, m, d));
            }
        }
        k = m;
    }
    if let Some((k, m, _)) = best_exact {
        return ((p[k].1, p[k].2), (p[m - 1].1, p[m - 1].2), k, m);
    }
    if has_exact {
        let at_u = p.partition_point(|q| q.0 < u - 1e-12);
        let end_u = p.partition_point(|q| q.0 <= u + 1e-12).max(at_u);
        let v = p.get(at_u).filter(|q| (q.0 - u).abs() <= 1e-12).map_or_else(|| profile.at(u), |q| (q.1, q.2));
        return (v, v, at_u, end_u);
    }
    ((p[lo].1, p[lo].2), (p[hi].1, p[hi].2), lo, hi + 1)
}

/// Width limits `(before, after)` at `u` in `profile`, plus the slice bounds `(left_end, right_start)`
/// for points strictly before and strictly after `u`. Prefers a cluster tightly at `u` (`<= 1e-9`)
/// before falling back to a nearby knot within [`STEP`], using [`cluster_at`] for both.
fn split_limits(profile: &WidthProfile, u: f64) -> ((f64, f64), (f64, f64), usize, usize) {
    let p = &profile.points;
    let tight = p.partition_point(|q| q.0 < u - 1e-9);
    if p.get(tight).is_some_and(|q| (q.0 - u).abs() <= 1e-9) {
        return cluster_at(profile, tight, u);
    }
    let i = p.partition_point(|q| q.0 < u && (q.0 - u).abs() > STEP);
    if p.get(i).is_some_and(|q| (q.0 - u).abs() <= STEP) {
        return cluster_at(profile, i, u);
    }
    let v = profile.at(u);
    (v, v, i, i)
}

/// Adaptively insert knots at the worst-error probe on non-step spans where the rebuilt
/// Fritsch–Carlson curve deviates from `orig` (mapped via `orig_t`) by more than `TOL`.
/// Straight/linear spans keep zero extra knots. Returns an error if residual error remains above
/// `TOL` after hitting the refinement limits.
fn refine_profile(orig: &WidthProfile, orig_t: impl Fn(f64) -> f64, mut pts: Vec<(f64, f64, f64)>) -> Result<Vec<(f64, f64, f64)>, &'static str> {
    const TOL: f64 = 0.005;
    const MAX_PASSES: usize = 16;
    const MAX_ADDED: usize = 512;
    let worst_on_span = |pts: &[(f64, f64, f64)], a: f64, b: f64| {
        [0.25, 0.5, 0.75]
            .into_iter()
            .map(|f| {
                let x = a + (b - a) * f;
                let (wl, wr) = WidthProfile::at_points(pts, x);
                let (ol, or) = orig.at(orig_t(x));
                ((wl - ol).abs().max((wr - or).abs()), x, ol, or)
            })
            .max_by(|p, q| p.0.total_cmp(&q.0))
            .unwrap_or((0.0, 0.5 * (a + b), 0.0, 0.0))
    };
    let mut added = 0;
    for _ in 0..MAX_PASSES {
        let mut inserts: Vec<(usize, (f64, f64, f64))> = Vec::new();
        let mut capped = false;
        for (i, w) in pts.windows(2).enumerate() {
            let (a, b) = (w[0].0, w[1].0);
            if b - a <= STEP {
                continue;
            }
            let (err, x, ol, or) = worst_on_span(&pts, a, b);
            if err > TOL {
                if added + inserts.len() < MAX_ADDED {
                    inserts.push((i + 1, (x, ol, or)));
                } else {
                    capped = true;
                }
            }
        }
        if inserts.is_empty() {
            if capped {
                break;
            }
            return Ok(pts);
        }
        added += inserts.len();
        for (pos, pt) in inserts.into_iter().rev() {
            pts.insert(pos, pt);
        }
    }
    let residual = pts.windows(2).filter(|w| w[1].0 - w[0].0 > STEP).map(|w| worst_on_span(&pts, w[0].0, w[1].0).0).fold(0.0_f64, f64::max);
    if residual > TOL {
        return Err("width profile curve could not be refined within tolerance");
    }
    Ok(pts)
}
/// The slope of one side (`v` reads it from a point) of width profile `p` at its point `j`, in
/// width per unit of position: Fritsch–Carlson's choice for a monotone cubic curve. It is 0 where
/// the point is wider or narrower than both neighbours, and the weighted harmonic mean of the
/// slopes of the spans on either side elsewhere (never more than three times either, so no span
/// overshoots its points). The ends of a run take their secant; a step ends the run on each
/// side, so the points either side of it do not see across it.
fn tangent(p: &[(f64, f64, f64)], j: usize, v: fn(&(f64, f64, f64)) -> f64) -> f64 {
    let Some(q) = p.get(j) else { return 0.0 };
    let before = j.checked_sub(1).and_then(|k| p.get(k)).filter(|a| q.0 - a.0 > STEP);
    let after = p.get(j + 1).filter(|b| b.0 - q.0 > STEP);
    let slope = |a: &(f64, f64, f64), b: &(f64, f64, f64)| (v(b) - v(a)) / (b.0 - a.0);
    match (before, after) {
        (Some(a), Some(b)) => {
            let (d0, d1) = (slope(a, q), slope(q, b));
            if d0 * d1 <= 0.0 {
                return 0.0;
            }
            let (h0, h1) = (q.0 - a.0, b.0 - q.0);
            3.0 * (h0 + h1) / ((2.0 * h1 + h0) / d0 + (h1 + 2.0 * h0) / d1)
        }
        (Some(a), None) => slope(a, q),
        (None, Some(b)) => slope(q, b),
        (None, None) => 0.0,
    }
}

/// The cubic Hermite curve from `y0` to `y1` at `u` (0..1), with end slopes `m0` and `m1` per
/// whole span.
fn hermite(y0: f64, y1: f64, m0: f64, m1: f64, u: f64) -> f64 {
    let (u2, u3) = (u * u, u * u * u);
    (2.0 * u3 - 3.0 * u2 + 1.0) * y0 + (u3 - 2.0 * u2 + u) * m0 + (-2.0 * u3 + 3.0 * u2) * y1 + (u3 - u2) * m1
}

/// The value of samples `p` (position, value) at `t`, linear between them; `None` without any.
fn interpolated(p: &[(f64, f64)], t: f64) -> Option<f64> {
    let (first, last) = (p.first()?, p.last()?);
    if t <= first.0 {
        return Some(first.1);
    }
    // (Positions go forward; a profile read from a file is searched as if they do, in log time.)
    let i = p.partition_point(|q| q.0 < t);
    Some(match (i.checked_sub(1).and_then(|j| p.get(j)), p.get(i)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * ((t - a.0) / (b.0 - a.0).max(1e-9)).clamp(0.0, 1.0),
        _ => last.1,
    })
}

/// Samples (position, value) with positions in 0..1 and finite values, simplified to within `tol`
/// of the value and kept to [`PressureProfile::MAX_POINTS`]. `None` without a sample.
fn simplified(pts: Vec<(f64, f64)>, tol: f64) -> Option<Vec<(f64, f64)>> {
    if pts.is_empty() {
        return None;
    }
    // Simplifying is quadratic at worst: a huge stroke is thinned evenly first.
    let mut pts = thin(pts, 16 * PressureProfile::MAX_POINTS);
    // Positions only ever go forward.
    let mut prev = 0.0;
    for p in &mut pts {
        p.0 = p.0.max(prev);
        prev = p.0;
    }
    let keep = simplify_1d(&pts, tol);
    let pts = thin(pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect(), PressureProfile::MAX_POINTS);
    let round = |v: f64| (v * 1e4).round() / 1e4;
    Some(pts.into_iter().map(|(t, p)| (round(t), round(p))).collect())
}

/// The samples of a path `old_len` long (`old`) continued at its end by a stroke `added_len` long
/// (`added`), in order along the whole path, a side without samples (`None`) flat at `none`.
/// `None` when neither side has samples; the side that has them, as they are, when the two
/// lengths add up to no length.
fn extended_points<'a>(
    old: Option<&'a [(f64, f64)]>,
    old_len: f64,
    added: Option<&'a [(f64, f64)]>,
    added_len: f64,
    none: f64,
) -> Option<Cow<'a, [(f64, f64)]>> {
    if old.is_none() && added.is_none() {
        return None;
    }
    let (old_len, added_len) = (old_len.max(0.0), added_len.max(0.0));
    let total = old_len + added_len;
    if !total.is_finite() || total <= 1e-9 {
        return old.or(added).map(Cow::Borrowed);
    }
    let flat = [(0.0, none), (1.0, none)];
    let (old, added) = (old.unwrap_or(&flat), added.unwrap_or(&flat));
    let o = old_len / total;
    let old_pts = old.iter().map(|&(t, p)| (t * o, p));
    Some(Cow::Owned(old_pts.chain(added.iter().map(|&(u, p)| (o + u * (1.0 - o), p))).collect()))
}

/// Samples (position, value) of a path, for the path reversed.
fn reversed_points(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    points.iter().rev().map(|&(t, p)| (1.0 - t, p)).collect()
}

/// At most `max` of `pts`, evenly spread (the ends kept).
fn thin(pts: Vec<(f64, f64)>, max: usize) -> Vec<(f64, f64)> {
    let n = pts.len();
    if n <= max || max < 2 {
        return pts;
    }
    (0..max).filter_map(|i| pts.get(i * (n - 1) / (max - 1)).copied()).collect()
}

/// Douglas–Peucker over a function sampled at `pts`: which samples to keep so the polyline through
/// them stays within `tol` (vertically) of every sample. The ends are always kept.
fn simplify_1d(pts: &[(f64, f64)], tol: f64) -> Vec<bool> {
    let mut keep = vec![false; pts.len()];
    let Some(last) = pts.len().checked_sub(1) else { return keep };
    for i in [0, last] {
        if let Some(k) = keep.get_mut(i) {
            *k = true;
        }
    }
    let mut stack = vec![(0, last)];
    while let Some((i, j)) = stack.pop() {
        let (Some(&a), Some(&b)) = (pts.get(i), pts.get(j)) else { continue };
        let line = |t: f64| if b.0 - a.0 > 1e-12 { a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0) } else { (a.1 + b.1) / 2.0 };
        let far = (i + 1..j).filter_map(|k| pts.get(k).map(|q| (k, (q.1 - line(q.0)).abs()))).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((k, d)) = far
            && d > tol
        {
            if let Some(f) = keep.get_mut(k) {
                *f = true;
            }
            stack.push((i, k));
            stack.push((k, j));
        }
    }
    keep
}

/// A width profile saved to the Profile list under a name (Add to Profiles), kept with the
/// preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedProfile {
    pub name: String,
    pub profile: WidthProfile,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step near either end prevents a seam even if only one half is within tolerance of the end.
    #[test]
    fn a_step_near_an_endpoint_is_not_a_seam() {
        let near_start = 0.00000099;
        let step = 0.00000101;
        let mut profile = WidthProfile { points: vec![(near_start, 1.0, 1.0), (step, 2.0, 2.0), (1.0, 1.0, 1.0)] };
        assert_eq!(profile.seam(), None);
        profile.points = vec![(0.0, 1.0, 1.0), (1.0 - step, 2.0, 2.0), (1.0 - near_start, 1.0, 1.0)];
        assert_eq!(profile.seam(), None);
    }

    /// Widths and steps are found by search, at the ends, between points and at a step.
    #[test]
    fn width_profile_lookups_by_search() {
        let p = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (0.5, 0.5, 0.25), (1.0, 0.0, 0.0)] };
        assert_eq!(p.at(-1.0), (0.0, 0.0));
        assert_eq!(p.at(0.25), (0.5, 0.5));
        assert_eq!(p.at(0.75), (0.25, 0.125));
        assert_eq!(p.at(2.0), (0.0, 0.0));
        // A step: the widths just before and just after it.
        assert_eq!(p.around(0.5), ((1.0, 1.0), (0.5, 0.25)));
        assert_eq!(p.around(0.25), ((0.5, 0.5), (0.5, 0.5)));
        // Many points at one position are one step, found without a pass over them all.
        let many = WidthProfile { points: (0..1000).map(|i| (0.5, i as f64, i as f64)).collect() };
        assert_eq!(many.around(0.5), ((0.0, 0.0), (999.0, 999.0)));
        // 0.4999999 == 0.5 - 1e-7, yet its distance from 0.5 rounds above 1e-7: it is not part of the step.
        let near = WidthProfile { points: vec![(0.4999999, 2.0, 2.0), (0.5, 1.0, 1.0), (0.5, 0.5, 0.25)] };
        assert_eq!(near.around(0.5), ((1.0, 1.0), (0.5, 0.25)));
        // A step at the position asked for counts, however near another one is, and one just beside it does not.
        assert_eq!(p.drawn_around(0.5), ((1.0, 1.0), (0.5, 0.25)));
        assert_eq!(p.drawn_around(0.25), ((0.5, 0.5), (0.5, 0.5)));
        assert_eq!(many.drawn_around(0.5), ((0.0, 0.0), (999.0, 999.0)));
        let mut beside = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.99999995, 0.0, 0.0), (0.99999995, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        assert_eq!(beside.drawn_around(1.0), ((1.0, 1.0), (1.0, 1.0)));
        beside.points.push((1.0, 0.5, 0.25));
        assert_eq!(beside.drawn_around(1.0), ((1.0, 1.0), (0.5, 0.25)));
    }

    /// The slope of one side of `p` just before and just after `t`.
    fn slopes(p: &WidthProfile, t: f64) -> (f64, f64) {
        let e = 1e-6;
        ((p.at(t).0 - p.at(t - e).0) / e, (p.at(t + e).0 - p.at(t).0) / e)
    }

    /// #5714: the width flows through a width point instead of turning a corner there.
    #[test]
    fn widths_run_smoothly_through_width_points() {
        // A swell in the middle: flat at its widest, and a quarter of the way along above the
        // straight ramp from 1 to 3 (2).
        let swell = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 3.0, 2.0), (1.0, 1.0, 1.0)] };
        let (before, after) = slopes(&swell, 0.5);
        assert!(before.abs() < 1e-4 && after.abs() < 1e-4, "{before} {after}");
        let (l, r) = swell.at(0.25);
        assert!((l - 2.25).abs() < 1e-12 && (r - 1.625).abs() < 1e-12, "{l} {r}");
        // Rising on both sides of a point: the slope is the same either side of it.
        let rise = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.3, 1.0, 1.0), (1.0, 4.0, 4.0)] };
        let (before, after) = slopes(&rise, 0.3);
        assert!(before > 0.0 && (before - after).abs() < 1e-3 * before, "{before} {after}");
        // Points on one line stay on it.
        let straight = WidthProfile { points: vec![(0.0, 0.0, 1.0), (0.25, 0.5, 1.0), (1.0, 2.0, 1.0)] };
        for t in [0.1, 0.25, 0.6, 0.9] {
            let (l, r) = straight.at(t);
            assert!((l - 2.0 * t).abs() < 1e-12 && (r - 1.0).abs() < 1e-12, "{t}: {l} {r}");
        }
    }

    /// Neither side of a profile goes wider or narrower than the two points of the span it is in.
    #[test]
    fn widths_never_pass_the_points_either_side() {
        for preset in WidthProfile::PRESETS {
            let p = WidthProfile { points: preset.points.to_vec() };
            for w in p.points.windows(2) {
                let (lo, hi) = (w[0].1.min(w[1].1), w[0].1.max(w[1].1));
                for k in 0..=100 {
                    let t = w[0].0 + (w[1].0 - w[0].0) * k as f64 / 100.0;
                    let l = p.at(t).0;
                    assert!(l >= lo - 1e-12 && l <= hi + 1e-12, "{}: {l} at {t} outside {lo}..{hi}", preset.id);
                }
            }
        }
        // Uneven spacing and a steep jump next to a gentle rise.
        let p = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.05, 1.0, 1.0), (0.9, 1.1, 1.1), (1.0, 5.0, 5.0)] };
        for k in 0..=1000 {
            let t = k as f64 / 1000.0;
            let l = p.at(t).0;
            let span = p.points.windows(2).find(|w| t >= w[0].0 && t <= w[1].0).map(|w| (w[0].1.min(w[1].1), w[0].1.max(w[1].1)));
            let (lo, hi) = span.unwrap();
            assert!(l >= lo - 1e-12 && l <= hi + 1e-12, "{l} at {t}");
        }
    }

    /// A step still breaks the width sharply, and the curve on either side ends at it.
    #[test]
    fn a_step_ends_the_curve_on_each_side() {
        let p = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 3.0, 3.0), (0.5, 1.0, 1.0), (1.0, 2.0, 2.0)] };
        assert_eq!(p.around(0.5), ((3.0, 3.0), (1.0, 1.0)));
        // Two points between ends: each side of the step is a straight ramp.
        assert!((p.at(0.25).0 - 2.0).abs() < 1e-12 && (p.at(0.75).0 - 1.5).abs() < 1e-12);
    }

    /// `widest()` is at least the stroke's width anywhere along the profile, even where the sides peak apart.
    #[test]
    fn widest_covers_every_width_along_the_profile() {
        let profiles = [
            vec![(0.0, 1.0, 0.0), (0.5, 0.2, 1.0), (1.0, 1.0, 0.0)],
            vec![(0.0, 0.0, 1.0), (0.3, 1.0, 0.0), (0.6, 0.0, 1.0), (1.0, 1.0, 1.0)],
            vec![(0.0, 0.3, 0.3), (0.25, 1.0, 1.0), (0.5, 0.3, 0.3), (0.75, 1.0, 1.0), (1.0, 0.3, 0.3)],
        ];
        for points in profiles {
            let p = WidthProfile { points };
            let most = (0..=1000).map(|k| p.at(k as f64 / 1000.0)).map(|(l, r)| (l.max(0.0) + r.max(0.0)) / 2.0).fold(0.0, f64::max);
            assert!(p.widest() >= most - 1e-12, "{} < {most}: {:?}", p.widest(), p.points);
        }
        assert_eq!(WidthProfile::lens().widest(), 1.0);
        assert_eq!(WidthProfile::default().widest(), 1.0);
    }

    #[test]
    fn smoothing_pressure_preserves_ends_and_removes_a_narrow_peak() {
        let profile = PressureProfile::from_samples([(0.0, 0.2), (0.49, 0.2), (0.5, 1.0), (0.51, 0.2), (1.0, 0.7)]).unwrap();
        let smooth = profile.smoothed(0.1);
        assert_eq!(smooth.at(0.0), profile.at(0.0));
        assert_eq!(smooth.at(1.0), profile.at(1.0));
        assert!(smooth.at(0.5) < 0.4);
        assert_eq!(profile.smoothed(0.0), profile);
    }

    #[test]
    fn smoothing_tracks_the_mean_between_knots_and_keeps_the_last_reading() {
        let profile = PressureProfile::from_samples([(0.0, 0.2), (0.5, 1.0), (1.0, 0.2)]).unwrap();
        let smooth = profile.smoothed(0.3);
        assert!((smooth.at(0.4) - 0.7333333333333333).abs() <= 0.012);
        let profile = PressureProfile::from_samples([(0.0, 0.2), (0.9, 1.0), (1.0, 0.0)]).unwrap();
        assert_eq!(profile.smoothed(0.09998).at(1.0), 0.0);
        let remapped = PressureProfile::from_samples([(0.0, 0.2), (0.99998, 0.5), (1.0, 0.0)]).unwrap();
        assert_eq!(remapped.at(1.0), 0.0);
        let exact = PressureProfile { points: vec![(0.0, 0.123456), (0.5, 1.0), (1.0, 0.765432)] };
        let smooth = exact.smoothed(0.3);
        assert_eq!(smooth.at(0.0), exact.at(0.0));
        assert_eq!(smooth.at(1.0), exact.at(1.0));
    }

    /// Widths read from a file may be absurd: the curve stays finite or falls back to the line.
    #[test]
    fn huge_widths_stay_finite() {
        let p = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, f64::MAX, 1.0), (1.0, -f64::MAX, 0.0)] };
        for k in 0..=10 {
            let (l, r) = p.at(k as f64 / 10.0);
            assert!(!l.is_nan() && r.is_finite(), "{l} {r}");
        }
    }

    #[test]
    fn seam_limits_ignore_nearby_interior_steps_and_step_clusters_match_straddling_pairs() {
        let interior_start = WidthProfile { points: vec![(5e-8, 1.0, 1.0), (5e-8, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        assert_eq!(interior_start.seam_limits(), ((0.0, 0.0), (1.0, 1.0)));

        let interior_end = WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0 - 5e-8, 1.0, 1.0), (1.0 - 5e-8, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        assert_eq!(interior_end.seam_limits(), ((0.0, 0.0), (0.0, 0.0)));

        let straddle = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5 - 4e-10, 1.0, 1.0), (0.5 + 4e-10, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        assert_eq!(straddle.step_clusters().at(0.5), Some(((1.0, 1.0), (0.0, 0.0))));
        assert_eq!(straddle.step_clusters().at(0.25), None);

        let triple =
            WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5000000008, 0.5, 0.5), (0.5000000016, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        assert_eq!(triple.step_clusters().at(0.5000000016), Some(((1.0, 1.0), (0.0, 0.0))));

        let separate = WidthProfile {
            points: vec![
                (0.0, 1.0, 1.0),
                (0.125, 1.0, 1.0),
                (0.125, 0.5, 0.5),
                (0.125 + 5e-10, 0.5, 0.5),
                (0.125 + 5e-10, 0.0, 0.0),
                (1.0, 0.0, 0.0),
            ],
        };
        assert_eq!(separate.step_clusters().at(0.125), Some(((1.0, 1.0), (0.5, 0.5))));
        assert_eq!(separate.step_clusters().at(0.125 + 5e-10), Some(((0.5, 0.5), (0.0, 0.0))));
        assert_eq!(separate.step_clusters().at(0.125 + 2e-10), None);

        // Reading only the points around a position gives the same limits as all the clusters.
        for profile in [&interior_start, &interior_end, &straddle, &triple, &separate, &WidthProfile { points: vec![] }] {
            let clusters = profile.step_clusters();
            for u in profile.points.iter().map(|q| q.0).chain([0.0, 0.125 + 2e-10, 0.25, 0.5, 1.0]) {
                let width = profile.at(u);
                assert_eq!(profile.drawn_around(u), clusters.at(u).unwrap_or((width, width)), "{:?} at {u}", profile.points);
            }
        }

        // shifted_by rotates a closed profile into path coordinates with matched 0/1 knots and seam_limits at `start`.
        let shifted = WidthProfile::taper_start().shifted_by(0.25);
        assert_eq!(shifted.points.first().map(|p| p.0), Some(0.0));
        assert_eq!(shifted.points.last().map(|p| p.0), Some(1.0));
        assert_eq!(shifted.seam_limits(), ((0.75, 0.75), (0.75, 0.75)));
        assert_eq!(shifted.step_clusters().at(0.25), Some(((1.0, 1.0), (0.0, 0.0))));
    }

    #[test]
    fn split_at_slices_clean_knots_and_preserves_steps() {
        let lens = WidthProfile::lens();
        let (l, r) = lens.split_at(0.5).unwrap();
        assert_eq!(l.points.first(), Some(&(0.0, 0.0, 0.0)));
        assert_eq!(l.points.last(), Some(&(1.0, 1.0, 1.0)));
        assert_eq!(r.points.first(), Some(&(0.0, 1.0, 1.0)));
        assert_eq!(r.points.last(), Some(&(1.0, 0.0, 0.0)));
        for f in [0.1, 0.25, 0.5, 0.75, 0.9] {
            assert!((l.at(f).0 - lens.at(f * 0.5).0).abs() <= 0.005, "left at {f}: {:?} vs {:?}", l.at(f), lens.at(f * 0.5));
            assert!((r.at(f).0 - lens.at(0.5 + f * 0.5).0).abs() <= 0.005, "right at {f}: {:?} vs {:?}", r.at(f), lens.at(0.5 + f * 0.5));
        }

        let step = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (0.5, 0.5, 0.25), (1.0, 1.0, 1.0)] };
        let (l, r) = step.split_at(0.5).unwrap();
        assert_eq!(l.points, vec![(0.0, 1.0, 1.0), (1.0, 2.0, 2.0)]);
        assert_eq!(r.points, vec![(0.0, 0.5, 0.25), (1.0, 1.0, 1.0)]);

        // Linear taper keeps zero extra knots.
        let (l, r) = WidthProfile::taper_start().split_at(0.25).unwrap();
        assert_eq!(l.points, vec![(0.0, 0.0, 0.0), (1.0, 0.25, 0.25)]);
        assert_eq!(r.points, vec![(0.0, 0.25, 0.25), (1.0, 1.0, 1.0)]);

        // A nearby singleton at 0.5 - 5e-8 must not shadow the actual step cluster at 0.5.
        let near = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5 - 5e-8, 2.0, 2.0), (0.5, 3.0, 3.0), (0.5, 0.5, 0.25), (1.0, 1.0, 1.0)] };
        let (l, r) = near.split_at(0.5).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 3.0, 3.0)));
        assert_eq!(r.points.first(), Some(&(0.0, 0.5, 0.25)));

        // Consecutive-spacing clusters and exact-duplicate precedence match step_clusters.
        let triple =
            WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5000000008, 0.5, 0.5), (0.5000000016, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        let (l, r) = triple.split_at(0.5).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 1.0, 1.0)));
        assert_eq!(r.points.first(), Some(&(0.0, 0.0, 0.0)));

        let separate = WidthProfile {
            points: vec![
                (0.0, 1.0, 1.0),
                (0.125, 1.0, 1.0),
                (0.125, 0.5, 0.5),
                (0.125 + 5e-10, 0.5, 0.5),
                (0.125 + 5e-10, 0.0, 0.0),
                (1.0, 0.0, 0.0),
            ],
        };
        let (l, r) = separate.split_at(0.125).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 1.0, 1.0)));
        assert_eq!(r.points.first(), Some(&(0.0, 0.5, 0.5)));
        let (l, r) = separate.split_at(0.125 + 5e-10).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 0.5, 0.5)));
        assert_eq!(r.points.first(), Some(&(0.0, 0.0, 0.0)));

        // An off-cut exact step inside the same consecutive run stays on its own piece.
        let off_cut = WidthProfile {
            points: vec![
                (0.0, 1.0, 1.0),
                (0.5, 1.0, 1.0),
                (0.5000000008, 1.0, 1.0),
                (0.5000000016, 1.0, 1.0),
                (0.5000000016, 0.0, 0.0),
                (1.0, 0.0, 0.0),
            ],
        };
        let (l, r) = off_cut.split_at(0.5).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 1.0, 1.0)));
        assert_eq!(r.points.first(), Some(&(0.0, 1.0, 1.0)));
        assert!(r.points.iter().any(|&(_, wl, _)| wl == 0.0));

        // When two exact steps both cover `u`, pick the nearer one (matching StepClusters::at).
        let overlap = WidthProfile {
            points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.5, 0.5), (0.5 + 1.5e-12, 0.5, 0.5), (0.5 + 1.5e-12, 0.0, 0.0), (1.0, 0.0, 0.0)],
        };
        let (l, r) = overlap.split_at(0.5 + 0.9e-12).unwrap();
        assert_eq!(l.points.last(), Some(&(1.0, 0.5, 0.5)));
        assert_eq!(r.points.first(), Some(&(0.0, 0.0, 0.0)));

        // When no knot covers `u` near an off-cut exact step, sample the profile at `u`.
        let step_off = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        let (_, r) = step_off.split_at(0.50000005).unwrap();
        assert_eq!(r.points.first(), Some(&(0.0, 0.0, 0.0)));

        // A steep profile either refines within tolerance or fails explicitly instead of returning an inaccurate curve.
        let steep = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 100.0, 100.0), (1.0, 0.0, 0.0)] };
        let (l, r) = steep.split_at(0.5).unwrap();
        for f in [0.1, 0.25, 0.5, 0.75, 0.9] {
            assert!((l.at(f).0 - steep.at(f * 0.5).0).abs() <= 0.005);
            assert!((r.at(f).0 - steep.at(0.5 + f * 0.5).0).abs() <= 0.005);
        }
        let extreme = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 1e9, 1e9), (1.0, 0.0, 0.0)] };
        assert!(extreme.split_at(0.5).is_err());
    }

    #[test]
    fn rotated_to_open_retains_positions_and_seams() {
        let taper = WidthProfile::taper_start();
        // Cut at old seam: profile stays as-is (caller resets profile_start to 0).
        assert_eq!(taper.rotated_to_open(0.25, 0.25).unwrap().points, taper.points);

        // Stepped seam at profile_start=0.0 cut at 0.25 lands at new t=0.75 with no extra knots.
        let r = taper.rotated_to_open(0.25, 0.0).unwrap();
        assert_eq!(r.points, vec![(0.0, 0.25, 0.25), (0.75, 1.0, 1.0), (0.75, 0.0, 0.0), (1.0, 0.25, 0.25)]);

        // Matched seam with profile_start=0.25 and bulge at profile u=0.5 (path_t=0.75), cut at path_t=0.5 (u=0.25).
        let bulge = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)] };
        let r = bulge.rotated_to_open(0.5, 0.25).unwrap();
        let w25 = bulge.at(0.25);
        assert_eq!(r.points.first(), Some(&(0.0, w25.0, w25.1)));
        assert_eq!(r.points.last(), Some(&(1.0, w25.0, w25.1)));
        for f in [0.1, 0.125, 0.25, 0.5, 0.75, 0.875, 0.9] {
            let orig_u = (f + 0.25) % 1.0;
            assert!((r.at(f).0 - bulge.at(orig_u).0).abs() <= 0.005, "rotated at {f}: {:?} vs {:?}", r.at(f), bulge.at(orig_u));
        }

        // Interior discontinuous point right at the cut puts outgoing width at 0.0 and incoming width at 1.0,
        // and keeps interpolated widths across the old seam (whose slopes differ on each side).
        let step = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (0.5, 0.5, 0.25), (1.0, 1.0, 1.0)] };
        let r = step.rotated_to_open(0.5, 0.0).unwrap();
        assert_eq!(r.points.first(), Some(&(0.0, 0.5, 0.25)));
        assert_eq!(r.points.last(), Some(&(1.0, 2.0, 2.0)));
        assert!(r.points.contains(&(0.5, 1.0, 1.0)));
        for f in [0.1, 0.25, 0.4, 0.6, 0.75, 0.9] {
            let orig_u = (f + 0.5) % 1.0;
            let (rl, rr) = r.at(f);
            let (ol, or) = step.at(orig_u);
            assert!((rl - ol).abs() <= 0.005 && (rr - or).abs() <= 0.005, "step rotated at {f}: ({rl}, {rr}) vs ({ol}, {or})");
        }

        // Nearby singleton does not shadow the actual cut step on rotation either.
        let near = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5 - 5e-8, 2.0, 2.0), (0.5, 3.0, 3.0), (0.5, 0.5, 0.25), (1.0, 1.0, 1.0)] };
        let r = near.rotated_to_open(0.5, 0.0).unwrap();
        assert_eq!(r.points.first(), Some(&(0.0, 0.5, 0.25)));
        assert_eq!(r.points.last(), Some(&(1.0, 3.0, 3.0)));
    }
}
