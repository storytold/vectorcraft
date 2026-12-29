//! Guides and arc-length positions for path-based Repeaters.

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_radial::GuideWork;
use craft_geom::kurbo::{ParamCurve, ParamCurveArclen, ParamCurveDeriv, Shape, flatten, segments};
use craft_geom::{BezPath, PathEl, PathSeg, Point, Vec2};
use std::borrow::Cow;
use std::f64::consts::TAU;

const ARC_ACCURACY: f64 = 1e-4;
const MIN_LENGTH: f64 = 1e-9;
const MAX_GUIDE_POINTS: usize = 100_000;
const MAX_WAVE_PARTS: usize = 4096;

/// The part of a step count read as floating-point error. Turning a Repeater moves its measured
/// sizes by a few units in the last place, far below this.
pub(crate) const STEP_SLACK: f64 = 1e-9;

/// The rounding allowed in a position, as a part of its distance from the origin or along its guide.
/// It covers hundreds of thousands of units in the last place and stays far below any distance a drawing uses.
pub(crate) const POSITION_SLACK: f64 = 1e-10;

/// How far a size of `ratio` steps can miss a whole number of steps and still count as that number.
fn step_slack(ratio: f64) -> f64 {
    (ratio.abs() * STEP_SLACK).min(1e-3)
}

/// The whole steps that fit in a size of `ratio` steps. A size within [`STEP_SLACK`] of the next
/// whole number holds that many.
pub(crate) fn whole_steps(ratio: f64) -> f64 {
    (ratio + step_slack(ratio)).floor()
}

/// The steps that cover a size of `ratio` steps. A size within [`STEP_SLACK`] past a whole number
/// needs no more than that number.
pub(crate) fn covering_steps(ratio: f64) -> f64 {
    (ratio - step_slack(ratio)).ceil()
}

/// The whole number of steps nearest to `ratio`. Half a step rounds up, also when it is measured
/// [`STEP_SLACK`] short.
pub(crate) fn nearest_steps(ratio: f64) -> f64 {
    (ratio + step_slack(ratio)).round()
}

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
/// budget is full. `visit` charges each sampled candidate, rejected ones included, so sampling
/// stops at the work allowance; an exhausted allowance returns no layout rather than a partial one.
pub(crate) fn visit_path_guide<W: GuideWork>(
    guide: &BezPath,
    spacing: PathSpacing,
    shift: f64,
    work: &mut W,
    mut visit: impl FnMut(PathPlacement, &mut W) -> Option<bool>,
) -> Option<bool> {
    work.charge(guide.elements().len())?;
    let mut more = true;
    visit_path_placements(guide, spacing, shift, |at| {
        more = visit(at, work)?;
        Some(more)
    })?;
    Some(more)
}

/// A guide over the path complexity limit must be distinguished from a valid empty guide.
pub(crate) fn checked_path_placements(path: &BezPath, spacing: PathSpacing, shift: f64, limit: usize) -> Option<Vec<PathPlacement>> {
    if limit == 0 {
        return valid_guide(path, shift).then(Vec::new);
    }
    let mut placed = Vec::new();
    visit_path_placements(path, spacing, shift, |at| {
        placed.push(at);
        Some(placed.len() < limit)
    })?;
    Some(placed)
}

fn valid_guide(path: &BezPath, shift: f64) -> bool {
    shift.is_finite() && path.is_finite() && path.elements().len() <= MAX_GUIDE_POINTS
}

/// `path` with a move before each drawing element that directly follows a close. kurbo starts
/// such an element at the closed subpath's first point without a `MoveTo`, so the guide splits
/// there as it does at an explicit move.
fn explicit_starts(path: &BezPath) -> Cow<'_, BezPath> {
    let elements = path.elements();
    if !elements.windows(2).any(|pair| matches!(pair, [PathEl::ClosePath, next] if !matches!(next, PathEl::MoveTo(_)))) {
        return Cow::Borrowed(path);
    }
    let mut out = BezPath::new();
    let mut start = None;
    let mut after_close = false;
    for &element in elements {
        match element {
            PathEl::MoveTo(at) => start = Some(at),
            PathEl::ClosePath => {}
            _ if after_close => {
                if let Some(at) = start {
                    out.move_to(at);
                }
            }
            _ => {}
        }
        after_close = matches!(element, PathEl::ClosePath);
        out.push(element);
    }
    Cow::Owned(out)
}

