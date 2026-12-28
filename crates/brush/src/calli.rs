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

use craft_geom::{BezPath, PathData, Point, SubPath, Vec2};
use vectorcraft_doc::{Node, StrokeLayer};

use crate::track::{Rng, Track, normal, tracks};
use crate::{Bristle, BristleShape, Calligraphic, PenAt, Variation, filled, tolerance};

/// The most pieces a varying nib cuts one segment of a subpath into, and about how many samples
/// it takes along a whole subpath.
const MAX_STEPS: f64 = 1024.0;

/// The most outline anchors one calligraphic or bristle stroke keeps across all its tracks and
/// strands: the same figure as a brushed stroke's art budget (`MAX_ANCHORS` in `warp`). A track at
/// its own sampling cap sweeps about two thousand anchors, so only a path of hundreds of
/// thousands of subpaths reaches it, and the strands past it are left out.
const MAX_OUTLINE_ANCHORS: usize = 2_000_000;

/// Anchors in `subs`.
fn anchors_in(subs: &[SubPath]) -> usize {
    subs.iter().map(|s| s.anchors.len()).sum()
}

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

/// Samples (point, tangent, fraction of the track's length) along a track, with extra tangents
/// fanned in at corners so the outer edge of the sweep follows the nib around the corner. `step`
/// (for a nib that varies along the track): segments are cut into pieces at most that long.
fn samples(t: &Track, step: Option<f64>, limit: usize) -> Option<Vec<(Point, Vec2, f64)>> {
    let mut out = vec![];
    let n = t.segments();
    if n >= limit {
        return None;
    }
    let len = t.len().max(1e-12);
    for i in 0..=n {
        let p = t.verts[i];
        let f = t.cum[i] / len;
        if t.corner[i] {
            let (a, b) = t.in_out(i);
            let turn = a.cross(b).atan2(a.dot(b));
            let steps = (turn.abs() / 10f64.to_radians()).ceil().max(1.0) as usize;
            if out.len().saturating_add(steps + 1) > limit {
                return None;
            }
            for k in 0..=steps {
                out.push((p, rot(a, turn * k as f64 / steps as f64), f));
            }
        } else {
            if out.len() == limit {
                return None;
            }
            out.push((p, t.tangents[i], f));
        }
        if let Some(step) = step
            && i < n
        {
            let seg = t.cum[i + 1] - t.cum[i];
            let pieces = (seg / step).ceil().clamp(1.0, MAX_STEPS) as usize;
            if out.len().saturating_add(pieces - 1) > limit {
                return None;
            }
            for k in 1..pieces {
                let u = k as f64 / pieces as f64;
                let s = t.cum[i] + seg * u;
                // On a chord of a flattened curve the samples follow the smooth frame through the
                // vertices.
                let (q, tg) = if t.curved.get(i).copied().unwrap_or(false) { t.frame_in(i, u) } else { (p.lerp(t.verts[i + 1], u), t.dirs[i]) };
                out.push((q, tg, s / len));
            }
        }
    }
    Some(out)
}

/// The swept outline along `t` of the nib `nib(f)` (`f`: the fraction of the track's length) as
/// closed subpaths. `step`: how often a varying nib is sampled (None: a constant nib).
fn sweep(t: &Track, nib: &dyn Fn(f64) -> Nib, step: Option<f64>, left: usize) -> Option<Vec<SubPath>> {
    // Each sample contributes two sides. Each open end adds 15 intermediate cap points.
    let cap = if t.closed { 0 } else { 30 };
    let s = samples(t, step, left.checked_sub(cap)? / 2)?;
    let left: Vec<Point> = s.iter().map(|(p, tg, f)| *p + nib(*f).support(normal(*tg))).collect();
    let right: Vec<Point> = s.iter().map(|(p, tg, f)| *p + nib(*f).support(-normal(*tg))).collect();
    if t.closed {
        let mut r = right;
        r.reverse();
        return Some(vec![SubPath::polyline(&left, true), SubPath::polyline(&r, true)]);
    }
    let cap = |(p, tg, f): (Point, Vec2, f64), from: f64, to: f64, out: &mut Vec<Point>| {
        let (steps, nib) = (16, nib(f));
        for k in 1..steps {
            let ang = from + (to - from) * k as f64 / steps as f64;
            out.push(p + nib.support(rot(tg, ang)));
        }
    };
    let half = std::f64::consts::FRAC_PI_2;
    let mut poly = left.clone();
    let (Some(&end), Some(&start)) = (s.last(), s.first()) else { return Some(Vec::new()) };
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
    [angle, round.clamp(1.0, 100.0), size.max(0.05)]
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

/// `sweep` of each track, stopping once the outlines kept pass [`MAX_OUTLINE_ANCHORS`].
fn swept<'a>(tracks: impl Iterator<Item = &'a Track>, sweep: impl Fn(&Track, usize) -> Option<Vec<SubPath>>) -> Vec<SubPath> {
    let (mut subs, mut anchors) = (vec![], 0usize);
    for t in tracks {
        if anchors >= MAX_OUTLINE_ANCHORS {
            break;
        }
        let Some(made) = sweep(t, MAX_OUTLINE_ANCHORS - anchors) else { break };
        anchors = anchors.saturating_add(anchors_in(&made));
        subs.extend(made);
    }
    subs
}

