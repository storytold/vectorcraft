//! The Blob Brush's and the Eraser's Angle, Roundness and Size variations, and the area a tip
//! covers while its angle, roundness and size follow the pen.
//!
//! The tip at each point of a stroke is an ellipse. The area between two of them is their convex
//! hull, which is the union of every ellipse blended between the two. The stroke is cut finely
//! enough that the blended ellipses stay within [`SWEEP_TOL`] of the tip the pen gives, and the
//! hulls are united into one outline.

use std::f64::consts::{PI, TAU};

use vectorcraft_brush::track::{Rng, seed_of};
use vectorcraft_brush::{Calligraphic, Variation};
use vectorcraft_tools::draw2::{MIN_HALF_AXIS, pressure_size};

use super::common::{PenRecord, SIZE_VARIATIONS, SWEEP_TOL, flatten_spine, ranged, spine_point_at};
use super::{EngineError, FillRule, PathData, Point, Result, SubPath, Value, Vec2, bad, number_or, po};

/// How a tip's angle (°), roundness (%) and size (pt) vary, each as its mode and how far it goes
/// either way.
pub(super) type Variations = [(Variation, f64); 3];

/// The variation modes each of `angleMode`, `roundnessMode` and `sizeMode` takes.
const TIP_MODES: &str = "\"fixed\", \"random\", \"pressure\", \"tilt\", \"bearing\", \"rotation\" or \"stylusWheel\"";

/// Blob Brush and Eraser Tool Options' Angle, Roundness and Size variations: for each of angle
/// (`angleMode` with `angleVariation` in degrees, at most 180), roundness (`roundnessMode` with
/// `roundnessVariation` in percent, at most 100) and size (`sizeMode` with `sizeVariation` in points,
/// at most 1000), its mode and how far it varies either way. A mode left out is Fixed, and a
/// variation left out is 0. Any other mode, or a variation outside its range, is refused, in every
/// mode. A mode whose variation is 0 is given back as Fixed.
pub(super) fn tip_variations(p: &Value, cmd: &str) -> Result<Variations> {
    const KEYS: [(&str, &str, f64); 3] =
        [("angleMode", "angleVariation", 180.0), ("roundnessMode", "roundnessVariation", 100.0), ("sizeMode", "sizeVariation", SIZE_VARIATIONS.1)];
    let mut out = [(Variation::Fixed, 0.0); 3];
    for (slot, (mode_key, var_key, most)) in out.iter_mut().zip(KEYS) {
        let mode = match crate::cmd::given(p, mode_key) {
            None => Variation::Fixed,
            Some(Value::String(id)) => Variation::parse(id).ok_or_else(|| bad(cmd, format!("{mode_key} is one of {TIP_MODES}, not `{id}`")))?,
            Some(other) => return Err(bad(cmd, format!("{mode_key} is one of {TIP_MODES}, not {other}"))),
        };
        let variation = if var_key == "sizeVariation" {
            ranged(p, var_key, 0.0, SIZE_VARIATIONS, cmd)?
        } else {
            let variation = number_or(p, var_key, 0.0, cmd)?;
            if !(variation.is_finite() && variation >= 0.0) {
                return Err(bad(cmd, format!("{var_key} must be 0 or more")));
            }
            if variation > most {
                return Err(bad(cmd, format!("{var_key} must be at most {most}")));
            }
            variation
        };
        if mode != Variation::Fixed && variation > 0.0 {
            *slot = (mode, variation);
        }
    }
    Ok(out)
}

/// Value `i` of a tip (0 angle, 1 roundness, 2 size), `value`, varying by `variation` either way,
/// where its mode reads `c` (0..1): the value less the variation at 0, itself at ½ and plus the
/// variation at 1. The angle turns round past ±180°, the roundness stays within 0..100 and the size
/// at [`vectorcraft_tools::draw2::MIN_BRUSH_SIZE`] or more.
fn varied(i: usize, value: f64, variation: f64, c: f64) -> f64 {
    if i == 2 { pressure_size(value, variation, c) } else { Calligraphic::moved(i, value, variation * (2.0 * c - 1.0)) }
}

