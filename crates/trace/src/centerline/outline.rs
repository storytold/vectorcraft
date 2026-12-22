//! A stroke profile that follows the source outline on each side of a fitted centerline.
//!
//! A medial disc touches the outline where the disc's radius is square to the outline, which is
//! square to the centerline only where the width is steady. A stroke of the disc diameters falls
//! short of the outline at every bend, corner and junction. The profile written here is measured
//! instead: from each point of the fitted path to the outline along the path's own normal,
//! separately on each side.

use craft_geom::Point;
use kurbo::{CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Vec2};

use super::CenterlineBranch;
use super::source::{self, Geometry, Ink, Sample, direction, index_at, normal};
use crate::logo::Style;

/// The farthest apart, in mask pixels, the sides of a branch are measured.
const SPACING: f64 = 1.0;
/// A side that reaches farther than this many disc radii looks along another arm of the shape,
/// which has its own stroke. The disc stands in for it.
const OPEN: f64 = 2.5;
/// How far off the shape, in mask pixels, a fitted path may stray and still be measured to it.
const ASTRAY: f64 = 2.0;
/// How far a loose fit can stray before it is fitted again.
const FIT_GAP: f64 = 1.5;
/// How far from an open tip missing ink is allowed.
const TIP_GAP: f64 = 4.0;
/// How far a skeleton is smoothed along its length, in disc radii and at least in mask pixels.
/// Its staircase would otherwise turn the normals the sides are measured along.
const SMOOTHING: f64 = 0.3;
const LEAST_SMOOTHING: f64 = 2.0;
/// The directions tried on each side of a line's own, up to an eighth of a turn, for its way out
/// at an end, and the least disc radius in mask pixels that has a face to turn to.
const TURNS: i32 = 15;
const LEAST_TURNED_RADIUS: f64 = 3.0;
/// How far the forward exit may lie beyond the closing section, in mask pixels.
const FORWARD_EXIT_ALLOWANCE: f64 = 1.25;
/// How close to an open end, in mask pixels, its profile closes.
const CLOSING: f64 = 0.25;

/// Fit a smoothed open branch. If it leaves the ink, retry without smoothing.
pub(super) fn fit(
    ink: &mut Ink<'_, impl FnMut() -> bool>,
    mut geometry: Geometry,
    free: [bool; 2],
    width: f64,
    style: &Style,
    tight_style: &Style,
) -> Result<CenterlineBranch, crate::TraceError> {
    extend_free_ends(ink, &mut geometry, free)?;
    let mut smoothed = geometry.clone();
    smooth(ink, &mut smoothed)?;
    let line = source::fit(ink, &mut smoothed, false, width, style)?;
    if leaves_ink(ink, &line)? {
        return source::fit(ink, &mut geometry, false, width, tight_style);
    }
    Ok(line)
}

/// Carry free ends without recovered faces to the outline.
pub(super) fn extend_free_ends(ink: &mut Ink<'_, impl FnMut() -> bool>, geometry: &mut Geometry, free: [bool; 2]) -> Result<(), crate::TraceError> {
    if geometry.samples.len() < 2 {
        return Ok(());
    }
    for reverse in [false, true] {
        let end = usize::from(reverse);
        if !free[end] || geometry.faced[end] {
            continue;
        }
        let Some(added) = extension(ink, &geometry.samples, reverse) else {
            ink.checkpoint()?;
            return Err(crate::TraceError::Decode("a centerline end cannot reach the outline; lower tolerance".into()));
        };
        geometry.open_ends[end] = true;
        let count = added.len();
        // The edge that meets the outline is straight, the ones before it are not.
        geometry.straight.resize(geometry.samples.len() - 1, false);
        if reverse {
            geometry.samples.extend(added);
            geometry.straight.resize(geometry.samples.len() - 2, false);
            geometry.straight.push(true);
        } else {
            geometry.samples.splice(0..0, added.into_iter().rev());
            geometry.straight.splice(0..0, std::iter::once(true).chain(std::iter::repeat_n(false, count - 1)));
            geometry.seam = geometry.seam.map(|i| i + count);
        }
    }
    Ok(())
}

