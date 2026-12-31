use super::{
    AngleProfile, Appearance, Arc, Beside, Cap, Color, Document, EngineError, FillRule, Join, Node, NodeId, NodeKind, Paint, PathData, Point,
    PressureProfile, Rect, Result, Selection, Session, SubPath, Value, Vec2, bad, index, json, number_or, po,
};
use crate::DocState;
use crate::cmd::pathops::is_blend_key;
use vectorcraft_brush::Variation;
use vectorcraft_doc::StrokeLayer;
use vectorcraft_tools::addons::box3d::CustomShape;
use vectorcraft_tools::draw2::{tilt_bearing, tilt_from_upright};

// ---------- helpers ----------

/// `[[x,y]…]` or `[{x,y}…]`.
pub(super) fn points_param(p: &Value, key: &str, cmd: &str) -> Result<Vec<Point>> {
    Ok(samples_param(p, key, cmd)?.into_iter().map(|s| s.pt).collect())
}

/// One point of a stroke, with what a pen read there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub(super) pt: Point,
    /// Pressure, 0..1.
    pressure: Option<f64>,
    /// Tilt `[x, y]` in degrees, each −90..90, in document axes (x positive leaning right, y
    /// positive leaning down the page).
    tilt: Option<[f64; 2]>,
    /// Barrel rotation, degrees clockwise.
    rotation: Option<f64>,
    /// The airbrush finger wheel, 0..1.
    wheel: Option<f64>,
}

/// The keys of a point's pen values, in the order a point given as an array holds them after its
/// x and y.
const PEN_KEYS: [&str; 5] = ["pressure", "tiltX", "tiltY", "rotation", "wheel"];

/// The range each of [`PEN_KEYS`] takes: pressure 0..1, each tilt −90..90 degrees, rotation
/// 0..360 degrees (360 is the same direction as 0) and the wheel 0..1.
const PEN_RANGES: [(f64, f64); PEN_KEYS.len()] = [(0.0, 1.0), (-90.0, 90.0), (-90.0, 90.0), (0.0, 360.0), (0.0, 1.0)];

/// Blob Brush and Eraser Tool Options' Size, in points.
pub(super) const SIZES: (f64, f64) = (0.1, 1000.0);

/// Blob Brush and Eraser Tool Options' Size Variation, in points.
pub(super) const SIZE_VARIATIONS: (f64, f64) = (0.0, 1000.0);

/// `v`, or an error naming `key` when it is outside `lo..=hi` (or not a number at all, NaN).
fn within(v: f64, key: &str, (lo, hi): (f64, f64), cmd: &str) -> Result<f64> {
    if (lo..=hi).contains(&v) { Ok(v) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// The number `p` gives for `key`, `default` when it leaves it out or gives null, as [`number_or`]
/// reads it, or an error naming `key` when the number is outside `range`.
pub(super) fn ranged(p: &Value, key: &str, default: f64, range: (f64, f64), cmd: &str) -> Result<f64> {
    within(number_or(p, key, default, cmd)?, key, range, cmd)
}

/// The point `[x, y, …]` or `{x, y, …}` that `v` holds, or an error when its x or y is not a finite
/// number.
pub(super) fn point_entry(v: &Value, cmd: &str) -> Result<Point> {
    let xy = match v {
        Value::Array(xy) => xy.first().and_then(Value::as_f64).zip(xy.get(1).and_then(Value::as_f64)),
        Value::Object(_) => v.get("x").and_then(Value::as_f64).zip(v.get("y").and_then(Value::as_f64)),
        _ => None,
    };
    xy.filter(|(x, y)| x.is_finite() && y.is_finite()).map(|(x, y)| Point::new(x, y)).ok_or_else(|| bad(cmd, "x and y must both be numbers"))
}

/// [`points_param`] with what a pen read at each point, as far as it is given:
/// `[[x,y,pressure,tiltX,tiltY,rotation,wheel]…]` or `[{x,y,pressure,tiltX,tiltY,rotation,wheel}…]`.
/// Pressure is 0..1; tilt in degrees, each −90..90 (one of the two without the other is 0);
/// rotation in degrees clockwise, 0..360; the wheel 0..1. A point whose x or y is not a number,
/// whose pressure, tilt, rotation or wheel is neither a number nor null or is outside its range,
/// or an array of more than seven numbers, is an error.
pub(super) fn samples_param(p: &Value, key: &str, cmd: &str) -> Result<Vec<Sample>> {
    let a = p.get(key).and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("missing array `{key}`")))?;
    let pts: Vec<Sample> = a
        .iter()
        .enumerate()
        .map(|(at, v)| {
            const MAX_ITEMS: usize = 2 + PEN_KEYS.len();
            if let Value::Array(xy) = v
                && xy.len() > MAX_ITEMS
            {
                let key = format!("{key}[{at}]");
                return Err(bad(cmd, format!("`{key}` must be an array of at most {MAX_ITEMS} entries")));
            }
            let mut pen = [None; PEN_KEYS.len()];
            for (i, ((key, range), slot)) in PEN_KEYS.iter().zip(PEN_RANGES).zip(&mut pen).enumerate() {
                let given = match v {
                    Value::Array(xy) => xy.get(i + 2),
                    _ => v.get(*key),
                };
                *slot = match given {
                    None | Some(Value::Null) => None,
                    Some(n @ Value::Number(_)) => n.as_f64().map(|x| within(x, key, range, cmd)).transpose()?,
                    Some(v) => return Err(bad(cmd, format!("`{key}` must be a number, not {v}"))),
                };
            }
            let [pressure, tx, ty, rotation, wheel] = pen;
            let tilt = (tx.is_some() || ty.is_some()).then(|| [tx, ty].map(|t| t.unwrap_or(0.0)));
            Ok(Sample { pt: point_entry(v, cmd)?, pressure, tilt, rotation, wheel })
        })
        .collect::<Result<_>>()?;
    if pts.is_empty() {
        return Err(bad(cmd, "need at least one point"));
    }
    Ok(pts)
}