/// The stroke's tip (angle, roundness, size) with a value drawn for each one on Random, which
/// becomes Fixed in `vary`. The stroke's points decide the values, so the same stroke paints the
/// same area every time.
pub(super) fn draw_random(tip: [f64; 3], vary: &mut Variations, pts: &[Point]) -> [f64; 3] {
    if vary.iter().all(|(mode, _)| *mode != Variation::Random) {
        return tip;
    }
    let mut rng = Rng::new(seed_of(&PathData::single(SubPath::polyline(pts, false)).to_bezpath(), "Blob Brush", Vec2::ZERO));
    let mut out = tip;
    for (i, (value, (mode, variation))) in out.iter_mut().zip(vary).enumerate() {
        // Every value draws, so one on Random stays the same whatever the modes of the others.
        let c = rng.unit();
        if *mode == Variation::Random {
            *value = varied(i, *value, *variation, c);
            (*mode, *variation) = (Variation::Fixed, 0.0);
        }
    }
    out
}

/// How many directions, evenly round the circle, two tips are compared in.
const DIRECTIONS: usize = 24;

/// The most a tip turns between two neighboring stations.
const MAX_TURN: f64 = 30.0;

/// How many times the stretch between two stations is halved at most.
const MAX_HALVINGS: usize = 9;

/// The most stations halving adds to a stroke.
const MAX_ADDED: usize = 8192;

/// The most stations one hull stands for, which bounds the time simplifying takes.
const MAX_RUN: usize = 256;

/// The hulls united into one outline before the outlines are united with each other: hulls of
/// neighboring tips overlap, and uniting them all at once compares each with every other.
const HULLS_AT_ONCE: usize = 32;

/// A tip as an ellipse about the origin.
#[derive(Clone, Copy, Debug)]
struct Ellipse {
    /// The unit vectors along the long and the short axis.
    u: Vec2,
    v: Vec2,
    /// Half the long and the short axis.
    a: f64,
    b: f64,
}

impl Ellipse {
    /// The tip `size` points long and `roundness` percent as wide (at least 0.1 %, as
    /// [`vectorcraft_tools::draw2::blob_tip`] draws it, and at least twice [`MIN_HALF_AXIS`]), its
    /// long axis `angle` degrees counter-clockwise on the page.
    fn new([angle, roundness, size]: [f64; 3]) -> Self {
        let t = angle.to_radians();
        let u = Vec2::new(t.cos(), -t.sin());
        let a = (size / 2.0).max(MIN_HALF_AXIS);
        Self { u, v: Vec2::new(-u.y, u.x), a, b: (a * roundness.max(0.1) / 100.0).clamp(MIN_HALF_AXIS, a) }
    }
    /// How far it reaches in direction `d`.
    fn support(&self, d: Vec2) -> f64 {
        (self.a * self.u.dot(d)).hypot(self.b * self.v.dot(d))
    }
    /// Where its outline faces direction `d`, as the angle [`kurbo::Arc`] measures from the long
    /// axis.
    fn facing(&self, d: Vec2) -> f64 {
        (self.b * self.v.dot(d)).atan2(self.a * self.u.dot(d))
    }
    /// The point of its outline at angle `phi` when it is centered at `at`.
    fn point(&self, at: Point, phi: f64) -> Point {
        at + self.u * (self.a * phi.cos()) + self.v * (self.b * phi.sin())
    }
}

/// A tip at one place on the stroke, with how far it reaches in each of [`DIRECTIONS`].
#[derive(Clone, Copy, Debug)]
struct Station {
    at: Point,
    tip: Ellipse,
    reach: [f64; DIRECTIONS],
}

impl Station {
    fn new(at: Point, tip: Ellipse) -> Self {
        let mut reach = [0.0; DIRECTIONS];
        for (k, r) in reach.iter_mut().enumerate() {
            let d = Vec2::from_angle(TAU * k as f64 / DIRECTIONS as f64);
            *r = at.to_vec2().dot(d) + tip.support(d);
        }
        Self { at, tip, reach }
    }
}

