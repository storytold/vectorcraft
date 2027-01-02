//! Calligraphic and bristle brushes: an elliptical nib swept along the path.
//!
//! The swept area of an ellipse moving along a curve is bounded by the ellipse's support points
//! in the directions normal to the path. For nib axes `u`, `v` with semi-axes `a`, `b` the
//! support point in direction `d` is `(a²(u·d)u + b²(v·d)v) / √(a²(u·d)² + b²(v·d)²)`, so the
//! stroke's local width across direction `n` is `2·√(a²(u·n)² + b²(v·n)²)`.
//!
//! A Calligraphic brush with Pressure, Tilt, Bearing or Rotation variation changes its nib along
//! the stroke with what the pen recorded on it (`StrokeLayer::pressure`, `tilt`, `bearing` and
//! `rotation`): the sweep is sampled densely and each sample takes the nib for the pen there.
//!
//! A Calligraphic stroke that follows its width profile (`StrokeLayer::brush_uses_width_profile`)
//! scales the nib at each point by the mean of the profile's two side factors there, and moves it
//! sideways so that each side reaches its own factor times as far as the brush's nib does. The nib
//! keeps its angle and roundness.

use craft_geom::{BezPath, PathData, Point, SubPath, Vec2};
use vectorcraft_doc::{Node, StrokeLayer, WidthProfile};

use crate::track::{Rng, Track, corner_cos, normal, tracks};
use crate::warp::{active_profile, anchors_left, anchors_of, profile_marks, profile_sides, within_limit};
use crate::{Bristle, BristleShape, BrushKind, Calligraphic, PenAt, Variation, filled, tolerance};

/// The most pieces a varying nib cuts one segment of a subpath into, and about how many samples
/// it takes along a whole subpath.
pub(crate) const MAX_STEPS: f64 = 1024.0;

/// An elliptical nib.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Nib {
    u: Vec2,
    v: Vec2,
    a: f64,
    b: f64,
}

impl Nib {
    /// The shortest semi-axis of a nib.
    const LEAST: f64 = 1e-4;

    /// `angle` in degrees counter-clockwise on the page (y-down document space), `size` the
    /// major diameter, `roundness` the minor/major ratio (0..1].
    pub fn new(angle_deg: f64, roundness: f64, size: f64) -> Self {
        let t = angle_deg.to_radians();
        let u = Vec2::new(t.cos(), -t.sin());
        let v = Vec2::new(-u.y, u.x);
        let a = (size / 2.0).max(Self::LEAST);
        Nib { u, v, a, b: (a * roundness.clamp(0.01, 1.0)).max(Self::LEAST) }
    }
    pub fn support(&self, d: Vec2) -> Vec2 {
        let (du, dv) = (self.u.dot(d), self.v.dot(d));
        let den = ((self.a * du).powi(2) + (self.b * dv).powi(2)).sqrt().max(1e-12);
        (self.u * (self.a * self.a * du) + self.v * (self.b * self.b * dv)) / den
    }
}

/// Unit vector at `angle` radians from `base` towards its left normal.
fn rot(base: Vec2, angle: f64) -> Vec2 {
    base * angle.cos() + normal(base) * angle.sin()
}

/// How many steps the directions fanned in at a corner that turns `turn` radians take, each of 10° at
/// most.
fn fan_steps(turn: f64, angle: f64) -> usize {
    (turn.abs() / angle).ceil().max(1.0) as usize
}

/// How many directions [`samples`] adds to the one it takes at a vertex where a track turns from unit
/// direction `a` to `b`: none where that is no corner.
pub(crate) fn fanned(a: Vec2, b: Vec2) -> usize {
    let along = a.dot(b);
    if along < corner_cos() { fan_steps(a.cross(b).atan2(along), Sampling::STORED.angle) } else { 0 }
}

/// The segments in each round cap at the stored outline precision.
const CAP_STEPS: usize = 16;

/// Shared with art brushes: a finer stroke is used only if the entire outline fits.
const MAX_REFINED_ANCHORS: usize = 2_000_000;