/// Where each sample of a freehand stroke is along its polyline, as a fraction of its length.
fn along(samples: &[Sample]) -> Vec<f64> {
    let mut at = 0.0;
    let mut prev: Option<Point> = None;
    let dist: Vec<f64> = samples
        .iter()
        .map(|s| {
            at += prev.map_or(0.0, |q| q.distance(s.pt));
            prev = Some(s.pt);
            at
        })
        .collect();
    dist.into_iter().map(|s| if at > 1e-9 { s / at } else { 0.0 }).collect()
}

/// The pen pressure along a freehand stroke (positions measured along its polyline), when any of
/// its samples has one; samples without one count as full pressure, as a pen event without one.
fn stroke_pressure(samples: &[Sample]) -> Option<PressureProfile> {
    if samples.iter().all(|s| s.pressure.is_none()) {
        return None;
    }
    PressureProfile::from_samples(along(samples).into_iter().zip(samples).map(|(t, s)| (t, s.pressure.unwrap_or(1.0))))
}

/// Smooth Blob Brush pressure over the same document-space distance as its Fidelity setting.
/// Do it before the tip's coordinate transform so changing tip roundness does not change
/// how much pen jitter the tool removes.
pub(super) fn smooth_blob_pressure(samples: &[Sample], mapped: &[Sample], fidelity: f64) -> Option<PressureProfile> {
    let length: f64 = samples.windows(2).map(|pair| pair[0].pt.distance(pair[1].pt)).sum();
    if length <= 1e-9 {
        return None;
    }
    let profile = stroke_pressure(samples)?;
    let smooth = profile.smoothed(fidelity / length);
    let positions = along(samples);
    let mapped_positions = along(mapped);
    let mut knots: Vec<f64> = smooth.points.iter().map(|&(t, _)| t).chain(positions.iter().copied()).collect();
    knots.sort_by(f64::total_cmp);
    knots.dedup();
    PressureProfile::from_samples(knots.into_iter().map(|t| {
        let i = positions.partition_point(|at| *at <= t);
        let at = if i == 0 {
            0.0
        } else if i == positions.len() {
            1.0
        } else {
            let fraction = (t - positions[i - 1]) / (positions[i] - positions[i - 1]);
            mapped_positions[i - 1] + fraction * (mapped_positions[i] - mapped_positions[i - 1])
        };
        (at, smooth.at(t))
    }))
}

/// Where an airbrush pen's finger wheel was set along a freehand stroke, when any of its samples
/// has it; samples without it count as the middle of its travel, which draws a brush's own value.
fn stroke_wheel(samples: &[Sample]) -> Option<PressureProfile> {
    if samples.iter().all(|s| s.wheel.is_none()) {
        return None;
    }
    PressureProfile::from_samples(along(samples).into_iter().zip(samples).map(|(t, s)| (t, s.wheel.unwrap_or(PressureProfile::MID))))
}

/// How far the pen leaned from upright (0 upright to 1 flat), which way (degrees
/// counter-clockwise on the page from the x axis) and how far its barrel turned (degrees
/// counter-clockwise) along a freehand stroke, each when any sample has it. A sample without the
/// tilt or the rotation that others have counts as half way over (45°) or unturned, which draws a
/// brush's own value. The bearing of a pen within 1° of upright is the bearing before it (the
/// first one the stroke has, at its start; 0° when it never leaned).
fn stroke_pose(samples: &[Sample]) -> (Option<PressureProfile>, Option<AngleProfile>, Option<AngleProfile>) {
    let at = along(samples);
    let tilt = samples.iter().any(|s| s.tilt.is_some()).then(|| {
        let tilts = at.iter().zip(samples).map(|(t, s)| (*t, s.tilt.map_or(PressureProfile::MID, |q| tilt_from_upright(q) / 90.0)));
        PressureProfile::from_samples(tilts)
    });
    let bearing = samples.iter().any(|s| s.tilt.is_some()).then(|| {
        let leans: Vec<Option<f64>> = samples.iter().map(|s| s.tilt.and_then(tilt_bearing)).collect();
        let mut last = leans.iter().flatten().next().copied().unwrap_or(0.0);
        AngleProfile::from_samples(at.iter().zip(leans).map(|(t, b)| {
            last = b.unwrap_or(last);
            (*t, last)
        }))
    });
    let rotation = samples
        .iter()
        .any(|s| s.rotation.is_some())
        .then(|| AngleProfile::from_samples(at.iter().zip(samples).map(|(t, s)| (*t, -s.rotation.unwrap_or(0.0)))));
    (tilt.flatten(), bearing.flatten(), rotation.flatten())
}

/// What a pen recorded along a stroke ([`StrokeLayer`]'s `pressure`, `tilt`, `bearing`,
/// `rotation` and `wheel`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PenRecord {
    pub(super) pressure: Option<PressureProfile>,
    tilt: Option<PressureProfile>,
    bearing: Option<AngleProfile>,
    pub(super) rotation: Option<AngleProfile>,
    wheel: Option<PressureProfile>,
}