/// How far `mid` is from the nearest of the tips blended between `from` and `to`. A flat tip that
/// turns is thinner than the blend across its short axis, and what the blend adds there counts as far
/// as the tip does not cross it on its way from `from` to `to`.
fn off_blend(from: &Station, to: &Station, mid: &Station) -> f64 {
    let rows = || from.reach.iter().zip(&to.reach).zip(&mid.reach).map(|((a, b), m)| (b - a, m - a));
    let (dot, len2) = rows().fold((0.0, 0.0), |(dot, len2), (ab, am)| (dot + ab * am, len2 + ab * ab));
    let along = if len2 > 1e-18 { (dot / len2).clamp(0.0, 1.0) } else { 0.0 };
    let across = [mid.tip.v, -mid.tip.v].map(|d| {
        let [a, b, m] = [from, to, mid].map(|s| (s.at.to_vec2().dot(d), s.tip.support(d)));
        let blend = (a.0 + a.1) + (b.0 + b.1 - a.0 - a.1) * along;
        blend - (a.0.max(b.0).max(m.0) + m.1)
    });
    rows().map(|(ab, am)| (am - ab * along).abs()).chain(across).fold(0.0, f64::max)
}

/// What the pen read at one place on the stroke for each of the tip's values, as the profile the
/// value's mode follows holds it.
#[derive(Clone, Copy, Debug)]
struct Reading {
    at: Point,
    raw: [f64; 3],
}

impl Reading {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        let mut raw = self.raw;
        for (x, y) in raw.iter_mut().zip(to.raw) {
            *x += (y - *x) * t;
        }
        Self { at: self.at.lerp(to.at, t), raw }
    }
}

/// A tip (angle, roundness, size) that follows what `pen` recorded along a stroke.
pub(super) struct PenTip {
    pub(super) tip: [f64; 3],
    pub(super) vary: Variations,
    pub(super) pen: PenRecord,
}

impl PenTip {
    /// The tip where the pen read `reading`.
    fn station(&self, reading: &Reading) -> Station {
        let mut tip = self.tip;
        for (i, ((value, (mode, variation)), raw)) in tip.iter_mut().zip(self.vary).zip(reading.raw).enumerate() {
            *value = varied(i, *value, variation, PenRecord::control(mode, raw));
        }
        Station::new(reading.at, Ellipse::new(tip))
    }

    /// The readings along the flattened spine `poly`: at every vertex, and at every sample the
    /// record keeps of a value that follows the pen. Where the pen rested in one place, one for
    /// each sample it took there.
    fn readings(&self, poly: &[(f64, Point)], total: f64) -> Vec<Reading> {
        const SAME: f64 = 1e-9;
        let kept = self.vary.map(|(mode, _)| self.pen.samples_of(mode));
        let mut places: Vec<f64> = poly.iter().map(|(s, _)| s / total).collect();
        places.extend(kept.iter().flat_map(|points| points.iter().map(|(t, _)| t.clamp(0.0, 1.0))));
        places.sort_by(f64::total_cmp);
        places.dedup_by(|a, b| *a - *b <= SAME);
        let mut out = Vec::with_capacity(places.len());
        for t in places {
            let here = kept.map(|points| &points[points.partition_point(|q| q.0 < t - SAME)..points.partition_point(|q| q.0 <= t + SAME)]);
            let steps = here.iter().map(|h| h.len()).max().unwrap_or(0).max(1);
            let at = spine_point_at(poly, t * total);
            for k in 0..steps {
                let mut raw = [0.0; 3];
                for ((raw, here), (mode, _)) in raw.iter_mut().zip(here).zip(self.vary) {
                    // The values that changed fewer times here are spread over the steps, each
                    // from its first reading to its last.
                    let i = if steps > 1 { (k * here.len().saturating_sub(1) + (steps - 1) / 2) / (steps - 1) } else { 0 };
                    *raw = here.get(i).map_or_else(|| self.pen.reading_at(mode, t), |q| q.1);
                }
                out.push(Reading { at, raw });
            }
        }
        out
    }