/// Smooth between straight pieces pinned to source features.
fn smooth(ink: &mut Ink<'_, impl FnMut() -> bool>, geometry: &mut Geometry) -> Result<(), crate::TraceError> {
    let samples = &mut geometry.samples;
    let pinned = |i: usize| geometry.straight.get(i) == Some(&true);
    let mut at = 0;
    while at + 1 < samples.len() {
        ink.checkpoint()?;
        let mut end = at + 1;
        if !pinned(at) {
            while end + 1 < samples.len() && !pinned(end) {
                end += 1;
            }
            let Some(run) = samples.get_mut(at..=end) else { break };
            let radius = run.iter().map(|s| s.diameter).sum::<f64>() / run.len() as f64 * 0.5;
            let points: Vec<Point> = run.iter().map(|s| s.p).collect();
            let smooth = crate::logo::smooth_pinned(&points, (SMOOTHING * radius).max(LEAST_SMOOTHING));
            for (sample, p) in run.iter_mut().zip(smooth) {
                sample.p = p;
            }
        }
        at = end;
    }
    Ok(())
}

/// The points from an end of the skeleton straight on to the outline.
fn extension(ink: &mut Ink<'_, impl FnMut() -> bool>, samples: &[Sample], reverse: bool) -> Option<Vec<Sample>> {
    let mut lengths = vec![0.0];
    let from_end = |i: usize| if reverse { samples[samples.len() - 1 - i] } else { samples[i] };
    let tip = from_end(0);
    let radius = tip.diameter * 0.5;
    let mut length = 0.0;
    for i in 1..samples.len() {
        length += from_end(i - 1).p.distance(from_end(i).p);
        lengths.push(length);
        if length > 1.5 * radius {
            break;
        }
    }
    let near = from_end(index_at(&lengths, 0.25 * radius));
    let far = from_end(index_at(&lengths, 1.5 * radius));
    // A run too short to leave its end's own disc still leads from its far sample to the end.
    let travel = direction(far.p, near.p).or_else(|| direction(far.p, tip.p))?;
    // Look for the shortest way out to meet a flat end squarely.
    let limit = OPEN * radius + 2.0;
    let mut best = (f64::INFINITY, travel, 0.0);
    let turns = if radius < LEAST_TURNED_RADIUS { 0 } else { TURNS };
    for k in -turns..=turns {
        let turn = f64::from(k) / f64::from(TURNS);
        let (sin, cos) = (turn * std::f64::consts::FRAC_PI_4).sin_cos();
        let outward = travel * cos + normal(travel) * sin;
        if let Some(reach) = ink.reach(tip.p, outward, limit) {
            let cost = reach + turn.abs();
            if cost < best.0 {
                best = (cost, outward, reach);
            }
        }
    }
    let (_, mut outward, mut reach) = best;
    if turns > 0 {
        // Take the face's slope from the way out half a radius to each side.
        let across = normal(outward) * (0.5 * radius);
        let sides = [tip.p + across, tip.p - across].map(|p| ink.reach(p, outward, limit));
        if let [Some(a), Some(b)] = sides
            && (a - b).abs() < LEAST_TURNED_RADIUS.max(0.1 * radius)
        {
            let square = outward * radius - normal(outward) * (a - b);
            let square = square / square.hypot();
            if let Some(squared) = ink.reach(tip.p, square, limit) {
                (outward, reach) = (square, squared);
            }
        }
    }
    if reach <= 0.0 {
        // Pruning can leave an end well inside a wide part. All of the way out is on ink.
        reach = ink.reach(tip.p, travel, ink.diagonal())?;
        outward = travel;
    } else if outward != travel
        && let Some(forward) = ink.reach(tip.p, travel, limit)
        && forward * travel.dot(outward) > reach + FORWARD_EXIT_ALLOWANCE
    {
        // Follow the line when it reaches beyond the closing section.
        (outward, reach) = (travel, forward);
    }
    // The outer half is one straight piece, which smoothing the rest leaves as it is.
    let steps = (0.5 * reach).ceil();
    let inner = (1..=steps as usize).map(|k| 0.5 * reach * k as f64 / steps);
    Some(inner.chain([reach]).map(|along| Sample { p: tip.p + outward * along, diameter: tip.diameter }).collect())
}