impl PenRecord {
    /// The samples kept of what a value on `mode` follows, in order: (position 0..1 along the
    /// stroke, reading). None for Fixed and Random, or when the pen did not give it.
    pub(super) fn samples_of(&self, mode: Variation) -> &[(f64, f64)] {
        let points = match mode {
            Variation::Fixed | Variation::Random => None,
            Variation::Pressure => self.pressure.as_ref().map(|p| &p.points),
            Variation::Tilt => self.tilt.as_ref().map(|p| &p.points),
            Variation::Bearing => self.bearing.as_ref().map(|p| &p.points),
            Variation::Rotation => self.rotation.as_ref().map(|p| &p.points),
            Variation::StylusWheel => self.wheel.as_ref().map(|p| &p.points),
        };
        points.map_or(&[], Vec::as_slice)
    }
    /// The reading [`Self::samples_of`] gives at `t` (0..1), linear between samples; without any, the
    /// reading that leaves a value as it is.
    pub(super) fn reading_at(&self, mode: Variation, t: f64) -> f64 {
        let scalar = |p: &Option<PressureProfile>| p.as_ref().map_or(PressureProfile::MID, |p| p.at(t));
        let angle = |p: &Option<AngleProfile>| p.as_ref().map_or(0.0, |p| p.unwrapped_at(t));
        match mode {
            Variation::Fixed | Variation::Random => PressureProfile::MID,
            Variation::Pressure => scalar(&self.pressure),
            Variation::Tilt => scalar(&self.tilt),
            Variation::Bearing => angle(&self.bearing),
            Variation::Rotation => angle(&self.rotation),
            Variation::StylusWheel => scalar(&self.wheel),
        }
    }
    /// The 0..1 that `reading` gives a value on `mode`, as a Calligraphic brush reads it: 0 gives the
    /// value less its variation and 1 the value plus it. A tilt reads 1 upright (0) and 0 flat (1);
    /// a bearing and a rotation read ½ plus the angle over 360°.
    pub(super) fn control(mode: Variation, reading: f64) -> f64 {
        let c = match mode {
            Variation::Fixed | Variation::Random => PressureProfile::MID,
            Variation::Pressure | Variation::StylusWheel => reading,
            Variation::Tilt => 1.0 - reading,
            Variation::Bearing | Variation::Rotation => 0.5 + craft_geom::normalize_deg(reading) / 360.0,
        };
        if c.is_finite() { c.clamp(0.0, 1.0) } else { PressureProfile::MID }
    }
    /// How much of [`Self::control`]'s range the pen passed through going from reading `a` to `b`: more
    /// than 1 for an angle that made more than a whole turn.
    pub(super) fn control_span(mode: Variation, a: f64, b: f64) -> f64 {
        let span = match mode {
            Variation::Fixed | Variation::Random => 0.0,
            Variation::Pressure | Variation::Tilt | Variation::StylusWheel => (b - a).abs(),
            Variation::Bearing | Variation::Rotation => (b - a).abs() / 360.0,
        };
        if span.is_finite() { span } else { 0.0 }
    }
    /// What a freehand stroke's samples recorded.
    pub(super) fn of_samples(samples: &[Sample]) -> Self {
        let (tilt, bearing, rotation) = stroke_pose(samples);
        Self { pressure: stroke_pressure(samples), tilt, bearing, rotation, wheel: stroke_wheel(samples) }
    }
    pub(super) fn of(st: &StrokeLayer) -> Self {
        Self {
            pressure: st.pressure.clone(),
            tilt: st.tilt.clone(),
            bearing: st.bearing.clone(),
            rotation: st.rotation.clone(),
            wheel: st.wheel.clone(),
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    /// The record of a path `old_len` long (this one) continued at its end by a stroke
    /// `added_len` long (`added`).
    pub(super) fn extended(&self, old_len: f64, added: &Self, added_len: f64) -> Self {
        Self {
            pressure: PressureProfile::extended(self.pressure.as_ref(), old_len, added.pressure.as_ref(), added_len),
            tilt: PressureProfile::extended(self.tilt.as_ref(), old_len, added.tilt.as_ref(), added_len),
            bearing: AngleProfile::extended(self.bearing.as_ref(), old_len, added.bearing.as_ref(), added_len),
            rotation: AngleProfile::extended(self.rotation.as_ref(), old_len, added.rotation.as_ref(), added_len),
            wheel: PressureProfile::extended(self.wheel.as_ref(), old_len, added.wheel.as_ref(), added_len),
        }
    }
    /// The record along the path reversed.
    pub(super) fn reversed(&self) -> Self {
        Self {
            pressure: self.pressure.as_ref().map(PressureProfile::reversed),
            tilt: self.tilt.as_ref().map(PressureProfile::reversed),
            bearing: self.bearing.as_ref().map(AngleProfile::reversed),
            rotation: self.rotation.as_ref().map(AngleProfile::reversed),
            wheel: self.wheel.as_ref().map(PressureProfile::reversed),
        }
    }
    /// Keep the record on stroke `st`.
    pub(super) fn write(self, st: &mut StrokeLayer) {
        st.pressure = self.pressure;
        st.tilt = self.tilt;
        st.bearing = self.bearing;
        st.rotation = self.rotation;
        st.wheel = self.wheel;
    }
}

/// A tip's size on Pressure or Stylus Wheel with a variation in points: the stroke's pen pressure or
/// airbrush finger wheel along it (0..1, the size less the variation at 0 and plus it at 1) and the
/// variation. `None` for another mode, no variation or a stroke without that reading (a mouse, a
/// pen without a wheel), which keeps the size.
pub(super) fn size_profile((mode, variation): (Variation, f64), samples: &[Sample]) -> Option<(PressureProfile, f64)> {
    let read = match mode {
        Variation::Pressure => stroke_pressure(samples),
        Variation::StylusWheel => stroke_wheel(samples),
        _ => None,
    };
    read.filter(|_| variation > 0.0).map(|prof| (prof, variation))
}

/// Tolerance, in points, used when flattening the spine of a stroke whose tip varies and
/// simplifying the tips along it.
pub(super) const SWEEP_TOL: f64 = 0.05;

/// Flatten the first subpath of `spine` into `(arc_length, point)` pairs.
pub(super) fn flatten_spine(spine: &PathData, tol: f64) -> Vec<(f64, Point)> {
    let mut out: Vec<(f64, Point)> = Vec::new();
    let mut at = 0.0;
    let mut started = false;
    craft_geom::flatten(spine.to_bezpath(), tol, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if started {
                return;
            }
            started = true;
            out.push((0.0, p));
        }
        kurbo::PathEl::LineTo(p) => {
            if let Some(&(_, prev)) = out.last() {
                let d = prev.distance(p);
                if d > 1e-9 {
                    at += d;
                    out.push((at, p));
                }
            } else {
                started = true;
                out.push((0.0, p));
            }
        }
        kurbo::PathEl::ClosePath => {
            if let (Some(&(_, first)), Some(&(_, prev))) = (out.first(), out.last()) {
                let d = prev.distance(first);
                if d > 1e-9 {
                    at += d;
                    out.push((at, first));
                }
            }
        }
        _ => {}
    });
    out
}