/// Marks strictly inside one track segment.
fn marks_in_segment(marks: &[f64], left: f64, right: f64) -> &[f64] {
    let from = marks.partition_point(|m| *m <= left);
    let until = marks.partition_point(|m| *m < right);
    &marks[from..until.max(from)]
}

/// The number of uniform cuts strictly inside a segment.
fn segment_cuts(left: f64, right: f64, step: f64) -> usize {
    ((right - left) / step).ceil().clamp(1.0, MAX_STEPS) as usize - 1
}

/// Angular resolution of the corner fans and caps across the entire outline.
#[derive(Clone, Copy)]
struct Sampling {
    angle: f64,
    caps: usize,
}

impl Sampling {
    const STORED: Self = Self { angle: 10f64.to_radians(), caps: CAP_STEPS };

    /// Angular steps shrink with the square root of magnification, as the deviation of a chord
    /// from a round cap grows with the square of its angular step.
    fn refined(scale: f64) -> Self {
        let detail = scale.sqrt().clamp(1.0, 16.0);
        Self { angle: Self::STORED.angle / detail, caps: (CAP_STEPS as f64 * detail).ceil() as usize }
    }

    fn cap_anchors(self, t: &Track) -> usize {
        if t.closed { 0 } else { 2 * (self.caps - 1) }
    }
}

/// The number of longitudinal and corner samples, up to the first segment past the allowance.
fn sample_count(t: &Track, step: Option<f64>, marks: &[f64], sampling: Sampling, max: usize) -> Option<usize> {
    let n = t.segments();
    (0..=n).try_fold(0usize, |count, i| {
        let corners = if t.corner[i] {
            let (a, b) = t.in_out(i);
            fan_steps(a.cross(b).atan2(a.dot(b)), sampling.angle)
        } else {
            0
        };
        let inside = step.filter(|_| i < n).map_or(0, |step| {
            let (left, right) = (t.cum[i], t.cum[i + 1]);
            segment_cuts(left, right, step).saturating_add(marks_in_segment(marks, left, right).len())
        });
        let count = count.saturating_add(1).saturating_add(corners).saturating_add(inside);
        (count <= max).then_some(count)
    })
}

/// Samples (point, tangent, fraction of the track's length) along a track, with extra tangents
/// fanned in at corners so the outer edge of the sweep follows the nib around the corner. `step`
/// (for a nib that varies along the track): segments are cut into pieces at most that long, and at
/// each of `marks`, arc lengths in ascending order.
fn samples(t: &Track, step: Option<f64>, marks: &[f64], sampling: Sampling, capacity: usize) -> Vec<(Point, Vec2, f64)> {
    let mut out = Vec::with_capacity(capacity);
    let n = t.segments();
    let len = t.len().max(1e-12);
    for i in 0..=n {
        let p = t.verts[i];
        let f = t.cum[i] / len;
        if t.corner[i] {
            let (a, b) = t.in_out(i);
            let turn = a.cross(b).atan2(a.dot(b));
            let steps = fan_steps(turn, sampling.angle);
            for k in 0..=steps {
                out.push((p, rot(a, turn * k as f64 / steps as f64), f));
            }
        } else {
            out.push((p, t.tangents[i], f));
        }
        if let Some(step) = step
            && i < n
        {
            let seg = t.cum[i + 1] - t.cum[i];
            let pieces = segment_cuts(t.cum[i], t.cum[i + 1], step) + 1;
            let mut at: Vec<f64> = (1..pieces).map(|k| k as f64 / pieces as f64).collect();
            let inside = marks_in_segment(marks, t.cum[i], t.cum[i + 1]);
            at.extend(inside.iter().map(|m| (m - t.cum[i]) / seg));
            at.sort_by(f64::total_cmp);
            for u in at {
                let s = t.cum[i] + seg * u;
                // On a chord of a flattened curve the samples follow the smooth frame through the
                // vertices.
                let (q, tg) = if t.curved.get(i).copied().unwrap_or(false) { t.frame_in(i, u) } else { (p.lerp(t.verts[i + 1], u), t.dirs[i]) };
                out.push((q, tg, s / len));
            }
        }
    }
    out
}