/// Sample the placements one at a time, in the order [`path_placements`] returns them, until
/// `place` returns `Some(false)` or the guide ends. `None` from `place`, or a guide over the
/// complexity limit, gives `None`.
pub(crate) fn visit_path_placements(
    path: &BezPath,
    spacing: PathSpacing,
    shift: f64,
    mut place: impl FnMut(PathPlacement) -> Option<bool>,
) -> Option<()> {
    if !valid_guide(path, shift) {
        return None;
    }
    let path = explicit_starts(path);
    let mut remaining = path.elements();
    while !remaining.is_empty() {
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
        let mut add = |distance: f64| {
            // A closed guide ends where it starts, so a distance that misses its end only by rounding is 0.
            let wraps = closed && arc.last().is_some_and(|last| length - distance <= node_slack(last, distance));
            place(sample(&arc, if wraps { 0.0 } else { distance }))
        };
        match spacing {
            PathSpacing::Distance(step) if step.is_finite() && step > MIN_LENGTH && closed => {
                // Shift the unshifted positions around the seam, so Shift never drops a copy.
                let phase = shift.rem_euclid(length);
                for i in 0..covering_steps(length / step) as usize {
                    let distance = i as f64 * step + phase;
                    if !add(if distance >= length { distance - length } else { distance })? {
                        return Some(());
                    }
                }
            }
            PathSpacing::Distance(step) if step.is_finite() && step > MIN_LENGTH => {
                // Both ends take a copy when the guide holds a whole number of steps, so a distance
                // that misses an end only by rounding still counts as reaching it.
                let slack = step_slack(length / step) * step;
                let rest = length % step;
                let inset = if step - rest <= slack { 0.0 } else { rest / 2.0 };
                let start = shifted_start(inset, shift, step, slack);
                for i in 0usize.. {
                    let distance = start + i as f64 * step;
                    if distance > length + slack {
                        break;
                    }
                    if !add(distance.min(length))? {
                        return Some(());
                    }
                }
            }
            PathSpacing::Count(count) if count > 0 && closed => {
                // As for distances: shift every position around the seam, keeping the copy order.
                let step = length / count as f64;
                let phase = shift.rem_euclid(length);
                for i in 0..count {
                    let distance = i as f64 * step + phase;
                    if !add(if distance >= length { distance - length } else { distance })? {
                        return Some(());
                    }
                }
            }
            PathSpacing::Count(count) if count > 0 => {
                let step = length / count as f64;
                let start = shifted_start(step / 2.0, shift, step, 0.0);
                for i in 0..count {
                    if !add((start + i as f64 * step).min(length))? {
                        return Some(());
                    }
                }
            }
            PathSpacing::Nodes { segment_centers } => {
                let positions = arc.iter().flat_map(|seg| {
                    let start = seg.end - seg.length;
                    [Some(start), segment_centers.then_some(start + seg.length / 2.0)].into_iter().flatten()
                });
                for distance in positions.chain((!closed).then_some(length)) {
                    if !add(distance)? {
                        return Some(());
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// The first position at or after the guide's start. One that falls within `slack` before the start
/// sits on it.
fn shifted_start(inset: f64, shift: f64, step: f64, slack: f64) -> f64 {
    let phase = shift.rem_euclid(step);
    // Wrap before adding so large, finite steps cannot overflow the sum.
    if phase >= step - inset - slack { (phase - (step - inset)).max(0.0) } else { phase + inset }
}

#[cfg(test)]
thread_local! {
    pub(crate) static SAMPLED_PLACEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far a `distance` along a guide can miss a node of `segment` by rounding. It is a quarter of the
/// segment at most, so that a short segment keeps its nodes and its middle.
fn node_slack(segment: &ArcSegment, distance: f64) -> f64 {
    (distance * POSITION_SLACK).min(segment.length / 4.0)
}

fn sample(arc: &[ArcSegment], distance: f64) -> PathPlacement {
    #[cfg(test)]
    SAMPLED_PLACEMENTS.with(|n| n.set(n.get() + 1));
    // A distance that misses a node only by rounding sits on it, at the start of the next segment. The
    // inverse is far coarser than that.
    let index = arc.partition_point(|segment| segment.end <= distance + node_slack(segment, distance)).min(arc.len() - 1);
    let segment = &arc[index];
    let slack = node_slack(segment, distance);
    let into = (distance - (segment.end - segment.length)).clamp(0.0, segment.length);
    let t = if into <= slack {
        0.0
    } else if segment.length - into <= slack {
        1.0
    } else {
        segment.curve.inv_arclen(into, ARC_ACCURACY)
    };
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
    flatten(explicit_starts(path).iter(), tolerance, |el| {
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
    use super::{ArcSegment, PathSpacing, covering_steps, nearest_steps, offset_guide, path_placements, sample, wave_guide, whole_steps};
    use craft_geom::kurbo::{Line, PathSeg};
    use craft_geom::{BezPath, PathEl, Point, Rect, Shape};

    #[test]
    fn step_counts_match_decimal_sizes_with_and_without_rounding_error() {
        // Sizes and steps in ten-thousandths of a point, so whole numbers give the exact counts.
        for step in (7_u64..200_000).step_by(997) {
            let multiples = (1..=40).flat_map(|n| [step * n - 1, step * n, step * n + 1]);
            for size in (1..10_000_000).step_by(99_991).chain(multiples) {
                for error in [1.0 - 1e-12, 1.0, 1.0 + 1e-12] {
                    let ratio = (size as f64 / 1e4) * error / (step as f64 / 1e4);
                    let counts = (whole_steps(ratio), covering_steps(ratio), nearest_steps(ratio));
                    let exact = ((size / step) as f64, size.div_ceil(step) as f64, ((2 * size + step) / (2 * step)) as f64);
                    assert_eq!(counts, exact, "{size} in steps of {step}, off by a factor of {error}");
                }
            }
        }
    }

    #[test]
    fn guides_that_hold_a_whole_number_of_steps_keep_every_copy_through_rounding() {
        let spacing = PathSpacing::Distance(12.5);
        for error in [-1e-11, 0.0, 1e-11] {
            let mut line = BezPath::new();
            line.move_to((0.0, 0.0));
            line.line_to((100.0 + error, 0.0));
            // A copy at each end and seven between them.
            for shift in [0.0, 12.5, -1e-12, 1e-12] {
                let copies = path_placements(&line, spacing, shift, 100);
                assert_eq!(copies.len(), 9, "off by {error}, shift {shift}");
                assert!(copies.iter().enumerate().all(|(i, copy)| (copy.at.x - 12.5 * i as f64).abs() < 1e-9));
            }
            // A closed guide has no second copy at its seam.
            let ring = Rect::new(0.0, 0.0, 100.0 + error, 50.0).to_path(0.1);
            assert_eq!(path_placements(&ring, spacing, 0.0, 100).len(), 24, "off by {error}");
        }
    }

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

    /// A triangle from (0,0), then a line to (20,0) drawn after the close. With `explicit`, a move
    /// to (0,0) starts the line; without it, the line starts there with no move.
    fn triangle_then_line(explicit: bool) -> BezPath {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        guide.line_to((10.0, 0.0));
        guide.line_to((10.0, 10.0));
        guide.close_path();
        if explicit {
            guide.move_to((0.0, 0.0));
        }
        guide.line_to((20.0, 0.0));
        guide
    }

    #[test]
    fn a_line_after_a_close_is_its_own_guide_without_a_move() {
        let implicit = path_placements(&triangle_then_line(false), PathSpacing::Count(1), 0.0, 100);
        assert_eq!(implicit, path_placements(&triangle_then_line(true), PathSpacing::Count(1), 0.0, 100));
        assert_eq!(implicit.len(), 2);
        assert!(implicit[1].at.distance(Point::new(10.0, 0.0)) < 1e-9, "the open line's copy is at {:?}", implicit[1].at);
    }

    #[test]
    fn an_offset_keeps_a_line_drawn_after_a_close_without_a_move() {
        let implicit = offset_guide(&triangle_then_line(false), 3.0);
        assert_eq!(implicit, offset_guide(&triangle_then_line(true), 3.0));
        assert_eq!(
            &implicit.elements()[implicit.elements().len() - 2..],
            [PathEl::MoveTo(Point::new(0.0, 3.0)), PathEl::LineTo(Point::new(20.0, 3.0))]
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

    #[test]
    fn a_shift_on_a_closed_guide_wraps_copies_around_the_seam() {
        // A 25 pt perimeter: unshifted copies at 0, 10 and 20 pt; an 8 pt shift puts the third at 3 pt.
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        guide.line_to((10.0, 0.0));
        guide.line_to((10.0, 2.5));
        guide.line_to((0.0, 2.5));
        guide.close_path();
        let at = |shift: f64| path_placements(&guide, PathSpacing::Distance(10.0), shift, 200).iter().map(|p| p.at).collect::<Vec<_>>();
        assert_eq!(at(0.0).len(), 3);
        let shifted = at(8.0);
        assert_eq!(shifted.len(), 3, "{shifted:?}");
        for (got, want) in shifted.iter().zip([Point::new(8.0, 0.0), Point::new(4.5, 2.5), Point::new(3.0, 0.0)]) {
            assert!(got.distance(want) < 1e-6, "{shifted:?}");
        }
        // A shift of a whole perimeter places the copies where no shift does, with none doubled at the seam.
        let whole = at(25.0);
        assert_eq!(whole.len(), 3);
        for (got, want) in whole.iter().zip(at(0.0)) {
            assert!(got.distance(want) < 1e-6, "{whole:?}");
        }
    }

    #[test]
    fn a_distance_short_of_a_node_by_rounding_is_at_the_node() {
        let line = |from: (f64, f64), to: (f64, f64), start: f64| {
            let (from, to) = (Point::from(from), Point::from(to));
            let length = from.distance(to);
            ArcSegment { curve: PathSeg::Line(Line::new(from, to)), length, end: start + length }
        };
        let corner = [line((0.0, 0.0), (10.0, 0.0), 0.0), line((10.0, 0.0), (10.0, 10.0), 10.0)];
        for distance in [10.0 - 1e-12, 10.0, 10.0 + 1e-12] {
            let place = sample(&corner, distance);
            assert_eq!(place.at, Point::new(10.0, 0.0), "{distance:?}");
            // A corner takes the direction of the segment it starts.
            assert_eq!(place.angle, std::f64::consts::FRAC_PI_2, "{distance:?}");
        }
        assert_eq!(sample(&corner, 20.0 - 1e-12).at, Point::new(10.0, 10.0));
        // A segment shorter than the rounding keeps its nodes and its middle.
        let length = 2.0_f64.powi(-17);
        let short = [line((0.0, 0.0), (1e6, 0.0), 0.0), line((1e6, 0.0), (1e6, length), 1e6)];
        for part in [0.0, 0.5, 1.0] {
            assert_eq!(sample(&short, 1e6 + length * part).at, Point::new(1e6, length * part), "{part}");
        }
        // Positions closer together than a small part of a long segment stay apart.
        let long = [line((0.0, 0.0), (1e8, 0.0), 0.0)];
        for distance in [0.0, 0.01, 0.02, 0.1] {
            assert!((sample(&long, distance).at.x - distance).abs() < 1e-6, "{distance}");
        }
    }

    #[test]
    fn a_distance_short_of_a_closed_guides_seam_by_rounding_is_at_its_start() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        for corner in [(10.0, 0.0), (10.0, 10.0), (0.0, 10.0)] {
            guide.line_to(corner);
        }
        guide.close_path();
        for spacing in [PathSpacing::Count(4), PathSpacing::Distance(10.0)] {
            let exact = path_placements(&guide, spacing, 0.0, 10);
            assert_eq!(exact.len(), 4);
            // The shift wraps the first copy to just before the seam.
            for (got, want) in path_placements(&guide, spacing, -1e-12, 10).iter().zip(&exact) {
                assert_eq!((got.at, got.angle), (want.at, want.angle));
            }
        }
    }

    #[test]
    fn a_shift_on_a_closed_fixed_count_guide_keeps_the_copy_order() {
        // A 100 pt perimeter with four copies: a 30 pt shift starts at 30 pt and wraps the last to 5 pt.
        let guide = Rect::new(0.0, 0.0, 25.0, 25.0).to_path(0.01);
        let at = path_placements(&guide, PathSpacing::Count(4), 30.0, 10).iter().map(|p| p.at).collect::<Vec<_>>();
        assert_eq!(at.len(), 4);
        for (got, want) in at.iter().zip([Point::new(25.0, 5.0), Point::new(20.0, 25.0), Point::new(0.0, 20.0), Point::new(5.0, 0.0)]) {
            assert!(got.distance(want) < 1e-6, "{at:?}");
        }
    }
}