/// Linearly interpolate a point on flattened spine `poly` at arc length `s`.
pub(super) fn spine_point_at(poly: &[(f64, Point)], s: f64) -> Point {
    let Some(&(s0, p0)) = poly.first() else { return Point::ORIGIN };
    if s <= s0 {
        return p0;
    }
    let idx = poly.partition_point(|&(d, _)| d < s);
    let (Some(&(a, pa)), Some(&(b, pb))) = (idx.checked_sub(1).and_then(|i| poly.get(i)), poly.get(idx)) else {
        return poly.last().map_or(p0, |&(_, p)| p);
    };
    let span = b - a;
    if span <= 1e-12 {
        return pb;
    }
    pa.lerp(pb, ((s - a) / span).clamp(0.0, 1.0))
}

/// A sampled station along a pressure-sized stroke's spine, retaining separate incoming and
/// outgoing radii when multiple profile knots coincide at the same arc length (a step).
#[derive(Clone, Copy, Debug)]
struct DiskStep {
    pt: Point,
    r_in: f64,
    r_out: f64,
    r_max: f64,
}

impl DiskStep {
    fn is_step(self) -> bool {
        (self.r_in - self.r_out).abs() > 1e-6 || self.r_max > self.r_in.max(self.r_out) + 1e-6
    }
}

/// Sample [`DiskStep`] stations along flattened spine `poly` at every spine vertex and every knot
/// of `prof`, preserving both sides of any pressure step at the same arc length.
fn sample_disks(poly: &[(f64, Point)], size: f64, variation: f64, prof: &PressureProfile) -> Vec<DiskStep> {
    let Some(&(total, _)) = poly.last() else { return Vec::new() };
    if total <= 1e-9 {
        return Vec::new();
    }
    let mut knots: Vec<(f64, Option<f64>)> = Vec::with_capacity(poly.len() + prof.points.len());
    knots.extend(poly.iter().map(|&(s, _)| (s, None)));
    knots.extend(prof.points.iter().map(|&(t, p)| (t.clamp(0.0, 1.0) * total, Some(p))));
    // Insert exact breakpoints where pressure_size crosses MIN_BRUSH_SIZE between profile knots.
    if variation > 0.0 {
        let p_floor = ((vectorcraft_tools::draw2::MIN_BRUSH_SIZE - size) / variation + 1.0) * 0.5;
        if (0.0..1.0).contains(&p_floor) && p_floor > 0.0 {
            for w in prof.points.windows(2) {
                let (t0, p0) = (w[0].0.clamp(0.0, 1.0), w[0].1.clamp(0.0, 1.0));
                let (t1, p1) = (w[1].0.clamp(0.0, 1.0), w[1].1.clamp(0.0, 1.0));
                if t1 > t0 + 1e-9 && (p0 - p_floor) * (p1 - p_floor) < 0.0 {
                    let u = (p_floor - p0) / (p1 - p0);
                    knots.push(((t0 + (t1 - t0) * u) * total, Some(p_floor)));
                }
            }
        }
    }
    knots.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut out: Vec<(f64, DiskStep, bool)> = Vec::with_capacity(knots.len());
    for (s, pressure_opt) in knots {
        let reading = pressure_opt.unwrap_or_else(|| prof.at(s / total));
        let r = (vectorcraft_tools::draw2::pressure_size(size, variation, reading) * 0.5).max(0.0);
        if let Some((prev_s, step, has_explicit)) = out.last_mut()
            && (s - *prev_s) <= 1e-6
        {
            if pressure_opt.is_some() {
                if !*has_explicit {
                    step.r_in = r;
                    *has_explicit = true;
                }
                step.r_out = r;
                step.r_max = step.r_max.max(r);
            } else if !*has_explicit {
                step.r_max = step.r_max.max(r);
            }
            continue;
        }
        let step = DiskStep { pt: spine_point_at(poly, s), r_in: r, r_out: r, r_max: r };
        out.push((s, step, pressure_opt.is_some()));
    }
    out.into_iter().map(|(_, step, _)| step).collect()
}