/// Sweep the shape whose edge towards direction `d` is `support(f, tangent, d)` from the path,
/// sampled at `marks` too. Refuse before generating anchors when the outline cannot fit.
fn outline(
    t: &Track,
    support: &dyn Fn(f64, Vec2, Vec2) -> Vec2,
    step: Option<f64>,
    marks: &[f64],
    sampling: Sampling,
    left: &mut usize,
) -> Option<Vec<SubPath>> {
    let caps = sampling.cap_anchors(t);
    let capacity = sample_count(t, step, marks, sampling, left.checked_sub(caps)? / 2)?;
    let anchors = capacity * 2 + caps;
    *left -= anchors;
    let s = samples(t, step, marks, sampling, capacity);
    let left: Vec<Point> = s.iter().map(|(p, tg, f)| *p + support(*f, *tg, normal(*tg))).collect();
    let right: Vec<Point> = s.iter().map(|(p, tg, f)| *p + support(*f, *tg, -normal(*tg))).collect();
    if t.closed {
        let mut r = right;
        r.reverse();
        return Some(vec![SubPath::polyline(&left, true), SubPath::polyline(&r, true)]);
    }
    let cap = |(p, tg, f): (Point, Vec2, f64), from: f64, to: f64, out: &mut Vec<Point>| {
        let steps = sampling.caps;
        for k in 1..steps {
            let ang = from + (to - from) * k as f64 / steps as f64;
            out.push(p + support(f, tg, rot(tg, ang)));
        }
    };
    let half = std::f64::consts::FRAC_PI_2;
    let mut poly = left;
    poly.reserve(anchors - poly.len());
    let (end, start) = (*s.last()?, *s.first()?);
    cap(end, half, -half, &mut poly);
    poly.extend(right.iter().rev());
    cap(start, -half, -3.0 * half, &mut poly);
    Some(vec![SubPath::polyline(&poly, true)])
}

/// The stroke's angle, roundness and size: Random ones drawn for this stroke (from `rng`), the
/// others the brush's values.
fn randomized(c: &Calligraphic, rng: &mut Rng) -> [f64; 3] {
    let mut out = [c.angle, c.roundness, c.size];
    for ((v, var), mode) in out.iter_mut().zip(c.variation).zip(c.modes()) {
        // Every value draws, so a stroke's random values stay the same whatever the other modes.
        let r = rng.range(-var, var);
        if mode == Variation::Random {
            *v += r;
        }
    }
    let [angle, round, size] = out;
    [angle, round.clamp(1.0, 100.0), size.max(Calligraphic::MIN_NIB_SIZE)]
}

/// The farthest the nib can paint past the path with any random values: half its largest size, as
/// it can be turned any way, on the side that the width profile the nib takes its size from widens most.
/// `None` when no value is random.
pub(crate) fn random_reach(c: &Calligraphic, weight: f64, stroke: &StrokeLayer) -> Option<f64> {
    let modes = c.modes();
    let ([.., varied], [.., mode]) = (c.variation, modes);
    let size = if mode == Variation::Fixed { c.size } else { c.size + varied.abs() };
    // The profile makes the nib as large as the mean of its sides and moves it by half their difference.
    let side = active_profile(stroke).filter(|p| !p.points.is_empty());
    let side = side.map_or(1.0, |p| p.points.iter().map(|(_, left, right)| left.max(*right)).fold(0.0, f64::max));
    let half = (size.max(Calligraphic::MIN_NIB_SIZE) * weight / 2.0).max(Nib::LEAST);
    modes.contains(&Variation::Random).then_some(half * side)
}

