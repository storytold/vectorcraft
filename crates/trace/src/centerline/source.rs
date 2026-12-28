//! Recover stroke features that a thinned mask alone does not retain.

mod ring;

use craft_geom::Point;
use kurbo::Vec2;

use super::graph::Branch;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub p: Point,
    pub diameter: f64,
}

#[derive(Clone)]
pub(super) struct Geometry {
    pub samples: Vec<Sample>,
    /// Each marked edge is an exact line and pins both endpoints through fitting.
    pub straight: Vec<bool>,
    pub square_ends: [bool; 2],
    pub sharp_corner: bool,
    /// Ends placed one local radius inside a probed source face.
    pub faced: [bool; 2],
    /// Ends carried on to the outline, whose profile closes there.
    pub open_ends: [bool; 2],
    pub seam: Option<usize>,
}

pub(super) struct Ink<'a, F> {
    mask: &'a [bool],
    width: usize,
    budget: usize,
    cancelled: &'a mut F,
}

impl<'a, F: FnMut() -> bool> Ink<'a, F> {
    pub fn new(mask: &'a [bool], width: usize, cancelled: &'a mut F) -> Self {
        Self { mask, width, budget: (16 * mask.len()).clamp(32_768, 8_000_000), cancelled }
    }

    /// [`Self::new`] for measuring every branch of a shape to its outline, which takes a few
    /// probes for each cell of the shape.
    pub fn for_outline(mask: &'a [bool], width: usize, cancelled: &'a mut F) -> Self {
        Self { budget: (16 * mask.len()).max(32_768), ..Self::new(mask, width, cancelled) }
    }

    /// The longest way across the mask, in pixels.
    pub fn diagonal(&self) -> f64 {
        (self.width as f64).hypot((self.mask.len() / self.width) as f64)
    }

    pub fn on(&mut self, p: Point) -> Option<bool> {
        self.budget = self.budget.checked_sub(1)?;
        if self.budget.is_multiple_of(256) && (self.cancelled)() {
            return None;
        }
        if p.x < 0.0 || p.y < 0.0 || p.x >= self.width as f64 || p.y >= (self.mask.len() / self.width) as f64 {
            return Some(false);
        }
        let i = (p.y as usize).checked_mul(self.width)?.checked_add(p.x as usize)?;
        Some(self.mask.get(i).copied().unwrap_or(false))
    }

    // Locate the first ink-to-paper crossing. The subpixel refinement is in mask space.
    pub fn reach(&mut self, p: Point, direction: Vec2, limit: f64) -> Option<f64> {
        if !self.on(p)? {
            return None;
        }
        let mut inside = 0.0;
        #[allow(clippy::while_float, reason = "each pass takes from the budget in `on`, which ends the loop")]
        while inside < limit {
            let mut outside = (inside + 0.5_f64).min(limit);
            if self.on(p + direction * outside)? {
                inside = outside;
                continue;
            }
            for _ in 0..4 {
                let mid = (inside + outside) * 0.5;
                if self.on(p + direction * mid)? {
                    inside = mid;
                } else {
                    outside = mid;
                }
            }
            return Some((inside + outside) * 0.5);
        }
        None
    }

    fn section(&mut self, p: Point, across: Vec2, r: f64) -> Option<(Point, f64)> {
        let a = self.reach(p, across, 2.25 * r + 2.0)?;
        let b = self.reach(p, -across, 2.25 * r + 2.0)?;
        Some((p + across * ((a - b) * 0.5), (a + b) * 0.5))
    }