    /// The tips along the stroke, close enough together that the tips blended between two
    /// neighbors follow the pen. The tip jumps where a bearing or a rotation passes ±180°, and a new
    /// run of tips starts there.
    fn runs(&self, readings: &[Reading]) -> Vec<Vec<Station>> {
        let Some(first) = readings.first() else { return vec![] };
        let (mut start, mut last) = (*first, self.station(first));
        let (mut runs, mut run) = (vec![], vec![last]);
        let mut room = MAX_ADDED;
        for w in readings.windows(2) {
            for (end, jumped) in self.cuts(&w[0], &w[1], &mut room) {
                let next = self.station(&end);
                self.halve((&start, &last), (&end, &next), MAX_HALVINGS, &mut room, &mut run);
                (start, last) = (end, next);
                let Some(after) = jumped else { continue };
                let next = self.station(&after);
                if last.reach.iter().zip(&next.reach).any(|(a, b)| (a - b).abs() > SWEEP_TOL) {
                    runs.push(std::mem::replace(&mut run, vec![next]));
                }
                (start, last) = (after, next);
            }
        }
        runs.push(run);
        runs
    }

    /// Where to cut the stretch between two readings, in order and with `to` last: often enough that
    /// the tip turns at most [`MAX_TURN`] and the pen at most a quarter turn in between, and where a
    /// bearing or a rotation passes ±180°, with the reading just past it.
    fn cuts(&self, from: &Reading, to: &Reading, room: &mut usize) -> Vec<(Reading, Option<Reading>)> {
        /// How far to either side of ±180° a jump is read, in degrees.
        const BESIDE: f64 = 1e-6;
        const SAME: f64 = 1e-9;
        let mut pieces = 1.0f64;
        let mut jumps: Vec<(f64, usize, f64)> = vec![];
        for (i, (mode, variation)) in self.vary.into_iter().enumerate() {
            let (a, b) = (from.raw[i], to.raw[i]);
            let span = PenRecord::control_span(mode, a, b);
            if i == 0 {
                pieces = pieces.max((variation * span * 2.0 / MAX_TURN).ceil());
            }
            if matches!(mode, Variation::Bearing | Variation::Rotation) {
                pieces = pieces.max((span * 4.0).ceil());
                let (low, high) = (a.min(b), a.max(b));
                let mut x = 180.0 + 360.0 * ((low - 180.0) / 360.0).ceil();
                while x < high && jumps.len() < *room {
                    jumps.push((((x - a) / (b - a)).clamp(0.0, 1.0), i, x));
                    x += 360.0;
                }
            }
        }
        jumps.sort_by(|a, b| a.0.total_cmp(&b.0));
        let pieces = (pieces as usize).clamp(1, (*room).max(1));
        *room = room.saturating_sub(pieces - 1 + jumps.len());
        let mut out: Vec<(f64, Reading, Option<Reading>)> = (1..pieces)
            .map(|k| k as f64 / pieces as f64)
            .filter(|t| jumps.iter().all(|j| (j.0 - t).abs() > SAME))
            .map(|t| (t, from.lerp(to, t), None))
            .collect();
        for at in jumps.chunk_by(|a, b| b.0 - a.0 <= SAME) {
            let t = at[0].0;
            let (mut before, mut after) = (from.lerp(to, t), from.lerp(to, t));
            for &(_, i, x) in at {
                let beside = BESIDE.copysign(to.raw[i] - from.raw[i]);
                (before.raw[i], after.raw[i]) = (x - beside, x + beside);
            }
            out.push((t, before, Some(after)));
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|(_, end, jumped)| (end, jumped)).chain([(*to, None)]).collect()
    }

    /// Push the stations after `from` up to and including `to`, halving the stretch between them
    /// while the tip half way is off the blend of its ends.
    fn halve(&self, from: (&Reading, &Station), to: (&Reading, &Station), halvings: usize, room: &mut usize, out: &mut Vec<Station>) {
        if halvings > 0 && *room > 0 {
            let reading = from.0.lerp(to.0, 0.5);
            let mid = self.station(&reading);
            if off_blend(from.1, to.1, &mid) > SWEEP_TOL / 2.0 {
                *room -= 1;
                self.halve(from, (&reading, &mid), halvings - 1, room, out);
                self.halve((&reading, &mid), to, halvings - 1, room, out);
                return;
            }
        }
        out.push(*to.1);
    }