/// The nib's angle, roundness and size where the pen recorded `pen`: each value on a mode that
/// follows the pen goes from the brush's value less its variation (where the pen reads 0 for it)
/// to the value plus the variation (where it reads 1), the angle turning round past ±180° and the
/// others kept within their ranges; the other values are `base`'s.
fn pressured(c: &Calligraphic, base: [f64; 3], pen: PenAt) -> [f64; 3] {
    let values = [c.angle, c.roundness, c.size];
    let mut out = base;
    for (i, (v, mode)) in out.iter_mut().zip(c.modes()).enumerate() {
        let (Some(&value), Some(&var), Some(p)) = (values.get(i), c.variation.get(i), pen.control(mode)) else { continue };
        *v = Calligraphic::moved(i, value, var * (2.0 * p - 1.0));
    }
    let [angle, round, size] = out;
    [angle, round.clamp(1.0, 100.0), size.max(Calligraphic::MIN_NIB_SIZE)]
}

/// The nib where the pen recorded `pen` on a stroke that takes its size from a width profile, before
/// the profile's factors: the size the stroke has without the pen (`base`'s), and the angle and
/// roundness the pen gives.
fn unprofiled(c: &Calligraphic, base: [f64; 3], weight: f64, pen: PenAt) -> Nib {
    let [_, _, size] = base;
    let [angle, round, _] = pressured(c, base, pen);
    Nib::new(angle, round / 100.0, size * weight)
}

/// The tolerance a stroke of `c` flattens its path to, for its narrowest width: the nib's minor axis,
/// or that of the narrowest nib the pen and the width profile it takes its size from give. `base`:
/// its angle, roundness and size ([`randomized`]).
fn flattened_to(c: &Calligraphic, base: [f64; 3], weight: f64, profile: Option<&WidthProfile>) -> f64 {
    if let Some(profile) = profile {
        let [light, full] = [0.0, 1.0].map(|p| unprofiled(c, base, weight, PenAt::uniform(p)).b * 2.0);
        let least = profile.points.iter().map(|(_, left, right)| (left + right) / 2.0).fold(1.0, f64::min);
        tolerance(light.min(full) * least)
    } else if c.uses_pen() {
        let [light, full] = [0.0, 1.0].map(|p| {
            let [_, round, size] = pressured(c, base, PenAt::uniform(p));
            size * round / 100.0
        });
        tolerance(light.min(full) * weight)
    } else {
        let [_, round, size] = base;
        tolerance(size * weight * round / 100.0)
    }
}

/// The tolerance [`calligraphic`] flattens its path to.
pub(crate) fn path_tolerance(c: &Calligraphic, weight: f64, stroke: &StrokeLayer, seed: u64) -> f64 {
    flattened_to(c, randomized(c, &mut Rng::new(seed)), weight, active_profile(stroke))
}

/// Does the nib change along `stroke`, with the pen or with the width profile it takes its size from?
pub(crate) fn nib_varies(c: &Calligraphic, stroke: &StrokeLayer) -> bool {
    c.uses_pen() || active_profile(stroke).is_some_and(|p| !p.is_even())
}

/// How much of a stroke's outline is made.
enum Fit<'a> {
    /// All of it within this many anchors, or none.
    Whole(usize),
    /// One part after another (a subpath of the path, or a strand) until the anchors of the stroke, which
    /// each part adds its own to, reach the limit of a stroke. The last part is made whole.
    Parts(&'a mut usize),
}

impl Fit<'_> {
    /// Whether another part may be made ([`within_limit`]).
    fn more(&self) -> bool {
        match self {
            Fit::Whole(_) => true,
            Fit::Parts(made) => within_limit(**made),
        }
    }

    /// [`outline`], with its anchors counted.
    fn outline(
        &mut self,
        t: &Track,
        support: &dyn Fn(f64, Vec2, Vec2) -> Vec2,
        step: Option<f64>,
        marks: &[f64],
        sampling: Sampling,
    ) -> Option<Vec<SubPath>> {
        match self {
            Fit::Whole(left) => outline(t, support, step, marks, sampling, left),
            Fit::Parts(made) => {
                let mut left = usize::MAX;
                let subs = outline(t, support, step, marks, sampling, &mut left)?;
                **made = made.saturating_add(usize::MAX - left);
                Some(subs)
            }
        }
    }
}

