//! Guides and arc-length positions for path-based Repeaters.

use crate::repeater::MAX_REPEATER_CELLS;
use craft_geom::kurbo::{ParamCurve, ParamCurveArclen, ParamCurveDeriv, Shape, flatten, segments};
use craft_geom::{BezPath, PathEl, PathSeg, Point, Vec2};
use std::f64::consts::TAU;

const ARC_ACCURACY: f64 = 1e-4;
const MIN_LENGTH: f64 = 1e-9;
const MAX_GUIDE_POINTS: usize = 100_000;
const MAX_WAVE_PARTS: usize = 4096;

/// Where the copies sit along each continuous guide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSpacing {
    /// Center-to-center distance, in points. An open guide centers its unshifted copies.
    Distance(f64),
    /// One copy per equal-length interval. Open guides place copies at the interval centers.
    Count(usize),
    /// Place a copy at each node, and optionally one at each segment's arc-length midpoint.
    Nodes { segment_centers: bool },
}

/// A copy's center and tangent in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathPlacement {
    pub at: Point,
    /// Angle in radians from the positive horizontal axis.
    pub angle: f64,
}

struct ArcSegment {
    curve: PathSeg,
    length: f64,
    end: f64,
}

/// Samples each subpath independently, never placing a copy across a move between subpaths.
/// Shift is in points for distance and count spacing. A closed guide wraps the positions around its seam. The output is in
/// subpath and copy order, limited to `limit` and the Repeater's global copy budget.
pub fn path_placements(path: &BezPath, spacing: PathSpacing, shift: f64, limit: usize) -> Vec<PathPlacement> {
    checked_path_placements(path, spacing, shift, limit.min(MAX_REPEATER_CELLS)).unwrap_or_default()
}

/// Offer guide placements to a shared boundary/copy visitor. A false result means the copy
/// budget is full. An exhausted work budget returns no layout rather than a partial result.
pub(crate) fn visit_path_guide(
    guide: &BezPath,
    spacing: PathSpacing,
    shift: f64,
    work: &mut usize,
    mut visit: impl FnMut(PathPlacement, &mut usize) -> Option<bool>,
) -> Option<bool> {
    *work = work.checked_sub(guide.elements().len())?;
    let limit = *work;
    let placements = checked_path_placements(guide, spacing, shift, limit)?;
    let exhausted = placements.len() == limit;
    for at in placements {
        if !visit(at, work)? {
            return Some(false);
        }
    }
    (!exhausted).then_some(true)
}

/// A guide over the path complexity limit must be distinguished from a valid empty guide.
pub(crate) fn checked_path_placements(path: &BezPath, spacing: PathSpacing, shift: f64, limit: usize) -> Option<Vec<PathPlacement>> {
    if !shift.is_finite() || !path.is_finite() || path.elements().len() > MAX_GUIDE_POINTS {
        return None;
    }
    let mut placed = Vec::new();
    let mut remaining = path.elements();
    while !remaining.is_empty() && placed.len() < limit {
        let next = remaining.iter().skip(1).position(|el| matches!(el, PathEl::MoveTo(_))).map_or(remaining.len(), |i| i + 1);
        let contour;
        (contour, remaining) = remaining.split_at(next);
        let closed = matches!(contour.last(), Some(PathEl::ClosePath));
        let mut length = 0.0;
        let arc: Vec<_> = segments(contour.iter().copied())
            .filter_map(|curve| {
                let part = curve.arclen(ARC_ACCURACY);
                if part <= MIN_LENGTH || !part.is_finite() {
                    return None;
                }
                length += part;
                Some(ArcSegment { curve, length: part, end: length })
            })
            .collect();
        if !(length > MIN_LENGTH && length.is_finite()) {
            continue;
        }
        let room = limit - placed.len();
        let mut add = |distance| placed.push(sample(&arc, distance));
        match spacing {
            PathSpacing::Distance(step) if step.is_finite() && step > MIN_LENGTH => {
                let inset = if closed { 0.0 } else { (length % step) / 2.0 };
                let start = shifted_start(inset, shift, step);
                for i in 0..room {
                    let distance = start + i as f64 * step;
                    if distance > length || closed && distance >= length {
                        break;
                    }
                    add(distance);
                }
            }
            PathSpacing::Count(count) if count > 0 => {
                let step = length / count as f64;
                let center = if closed { 0.0 } else { step / 2.0 };
                let start = shifted_start(center, shift, step);
                for i in 0..count.min(room) {
                    add((start + i as f64 * step).min(length));
                }
            }
            PathSpacing::Nodes { segment_centers } => {
                let mut positions = arc.iter().flat_map(|seg| {
                    let start = seg.end - seg.length;
                    [Some(start), segment_centers.then_some(start + seg.length / 2.0)].into_iter().flatten()
                });
                for distance in positions.by_ref().take(room) {
                    add(distance);
                }
                if !closed && placed.len() < limit {
                    placed.push(sample(&arc, length));
                }
            }
            _ => {}
        }
    }
    Some(placed)
}