    /// The area the tip covers along `spine`, or an empty path when the spine has no length.
    pub(super) fn region(&self, spine: &PathData) -> Result<PathData> {
        let poly = flatten_spine(spine, SWEEP_TOL);
        let total = poly.last().map_or(0.0, |(s, _)| *s);
        if total <= 1e-9 {
            return Ok(PathData::new(vec![]));
        }
        let mut hulls: Vec<(Station, Station)> = vec![];
        for run in self.runs(&self.readings(&poly, total)) {
            match simplify(&run)[..] {
                [only] => hulls.push((only, only)),
                ref kept => hulls.extend(kept.windows(2).map(|w| (w[0], w[1]))),
            }
        }
        let outlines: Vec<PathData> = hulls
            .chunks(HULLS_AT_ONCE)
            .map(|chunk| {
                let mut bp = kurbo::BezPath::new();
                for (from, to) in chunk {
                    push_hull(&mut bp, from, to);
                }
                PathData::from_bezpath(&bp)
            })
            .collect();
        // Uniting drops an outline whose mean width is under its precision. The thinnest tip, and a
        // stroke along its long axis, is between 1.5 and 2 times MIN_HALF_AXIS wide on average.
        po::try_unite_all_with(&outlines.iter().map(|o| (o, FillRule::NonZero)).collect::<Vec<_>>(), MIN_HALF_AXIS)
            .map_err(|e| EngineError::Other(e.to_string()))
    }

    /// The tip at `at` with the stroke's first readings: what a click paints.
    pub(super) fn dab(&self, at: Point) -> PathData {
        let raw = self.vary.map(|(mode, _)| self.pen.reading_at(mode, 0.0));
        let mut bp = kurbo::BezPath::new();
        let tip = self.station(&Reading { at, raw });
        push_ellipse(&mut bp, &tip);
        PathData::from_bezpath(&bp)
    }
}

/// The stations to keep so that every other one is within [`SWEEP_TOL`] of the blend of the two
/// kept ones around it (Douglas–Peucker).
fn simplify(stations: &[Station]) -> Vec<Station> {
    let Some(end) = stations.len().checked_sub(1) else { return vec![] };
    let mut keep: Vec<bool> = (0..=end).map(|i| i % MAX_RUN == 0 || i == end).collect();
    let mut runs: Vec<(usize, usize)> = (0..end).step_by(MAX_RUN).map(|i| (i, (i + MAX_RUN).min(end))).collect();
    while let Some((lo, hi)) = runs.pop() {
        let mut worst = (SWEEP_TOL, None);
        for (i, mid) in stations.iter().enumerate().take(hi).skip(lo + 1) {
            let off = off_blend(&stations[lo], &stations[hi], mid);
            if off > worst.0 {
                worst = (off, Some(i));
            }
        }
        if let (_, Some(i)) = worst {
            keep[i] = true;
            runs.extend([(lo, i), (i, hi)]);
        }
    }
    stations.iter().zip(keep).filter(|(_, k)| *k).map(|(s, _)| *s).collect()
}

/// Append the arc of `tip`'s outline that faces the directions from `from` to `to` (radians,
/// `from` < `to`), joined to the open contour in `bp` by a straight line.
fn push_arc(bp: &mut kurbo::BezPath, tip: &Station, from: f64, to: f64, start: bool) {
    let (e, turn) = (&tip.tip, to - from);
    let (phi, end) = (e.facing(Vec2::from_angle(from)), e.facing(Vec2::from_angle(to)));
    // The outline faces half a turn of directions over half a turn of its own angle, so rounding
    // near none or a whole turn shows as a sweep on the wrong side of half a turn.
    let sweep = match (end - phi).rem_euclid(TAU) {
        s if turn < PI && s > 1.5 * PI => 0.0,
        s if turn > PI && s < 0.5 * PI => TAU,
        s => s,
    };
    let p = e.point(tip.at, phi);
    if start {
        bp.move_to(p)
    } else {
        bp.line_to(p)
    }
    if sweep > 1e-9 {
        kurbo::Arc::new(tip.at, Vec2::new(e.a, e.b), phi, sweep, e.u.atan2()).to_cubic_beziers(SWEEP_TOL, |c1, c2, p| bp.curve_to(c1, c2, p));
    }
}