/// Outline a calligraphic stroke at one resolution, including marks from its width profile, as far as
/// `fit` lets it.
fn calligraphic_outline(
    c: &Calligraphic,
    base: [f64; 3],
    along: &[Track],
    weight: f64,
    stroke: &StrokeLayer,
    (sampling, mut fit): (Sampling, Fit<'_>),
) -> Option<Vec<SubPath>> {
    let profile = active_profile(stroke);
    let varies = nib_varies(c, stroke);
    let [angle, round, size] = base;
    let fixed_nib = Nib::new(angle, round / 100.0, size * weight);
    let varying_nib = (profile.is_none() && varies).then_some(|f| {
        let [angle, round, size] = pressured(c, base, PenAt::of(stroke, f));
        Nib::new(angle, round / 100.0, size * weight)
    });
    let mut subs = vec![];
    for t in along {
        if !fit.more() {
            break;
        }
        let support = |f: f64, tangent: Vec2, d: Vec2| {
            if let Some(profile) = profile {
                let nib = unprofiled(c, base, weight, PenAt::of(stroke, f));
                let (left, right) = profile_sides(stroke, t.closed, profile, f);
                let across = normal(tangent);
                nib.support(d) * ((left + right) / 2.0) + across * (nib.support(across).dot(across) * (right - left) / 2.0)
            } else {
                varying_nib.as_ref().map_or_else(|| fixed_nib.support(d), |varying| varying(f).support(d))
            }
        };
        let marks = profile.map_or_else(Vec::new, |profile| profile_marks(stroke, (t.len(), t.closed), profile));
        let step = varies.then_some((t.len() / MAX_STEPS).max(0.25));
        subs.extend(fit.outline(t, &support, step, &marks, sampling)?);
    }
    Some(subs)
}

/// The outline of a calligraphic stroke along `bp`. `anchors`: those of the stroke's art so far, to
/// which the outline adds its own.
pub(crate) fn calligraphic(
    c: &Calligraphic,
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    seed: u64,
    scale: f64,
    anchors: &mut usize,
) -> Vec<Node> {
    let base = randomized(c, &mut Rng::new(seed));
    let refined = (scale > 1.0).then(|| refined_calligraphic(c, base, bp, weight, stroke, scale, *anchors)).flatten();
    let subs = if let Some(subs) = refined {
        *anchors += subs.iter().map(|s| s.anchors.len()).sum::<usize>();
        subs
    } else {
        let along = tracks(bp, flattened_to(c, base, weight, active_profile(stroke)));
        calligraphic_outline(c, base, &along, weight, stroke, (Sampling::STORED, Fit::Parts(anchors))).unwrap_or_default()
    };
    if subs.is_empty() { vec![] } else { vec![filled(PathData::new(subs), &stroke.paint)] }
}

/// The outline of a calligraphic stroke along `bp`, refined for `scale`, of a stroke whose art holds
/// `anchors` so far. `None` when it does not fit whole.
fn refined_calligraphic(
    c: &Calligraphic,
    base: [f64; 3],
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    scale: f64,
    anchors: usize,
) -> Option<Vec<SubPath>> {
    let fine = flattened_to(c, base, weight, active_profile(stroke)) / scale;
    let along = crate::track::tracks_with_limit(bp, fine, MAX_REFINED_ANCHORS / 2)?;
    let most = MAX_REFINED_ANCHORS.min(anchors_left(anchors));
    calligraphic_outline(c, base, &along, weight, stroke, (Sampling::refined(scale), Fit::Whole(most)))
}

/// Whether the outlines that a Calligraphic or Bristle brush draws along the whole of `bp` from the
/// random values of `seed` fit refined for `scale`, in a stroke whose art holds `anchors` so far. The
/// other brushes have no refined outlines, and everything fits them.
pub(crate) fn fits_refined(kind: &BrushKind, bp: &BezPath, weight: f64, stroke: &StrokeLayer, seed: u64, scale: f64, anchors: usize) -> bool {
    let mut rng = Rng::new(seed);
    match kind {
        BrushKind::Calligraphic(c) => refined_calligraphic(c, randomized(c, &mut rng), bp, weight, stroke, scale, anchors).is_some(),
        BrushKind::Bristle(b) => refined_bristle(b, bp, weight, stroke, &mut rng, scale, anchors).is_some(),
        BrushKind::Art(_) | BrushKind::Scatter(_) | BrushKind::Pattern(_) => true,
    }
}

/// Offset a track sideways by `d` (a polyline following it).
fn offset_track(t: &Track, d: f64, trim0: f64, trim1: f64) -> Option<BezPath> {
    let l = t.len();
    let (s0, s1) = (trim0.clamp(0.0, l), (l - trim1).clamp(0.0, l));
    if s1 - s0 < 1e-6 {
        return None;
    }
    let mut bp = BezPath::new();
    let mut first = true;
    let mut push = |p: Point, bp: &mut BezPath| {
        if first {
            bp.move_to(p);
            first = false;
        } else {
            bp.line_to(p);
        }
    };
    push(t.map(s0, d), &mut bp);
    for (i, c) in t.cum.iter().enumerate() {
        if *c > s0 && *c < s1 {
            push(t.verts[i] + normal(t.tangents[i]) * d, &mut bp);
        }
    }
    push(t.map(s1, d), &mut bp);
    if t.closed && trim0 <= 0.0 && trim1 <= 0.0 {
        bp.close_path();
    }
    Some(bp)
}

/// A strand that follows the recorded pen pose. Pressure and tilt change its spread; bearing and
/// barrel rotation turn that spread in the path's local frame. Original path corners are included
/// in the samples so a turn is not rounded away by the pose sampling interval.
fn posed_bristle_track(
    t: &Track,
    d: f64,
    trim0: f64,
    trim1: f64,
    size: f64,
    stroke: &StrokeLayer,
    varies: bool,
) -> Option<(BezPath, Vec<(f64, f64)>)> {
    let l = t.len();
    let (s0, s1) = (trim0.clamp(0.0, l), (l - trim1).clamp(0.0, l));
    if s1 - s0 < 1e-6 {
        return None;
    }
    let steps = if varies { ((s1 - s0) / (size * 0.2).max(0.25)).ceil().clamp(1.0, MAX_STEPS) as usize } else { 1 };
    let mut positions: Vec<f64> = (0..=steps).map(|i| s0 + (s1 - s0) * i as f64 / steps as f64).collect();
    positions.extend(t.cum.iter().copied().filter(|&s| s > s0 && s < s1));
    positions.sort_by(f64::total_cmp);
    positions.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let mut path = BezPath::new();
    // Distance along the posed strand -> fraction along the original, untrimmed path.
    let mut source = Vec::with_capacity(positions.len());
    let mut previous: Option<Point> = None;
    let mut distance = 0.0;
    for (i, s) in positions.into_iter().enumerate() {
        let pen = PenAt::of(stroke, s / l);
        let pressure = pen.control(Variation::Pressure).unwrap_or(0.5);
        let tilt = pen.control(Variation::Tilt).unwrap_or(0.5);
        let bearing = pen.control(Variation::Bearing).unwrap_or(0.5);
        let rotation = pen.control(Variation::Rotation).unwrap_or(0.5);
        let spread = d * (0.5 + pressure) * (1.25 - 0.5 * tilt);
        let angle = std::f64::consts::TAU * (bearing + rotation - 1.0);
        let p = t.map(s + spread * angle.sin(), spread * angle.cos());
        if i == 0 {
            path.move_to(p)
        } else {
            path.line_to(p)
        }
        if let Some(previous) = previous {
            distance += previous.distance(p);
        }
        source.push((distance, s / l));
        previous = Some(p);
    }
    Some((path, source))
}

fn source_fraction(source: &[(f64, f64)], distance: f64) -> f64 {
    let next = source.partition_point(|(d, _)| *d < distance);
    if next == 0 {
        return source.first().map_or(0.0, |(_, f)| *f);
    }
    if next >= source.len() {
        return source.last().map_or(1.0, |(_, f)| *f);
    }
    let (d0, f0) = source[next - 1];
    let (d1, f1) = source[next];
    if d1 - d0 < 1e-9 { f1 } else { f0 + (f1 - f0) * ((distance - d0) / (d1 - d0)) }
}

/// The farthest the strands of [`bristle`] can paint past the path with any random values: the
/// outermost strand at its largest wobble, half its largest width, and with a recorded pen pose the
/// most that pose spreads and widens it.
pub(crate) fn bristle_reach(b: &Bristle, weight: f64, stroke: &StrokeLayer) -> f64 {
    let size = b.size.max(0.1) * weight;
    let thick = (size * b.thickness.clamp(1.0, 100.0) / 100.0 * 0.45).max(0.15);
    let wobble = (100.0 - b.stiffness.clamp(1.0, 100.0)) / 100.0;
    let posed = stroke.pressure.is_some() || stroke.tilt.is_some() || stroke.bearing.is_some() || stroke.rotation.is_some();
    let (spread, wide) = if posed { (1.5 * 1.25, 1.5) } else { (1.0, 1.0) };
    size * (0.5 + wobble * 0.08) * spread + thick * 1.2 / 2.0 * wide
}

/// How many strands [`bristle`] draws along each part of the path.
pub(crate) fn strands(b: &Bristle) -> usize {
    (3.0 + b.density.clamp(1.0, 100.0) / 100.0 * 13.0).round() as usize
}

/// The strands of a bristle stroke along `bp`. `anchors`: those of the stroke's art so far, to which
/// the strands add theirs.
pub(crate) fn bristle(b: &Bristle, bp: &BezPath, weight: f64, stroke: &StrokeLayer, rng: &mut Rng, scale: f64, anchors: &mut usize) -> Vec<Node> {
    if scale > 1.0 {
        let mut trial = rng.clone();
        if let Some(art) = refined_bristle(b, bp, weight, stroke, &mut trial, scale, *anchors) {
            *rng = trial;
            *anchors += art.iter().map(anchors_of).sum::<usize>();
            return art;
        }
    }
    let along = tracks(bp, tolerance(b.size.max(0.1) * weight));
    bristle_outline(b, along, weight, stroke, rng, (Sampling::STORED, Fit::Parts(anchors))).unwrap_or_default()
}

/// The strands of a bristle stroke along `bp`, refined for `scale`, of a stroke whose art holds
/// `anchors` so far. `None` when they do not fit whole.
fn refined_bristle(b: &Bristle, bp: &BezPath, weight: f64, stroke: &StrokeLayer, rng: &mut Rng, scale: f64, anchors: usize) -> Option<Vec<Node>> {
    let along = crate::track::tracks_with_limit(bp, tolerance(b.size.max(0.1) * weight) / scale, MAX_REFINED_ANCHORS / 2)?;
    let most = MAX_REFINED_ANCHORS.min(anchors_left(anchors));
    bristle_outline(b, along, weight, stroke, rng, (Sampling::refined(scale), Fit::Whole(most)))
}

fn bristle_outline(
    b: &Bristle,
    along: Vec<Track>,
    weight: f64,
    stroke: &StrokeLayer,
    rng: &mut Rng,
    (sampling, mut fit): (Sampling, Fit<'_>),
) -> Option<Vec<Node>> {
    let size = b.size.max(0.1) * weight;
    let strands = strands(b);
    let thick = (size * b.thickness.clamp(1.0, 100.0) / 100.0 * 0.45).max(0.15);
    let flat = matches!(
        b.shape,
        BristleShape::FlatPoint | BristleShape::FlatBlunt | BristleShape::FlatCurve | BristleShape::FlatAngle | BristleShape::FlatFan
    );
    let wobble = (100.0 - b.stiffness.clamp(1.0, 100.0)) / 100.0;
    let ragged = b.length.clamp(25.0, 300.0) / 100.0;
    let opacity = (b.opacity.clamp(1.0, 100.0) / 100.0) as f32;
    let posed = stroke.pressure.is_some() || stroke.tilt.is_some() || stroke.bearing.is_some() || stroke.rotation.is_some();
    let varies = |points: &[(f64, f64)]| points.first().is_some_and(|(_, first)| points.iter().any(|(_, value)| (value - first).abs() > 1e-6));
    let pressure_varies = stroke.pressure.as_ref().is_some_and(|p| varies(&p.points));
    let pose_varies = pressure_varies
        || stroke.tilt.as_ref().is_some_and(|p| varies(&p.points))
        || stroke.bearing.as_ref().is_some_and(|p| varies(&p.points))
        || stroke.rotation.as_ref().is_some_and(|p| varies(&p.points));
    let mut out = vec![];
    for t in along {
        let l = t.len();
        for k in 0..strands {
            // Round tips concentrate strands near the centre; flat tips spread them evenly.
            let lane = (k as f64 + 0.5) / strands as f64 * 2.0 - 1.0;
            let off = if flat { lane } else { lane.signum() * lane.abs().powf(1.4) } * size / 2.0 + rng.range(-wobble, wobble) * size * 0.08;
            let edge = 1.0 - lane.abs();
            let trim = |r: &mut Rng| r.unit() * ragged * size * (1.2 - edge) * 0.8;
            let (t0, t1) = (trim(rng), trim(rng));
            let (t0, t1) = (t0.min(l * 0.3), t1.min(l * 0.3));
            let sp = if posed {
                posed_bristle_track(&t, off, t0, t1, size, stroke, pose_varies)
            } else {
                offset_track(&t, off, t0, t1).map(|path| (path, Vec::new()))
            };
            let Some((sp, source)) = sp else { continue };
            let w = thick * (0.6 + 0.4 * edge) * rng.range(0.8, 1.2);
            let strand_tracks = tracks(&sp, tolerance(w));
            if !strand_tracks.is_empty() && !fit.more() {
                return Some(out);
            }
            let mut subs = vec![];
            let circular = Nib::new(0.0, 1.0, w);
            for tt in strand_tracks {
                let nib = |f, _, d| {
                    if posed {
                        let original_fraction = source_fraction(&source, f * tt.len());
                        let pressure = PenAt::of(stroke, original_fraction).control(Variation::Pressure).unwrap_or(0.5);
                        Nib::new(0.0, 1.0, w * (0.5 + pressure)).support(d)
                    } else {
                        circular.support(d)
                    }
                };
                let step = (posed && pressure_varies).then_some((tt.len() / MAX_STEPS).max(0.25));
                subs.extend(fit.outline(&tt, &nib, step, &[], sampling)?);
            }
            if subs.is_empty() {
                continue;
            }
            let mut n = filled(PathData::new(subs), &stroke.paint);
            n.opacity = (opacity * rng.range(0.7, 1.0) as f32).clamp(0.0, 1.0);
            out.push(n);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_fits_all_caps_and_corner_samples_before_generating() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((100.0, 0.0));
        path.line_to((100.0, 100.0));
        let track = &tracks(&path, 0.25)[0];
        let fixed = Nib::new(0.0, 1.0, 20.0);
        let support = |_, _, d| fixed.support(d);
        let sampling = Sampling::refined(16.0);
        let mut left = 1_000;
        let art = outline(track, &support, Some(7.0), &[2.0, 100.0, 101.0], sampling, &mut left).unwrap();
        let used = art.iter().map(|path| path.anchors.len()).sum::<usize>();
        assert_eq!(used, 1_000 - left);
        left = used - 1;
        let refused = |_, _, _| panic!("the outline must fit before asking for its nib");
        assert!(outline(track, &refused, Some(7.0), &[2.0, 100.0, 101.0], sampling, &mut left).is_none());
        assert_eq!(left, used - 1);
        let bounds = PathData::new(art).to_bezpath().control_box();
        assert!(bounds.x0 < 0.0 && bounds.y0 < 0.0);
        assert!(bounds.x1 > 100.0 && bounds.y1 > 100.0);
    }
}