fn shifted_start(inset: f64, shift: f64, step: f64) -> f64 {
    let phase = shift.rem_euclid(step);
    // Wrap before adding so large, finite steps cannot overflow the sum.
    if phase >= step - inset { phase - (step - inset) } else { phase + inset }
}

fn sample(arc: &[ArcSegment], distance: f64) -> PathPlacement {
    let index = arc.partition_point(|segment| segment.end <= distance).min(arc.len() - 1);
    let segment = &arc[index];
    let into = (distance - (segment.end - segment.length)).clamp(0.0, segment.length);
    let t = segment.curve.inv_arclen(into, ARC_ACCURACY);
    let at = segment.curve.eval(t);
    let direction = match segment.curve {
        PathSeg::Line(line) => line.p1 - line.p0,
        PathSeg::Quad(curve) => curve.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(curve) => curve.deriv().eval(t).to_vec2(),
    };
    let direction = if direction.hypot2() > MIN_LENGTH * MIN_LENGTH {
        direction
    } else {
        segment.curve.eval((t + 1e-5).min(1.0)) - segment.curve.eval((t - 1e-5).max(0.0))
    };
    PathPlacement { at, angle: direction.y.atan2(direction.x) }
}

/// An offset guide with separate subpaths. Positive distances follow the +90-degree normal.
/// The approximation uses a miter up to four offset widths, then a bevel at sharper corners.
pub fn offset_guide(path: &BezPath, distance: f64) -> BezPath {
    if !distance.is_finite() || !path.is_finite() || path.elements().len() > MAX_GUIDE_POINTS {
        return BezPath::new();
    }
    if distance == 0.0 {
        return path.clone();
    }
    let bounds = path.bounding_box();
    let extent = bounds.width().max(bounds.height());
    if !extent.is_finite() {
        return BezPath::new();
    }
    let tolerance = (extent / 16_384.0).max(0.1);
    let mut points = Vec::<Point>::new();
    let mut result = BezPath::new();
    let mut overflow = false;
    flatten(path.iter(), tolerance, |el| {
        if overflow {
            return;
        }
        match el {
            PathEl::MoveTo(at) => {
                append_offset(&mut result, &points, false, distance);
                points.clear();
                points.push(at);
            }
            PathEl::LineTo(at) => {
                if points.last().is_none_or(|previous| previous.distance(at) > MIN_LENGTH) {
                    points.push(at);
                }
            }
            PathEl::ClosePath => {
                if points.len() > 1 && points[0].distance(*points.last().unwrap_or(&points[0])) <= MIN_LENGTH {
                    points.pop();
                }
                append_offset(&mut result, &points, true, distance);
                points.clear();
            }
            _ => {}
        }
        overflow = result.elements().len() + 2 * points.len() > MAX_GUIDE_POINTS;
    });
    if overflow {
        return BezPath::new();
    }
    append_offset(&mut result, &points, false, distance);
    if result.is_finite() { result } else { BezPath::new() }
}

fn append_offset(result: &mut BezPath, points: &[Point], closed: bool, distance: f64) {
    if points.len() < 2 {
        return;
    }
    let normal = |a: Point, b: Point| {
        let d = b - a;
        Vec2::new(-d.y, d.x) / d.hypot()
    };
    let mut first = true;
    let mut point = |p: Point| {
        if first {
            result.move_to(p);
            first = false;
        } else {
            result.line_to(p);
        }
    };
    for (i, &at) in points.iter().enumerate() {
        let before = if i > 0 { Some(normal(points[i - 1], at)) } else { closed.then(|| normal(points[points.len() - 1], at)) };
        let after = points.get(i + 1).map(|&next| normal(at, next)).or_else(|| closed.then(|| normal(at, points[0])));
        match (before, after) {
            (Some(left), Some(right)) => {
                let denom = 1.0 + left.dot(right);
                let miter = (left + right) / denom;
                if denom > 1e-9 && miter.hypot2() <= 16.0 {
                    point(at + miter * distance);
                } else {
                    point(at + left * distance);
                    point(at + right * distance);
                }
            }
            (Some(n), None) | (None, Some(n)) => point(at + n * distance),
            _ => {}
        }
    }
    if closed {
        result.close_path();
    }
}