pub(crate) fn calligraphic(c: &Calligraphic, bp: &BezPath, weight: f64, stroke: &StrokeLayer, seed: u64) -> Vec<Node> {
    let mut rng = Rng::new(seed);
    let base = randomized(c, &mut rng);
    let subs: Vec<SubPath> = if c.uses_pen() {
        let nib = |f: f64| {
            let [angle, round, size] = pressured(c, base, PenAt::of(stroke, f));
            Nib::new(angle, round / 100.0, size * weight)
        };
        // Flattened for the narrowest stroke the pen gives.
        let narrowest = [0.0, 1.0].map(|p| {
            let [_, round, size] = pressured(c, base, PenAt::uniform(p));
            size * round / 100.0
        });
        let width = narrowest[0].min(narrowest[1]) * weight;
        swept(tracks(bp, tolerance(width)).iter(), |t, left| sweep(t, &nib, Some((t.len() / MAX_STEPS).max(0.25)), left))
    } else {
        let [angle, round, size] = base;
        let nib = Nib::new(angle, round / 100.0, size * weight);
        // Flattened for the stroke's narrowest width, the nib's minor axis.
        swept(tracks(bp, tolerance(size * weight * round / 100.0)).iter(), |t, left| sweep(t, &|_| nib, None, left))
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

pub(crate) fn bristle(b: &Bristle, bp: &BezPath, weight: f64, stroke: &StrokeLayer, seed: u64) -> Vec<Node> {
    let mut rng = Rng::new(seed);
    let size = b.size.max(0.1) * weight;
    let strands = (3.0 + b.density.clamp(1.0, 100.0) / 100.0 * 13.0).round() as usize;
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
    let mut anchors = 0usize;
    for t in tracks(bp, tolerance(size)) {
        let l = t.len();
        for k in 0..strands {
            // Every strand's outline is kept, so the strands past the stroke's budget are left out.
            if anchors >= MAX_OUTLINE_ANCHORS {
                return out;
            }
            // Round tips concentrate strands near the centre; flat tips spread them evenly.
            let lane = (k as f64 + 0.5) / strands as f64 * 2.0 - 1.0;
            let off = if flat { lane } else { lane.signum() * lane.abs().powf(1.4) } * size / 2.0 + rng.range(-wobble, wobble) * size * 0.08;
            let edge = 1.0 - lane.abs();
            let trim = |r: &mut Rng| r.unit() * ragged * size * (1.2 - edge) * 0.8;
            let (t0, t1) = (trim(&mut rng), trim(&mut rng));
            let (t0, t1) = (t0.min(l * 0.3), t1.min(l * 0.3));
            let sp = if posed {
                posed_bristle_track(&t, off, t0, t1, size, stroke, pose_varies)
            } else {
                offset_track(&t, off, t0, t1).map(|path| (path, Vec::new()))
            };
            let Some((sp, source)) = sp else { continue };
            let w = thick * (0.6 + 0.4 * edge) * rng.range(0.8, 1.2);
            let mut subs = Vec::new();
            for tt in &tracks(&sp, tolerance(w)) {
                let left = MAX_OUTLINE_ANCHORS - anchors;
                let made = if posed {
                    sweep(
                        tt,
                        &|f| {
                            let original_fraction = source_fraction(&source, f * tt.len());
                            let pressure = PenAt::of(stroke, original_fraction).control(Variation::Pressure).unwrap_or(0.5);
                            Nib::new(0.0, 1.0, w * (0.5 + pressure))
                        },
                        pressure_varies.then_some((tt.len() / MAX_STEPS).max(0.25)),
                        left,
                    )
                } else {
                    let nib = Nib::new(0.0, 1.0, w);
                    sweep(tt, &|_| nib, None, left)
                };
                let Some(made) = made else { return out };
                anchors += anchors_in(&made);
                subs.extend(made);
            }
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