    pub fn checkpoint(&mut self) -> Result<(), crate::TraceError> {
        if (self.cancelled)() {
            return Err(crate::TraceError::Cancelled);
        }
        if self.budget == 0 {
            return Err(crate::TraceError::Decode("centerline source-boundary probe budget exceeded; raise tolerance".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Axis {
    p: Point,
    along: Vec2,
    radius: f64,
}

impl Axis {
    fn project(self, p: Point) -> Point {
        self.p + self.along * (p - self.p).dot(self.along)
    }
}

pub(super) fn normal(v: Vec2) -> Vec2 {
    Vec2::new(-v.y, v.x)
}

pub(super) fn direction(a: Point, b: Point) -> Option<Vec2> {
    let v = b - a;
    let length = v.hypot();
    (length > 1e-6).then(|| v / length)
}

// Fit an axis to the centers between the mask edges, not to the raster staircase. Require
// straight, similarly spaced edges at several cross sections before extrapolating the axis.
fn strip(ink: &mut Ink<'_, impl FnMut() -> bool>, a: Point, b: Point, r: f64) -> Option<Axis> {
    let across = normal(direction(a, b)?);
    let (a, _) = ink.section(a, across, r)?;
    let (b, _) = ink.section(b, across, r)?;
    let along = direction(a, b)?;
    let mut radius = 0.0;
    let mut lo = f64::INFINITY;
    let mut hi: f64 = 0.0;
    for i in 0..=4 {
        let p = a.lerp(b, f64::from(i) / 4.0);
        let (center, half) = ink.section(p, normal(along), r)?;
        if center.distance(p) > 0.85 {
            return None;
        }
        radius += half / 5.0;
        lo = lo.min(half);
        hi = hi.max(half);
    }
    (hi - lo <= 1.25 && radius >= 0.65 * r && radius <= 1.4 * r).then_some(Axis { p: a, along, radius })
}

#[derive(Clone, Copy)]
enum Feature {
    Terminal(bool),
    Corner,
    Seam,
}

struct Patch {
    first: usize,
    last: usize,
    points: Vec<Sample>,
    feature: Feature,
}

impl Patch {
    fn new(first: usize, last: usize, points: &[Point], radius: f64, feature: Feature) -> Self {
        Self { first, last, points: points.iter().map(|&p| Sample { p, diameter: 2.0 * radius }).collect(), feature }
    }
}

pub(super) fn index_at(lengths: &[f64], s: f64) -> usize {
    lengths.partition_point(|&x| x < s).min(lengths.len() - 1)
}

fn terminal(ink: &mut Ink<'_, impl FnMut() -> bool>, run: &[Sample], lengths: &[f64], reverse: bool) -> Option<Patch> {
    let end = run.len() - 1;
    let total = lengths[end];
    let at = |d: f64| index_at(lengths, if reverse { total - d } else { d });
    let tip = if reverse { end } else { 0 };
    let estimate = run[tip].diameter * 0.5;
    let r = estimate.max(run[at(estimate.max(2.5))].diameter * 0.5);
    if r < 2.5 || total < 2.7 * r + 2.0 {
        return None;
    }
    let (near, far) = (at(1.25 * r), at(2.6 * r));
    let axis = strip(ink, run[near].p, run[far].p, r)?;
    let r = axis.radius;
    let outward = -axis.along;
    let p = axis.project(run[near].p);
    let reach = ink.reach(p, outward, 3.5 * r + 2.0)?;
    let mut square_error: f64 = 0.0;
    let mut round_error: f64 = 0.0;
    for fraction in [-0.75_f64, -0.5, 0.5, 0.75] {
        let side = p + normal(outward) * (fraction * r);
        let short = reach - ink.reach(side, outward, 3.5 * r + 2.0)?;
        square_error = square_error.max(short.abs());
        let round_short = r * (1.0 - (1.0 - fraction * fraction).sqrt());
        round_error = round_error.max((short - round_short).abs());
    }
    let error = 1.25_f64.max(0.075 * r);
    if square_error.min(round_error) > error || (round_error - square_error).abs() < 0.5 {
        return None;
    }
    let center = p + outward * (reach - r);
    if reach - r < 1.0 || center.distance(run[tip].p) > 1.4 * r + 1.0 || !ink.on(center)? {
        return None;
    }
    let feature = Feature::Terminal(square_error < round_error);
    Some(if reverse { Patch::new(near, end, &[p, center], r, feature) } else { Patch::new(0, near, &[center, p], r, feature) })
}

// A taper can pull the thinned tip toward a source corner. Keep the repaired samples in
// this end's half of the run, but allow the axis probe farther inward past that corner spur.
// Leave the opposite quarter untouched by the probe and still validate the whole repaired strip.
fn tapered_terminal(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    run: &[Sample],
    lengths: &[f64],
    reverse: bool,
) -> Result<Option<Patch>, crate::TraceError> {
    let end = run.len() - 1;
    let total = lengths[end];
    let at = |d: f64| index_at(lengths, if reverse { total - d } else { d });
    let tip = if reverse { end } else { 0 };
    let mut depth = (run[tip].diameter * 0.625).max(4.0);
    for _ in 0..18 {
        ink.checkpoint()?;
        let near = at(depth);
        let r = (run[near].diameter * 0.5).max(3.0);
        let far_depth = depth + (0.75 * r).max(8.0);
        if depth > total * 0.5 || far_depth > total * 0.75 {
            break;
        }
        let far = at(far_depth);
        if let Some((cap, body)) = tapered_cap(ink, run[tip].p, run[near].p, run[far].p, r, far_depth) {
            let (first, last, points) = if reverse { (near, end, [body, cap]) } else { (0, near, [cap, body]) };
            return Ok(Some(Patch { first, last, points: points.into(), feature: Feature::Terminal(true) }));
        }
        depth *= 1.4;
    }
    Ok(None)
}

fn tapered_cap(ink: &mut Ink<'_, impl FnMut() -> bool>, tip: Point, near: Point, far: Point, r: f64, depth: f64) -> Option<(Sample, Sample)> {
    let across = normal(direction(near, far)?);
    let (p, _) = ink.section(near, across, r)?;
    let (q, _) = ink.section(far, across, r)?;
    let outward = direction(q, p)?;
    let across = normal(outward);
    let (near_center, near_r) = ink.section(p, across, r)?;
    let (far_center, far_r) = ink.section(q, across, r)?;
    if near.distance(p) > 1.25 || near_center.distance(p) > 0.85 || far_center.distance(q) > 0.85 {
        return None;
    }

    let limit = depth + 2.0 * r + 2.0;
    let reach = ink.reach(p, outward, limit)?;
    let face = p + outward * reach;
    // Measure just inside the cap. A pointed end pinches here, and a round end has insufficient
    // forward reach at the shoulders. Both must fail before replacing any medial samples.
    let inner = face - outward * 1.5;
    let (center, cap_r) = ink.section(inner, across, r)?;
    if cap_r < 3.0 || center.distance(inner) > 1.0 || face.distance(tip) > 1.6 * cap_r + 2.0 || reach < cap_r + 1.0 {
        return None;
    }
    for fraction in [-0.85, -0.5, 0.5, 0.85] {
        let side = inner + across * (fraction * cap_r);
        if (ink.reach(side, outward, 3.0)? - 1.5).abs() > 1.2_f64.min(0.32 * cap_r) {
            return None;
        }
    }
    // Check the whole run used for this repair, including the part beyond the fitted axis.
    // A straight taper changes section widths linearly while its centers stay on the axis.
    for (a, b, ra, rb) in [(inner, p, cap_r, near_r), (p, q, near_r, far_r)] {
        for k in 1..=4 {
            let t = f64::from(k) / 5.0;
            let axis = a.lerp(b, t);
            let (center, half) = ink.section(axis, across, r)?;
            if center.distance(axis) > 1.0 || (half - (ra + t * (rb - ra))).abs() > 1.25 {
                return None;
            }
        }
    }

    // The square cap projects one endpoint radius. Preserve its measured diameter and leave
    // the interior profile in place beyond the patch.
    let cap = face - outward * cap_r;
    Some((Sample { p: cap, diameter: 2.0 * cap_r }, Sample { p, diameter: 2.0 * near_r }))
}

// A branch has one cap style, so the square cap of its free end also projects at the junction
// it is attached to. The junction's disc lies in the source, but a square of that diameter can
// reach past it. Find the largest diameter up to the disc's whose projecting sides stay on ink.
fn attached_square_diameter(ink: &mut Ink<'_, impl FnMut() -> bool>, p: Point, outward: Vec2, diameter: f64) -> Option<f64> {
    let across = normal(outward);
    let mut half = diameter * 0.5;
    'shrink: for _ in 0..24 {
        // Allow one pixel for the raster edge.
        let inset = (half - 1.0).max(0.0);
        for k in -8..=8 {
            let t = f64::from(k) / 8.0;
            // The projecting face, then the two sides that join it to the path's end.
            let side = across * t.signum() + outward * t.abs();
            if !ink.on(p + (outward + across * t) * inset)? || !ink.on(p + side * inset)? {
                half *= 0.95;
                continue 'shrink;
            }
        }
        break;
    }
    Some(2.0 * half)
}

fn corner(ink: &mut Ink<'_, impl FnMut() -> bool>, run: &[Sample], lengths: &[f64], i: usize, interval: std::ops::Range<usize>) -> Option<Patch> {
    let s = lengths[i];
    let r = run[i].diameter * 0.5;
    if r < 3.0 || s - 2.5 * r < lengths[interval.start] || s + 2.5 * r > lengths[interval.end - 1] {
        return None;
    }
    let [a, b, c, d] = [-2.5, -1.1, 1.1, 2.5].map(|offset| index_at(lengths, s + offset * r));
    let (incoming, outgoing) = (direction(run[a].p, run[b].p)?, direction(run[c].p, run[d].p)?);
    if !(-0.55..0.88).contains(&incoming.dot(outgoing)) {
        return None;
    }
    let (left, right) = (strip(ink, run[a].p, run[b].p, r)?, strip(ink, run[c].p, run[d].p, r)?);
    let (u, v) = (left.along, right.along);
    let turn = u.cross(v);
    let dot = u.dot(v);
    if !(-0.48..0.85).contains(&dot) || (left.radius - right.radius).abs() > 1.0 {
        return None;
    }
    let elbow = left.p + u * ((right.p - left.p).cross(v) / turn);
    let r = (left.radius + right.radius) * 0.5;
    // A shallow turn in a coarse round ring can occupy the same boundary pixels as a point.
    // Require the pointed sector to exceed the inside/outside mask uncertainty before
    // replacing that curve with a miter.
    if r * ((2.0 / (1.0 + dot)).sqrt() - 1.0) <= 2.0 {
        return None;
    }
    let (before, after) = (left.project(run[b].p), right.project(run[c].p));
    if elbow.distance(run[i].p) > 1.2 * r + 1.0 || (elbow - before).dot(u) < 1.0 || (after - elbow).dot(v) < 1.0 {
        return None;
    }

    let (n1, n2) = (normal(u) * -turn.signum(), normal(v) * -turn.signum());
    let outer = (n1 + n2) / (1.0 + dot);
    // Require the point of the miter in the source and paper beyond both of its faces, within
    // mask quantization. An elbow whose outside is rounded has paper inside this pointed sector.
    let tip = elbow + outer * r;
    if !ink.on(tip - outer * 1.25)? || ink.on(tip - u * (0.5 * r) + n1 * 1.25)? || ink.on(tip + v * (0.5 * r) + n2 * 1.25)? || !ink.on(elbow)? {
        return None;
    }
    // Check both legs between the straight runs and the intersection before discarding the
    // rounded medial bend and its inflated distance-transform widths.
    for k in 0..=8 {
        let t = f64::from(k) / 8.0;
        for (p, n) in [(before.lerp(elbow, t), n1), (after.lerp(elbow, t), n2)] {
            if !ink.on(p)? || !ink.on(p + n * (r - 1.25))? || !ink.on(p - n * (r - 1.25))? {
                return None;
            }
        }
    }
    Some(Patch::new(b, c, &[before, elbow, after], r, Feature::Corner))
}

fn seam(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    run: &[Sample],
    lengths: &[f64],
    i: usize,
    interval: std::ops::Range<usize>,
    uniform: f64,
) -> Option<Patch> {
    let s = lengths[i];
    let r = run[i].diameter * 0.5;
    let clearance = 1.65 * r.max(uniform * 0.5) + 2.0;
    if s - clearance < lengths[interval.start] || s + clearance > lengths[interval.end - 1] {
        return None;
    }
    let a = index_at(lengths, s - clearance).max(interval.start);
    let b = index_at(lengths, s + clearance).min(interval.end - 1);
    let axis = strip(ink, run[a].p, run[b].p, r)?;
    let (start, end) = (axis.project(run[a].p), axis.project(run[b].p));
    let half_length = start.distance(end) * 0.5;
    let r = axis.radius;
    let reach = r.max(uniform * 0.5);
    if half_length < reach + 1.0 || (r - uniform * 0.5).abs() > 1.0 {
        return None;
    }
    // Substituting the measured plateau may only remove raster-scale variation from the
    // original width samples. Also check the source across the full cap overlap at this seam.
    for (k, sample) in run[a..=b].iter().enumerate() {
        if k.is_multiple_of(64) && ink.checkpoint().is_err() {
            return None;
        }
        if sample.p.distance(axis.project(sample.p)) > 1.15 || (sample.diameter * 0.5 - r).abs() > 1.0 {
            return None;
        }
    }
    let across = normal(axis.along);
    let steps = (2.0 * half_length).ceil() as usize;
    for k in 0..=steps {
        let p = start.lerp(end, k as f64 / steps as f64);
        if !ink.on(p + across * (reach - 1.0).max(0.0))?
            || !ink.on(p - across * (reach - 1.0).max(0.0))?
            || ink.on(p + across * (r + 1.0))?
            || ink.on(p - across * (r + 1.0))?
        {
            return None;
        }
    }
    Some(Patch::new(a, b, &[start, start.midpoint(end), end], r, Feature::Seam))
}

fn find_seam(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    run: &[Sample],
    lengths: &[f64],
    patches: &[Patch],
    uniform: f64,
) -> Result<Option<Patch>, crate::TraceError> {
    // Mixed caps have two classified terminals, so only gaps between patches can be seams.
    for pair in patches.windows(2) {
        let (a, b) = (pair[0].last + 1, pair[1].first);
        if a >= b {
            continue;
        }
        // Try the middle first, then other interiors at bounded, evenly spaced positions.
        for slot in [8, 4, 12, 2, 6, 10, 14, 1, 3, 5, 7, 9, 11, 13, 15] {
            ink.checkpoint()?;
            let t = f64::from(slot) / 16.0;
            let i = index_at(lengths, lengths[a] + t * (lengths[b - 1] - lengths[a]));
            if let Some(patch) = seam(ink, run, lengths, i, a..b, uniform) {
                return Ok(Some(patch));
            }
        }
    }
    Ok(None)
}

pub(super) fn recover(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    branch: &Branch,
    free: [bool; 2],
    uniform: f64,
    to_outline: bool,
) -> Result<Geometry, crate::TraceError> {
    let mut samples = Vec::with_capacity(branch.pts.len());
    let mut lengths = Vec::with_capacity(branch.pts.len());
    let mut s = 0.0;
    for (i, (&p, &d)) in branch.pts.iter().zip(&branch.d).enumerate() {
        if i.is_multiple_of(256) {
            ink.checkpoint()?;
        }
        if i > 0 {
            s += p.distance(branch.pts[i - 1]);
        }
        lengths.push(s);
        samples.push(Sample { p, diameter: (2.0 * d - 1.0).max(1.0) });
    }
    let mut geometry =
        Geometry { samples, straight: vec![], square_ends: [false; 2], sharp_corner: false, faced: [false; 2], open_ends: [false; 2], seam: None };
    if branch.closed {
        return ring::recover(ink, geometry);
    }
    if lengths.len() < 3 || branch.pts.first() == branch.pts.last() {
        return Ok(geometry);
    }
    let run = &geometry.samples;
    let mut patches = Vec::new();
    let [mut left, mut right] = [false, true].map(|reverse| free[usize::from(reverse)].then(|| terminal(ink, run, &lengths, reverse)).flatten());
    if left.as_ref().zip(right.as_ref()).is_some_and(|(a, b)| a.last + 1 >= b.first) {
        (left, right) = (None, None);
    }
    // A variable-width stroke follows a tapered end to the outline.
    if free == [true; 2] && !to_outline {
        if left.is_none() {
            left = tapered_terminal(ink, run, &lengths, false)?.filter(|a| right.as_ref().is_none_or(|b| a.last + 1 < b.first));
        }
        if right.is_none() {
            right = tapered_terminal(ink, run, &lengths, true)?.filter(|b| left.as_ref().is_none_or(|a| a.last + 1 < b.first));
        }
    }
    let cap = |patch: &Option<Patch>| match patch.as_ref().map(|p| p.feature) {
        Some(Feature::Terminal(square)) => Some(square),
        _ => None,
    };
    let caps = [cap(&left), cap(&right)];
    geometry.faced = caps.map(|cap| cap.is_some());
    ink.checkpoint()?;
    if free == [true; 2] && !to_outline && matches!(caps, [Some(true), None] | [None, Some(true)]) {
        return Err(crate::TraceError::Decode(
            "a square centerline end has an unclassified opposite end; lower tolerance or simplify the source".into(),
        ));
    }
    geometry.square_ends = match (caps, free) {
        ([Some(a), Some(b)], _) => [a, b],
        ([Some(a), None], [true, false]) | ([None, Some(a)], [false, true]) => [a, a],
        // The end that runs on to the outline closes there, so either cap suits it.
        ([Some(a), None] | [None, Some(a)], [true, true]) if to_outline => [a, a],
        _ => [false; 2],
    };

    let first = left.as_ref().map_or(1, |p| p.last + 1);
    let end = right.as_ref().map_or(run.len() - 1, |p| p.first);
    patches.extend(left);
    let mut i = first;
    let mut start = first;
    while i < end {
        ink.checkpoint()?;
        let next = lengths[i] + (run[i].diameter * 0.16).max(2.0);
        if let Some(patch) = corner(ink, run, &lengths, i, start..end) {
            start = patch.last + 1;
            patches.push(patch);
        }
        i = index_at(&lengths, next).max(start).max(i + 1);
    }
    patches.extend(right);

    if geometry.square_ends[0] != geometry.square_ends[1]
        && let Some(patch) = find_seam(ink, run, &lengths, &patches, uniform)?
    {
        patches.insert(patches.partition_point(|p| p.first < patch.first), patch);
    }
    ink.checkpoint()?;
    if patches.is_empty() {
        return Ok(geometry);
    }

    let mut corrected = Vec::with_capacity(run.len());
    let mut at = 0;
    for patch in patches {
        ink.checkpoint()?;
        let unchanged = run.get(at..patch.first).ok_or_else(|| crate::TraceError::Decode("overlapping centerline source features".into()))?;
        corrected.extend_from_slice(unchanged);
        let first = corrected.len();
        geometry.straight.resize(first, false);
        geometry.straight.resize(first + patch.points.len() - 1, true);
        corrected.extend(patch.points);
        match patch.feature {
            Feature::Corner => geometry.sharp_corner = true,
            Feature::Seam => geometry.seam = Some(first + 1),
            Feature::Terminal(_) => {}
        }
        at = patch.last + 1;
    }
    corrected.extend_from_slice(&run[at..]);
    geometry.samples = corrected;
    Ok(geometry)
}

/// Fit between pinned features. Associate profile samples with the arc length of each fitted
/// piece so the corner and seam knots land at the corresponding anchors of the editable path.
pub(super) fn fit(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    geometry: &mut Geometry,
    closed: bool,
    mut width: f64,
    style: &crate::logo::Style,
) -> Result<super::CenterlineBranch, crate::TraceError> {
    let complex = || crate::TraceError::TooComplex { max: 200_000 };
    let samples = &mut geometry.samples;
    if closed && let Some(&first) = samples.first() {
        samples.push(first);
    }
    if closed && geometry.sharp_corner {
        width = ring::width(ink, samples, width)?;
    }
    let mut segments = vec![];
    let mut widths = WidthSamples::new(samples.len(), !geometry.straight.is_empty());
    let mut seam = None;
    let mut length = 0.0;
    let mut at = 0;
    while at + 1 < samples.len() {
        ink.checkpoint()?;
        let first = samples[at].p;
        let straight = geometry.straight.get(at) == Some(&true);
        let mut end = at + 1;
        let part = if straight {
            let last = samples[end].p;
            vec![[first, first, last, last]]
        } else {
            let limit = (at + 255).min(samples.len() - 1);
            while end < limit && geometry.straight.get(end) != Some(&true) {
                end += 1;
            }
            let points: Vec<_> = samples[at..=end].iter().map(|s| s.p).collect();
            crate::fit::fit_piece(&points, style, true)
        };
        if segments.len() + part.len() > 200_000 {
            return Err(complex());
        }
        if geometry.seam == Some(at) {
            seam = Some((segments.len(), length));
        }
        if !closed {
            let span = &samples[at..=end];
            let raw = span.windows(2).map(|p| p[0].p.distance(p[1].p)).sum::<f64>();
            let fitted = if widths.keep_pins { fitted_length(ink, &part)? } else { raw };
            if fitted > 0.0 {
                widths.measure(span, at, length, raw, fitted);
            }
            length += fitted;
        }
        segments.extend(part);
        at = end;
    }
    let sub = crate::fit::subpath(&segments, closed).ok_or_else(complex)?;
    if !closed && let Some(last) = samples.last() {
        widths.points.push((length, last.diameter));
    }
    if !geometry.straight.is_empty() && widths.measured_length > 0.0 {
        width = widths.measured / widths.measured_length;
    }
    let mut widths = widths.points;
    // The profile's value at the end sets the size of the projecting cap there.
    let attached = match (geometry.square_ends, geometry.faced) {
        ([true, true], [false, true]) => segments.first().zip(widths.first_mut()).map(|(&[a, b, c, d], w)| ([a, b, c, d], w)),
        ([true, true], [true, false]) => segments.last().zip(widths.last_mut()).map(|(&[a, b, c, d], w)| ([d, c, b, a], w)),
        _ => None,
    };
    if let Some(([p, inner @ ..], (_, diameter))) = attached
        && let Some(outward) = inner.into_iter().find_map(|q| direction(q, p))
        && let Some(fitting) = attached_square_diameter(ink, p, outward, *diameter)
    {
        *diameter = fitting;
    }
    ink.checkpoint()?;
    for (i, (t, f)) in widths.iter_mut().enumerate() {
        if i.is_multiple_of(64) {
            ink.checkpoint()?;
        }
        *t /= length.max(1e-9);
        *f /= width.max(1e-9);
    }
    // Seam validation used the original mean diameter. Its uniform cap also needs to fit after
    // terminal and corner corrections change that mean. The guaranteed straight runs on both
    // sides are at least the measured radius plus one mask pixel.
    let seam = seam
        .filter(|&(_, t)| {
            let t = t / length.max(1e-9);
            let i = widths.partition_point(|&(u, _)| u < t);
            widths.get(i).is_some_and(|&(_, f)| (1.0 - f) * width * 0.5 <= 1.0)
        })
        .map(|(index, t)| (index, t / length.max(1e-9)));
    Ok(super::CenterlineBranch {
        path: craft_geom::PathData::single(sub),
        width,
        widths,
        sides: vec![],
        square_ends: geometry.square_ends,
        sharp_corner: geometry.sharp_corner,
        faced: geometry.faced,
        open_ends: geometry.open_ends,
        seam,
    })
}

fn fitted_length(ink: &mut Ink<'_, impl FnMut() -> bool>, segments: &[crate::logo::Cubic]) -> Result<f64, crate::TraceError> {
    use kurbo::{CubicBez, ParamCurveArclen};

    let mut length = 0.0;
    for (i, &[a, b, c, d]) in segments.iter().enumerate() {
        if i.is_multiple_of(64) {
            ink.checkpoint()?;
        }
        let segment = if b == a && c == d { a.distance(d) } else { CubicBez::new(a, b, c, d).arclen(1e-4) };
        length += segment;
    }
    Ok(length)
}

struct WidthSamples {
    points: Vec<(f64, f64)>,
    stride: usize,
    keep_pins: bool,
    measured: f64,
    measured_length: f64,
}

impl WidthSamples {
    fn new(count: usize, keep_pins: bool) -> Self {
        Self { points: vec![], stride: (count / 512).max(1), keep_pins, measured: 0.0, measured_length: 0.0 }
    }

    // A piece contains at most 256 input points. Reconstructed pieces retain their endpoints
    // so exact lines can supply the two guards and the middle knot of a seam plateau.
    fn measure(&mut self, span: &[Sample], at: usize, length: f64, raw: f64, fitted: f64) {
        let mut along = 0.0;
        for (i, pair) in span.windows(2).enumerate() {
            let step = pair[0].p.distance(pair[1].p);
            if (i == 0 && self.keep_pins) || (at + i).is_multiple_of(self.stride) {
                let u = length + (along / raw.max(1e-9)) * fitted;
                if self.points.last().is_none_or(|&(t, _)| u > t) {
                    self.points.push((u, pair[0].diameter));
                }
            }
            along += step;
            self.measured += step * (pair[0].diameter + pair[1].diameter) * 0.5;
        }
        self.measured_length += along;
    }
}