/// Simplify [`DiskStep`] stations with 3D Douglas–Peucker so intermediate disks stay within `tol`
/// of the tapered capsules connecting consecutive kept stations, without simplifying across a step.
fn simplify_disks(disks: &[DiskStep], tol: f64) -> Vec<DiskStep> {
    let n = disks.len();
    if n <= 2 {
        return disks.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut anchors = vec![0usize];
    for (i, d) in disks.iter().enumerate().take(n - 1).skip(1) {
        if d.is_step() {
            keep[i] = true;
            anchors.push(i);
        }
    }
    anchors.push(n - 1);
    let mut stack: Vec<(usize, usize)> = anchors.windows(2).map(|w| (w[0], w[1])).collect();
    while let Some((lo, hi)) = stack.pop() {
        if hi <= lo + 1 {
            continue;
        }
        let (p0, r0) = (disks[lo].pt, disks[lo].r_out);
        let (p1, r1) = (disks[hi].pt, disks[hi].r_in);
        let v = p1 - p0;
        let d2 = v.hypot2();
        let mut best_i = lo;
        let mut best_err = tol;
        for (i, d) in disks.iter().enumerate().take(hi).skip(lo + 1) {
            let u = if d2 > 1e-12 { ((d.pt - p0).dot(v) / d2).clamp(0.0, 1.0) } else { 0.0 };
            let center_err = d.pt.distance(p0.lerp(p1, u));
            let radius_err = (d.r_max - (r0 + (r1 - r0) * u)).abs();
            let err = center_err + radius_err;
            if err > best_err {
                best_err = err;
                best_i = i;
            }
        }
        if best_i != lo {
            keep[best_i] = true;
            stack.push((lo, best_i));
            stack.push((best_i, hi));
        }
    }
    disks.iter().zip(keep).filter(|&(_, k)| k).map(|(&d, _)| d).collect()
}

/// Append a clockwise circular disk centered at `c` with radius `r` to `bp` within [`SWEEP_TOL`].
fn push_disk(bp: &mut kurbo::BezPath, c: Point, r: f64) {
    if r <= 1e-6 || !c.x.is_finite() || !c.y.is_finite() || !r.is_finite() {
        return;
    }
    bp.move_to(Point::new(c.x + r, c.y));
    kurbo::Arc::new(c, Vec2::new(r, r), 0.0, -std::f64::consts::TAU, 0.0).to_cubic_beziers(SWEEP_TOL, |c1, c2, p| bp.curve_to(c1, c2, p));
    bp.close_path();
}

/// Append the exact convex hull (tapered capsule) of disks `(p0, r0)` and `(p1, r1)` to `bp`,
/// oriented clockwise so overlapping capsules unite cleanly under [`FillRule::NonZero`].
fn push_capsule(bp: &mut kurbo::BezPath, p0: Point, r0: f64, p1: Point, r1: f64) {
    let v = p1 - p0;
    let d = v.hypot();
    if d + r0.min(r1) <= r0.max(r1) + 1e-6 {
        let (c, r) = if r0 >= r1 { (p0, r0) } else { (p1, r1) };
        push_disk(bp, c, r);
        return;
    }
    let u = v / d;
    let n = Vec2::new(-u.y, u.x);
    let sin_a = ((r0 - r1) / d).clamp(-1.0, 1.0);
    let cos_a = (1.0 - sin_a * sin_a).max(0.0).sqrt();
    let nl = u * sin_a + n * cos_a;
    let nr = u * sin_a - n * cos_a;
    let a0 = p0 + nl * r0;
    let a1 = p1 + nl * r1;
    let b0 = p0 + nr * r0;
    let sweep1 = -2.0 * cos_a.atan2(sin_a);
    let sweep0 = -2.0 * cos_a.atan2(-sin_a);

    bp.move_to(a0);
    bp.line_to(a1);
    if r1 > 1e-6 {
        kurbo::Arc::new(p1, Vec2::new(r1, r1), nl.atan2(), sweep1, 0.0).to_cubic_beziers(SWEEP_TOL, |c1, c2, p| bp.curve_to(c1, c2, p));
    }
    bp.line_to(b0);
    if r0 > 1e-6 {
        kurbo::Arc::new(p0, Vec2::new(r0, r0), nr.atan2(), sweep0, 0.0).to_cubic_beziers(SWEEP_TOL, |c1, c2, p| bp.curve_to(c1, c2, p));
    }
    bp.close_path();
}

/// A single clockwise circular disk centered at `center` with diameter `size`, built within
/// [`SWEEP_TOL`].
pub(super) fn pressure_disk(center: Point, size: f64) -> PathData {
    let mut bp = kurbo::BezPath::new();
    push_disk(&mut bp, center, (size * 0.5).max(0.0));
    PathData::from_bezpath(&bp)
}

/// The area a stroke along `spine` covers with Size set to Pressure or Stylus Wheel: the swept-disk
/// envelope where the disk at each point is as wide as [`vectorcraft_tools::draw2::pressure_size`]
/// gives for the reading `prof` records there, united into one smooth outline.
pub(super) fn pressure_region(spine: &PathData, size: f64, variation: f64, prof: &PressureProfile) -> Result<PathData> {
    let poly = flatten_spine(spine, SWEEP_TOL);
    if poly.len() < 2 {
        return Ok(PathData::new(Vec::new()));
    }
    let disks = simplify_disks(&sample_disks(&poly, size, variation, prof), SWEEP_TOL);
    let mut bp = kurbo::BezPath::new();
    if let &[only] = disks.as_slice() {
        push_disk(&mut bp, only.pt, only.r_max);
    } else {
        for w in disks.windows(2) {
            push_capsule(&mut bp, w[0].pt, w[0].r_out, w[1].pt, w[1].r_in);
        }
        let last_idx = disks.len().saturating_sub(1);
        for (i, d) in disks.iter().enumerate() {
            let edge_r = if i == 0 {
                d.r_out
            } else if i == last_idx {
                d.r_in
            } else {
                d.r_in.max(d.r_out)
            };
            if d.r_max > edge_r + 1e-6 {
                push_disk(&mut bp, d.pt, d.r_max);
            }
        }
    }
    if bp.elements().is_empty() {
        return Ok(PathData::new(Vec::new()));
    }
    let outline = PathData::from_bezpath(&bp);
    po::try_unite_all(&[(&outline, FillRule::NonZero)]).map_err(|e| EngineError::Other(e.to_string()))
}

/// The length of a subpath.
pub(super) fn subpath_len(sp: &SubPath) -> f64 {
    use kurbo::ParamCurveArclen;
    PathData::single(sp.clone()).to_bezpath().segments().map(|s| s.arclen(0.01)).sum()
}

/// The bound, in points, on the length of a `path.reshapeSegment` delta and on the x and y of a
/// point given to `path.convertAnchor` or `path.freehand`. The blend spine commands set the same
/// bound (`object.blend.spine.reshapeSegment`, `object.blend.spine.moveAnchor`).
pub(super) const MAX_INPUT: f64 = 1e9;

/// Whether `q` is finite and its x and y are each smaller than [`MAX_INPUT`] in size.
pub(super) fn within_input_bound(q: Point) -> bool {
    q.x.is_finite() && q.y.is_finite() && q.x.abs() < MAX_INPUT && q.y.abs() < MAX_INPUT
}

/// The whole number of 0 or more that `key` holds, read with [`u64_req`](crate::cmd::u64_req) and [`index`].
pub(super) fn usize_req(p: &Value, key: &str, cmd: &str) -> Result<usize> {
    crate::cmd::u64_req(p, key, cmd).map(index)
}

/// The whole number of 0 or more that `key` holds, or `None` when `key` is absent, as
/// [`index_opt`](crate::cmd::index_opt) reads it. Any other value, null included, is an error:
/// "`{key}` must be a whole number".
pub(in super::super) fn usize_opt(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    crate::cmd::index_opt(p, key, cmd)
}

pub(super) fn path_mut(d: &mut Document, id: NodeId) -> Result<&mut PathData> {
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    CustomShape::anchors_edited(n);
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            Ok(path)
        }
        _ => Err(EngineError::Other(format!("object {id} is not a path"))),
    }
}

