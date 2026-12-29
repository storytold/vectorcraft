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
use crate::warp::{active_profile, profile_marks, profile_sides};
use crate::{Bristle, BristleShape, Calligraphic, PenAt, Variation, filled, tolerance};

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
    /// `angle` in degrees counter-clockwise on the page (y-down document space), `size` the
    /// major diameter, `roundness` the minor/major ratio (0..1].
    pub fn new(angle_deg: f64, roundness: f64, size: f64) -> Self {
        let t = angle_deg.to_radians();
        let u = Vec2::new(t.cos(), -t.sin());
        let v = Vec2::new(-u.y, u.x);
        let a = (size / 2.0).max(1e-4);
        Nib { u, v, a, b: (a * roundness.clamp(0.01, 1.0)).max(1e-4) }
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
fn fan_steps(turn: f64) -> usize {
    (turn.abs() / 10f64.to_radians()).ceil().max(1.0) as usize
}

/// How many directions [`samples`] adds to the one it takes at a vertex where a track turns from unit
/// direction `a` to `b`: none where that is no corner.
pub(crate) fn fanned(a: Vec2, b: Vec2) -> usize {
    let along = a.dot(b);
    if along < corner_cos() { fan_steps(a.cross(b).atan2(along)) } else { 0 }
}

/// Samples (point, tangent, fraction of the track's length) along a track, with extra tangents
/// fanned in at corners so the outer edge of the sweep follows the nib around the corner. `step`
/// (for a nib that varies along the track): segments are cut into pieces at most that long, and at
/// each of `marks`, arc lengths in ascending order.
fn samples(t: &Track, step: Option<f64>, marks: &[f64]) -> Vec<(Point, Vec2, f64)> {
    let mut out = vec![];
    let n = t.segments();
    let len = t.len().max(1e-12);
    for i in 0..=n {
        let p = t.verts[i];
        let f = t.cum[i] / len;
        if t.corner[i] {
            let (a, b) = t.in_out(i);
            let turn = a.cross(b).atan2(a.dot(b));
            let steps = fan_steps(turn);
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
            let pieces = (seg / step).ceil().clamp(1.0, MAX_STEPS) as usize;
            let mut at: Vec<f64> = (1..pieces).map(|k| k as f64 / pieces as f64).collect();
            let from = marks.partition_point(|m| *m <= t.cum[i]);
            let inside = marks[from..].iter().take_while(|m| **m < t.cum[i + 1]);
            at.extend(inside.map(|m| (m - t.cum[i]) / seg));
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

/// The swept outline along `t` of the nib `nib(f)` (`f`: the fraction of the track's length) as
/// closed subpaths. `step`: how often a varying nib is sampled (None: a constant nib).
pub(crate) fn sweep(t: &Track, nib: &dyn Fn(f64) -> Nib, step: Option<f64>) -> Vec<SubPath> {
    outline(t, &|f, _, d| nib(f).support(d), step, &[])
}

/// [`sweep`] of the shape whose edge towards direction `d` is `support(f, tangent, d)` from the
/// path, sampled at `marks` too ([`samples`]).
fn outline(t: &Track, support: &dyn Fn(f64, Vec2, Vec2) -> Vec2, step: Option<f64>, marks: &[f64]) -> Vec<SubPath> {
    let s = samples(t, step, marks);
    let left: Vec<Point> = s.iter().map(|(p, tg, f)| *p + support(*f, *tg, normal(*tg))).collect();
    let right: Vec<Point> = s.iter().map(|(p, tg, f)| *p + support(*f, *tg, -normal(*tg))).collect();
    if t.closed {
        let mut r = right;
        r.reverse();
        return vec![SubPath::polyline(&left, true), SubPath::polyline(&r, true)];
    }
    let cap = |(p, tg, f): (Point, Vec2, f64), from: f64, to: f64, out: &mut Vec<Point>| {
        let steps = 16;
        for k in 1..steps {
            let ang = from + (to - from) * k as f64 / steps as f64;
            out.push(p + support(f, tg, rot(tg, ang)));
        }
    };
    let half = std::f64::consts::FRAC_PI_2;
    let mut poly = left.clone();
    let (Some(&end), Some(&start)) = (s.last(), s.first()) else { return Vec::new() };
    cap(end, half, -half, &mut poly);
    poly.extend(right.iter().rev());
    cap(start, -half, -3.0 * half, &mut poly);
    vec![SubPath::polyline(&poly, true)]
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
    [angle, round.clamp(1.0, 100.0), size.max(0.05)]
}

/// The farthest the nib can paint past the path with any random values: half its largest size, as
/// it can be turned any way. `None` when no value is random.
pub(crate) fn random_reach(c: &Calligraphic, weight: f64) -> Option<f64> {
    let modes = c.modes();
    let ([.., varied], [.., mode]) = (c.variation, modes);
    let size = if mode == Variation::Fixed { c.size } else { c.size + varied.abs() };
    modes.contains(&Variation::Random).then_some(size.max(0.05) * weight / 2.0)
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
    [angle, round.clamp(1.0, 100.0), size.max(0.05)]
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

/// The outlines along `along` of a stroke that takes its size from `profile`: the nib has the size the
/// stroke has without the pen (`base`'s), times the profile's factors, and its angle and roundness
/// follow the pen as they do without a profile.
fn profiled(c: &Calligraphic, base: [f64; 3], along: &[Track], weight: f64, stroke: &StrokeLayer, profile: &WidthProfile) -> Vec<SubPath> {
    let varies = nib_varies(c, stroke);
    let mut subs = vec![];
    for t in along {
        let support = |f: f64, tangent: Vec2, d: Vec2| {
            let nib = unprofiled(c, base, weight, PenAt::of(stroke, f));
            let (left, right) = profile_sides(stroke, t.closed, profile, f);
            let across = normal(tangent);
            nib.support(d) * ((left + right) / 2.0) + across * (nib.support(across).dot(across) * (right - left) / 2.0)
        };
        let marks = profile_marks(stroke, (t.len(), t.closed), profile);
        subs.extend(outline(t, &support, varies.then_some((t.len() / MAX_STEPS).max(0.25)), &marks));
    }
    subs
}

pub(crate) fn calligraphic(c: &Calligraphic, bp: &BezPath, weight: f64, stroke: &StrokeLayer, seed: u64) -> Vec<Node> {
    let mut rng = Rng::new(seed);
    let base = randomized(c, &mut rng);
    let profile = active_profile(stroke);
    let along = tracks(bp, flattened_to(c, base, weight, profile));
    let subs: Vec<SubPath> = if let Some(profile) = profile {
        profiled(c, base, &along, weight, stroke, profile)
    } else if c.uses_pen() {
        let nib = |f: f64| {
            let [angle, round, size] = pressured(c, base, PenAt::of(stroke, f));
            Nib::new(angle, round / 100.0, size * weight)
        };
        along.iter().flat_map(|t| sweep(t, &nib, Some((t.len() / MAX_STEPS).max(0.25)))).collect()
    } else {
        let [angle, round, size] = base;
        let nib = Nib::new(angle, round / 100.0, size * weight);
        along.iter().flat_map(|t| sweep(t, &|_| nib, None)).collect()
    };
    if subs.is_empty() {
        return vec![];
    }
    vec![filled(PathData::new(subs), &stroke.paint)]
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

pub(crate) fn bristle(b: &Bristle, bp: &BezPath, weight: f64, stroke: &StrokeLayer, rng: &mut Rng) -> Vec<Node> {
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
    for t in tracks(bp, tolerance(size)) {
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
            let subs: Vec<SubPath> = tracks(&sp, tolerance(w))
                .iter()
                .flat_map(|tt| {
                    if posed {
                        sweep(
                            tt,
                            &|f| {
                                let original_fraction = source_fraction(&source, f * tt.len());
                                let pressure = PenAt::of(stroke, original_fraction).control(Variation::Pressure).unwrap_or(0.5);
                                Nib::new(0.0, 1.0, w * (0.5 + pressure))
                            },
                            pressure_varies.then_some((tt.len() / MAX_STEPS).max(0.25)),
                        )
                    } else {
                        let nib = Nib::new(0.0, 1.0, w);
                        sweep(tt, &|_| nib, None)
                    }
                })
                .collect();
            if subs.is_empty() {
                continue;
            }
            let mut n = filled(PathData::new(subs), &stroke.paint);
            n.opacity = (opacity * rng.range(0.7, 1.0) as f32).clamp(0.0, 1.0);
            out.push(n);
        }
    }
    out
}