struct Section {
    along: f64,
    disc: f64,
    left: f64,
    right: f64,
}

/// The direction of travel of `curve` at `u`, also where a control point lies on its anchor.
fn heading(curve: CubicBez, u: f64) -> Option<Vec2> {
    let d = curve.deriv().eval(u).to_vec2();
    let length = d.hypot();
    if length > 1e-6 {
        return Some(d / length);
    }
    direction(curve.eval((u - 0.01).max(0.0)), curve.eval((u + 0.01).min(1.0)))
}

/// The disc's diameter factor recorded at arc fraction `t`.
fn factor_at(widths: &[(f64, f64)], t: f64) -> f64 {
    let i = widths.partition_point(|&(u, _)| u < t);
    let before = i.checked_sub(1).and_then(|i| widths.get(i));
    match (before, widths.get(i)) {
        (Some(&(a, x)), Some(&(b, y))) if b > a => x + (y - x) * (t - a) / (b - a),
        (_, Some(&(_, x))) | (Some(&(_, x)), None) => x,
        (None, None) => 1.0,
    }
}

// Find ink at the point or along its normal in half-pixel steps.
fn ink_along_normal(ink: &mut Ink<'_, impl FnMut() -> bool>, p: Point, left: Vec2, max_gap: f64) -> Option<(Vec2, f64)> {
    if ink.on(p)? {
        return Some((left, 0.0));
    }
    for gap in (1..=(2.0 * max_gap) as usize).map(|k| 0.5 * k as f64) {
        for side in [left, -left] {
            if ink.on(p + side * gap)? {
                return Some((side, gap));
            }
        }
    }
    None
}

/// How far the shape reaches from `p` towards `left` and away from it. A side with no outline near
/// takes the `disc`. A path that strayed off the shape gets the whole width on the side the shape
/// lies on, if that is near.
fn across(ink: &mut Ink<'_, impl FnMut() -> bool>, p: Point, left: Vec2, disc: f64) -> Option<(f64, f64)> {
    let limit = OPEN * disc + 2.0;
    let (side, gap) = ink_along_normal(ink, p, left, ASTRAY)?;
    if gap == 0.0 {
        let mut reach = |side: Vec2| ink.reach(p, side, limit).unwrap_or(disc);
        return Some((reach(left), reach(-left)));
    }
    let far = gap + ink.reach(p + side * gap, side, limit).unwrap_or(2.0 * disc);
    Some(if side == left { (far, 0.0) } else { (0.0, far) })
}

// Three times the longest control leg bounds the cubic's speed.
fn steps_for(curve: CubicBez, spacing: f64) -> usize {
    let leg = curve.p0.distance(curve.p1).max(curve.p1.distance(curve.p2)).max(curve.p2.distance(curve.p3));
    (3.0 * leg / spacing).ceil().max(1.0) as usize
}

fn near_open_tip([start, end]: [bool; 2], along: f64, length: f64) -> bool {
    start && along <= TIP_GAP || end && length - along <= TIP_GAP
}

/// Check a loose fit at intervals of at most one pixel.
pub(super) fn leaves_ink(ink: &mut Ink<'_, impl FnMut() -> bool>, line: &CenterlineBranch) -> Result<bool, crate::TraceError> {
    let Some(sub) = line.path.subpaths.first().filter(|sub| !sub.closed) else { return Ok(false) };
    let curves = (0..sub.segment_count()).map(|i| sub.segment(i));
    let length: f64 = curves.clone().map(|c| c.arclen(1e-3)).sum();
    let mut along = 0.0;
    for curve in curves {
        let steps = steps_for(curve, SPACING);
        let mut previous = curve.p0;
        for k in 0..=steps {
            if k.is_multiple_of(64) {
                ink.checkpoint()?;
            }
            let u = k as f64 / steps as f64;
            let p = curve.eval(u);
            along += previous.distance(p);
            previous = p;
            if near_open_tip(line.open_ends, along, length) {
                continue;
            }
            let Some(direction) = heading(curve, u) else { continue };
            if ink_along_normal(ink, p, -normal(direction), FIT_GAP).is_none() {
                ink.checkpoint()?;
                return Ok(true);
            }
        }
    }
    ink.checkpoint()?;
    Ok(false)
}