/// Run `f` on the anchors the anchor tools edit on `id` ([`Node::anchor_path`]): a path's, as
/// [`path_mut`] gives them, or type on a path's path in document space. The type keeps the edited
/// path and lays out again; an edit that leaves a subpath with fewer than two anchors, or a path
/// that is not finite or reaches past the canvas, is an error and changes nothing.
pub(in super::super) fn with_anchor_path<R>(d: &mut Document, id: NodeId, f: impl FnOnce(&mut PathData) -> Result<R>) -> Result<R> {
    if !matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        return f(path_mut(d, id)?);
    }
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    let mut path = n.anchor_path().map(std::borrow::Cow::into_owned).ok_or_else(|| EngineError::Other(format!("object {id} is not a path")))?;
    let r = f(&mut path)?;
    let within = path.bounds().is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= crate::coord_limit()));
    if path.subpaths.is_empty() || path.subpaths.iter().any(|sp| sp.anchors.len() < 2) || !within {
        return Err(EngineError::Other(format!("type on a path keeps at least two anchors on its path, within the canvas (object {id})")));
    }
    let NodeKind::Text(t) = &mut n.kind else { return Err(EngineError::NoNode(id)) };
    if !t.set_type_path(&path) {
        return Err(EngineError::Other(format!("the path of object {id} would not be finite")));
    }
    crate::cmd::typecmd::refresh_bounds(t);
    Ok(r)
}

pub(super) fn path_of(d: &Document, id: NodeId) -> Result<(PathData, FillRule)> {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, rule, .. }) => Ok((path.clone(), *rule)),
        Some(_) => Err(EngineError::Other(format!("object {id} is not a path"))),
        None => Err(EngineError::NoNode(id)),
    }
}

pub(super) fn dist_to_polyline(pts: &[Point], q: Point) -> f64 {
    if pts.len() == 1 {
        return pts[0].distance(q);
    }
    pts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let l2 = ab.hypot2();
            let t = if l2 < 1e-18 { 0.0 } else { ((q - a).dot(ab) / l2).clamp(0.0, 1.0) };
            (a + ab * t).distance(q)
        })
        .fold(f64::INFINITY, f64::min)
}

pub(super) fn poly_bounds(pts: &[Point], pad: f64) -> Rect {
    let r = pts.iter().fold(Rect::from_points(pts[0], pts[0]), |r, p| r.union_pt(*p));
    r.inflate(pad, pad)
}

/// The filled area painted by a round brush of diameter `size` along `pts`.
pub(super) fn brush_region(pts: &[Point], size: f64) -> PathData {
    let mut pts = pts.to_vec();
    if pts.len() == 1 {
        pts.push(pts[0] + Vec2::new(0.01, 0.0));
    }
    po::outline_stroke(&PathData::single(SubPath::polyline(&pts, false)), size, Cap::Round, Join::Round, 4.0)
}

/// Path leaves the area tools act on: under the selected objects, or every path when nothing is
/// selected. Only editable, non-guide paths whose bounds meet `area`, and in isolation mode only
/// those in the isolated object.
pub(super) fn target_paths(st: &DocState, sel: &Selection, area: Rect) -> Vec<NodeId> {
    let doc = &st.doc;
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut push = |n: &Node| {
        if let NodeKind::Path { guide: false, path, .. } = &n.kind
            && path.control_bounds().is_some_and(|b| b.inflate(0.5, 0.5).intersect(area).area() > 0.0 || b.width() == 0.0 || b.height() == 0.0)
            && seen.insert(n.id)
        {
            out.push(n.id);
        }
    };
    if sel.is_empty() {
        doc.walk(&mut push);
    } else {
        for id in &sel.objects {
            if let Some(n) = doc.node(*id) {
                n.walk(&mut |c: &Node| push(c));
            }
        }
    }
    let editable = st.editable_in_isolation();
    out.retain(|id| editable(*id));
    out
}