/// Makes a horizontal wave or zigzag guide within `left..right`. Frequency is in cycles across
/// that whole interval; a quarter-cycle is one cubic piece or one straight zigzag segment.
pub fn wave_guide(left: f64, right: f64, midline: f64, amplitude: f64, cycles: f64, zigzag: bool) -> BezPath {
    let mut guide = BezPath::new();
    let width = right - left;
    if ![left, right, width, midline, amplitude, cycles, midline + amplitude, midline - amplitude].iter().all(|v| v.is_finite())
        || width <= 0.0
        || cycles < 0.0
        || cycles * 4.0 > MAX_WAVE_PARTS as f64
    {
        return guide;
    }
    guide.move_to((left, midline));
    if amplitude == 0.0 || cycles == 0.0 {
        guide.line_to((right, midline));
        return guide;
    }
    let value = |cycle: f64| {
        if zigzag {
            let phase = cycle.rem_euclid(1.0);
            amplitude * (1.0 - 4.0 * (phase - 0.25).abs().min(1.0 - (phase - 0.25).abs()))
        } else {
            amplitude * (TAU * cycle).sin()
        }
    };
    let mut old = 0.0;
    let mut from = Point::new(left, midline);
    for part in 1..=(cycles * 4.0).ceil() as usize {
        let next = (part as f64 / 4.0).min(cycles);
        let to = Point::new(left + width * (next / cycles), midline + value(next));
        if zigzag {
            guide.line_to(to);
        } else {
            let dx = (to.x - from.x) / 3.0;
            let rise = amplitude * ((next - old) * TAU / 3.0);
            guide.curve_to(Point::new(from.x + dx, from.y + rise * (old * TAU).cos()), Point::new(to.x - dx, to.y - rise * (next * TAU).cos()), to);
        }
        old = next;
        from = to;
    }
    if guide.is_finite() { guide } else { BezPath::new() }
}

#[cfg(test)]
mod tests {
    use super::{PathSpacing, offset_guide, path_placements, wave_guide};
    use craft_geom::{BezPath, PathEl, Point, Rect, Shape};

    #[test]
    fn equal_arc_steps_cross_curves_without_jumping_between_subpaths() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        guide.quad_to((10.0, 10.0), (20.0, 0.0));
        guide.move_to((100.0, 0.0));
        guide.line_to((120.0, 0.0));
        let copies = path_placements(&guide, PathSpacing::Count(3), 0.0, 10);
        assert_eq!(copies.len(), 6);
        assert!(copies[..3].iter().all(|copy| copy.at.x < 20.0));
        assert!(copies[3..].iter().all(|copy| copy.at.x > 100.0));
        assert!((copies[1].at.x - 10.0).abs() < 1e-4 && copies[1].at.y > 0.0);
        assert!(copies[0].angle > 0.0 && copies[2].angle < 0.0);
    }

    #[test]
    fn offsets_follow_an_open_guide_and_keep_a_right_angle_join() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        guide.line_to((20.0, 0.0));
        guide.line_to((20.0, 20.0));
        let offset = offset_guide(&guide, 3.0);
        assert_eq!(
            offset.elements(),
            [PathEl::MoveTo(Point::new(0.0, 3.0)), PathEl::LineTo(Point::new(17.0, 3.0)), PathEl::LineTo(Point::new(17.0, 20.0))]
        );
    }

    #[test]
    fn wave_and_zigzag_reach_the_same_extrema_and_use_different_segments() {
        let smooth = wave_guide(0.0, 100.0, 20.0, 10.0, 1.0, false);
        let angular = wave_guide(0.0, 100.0, 20.0, 10.0, 1.0, true);
        for guide in [&smooth, &angular] {
            let bounds = guide.bounding_box();
            assert!((bounds.y0 - 10.0).abs() < 1e-8 && (bounds.y1 - 30.0).abs() < 1e-8);
            assert_eq!(bounds.x1, 100.0);
        }
        assert!(smooth.elements().iter().any(|el| matches!(el, PathEl::CurveTo(..))));
        assert!(angular.elements().iter().all(|el| !matches!(el, PathEl::CurveTo(..))));
    }

    #[test]
    fn closed_guides_dont_repeat_a_copy_at_the_seam() {
        let guide = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.01);
        let placed = path_placements(&guide, PathSpacing::Distance(10.0), 0.0, 200);
        assert_eq!(placed.len(), 4);
        assert_ne!(placed.first(), placed.last());
        assert_eq!(path_placements(&guide, PathSpacing::Count(usize::MAX), 0.0, 4).len(), 4);
    }
}