/// Append `tip`'s outline.
fn push_ellipse(bp: &mut kurbo::BezPath, tip: &Station) {
    let e = &tip.tip;
    bp.move_to(e.point(tip.at, 0.0));
    kurbo::Arc::new(tip.at, Vec2::new(e.a, e.b), 0.0, TAU, e.u.atan2()).to_cubic_beziers(SWEEP_TOL, |c1, c2, p| bp.curve_to(c1, c2, p));
    bp.close_path();
}

/// Append the convex hull of two tips: the outline of the one that reaches farther in each
/// direction, with a straight line across where the two reach equally far.
fn push_hull(bp: &mut kurbo::BezPath, from: &Station, to: &Station) {
    /// Closer than this, in points, two tips reach equally far.
    const EQUAL: f64 = 1e-9;
    let step = to.at - from.at;
    // Above 0 where `to` reaches farther.
    let ahead = |t: f64| {
        let d = Vec2::from_angle(t);
        step.dot(d) + to.tip.support(d) - from.tip.support(d) - EQUAL
    };
    let turns = turning_directions(&ahead, &[from, to]);
    let Some(&first) = turns.first() else {
        push_ellipse(bp, if ahead(0.0) > 0.0 { to } else { from });
        return;
    };
    let ends = turns.iter().copied().skip(1).chain([first + TAU]);
    for (i, (a, b)) in turns.iter().copied().zip(ends).enumerate() {
        push_arc(bp, if ahead((a + b) / 2.0) > 0.0 { to } else { from }, a, b, i == 0);
    }
    bp.close_path();
}