/// Measure `line.sides`.
pub(super) fn follow(ink: &mut Ink<'_, impl FnMut() -> bool>, line: &mut CenterlineBranch) -> Result<(), crate::TraceError> {
    if !line.width.is_finite() || line.width <= 0.0 {
        return Err(crate::TraceError::Decode("invalid centerline width".into()));
    }
    let Some(sub) = line.path.subpaths.first().filter(|sub| !sub.closed && sub.anchors.len() >= 2) else { return Ok(()) };
    let curves = (0..sub.segment_count()).map(|i| sub.segment(i));
    let length: f64 = curves.clone().map(|c| c.arclen(1e-3)).sum();
    if length <= 0.0 {
        return Ok(());
    }
    let half = line.width * 0.5;
    let mut sections: Vec<Section> = vec![];
    let mut along = 0.0;
    for curve in curves {
        ink.checkpoint()?;
        let steps = steps_for(curve, 0.25 * SPACING);
        let mut previous = curve.p0;
        let mut since = 0.0;
        for k in 0..=steps {
            if k.is_multiple_of(64) {
                ink.checkpoint()?;
            }
            let u = k as f64 / steps as f64;
            let p = curve.eval(u);
            let step = previous.distance(p);
            previous = p;
            along += step;
            since += step;
            if k != 0 && k != steps && since <= 0.75 * SPACING {
                continue;
            }
            since = 0.0;
            let Some(direction) = heading(curve, u) else { continue };
            let disc = factor_at(&line.widths, along / length) * half;
            // Left of the direction of travel with y down, as a width profile counts it.
            let left = -normal(direction);
            let (left, right) = match across(ink, p, left, disc) {
                Some(sides) => sides,
                // Nothing lies beside the tip of a pointed end.
                None if near_open_tip(line.open_ends, along, length) => (0.0, 0.0),
                None => {
                    ink.checkpoint()?;
                    return Err(crate::TraceError::Decode("a centerline leaves the shape at this tolerance; lower tolerance".into()));
                }
            };
            sections.push(Section { along, disc, left, right });
        }
    }
    let Some(end) = sections.last().map(|s| s.along) else { return Ok(()) };
    // A cap projects by its end's width. At a recovered face that is the disc's, which places the
    // cap on the face. An end inside the shape is no wider than the disc found there.
    for (at, faced, open) in [(0, line.faced[0], line.open_ends[0]), (sections.len() - 1, line.faced[1], line.open_ends[1])] {
        let Some(s) = sections.get_mut(at) else { continue };
        if faced {
            (s.left, s.right) = (s.disc, s.disc);
        } else if !open {
            (s.left, s.right) = (s.left.min(s.disc), s.right.min(s.disc));
        }
    }
    line.sides = sections.iter().map(|s| (s.along / end, s.left / half, s.right / half)).collect();
    // An end on the outline closes across it and leaves nothing for a cap to add.
    let closing = CLOSING / end;
    if line.open_ends[0]
        && let Some(first) = line.sides.iter().position(|s| s.0 > closing)
    {
        let (_, left, right) = line.sides[first];
        line.sides.splice(0..first, [(0.0, 0.0, 0.0), (closing, left, right)]);
    }
    if line.open_ends[1]
        && let Some(last) = line.sides.iter().rposition(|s| s.0 < 1.0 - closing)
    {
        let (_, left, right) = line.sides[last];
        line.sides.truncate(last + 1);
        line.sides.extend([(1.0 - closing, left, right), (1.0, 0.0, 0.0)]);
    }
    ink.checkpoint()
}