/// Any visible non-None fill, including one below a topmost None.
pub(super) fn has_fill(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| item.is_fill() && item.visible() && !item.paint().is_none())
}

/// Whether a node has a visible painted stroke with positive width.
pub(super) fn has_painted_stroke(n: &Node) -> bool {
    n.appearance.items.iter().any(
        |item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(stroke) if stroke.visible && !stroke.paint.is_none() && stroke.width > 0.0),
    )
}

/// A container stroke that paints this target's open geometry. A clipping container's own
/// paint follows its clipping outline, and a compound shape paints its combined area instead.
/// Neither makes its descendants' implicit fill-closing edges into new stroked edges.
pub(super) fn has_painted_ancestor_stroke(doc: &Document, id: NodeId) -> bool {
    doc.ancestry(id)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .skip(1)
        .filter_map(|id| doc.node(id))
        .take_while(|node| !node.clips() && !node.is_compound_shape())
        .any(|node| matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && has_painted_stroke(node))
}

/// Keep the contours of `pd` whose bounds meet those of `region`. Contours outside those bounds
/// cannot affect the fill inside them. Return `None` when all contours meet the region.
pub(super) fn contours_near(pd: &PathData, region: &PathData) -> Option<PathData> {
    let within = region.bounds();
    let meets = |sp: &&SubPath| PathData::single((*sp).clone()).bounds().zip(within).is_some_and(|(b, within)| b.overlaps(within));
    let near: Vec<SubPath> = pd.subpaths.iter().filter(meets).cloned().collect();
    (near.len() < pd.subpaths.len()).then(|| PathData::new(near))
}

/// Keep the cleanup tolerance below a narrow band's mean width, including the round ends of a dab.
pub(super) fn tip_precision(short_axis: f64) -> f64 {
    po::DEFAULT_PRECISION.min(short_axis / 2.0)
}

/// Tests whether the fill of `pd` overlaps the nonzero `region` and retries with nearby contours if needed.
/// After a final refusal, pads the tried contours' bounds to account for thin overlaps and returns false only if the
/// intersection with the padded bounds succeeds and is below the same area tolerance.
pub(super) fn fills_part_of(pd: &PathData, rule: FillRule, region: &PathData, precision: f64) -> Result<bool> {
    let min_area = (precision / 10.0).powi(2);
    let covered = |pd: &PathData, rule| {
        let hit = po::try_boolean(pd, rule, region, FillRule::NonZero, po::BoolOp::Intersect, precision)?;
        po::try_area(&hit, FillRule::NonZero)
    };
    let e = match covered(pd, rule) {
        Ok(area) => return Ok(area > min_area),
        Err(e) => e,
    };
    let near = contours_near(pd, region);
    let e = match near.as_ref().map_or(Err(e), |near| covered(near, rule)) {
        Ok(area) => return Ok(area > min_area),
        Err(e) => e,
    };
    let pad = 10.0 * po::DEFAULT_PRECISION;
    let bounds = near.as_ref().unwrap_or(pd).bounds().map(|bounds| craft_geom::shapes::rectangle(bounds.inflate(pad, pad)));
    if bounds.is_some_and(|bounds| covered(&bounds, FillRule::NonZero).is_ok_and(|area| area <= min_area)) {
        return Ok(false);
    }
    Err(refused(e))
}

/// The error for shapes that a boolean operation refuses.
pub(super) fn refused(e: po::PathOpsError) -> EngineError {
    EngineError::Other(e.to_string())
}

/// [`target_paths`] of the selection for the tools that cut fills, with each target's geometry and
/// fill rule: the members of a compound path whose members are all closed paths give the compound
/// path itself, once, so its fill (holes included) is cut as one shape under its own fill rule.
/// With `open_fills`, an open compound with a visible fill and no painted visible stroke does too.
/// An isolated member stays a separate target with its compound’s fill rule.
pub(super) fn fill_targets(st: &DocState, area: Rect, open_fills: bool) -> Result<Vec<(NodeId, PathData, FillRule)>> {
    let doc = &st.doc;
    let area_compound = |n: &Node| {
        let filled = open_fills && has_fill(n) && !has_painted_stroke(n) && !has_painted_ancestor_stroke(doc, n.id);
        matches!(&n.kind, NodeKind::Compound { children, .. }
            if children.iter().all(|c| matches!(&c.kind, NodeKind::Path { path, .. } if path.is_closed() || filled)))
    };
    let editable = st.editable_in_isolation();
    let mut out: Vec<(NodeId, PathData, FillRule)> = vec![];
    let mut seen = std::collections::HashSet::new();
    for id in target_paths(st, &st.selection, area) {
        let compound = doc.parent_of(id).and_then(|p| doc.node(p)).filter(|p| area_compound(p) && editable(p.id));
        let target = compound.map_or(id, |c| c.id);
        if !seen.insert(target) {
            continue;
        }
        let (pd, rule) = match compound.map(|c| &c.kind) {
            Some(NodeKind::Compound { children, rule }) => {
                (PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.clone()).collect()), *rule)
            }
            _ => {
                let (pd, rule) = path_of(doc, id)?;
                let rule = match doc.parent_of(id).and_then(|p| doc.node(p)).map(|p| &p.kind) {
                    Some(NodeKind::Compound { rule, .. }) => *rule,
                    _ => rule,
                };
                (pd, rule)
            }
        };
        out.push((target, pd, rule));
    }
    Ok(out)
}