/// The directions (radians, in order within one turn) where `ahead` changes sign. It is read every
/// 7.5° and across the short axis of each tip, where a flat tip's reach has its sharpest bend, and
/// where it comes near 0 between those without changing sign, its extreme there is read too.
fn turning_directions(ahead: &impl Fn(f64) -> f64, tips: &[&Station]) -> Vec<f64> {
    const EVEN: usize = 48;
    let across = tips.iter().flat_map(|s| [s.tip.v.atan2(), s.tip.v.atan2() + PI]).map(|t| t.rem_euclid(TAU));
    let mut at: Vec<f64> = (0..EVEN).map(|k| TAU * k as f64 / EVEN as f64).chain(across).collect();
    at.sort_by(f64::total_cmp);
    at.dedup();
    let read: Vec<(f64, f64)> = at.iter().map(|&t| (t, ahead(t))).collect();
    let n = read.len();
    let mut all = read.clone();
    for i in 0..n {
        let ((mut lo, before), (_, here), (mut hi, after)) = (read[(i + n - 1) % n], read[i], read[(i + 1) % n]);
        if i == 0 {
            lo -= TAU;
        }
        if i + 1 == n {
            hi += TAU;
        }
        let side = if here > 0.0 { 1.0 } else { -1.0 };
        if before * side <= 0.0 || after * side <= 0.0 || here.abs() > before.abs() || here.abs() > after.abs() {
            continue;
        }
        for _ in 0..40 {
            let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if ahead(a) * side < ahead(b) * side { hi = b } else { lo = a }
        }
        let t = (lo + hi) / 2.0;
        all.push((t.rem_euclid(TAU), ahead(t)));
    }
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ends = all.iter().copied().skip(1).chain(all.first().map(|(t, v)| (t + TAU, *v)));
    let mut out = Vec::new();
    for ((mut lo, low), (mut hi, high)) in all.iter().copied().zip(ends) {
        if (low > 0.0) == (high > 0.0) {
            continue;
        }
        for _ in 0..48 {
            let mid = (lo + hi) / 2.0;
            if (ahead(mid) > 0.0) == (low > 0.0) { lo = mid } else { hi = mid }
        }
        out.push((lo + hi) / 2.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use craft_geom::hit::fill_contains;

    use super::*;

    fn station(at: (f64, f64), angle: f64, roundness: f64, size: f64) -> Station {
        Station::new(Point::new(at.0, at.1), Ellipse::new([angle, roundness, size]))
    }

    /// The hull of two tips reaches as far in every direction as the farther of the two, whether
    /// one lies inside the other, they cross in place, or they stand apart.
    #[test]
    fn a_hull_reaches_as_far_as_its_farther_tip() {
        let pairs = [
            ("apart", station((0.0, 0.0), 30.0, 20.0, 10.0), station((40.0, 5.0), 80.0, 50.0, 24.0)),
            ("crossing in place", station((3.0, 4.0), 0.0, 10.0, 20.0), station((3.0, 4.0), 90.0, 10.0, 20.0)),
            ("one inside the other", station((0.0, 0.0), 0.0, 50.0, 100.0), station((4.0, 1.0), 45.0, 50.0, 10.0)),
            ("the same", station((7.0, 7.0), 15.0, 30.0, 12.0), station((7.0, 7.0), 15.0, 30.0, 12.0)),
            ("flat, a little apart", station((0.0, 0.0), 0.0, 0.1, 200.0), station((0.5, 0.2), 3.0, 0.1, 200.0)),
        ];
        for (name, a, b) in pairs {
            let mut bp = kurbo::BezPath::new();
            push_hull(&mut bp, &a, &b);
            let pts: Vec<Point> = bp.segments().flat_map(|s| (0..=16).map(move |k| kurbo::ParamCurve::eval(&s, f64::from(k) / 16.0))).collect();
            assert!(!pts.is_empty(), "{name}");
            for k in 0..180 {
                let d = Vec2::from_angle(f64::from(k).to_radians() * 2.0);
                let reach = pts.iter().map(|p| p.to_vec2().dot(d)).fold(f64::MIN, f64::max);
                let want = [a, b].iter().map(|s| s.at.to_vec2().dot(d) + s.tip.support(d)).fold(f64::MIN, f64::max);
                assert!((reach - want).abs() < 2.0 * SWEEP_TOL + want.abs() * 1e-3, "{name} at {}°: {reach}, not {want}", 2 * k);
            }
        }
    }

    /// A flat tip that turns a quarter turn along a level stroke covers the tip the pen gives at
    /// each point and nothing beyond it, and a tip turned where the stroke rests covers every
    /// angle it passed.
    #[test]
    fn a_turning_tip_covers_the_angles_the_pen_gave() {
        let turning = |points: Vec<(f64, f64)>| {
            let mut pen = PenRecord::default();
            pen.rotation = Some(vectorcraft_doc::AngleProfile { points });
            PenTip { tip: [0.0, 1.0, 40.0], vary: [(Variation::Rotation, 180.0), (Variation::Fixed, 0.0), (Variation::Fixed, 0.0)], pen }
        };
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(200.0, 0.0)], false));
        let inside = |pd: &PathData, x: f64, y: f64| fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y));
        // Level at the left end, upright at the right.
        let along = turning(vec![(0.0, 0.0), (1.0, 90.0)]).region(&line).unwrap();
        assert!(inside(&along, 199.0, 18.0) && inside(&along, 199.0, -18.0), "upright at the right end");
        assert!(!inside(&along, 2.0, 5.0) && !inside(&along, 2.0, -5.0), "level at the left end");
        assert!(inside(&along, -19.0, 0.0) && !inside(&along, 203.0, 0.0), "as long as the tip at each end");
        // Turned from level to upright and back while resting at the middle.
        let rested = turning(vec![(0.0, 0.0), (0.5, 0.0), (0.5, 90.0), (0.5, 0.0), (1.0, 0.0)]).region(&line).unwrap();
        assert!(inside(&rested, 100.0, 15.0) && inside(&rested, 100.0, -15.0), "the tip stood upright there");
        assert!(!inside(&rested, 50.0, 3.0) && !inside(&rested, 150.0, 3.0), "and lay level elsewhere");
        // Turned by 7° while resting: a fan of thin tips, as thin at its middle as the tip.
        let fan = turning(vec![(0.0, 0.0), (0.5, 0.0), (0.5, 7.0), (1.0, 7.0)]).region(&line).unwrap();
        assert!(inside(&fan, 115.0, -1.0) && !inside(&fan, 100.0, -0.8), "nothing beside the middle of the fan");
    }

    /// Where the barrel passes 180° the angle goes from the value plus its variation to the value less
    /// it: both tips are painted there, and nothing between them. A size on a barrel that turns twice
    /// round between two readings follows both turns.
    #[test]
    fn a_barrel_that_passes_half_a_turn_jumps() {
        let pen = |points: Vec<(f64, f64)>| {
            let mut pen = PenRecord::default();
            pen.rotation = Some(vectorcraft_doc::AngleProfile { points });
            pen
        };
        let line = |to: f64| PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(to, 0.0)], false));
        let inside = |pd: &PathData, x: f64, y: f64| fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y));
        let fixed = (Variation::Fixed, 0.0);
        for (from, to) in [(170.0, 190.0), (190.0, 170.0)] {
            let tip = PenTip { tip: [0.0, 10.0, 40.0], vary: [(Variation::Rotation, 45.0), fixed, fixed], pen: pen(vec![(0.0, from), (1.0, to)]) };
            let crossed = tip.region(&line(1.0)).unwrap();
            for (x, y) in [(12.0, 12.0), (12.0, -12.0), (-12.0, 12.0), (-12.0, -12.0)] {
                assert!(inside(&crossed, x + 0.5, y), "a tip reaches ({x}, {y}), {from}° to {to}°");
            }
            assert!(!inside(&crossed, 10.0, 0.0) && !inside(&crossed, 0.5, 10.0), "nothing between the two tips, {from}° to {to}°");
        }
        // 0° to 720°: the size is 20 pt at 0°, 360° and 720°, near 36 just before each half turn and near
        // 4 just past it.
        let tip = PenTip { tip: [0.0, 100.0, 20.0], vary: [fixed, fixed, (Variation::Rotation, 16.0)], pen: pen(vec![(0.0, 0.0), (1.0, 720.0)]) };
        let twice = tip.region(&line(800.0)).unwrap();
        for x in [195.0, 595.0] {
            assert!(inside(&twice, x, 16.0) && !inside(&twice, x + 30.0, 6.0), "wide, then narrow at x {x}");
        }
        assert!(inside(&twice, 400.0, 9.0) && !inside(&twice, 400.0, 11.0), "20 pt after a whole turn");
        // A tip at 0 % roundness is a thousandth as wide as it is long.
        assert_eq!(Ellipse::new([0.0, 0.0, 1000.0]).b, 0.5);
    }

    /// Random values stay within their variation, are the same each time for one stroke, and one
    /// does not depend on whether the others are Random.
    #[test]
    fn random_values_are_drawn_once_for_a_stroke() {
        let pts = [Point::new(10.0, 20.0), Point::new(90.0, 25.0)];
        let every = [(Variation::Random, 30.0), (Variation::Random, 20.0), (Variation::Random, 4.0)];
        let mut vary = every;
        let drawn = draw_random([10.0, 50.0, 12.0], &mut vary, &pts);
        assert_eq!(vary, [(Variation::Fixed, 0.0); 3]);
        assert!((-20.0..=40.0).contains(&drawn[0]) && (30.0..=70.0).contains(&drawn[1]) && (8.0..=16.0).contains(&drawn[2]), "{drawn:?}");
        assert_ne!(drawn, [10.0, 50.0, 12.0]);
        assert_eq!(draw_random([10.0, 50.0, 12.0], &mut every.clone(), &pts), drawn);
        let mut size_only = [(Variation::Fixed, 0.0), (Variation::Pressure, 20.0), every[2]];
        assert_eq!(draw_random([10.0, 50.0, 12.0], &mut size_only, &pts), [10.0, 50.0, drawn[2]]);
        assert_eq!(size_only[1], (Variation::Pressure, 20.0), "a pen mode is left to the pen");
        assert_ne!(draw_random([10.0, 50.0, 12.0], &mut every.clone(), &[pts[0], Point::new(91.0, 25.0)]), drawn, "another stroke");
    }
}