/// The members of a compound path with geometry `pd`: one path per subpath, with fresh ids.
fn compound_members(d: &mut Document, pd: PathData) -> Vec<Arc<Node>> {
    pd.subpaths.into_iter().map(|sp| Arc::new(Node::path(d.alloc_id(), PathData::single(sp), Appearance::default()))).collect()
}

/// Give path or compound path `id` the geometry `pd` (dropping a live shape; a compound's members
/// are rebuilt, one per subpath).
pub(in super::super) fn set_geometry(d: &mut Document, id: NodeId, pd: PathData) -> Result<()> {
    if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Compound { .. })) {
        let members = compound_members(d, pd);
        if let Some(NodeKind::Compound { children, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            *children = members;
        }
        return Ok(());
    }
    *path_mut(d, id)? = pd;
    Ok(())
}

/// A copy of path or compound path node `id` (fresh ids, no live shape) with geometry `pd`.
pub(super) fn sibling_with(d: &mut Document, id: NodeId, pd: PathData) -> Result<Node> {
    let mut n = d.node(id).ok_or(EngineError::NoNode(id))?.clone();
    n.id = d.alloc_id();
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *path = pd;
            *live = None;
        }
        NodeKind::Compound { children, .. } => *children = compound_members(d, pd),
        _ => {}
    }
    Ok(n)
}

/// Set every stroke of node `id`, and every stroke of the compound path it is a member of (whose
/// strokes its members show), to Center alignment. Every other stroke and fill setting stays as it
/// is, and an appearance whose strokes are all centered stays shared with its other copies.
pub(in super::super) fn center_strokes(d: &mut Document, id: NodeId) {
    use vectorcraft_doc::{AppearanceItem, StrokeAlign};
    let parent = d.parent_of(id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    for n in [Some(id), parent].into_iter().flatten() {
        let Some(n) = d.node_mut(n) else { continue };
        let off = |it: &AppearanceItem| matches!(it, AppearanceItem::Stroke(st) if st.align != StrokeAlign::Center);
        if !n.appearance.items.iter().any(off) {
            continue;
        }
        for it in &mut n.appearance.items {
            if let AppearanceItem::Stroke(st) = it {
                st.align = StrokeAlign::Center;
            }
        }
    }
}

/// The geometry of the objects that take the place of path or compound path `id` when it is cut
/// into `pieces`: one for each piece, or a single one with every contour when `id` is a clipping path
/// or a key of a blend ([`keeps_pieces_in_one_path`]). The contours keep their order.
pub(in super::super) fn pieces_in_place(d: &Document, id: NodeId, pieces: Vec<PathData>) -> Vec<PathData> {
    if pieces.len() < 2 || !keeps_pieces_in_one_path(d, id) {
        return pieces;
    }
    vec![PathData::new(pieces.into_iter().flat_map(|p| p.subpaths).collect())]
}

/// Replace path or compound path `id` with `pieces` (first keeps the id, the rest go right above
/// it; none removes it). A clipping path or a key of a blend keeps them all ([`pieces_in_place`]). `cut` removes the
/// path or puts the other pieces above it. Returns ids.
pub(in super::super) fn replace_with_pieces(d: &mut Document, cut: &mut Beside, id: NodeId, pieces: Vec<PathData>) -> Result<Vec<NodeId>> {
    let mut it = pieces_in_place(d, id, pieces).into_iter();
    let Some(first) = it.next() else {
        cut.put(d, id, vec![])?;
        return Ok(vec![]);
    };
    let mut ids = vec![id];
    let mut above = vec![];
    for pd in it {
        let n = sibling_with(d, id, pd)?;
        ids.push(n.id);
        above.push(n);
    }
    set_geometry(d, id, first)?;
    if !above.is_empty() {
        let n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
        cut.put(d, id, [n].into_iter().chain(above).collect())?;
    }
    Ok(ids)
}

/// Whether [`replace_cut_pieces`] keeps the pieces of object `id` in one path: it is the clipping path
/// of its group or layer, or a blend's key object.
pub(in super::super) fn keeps_pieces_in_one_path(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|parent| d.node(parent)).and_then(Node::clipping_path).is_some_and(|clip| clip.id == id) || is_blend_key(d, id)
}

/// The masks among `ids`, resolved once per parent before any replacements change the tree.
pub(in super::super) fn clipping_targets(d: &Document, ids: impl IntoIterator<Item = NodeId>) -> std::collections::HashSet<NodeId> {
    let mut masks = vectorcraft_doc::ClippingPathCache::default();
    ids.into_iter().filter(|id| d.parent_of(*id).and_then(|parent| masks.get(d, parent)) == Some(*id)).collect()
}

/// [`replace_with_pieces`] with the mask role resolved before the edit: a clipping path keeps
/// every contour in its own slot, including an empty mask, so clipped art never becomes the mask.
/// Other targets become the pieces.
pub(in super::super) fn replace_cut_pieces(
    d: &mut Document,
    cut: &mut Beside,
    id: NodeId,
    pieces: Vec<PathData>,
    clipping: bool,
) -> Result<Vec<NodeId>> {
    if !clipping {
        return replace_with_pieces(d, cut, id, pieces);
    }
    set_geometry(d, id, PathData::new(pieces.into_iter().flat_map(|p| p.subpaths).collect()))?;
    Ok(vec![id])
}

pub(in super::super) fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

pub(super) fn stroke_paint(s: &Session) -> Paint {
    if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() }
}

pub(super) fn path_kind(path: PathData) -> NodeKind {
    NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false }
}
