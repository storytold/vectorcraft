//! Bounded guide generation for the Repeater's radial layouts.

use std::f64::consts::{PI, TAU};

use kurbo::{BezPath, Point, Vec2};

use crate::repeater_path::{covering_steps, whole_steps};

const MAX_GUIDE_POINTS: usize = 16_384;
const MAX_SUNFLOWER_CANDIDATES: usize = 16 * MAX_GUIDE_POINTS;
const STEPS_PER_TURN: usize = 64;

/// The work allowance that guide construction and its visitors draw from.
pub(crate) trait GuideWork {
    /// The work left.
    fn left(&self) -> usize;
    /// Take `amount` from the allowance, or `None` when it has run out.
    fn charge(&mut self, amount: usize) -> Option<()>;
}

impl GuideWork for usize {
    fn left(&self) -> usize {
        *self
    }

    fn charge(&mut self, amount: usize) -> Option<()> {
        *self = self.checked_sub(amount)?;
        Some(())
    }
}

#[derive(Clone, Copy)]
pub struct RadialExtent {
    pub center: Point,
    pub inner: f64,
    pub outer: f64,
    pub rotation: f64,
}

impl RadialExtent {
    fn is_valid(self) -> bool {
        self.is_finite() && self.inner >= 0.0 && self.outer > self.inner
    }

    /// Every number is finite, whether or not the radii leave any span between them.
    fn is_finite(self) -> bool {
        self.center.x.is_finite()
            && self.center.y.is_finite()
            && self.inner.is_finite()
            && self.outer.is_finite()
            && self.rotation.is_finite()
            && (self.center.x.abs().max(self.center.y.abs()) + self.outer).is_finite()
    }

    fn at(self, radius: f64, angle: f64) -> Point {
        let (sin, cos) = (self.rotation.rem_euclid(TAU) + angle).sin_cos();
        self.center + Vec2::new(radius * cos, radius * sin)
    }
}

#[derive(Clone, Copy)]
pub enum RingSpacing {
    Gap(f64),
    Count(usize),
}

/// Collect closed concentric guides. Returns `None` if their construction exceeds the guide budget.
pub fn concentric_guides(extent: RadialExtent, spacing: RingSpacing, shift: f64) -> Option<Vec<BezPath>> {
    let mut guides = Vec::new();
    let mut work = MAX_GUIDE_POINTS;
    visit_concentric_guides(extent, spacing, shift, &mut work, |guide, _| {
        guides.push(guide);
        Some(true)
    })?;
    Some(guides)
}

/// Visit one closed ring at a time. Each ring's seam advances by `shift` radians.
pub(crate) fn visit_concentric_guides<W: GuideWork>(
    extent: RadialExtent,
    spacing: RingSpacing,
    shift: f64,
    work: &mut W,
    mut visit: impl FnMut(BezPath, &mut W) -> Option<bool>,
) -> Option<()> {
    if !extent.is_valid() || !shift.is_finite() {
        return Some(());
    }
    let span = extent.outer - extent.inner;
    let count = match spacing {
        RingSpacing::Gap(gap) if gap.is_finite() && gap > 0.0 => (whole_steps(span / gap) as usize).saturating_add(1),
        RingSpacing::Count(count) => count,
        RingSpacing::Gap(_) => return Some(()),
    };
    let rotation = extent.rotation.rem_euclid(TAU);
    let shift = shift.rem_euclid(TAU);
    for index in 0..count {
        let radius = match spacing {
            // The last ring can pass the outer radius only by rounding.
            RingSpacing::Gap(gap) => (extent.inner + index as f64 * gap).min(extent.outer),
            RingSpacing::Count(_) if count > 1 && index == count - 1 => extent.outer,
            RingSpacing::Count(_) => extent.inner + span * (index as f64 / count.saturating_sub(1).max(1) as f64),
        };
        let radius = if radius == 0.0 && count == 1 { extent.outer } else { radius };
        if radius <= 0.0 || radius > extent.outer {
            continue;
        }
        // A move, four quarter-circle cubics and a close.
        work.charge(6)?;
        let path = circle_guide(extent.center, radius, rotation + index as f64 * shift);
        if !path.is_finite() {
            return None;
        }
        if !visit(path, work)? {
            break;
        }
    }
    Some(())
}

fn circle_guide(center: Point, radius: f64, seam: f64) -> BezPath {
    // The tangent handles are 4/3 tan(π/8) times the radius. The maximum
    // radial error is less than 0.000273 radii.
    const HANDLE: f64 = 0.552_284_749_830_793_4;
    let (sin, cos) = seam.sin_cos();
    let x = Vec2::new(radius * cos, radius * sin);
    let y = Vec2::new(-x.y, x.x);
    let quadrants = [x, y, -x, -y, x];
    let mut path = BezPath::new();
    path.move_to(center + x);
    for pair in quadrants.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        path.curve_to((center + from) + to * HANDLE, (center + to) + from * HANDLE, center + to);
    }
    path.close_path();
    path
}

#[derive(Clone, Copy)]
pub struct SpiralSpec {
    pub gap: f64,
    pub decay: f64,
    pub clockwise: bool,
    pub reversed: bool,
}

impl SpiralSpec {
    fn directions(self, extent: RadialExtent) -> Option<(f64, f64)> {
        if !extent.is_valid() || !self.gap.is_finite() || self.gap <= 0.0 || !self.decay.is_finite() {
            return None;
        }
        let direction = if self.clockwise { 1.0 } else { -1.0 };
        Some(((extent.outer - extent.inner) / self.gap, direction))
    }
}

/// Emit a continuous spiral. A closed normalized shape, when supplied, defines the outline of each revolution.
/// Returns `None` if the requested spiral exceeds the guide budget.
pub fn spiral_guide(extent: RadialExtent, spec: SpiralSpec, outline: &[Point]) -> Option<BezPath> {
    let mut work = MAX_GUIDE_POINTS;
    checked_spiral_guide(extent, spec, outline, &mut work)
}

pub(crate) fn checked_spiral_guide(extent: RadialExtent, spec: SpiralSpec, outline: &[Point], work: &mut impl GuideWork) -> Option<BezPath> {
    let Some((turns, direction)) = spec.directions(extent) else {
        return Some(BezPath::new());
    };
    let steps = guide_steps(turns * STEPS_PER_TURN as f64, 1)?;
    let normalized = outline.len() >= 3 && outline.iter().all(|point| point.x.hypot(point.y) <= 1.0);
    if !normalized {
        work.charge(steps + 1)?;
        return Some(guide((0..=steps).map(|step| {
            let step = if spec.reversed { steps - step } else { step };
            let progress = step as f64 / steps as f64;
            extent.at(radial_at(extent, progress, spec.decay), direction * TAU * turns * progress)
        })));
    }

    let limit = work.left().min(MAX_GUIDE_POINTS);
    let sides = outline.len();
    let end_vertex = turns * sides as f64;
    if steps >= limit || end_vertex.floor() >= limit as f64 {
        return None;
    }
    let (sin, cos) = extent.rotation.rem_euclid(TAU).sin_cos();
    let mut points = Vec::new();
    let mut add_point = |progress, point: Point| {
        if points.len() == MAX_GUIDE_POINTS {
            return None;
        }
        work.charge(1)?;
        let radius = radial_at(extent, progress, spec.decay);
        points.push(extent.center + Vec2::new(radius * (point.x * cos - point.y * sin), radius * (point.x * sin + point.y * cos)));
        Some(())
    };
    let mut vertices = (1..=end_vertex.floor() as usize)
        .map(|index| {
            let side = index % sides;
            let side = if spec.clockwise { side } else { (sides - side) % sides };
            (index as f64 / end_vertex, outline[side])
        })
        .peekable();
    // Merge regular samples and reached vertices in radial order. Prefer the
    // exact vertex at a coincidence, using the regular progress at the endpoint.
    const PHASE_EPSILON: f64 = 4.0 * f64::EPSILON;
    for step in 0..=steps {
        let progress = step as f64 / steps as f64;
        while let Some((at, point)) = vertices.next_if(|&(at, _)| at < progress - PHASE_EPSILON) {
            add_point(at, point)?;
        }
        let point = vertices
            .next_if(|&(at, _)| (at - progress).abs() <= PHASE_EPSILON)
            .map_or_else(|| point_on_outline(outline, direction * turns * progress), |(_, point)| point);
        add_point(progress, point)?;
    }
    if spec.reversed {
        points.reverse();
    }
    Some(guide(points))
}

#[derive(Clone, Copy)]
pub struct PolygonalSpec {
    pub spiral: SpiralSpec,
    pub sides: usize,
    pub bending: f64,
    pub spinning: f64,
    pub corner: f64,
}

/// Draw an open polygonal spiral, with optional quadratic sides and rounded joins.
/// Returns `None` if the requested spiral exceeds the guide budget or has a point that is not finite.
pub fn polygonal_guide(extent: RadialExtent, spec: PolygonalSpec) -> Option<BezPath> {
    let mut work = MAX_GUIDE_POINTS;
    checked_polygonal_guide(extent, spec, &mut work)
}

pub(crate) fn checked_polygonal_guide(extent: RadialExtent, spec: PolygonalSpec, work: &mut impl GuideWork) -> Option<BezPath> {
    if !(spec.bending.is_finite() && spec.spinning.is_finite() && spec.corner.is_finite()) {
        return Some(BezPath::new());
    }
    let sides = spec.sides.clamp(3, 128);
    let Some((turns, direction)) = spec.spiral.directions(extent) else {
        return Some(BezPath::new());
    };
    let end_step = turns * sides as f64;
    let steps = guide_steps(end_step, 1)?;
    let round = spec.corner.clamp(0.0, 0.5);
    let elements = if round > 0.0 { 2 * steps } else { steps + 1 };
    if elements > MAX_GUIDE_POINTS {
        return None;
    }
    work.charge(elements)?;
    let step_angle = direction * TAU / sides as f64;
    let spinning = spec.spinning.clamp(-TAU, TAU);
    let points: Vec<_> = (0..=steps)
        .map(|step| {
            let step = if spec.spiral.reversed { steps - step } else { step };
            // Only the last edge may be fractional. Give the endpoint full radial progress
            // even if the turn count underflows for an extreme gap.
            let progress = if step == steps { 1.0 } else { step as f64 / end_step.max(1.0) };
            let radius = radial_at(extent, progress, spec.spiral.decay);
            let angle = step_angle * (step as f64).min(end_step) + spinning * progress;
            extent.at(radius, angle)
        })
        .collect();
    // A reversed spiral walks each side the other way, so its bend changes sign to keep the
    // curve on the same side of the guide.
    let bend = spec.bending.clamp(-1.0, 1.0) * if spec.spiral.reversed { -0.5 } else { 0.5 };
    let mut path = BezPath::new();
    path.move_to(points[0]);
    for (edge, pair) in points.windows(2).enumerate() {
        let end = pair[1];
        let trim = round > 0.0 && edge + 2 < points.len();
        let approach = if trim { end.lerp(pair[0], round) } else { end };
        let leave = if edge == 0 { pair[0] } else { pair[0].lerp(end, round) };
        if bend == 0.0 {
            path.line_to(approach);
        } else {
            let direction = approach - leave;
            let control = leave.lerp(approach, 0.5) + Vec2::new(-direction.y, direction.x) * bend;
            path.quad_to(control, approach);
        }
        if trim {
            path.quad_to(end, end.lerp(points[edge + 2], round));
        }
    }
    // The control point of a bent side can overflow where both ends of the side are finite.
    path.is_finite().then_some(path)
}

/// Draw equally spaced arms, curving through `twirl` radians as they move away from the center.
/// Returns no arms when the inner radius is at or past the outer one, and `None` if a number is not
/// finite, the inner radius is negative or the arms exceed the guide budget.
pub fn swirling_guides(extent: RadialExtent, arms: usize, twirl: f64, stretch: f64) -> Option<Vec<BezPath>> {
    let mut work = MAX_GUIDE_POINTS;
    let mut guides = Vec::new();
    visit_swirling_guides(extent, arms, twirl, stretch, &mut work, |guide, _| {
        guides.push(guide);
        Some(true)
    })?;
    Some(guides)
}

pub(crate) fn visit_swirling_guides<W: GuideWork>(
    extent: RadialExtent,
    arms: usize,
    twirl: f64,
    stretch: f64,
    work: &mut W,
    mut visit: impl FnMut(BezPath, &mut W) -> Option<bool>,
) -> Option<()> {
    if !extent.is_finite() || extent.inner < 0.0 || !twirl.is_finite() || !stretch.is_finite() {
        return None;
    }
    // An inner radius at or past the outer one leaves no span for an arm.
    if !extent.is_valid() {
        return Some(());
    }
    let steps = guide_steps(twirl.abs() / TAU * STEPS_PER_TURN as f64, 16)?;
    for arm in 0..arms {
        work.charge(steps + 1)?;
        let angle = TAU * arm as f64 / arms as f64;
        let path = guide((0..=steps).map(|step| {
            let progress = step as f64 / steps as f64;
            let radius = radial_at(extent, progress, stretch);
            extent.at(radius, angle + twirl * progress)
        }));
        if !visit(path, work)? {
            break;
        }
    }
    Some(())
}

fn guide_steps(steps: f64, minimum: usize) -> Option<usize> {
    let steps = covering_steps(steps);
    (steps < MAX_GUIDE_POINTS as f64).then(|| (steps as usize).max(minimum))
}

/// Fill the radial extent using a golden-angle sequence with a configurable radial density.
pub fn sunflower_positions(extent: RadialExtent, count: usize, density: f64) -> Vec<Point> {
    sunflower_positions_in(extent, count, density, |_| true)
}

/// Fill an accepted part of the disk while keeping the requested radial density.
/// If the requested distribution misses the filled area, sample evenly over the disk
/// and select accepted points by radial rank to apply the density.
pub fn sunflower_positions_in(extent: RadialExtent, count: usize, density: f64, mut keep: impl FnMut(Point) -> bool) -> Vec<Point> {
    sunflower_select(extent, count, density, |_, point| keep(point).then_some(point))
}

/// As [`sunflower_positions_in`], but `accept` turns each accepted point into the value the
/// selection returns, so a caller can keep what it computed while testing a point. `accept` also
/// takes the point's index in its round of candidates, rejected ones counted.
pub(crate) fn sunflower_select<T>(extent: RadialExtent, count: usize, density: f64, mut accept: impl FnMut(usize, Point) -> Option<T>) -> Vec<T> {
    if !extent.is_valid() || !density.is_finite() {
        return Vec::new();
    }
    let count = count.min(MAX_GUIDE_POINTS);
    if count == 0 {
        return Vec::new();
    }
    let golden_angle = PI * (3.0 - 5.0_f64.sqrt());
    let density = density.clamp(0.125, 8.0);
    let mut exponent = 0.5 / density;
    let desired_pool = (count as f64 * density.max(1.0).sqrt()).ceil() as usize;
    let mut candidate_count = count;
    let mut remaining = MAX_SUNFLOWER_CANDIDATES;
    let mut best = Vec::new();
    let mut first = true;
    while remaining > 0 {
        let accepted: Vec<_> = (0..candidate_count)
            .filter_map(|index| {
                let progress = ((index as f64 + 0.5) / candidate_count as f64).powf(exponent);
                accept(index, extent.at(extent.inner + (extent.outer - extent.inner) * progress, index as f64 * golden_angle))
            })
            .collect();
        if first && accepted.len() == count {
            return accepted;
        }
        if !first && accepted.len() >= desired_pool {
            return select_radial_ranks(accepted, count, density);
        }
        if accepted.len() > best.len() {
            best = accepted;
        }
        remaining -= candidate_count;
        candidate_count = (candidate_count * 2).min(remaining);
        exponent = 0.5;
        first = false;
    }
    select_radial_ranks(best, count, density)
}

fn select_radial_ranks<T>(points: Vec<T>, count: usize, density: f64) -> Vec<T> {
    if points.len() <= count {
        return points;
    }
    let mut first_available = 0;
    // The ranks rise strictly, so the selection keeps the points' order.
    let ranks: Vec<usize> = (0..count)
        .map(|index| {
            let fraction = ((index as f64 + 0.5) / count as f64).powf(1.0 / density);
            let last_available = points.len() - (count - index);
            let rank = ((fraction * points.len() as f64) as usize).clamp(first_available, last_available);
            first_available = rank + 1;
            rank
        })
        .collect();
    let mut ranks = ranks.into_iter().peekable();
    points.into_iter().enumerate().filter_map(|(at, point)| ranks.next_if_eq(&at).map(|_| point)).collect()
}

fn radial_at(extent: RadialExtent, progress: f64, decay: f64) -> f64 {
    let exponent = 2.0_f64.powf(decay.clamp(-4.0, 4.0));
    extent.inner + (extent.outer - extent.inner) * progress.powf(exponent)
}

fn point_on_outline(outline: &[Point], phase: f64) -> Point {
    let position = phase.rem_euclid(1.0) * outline.len() as f64;
    let index = position.floor() as usize;
    let start = outline[index % outline.len()];
    let end = outline[(index + 1) % outline.len()];
    start.lerp(end, position.fract())
}

fn guide(points: impl IntoIterator<Item = Point>) -> BezPath {
    let mut path = BezPath::new();
    let mut points = points.into_iter();
    if let Some(first) = points.next() {
        path.move_to(first);
        for point in points {
            path.line_to(point);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{ParamCurve, PathEl};

    const EXTENT: RadialExtent = RadialExtent { center: Point::ZERO, inner: 10.0, outer: 50.0, rotation: 0.0 };
    const SPIRAL: SpiralSpec = SpiralSpec { gap: 20.0, decay: 0.0, clockwise: true, reversed: false };

    #[test]
    fn concentric_rings_close_and_shift_the_seam() {
        let rings = concentric_guides(EXTENT, RingSpacing::Count(3), PI / 2.0).unwrap();
        assert_eq!(rings.len(), 3);
        assert_eq!(rings[0].elements().first(), Some(&PathEl::MoveTo(Point::new(10.0, 0.0))));
        assert!(rings.iter().all(|ring| ring.elements().last() == Some(&PathEl::ClosePath)));
        let Some(PathEl::MoveTo(second)) = rings[1].elements().first() else { panic!("missing second ring") };
        assert!(second.distance(Point::new(0.0, 30.0)) < 1e-9);
        let segments: Vec<_> = rings[1].segments().collect();
        assert_eq!(segments.last().unwrap().eval(1.0), *second);
        assert!(segments.iter().all(|segment| matches!(segment, kurbo::PathSeg::Cubic(_))));
        for segment in segments {
            for i in 0..=32 {
                assert!((segment.eval(f64::from(i) / 32.0).distance(EXTENT.center) / 30.0 - 1.0).abs() < 0.000273);
            }
        }
    }

    #[test]
    fn spiral_uses_both_radii_and_can_reverse_its_direction() {
        let forward = spiral_guide(EXTENT, SPIRAL, &[]).unwrap();
        let reverse = spiral_guide(EXTENT, SpiralSpec { reversed: true, ..SPIRAL }, &[]).unwrap();
        assert_eq!(forward.elements().len(), 129);
        assert_eq!(forward.elements().first(), Some(&PathEl::MoveTo(Point::new(10.0, 0.0))));
        let Some(PathEl::LineTo(last)) = forward.elements().last() else { panic!("missing spiral endpoint") };
        assert!(last.distance(Point::new(50.0, 0.0)) < 1e-9);
        assert_eq!(reverse.elements().first(), Some(&PathEl::MoveTo(*last)));
    }

    #[test]
    fn rounding_error_in_the_radius_keeps_the_rings_and_spiral_steps() {
        for error in [-1e-11, 0.0, 1e-11] {
            let extent = RadialExtent { outer: EXTENT.outer + error, ..EXTENT };
            let rings = concentric_guides(extent, RingSpacing::Gap(20.0), 0.0).unwrap();
            assert_eq!(rings.len(), 3, "off by {error}");
            assert_eq!(spiral_guide(extent, SPIRAL, &[]).unwrap().elements().len(), 129, "off by {error}");
            let polygon = PolygonalSpec { spiral: SPIRAL, sides: 4, bending: 0.0, spinning: 0.0, corner: 0.0 };
            assert_eq!(polygonal_guide(extent, polygon).unwrap().elements().len(), 9, "off by {error}");
        }
    }

    #[test]
    fn spirals_keep_wide_gap_angles_and_refuse_excess_complexity() {
        let span = EXTENT.outer - EXTENT.inner;
        let spiral = SpiralSpec { gap: span * 256.0, ..SPIRAL };
        let polygon = PolygonalSpec { spiral, sides: 4, bending: 0.0, spinning: 0.0, corner: 0.0 };
        for path in [spiral_guide(EXTENT, spiral, &[]).unwrap(), polygonal_guide(EXTENT, polygon).unwrap()] {
            let Some(PathEl::LineTo(end)) = path.elements().last() else { panic!("missing partial turn") };
            assert!(end.distance(EXTENT.at(EXTENT.outer, TAU / 256.0)) < 1e-9);
        }

        let spiral = SpiralSpec { gap: span / 300.0, ..SPIRAL };
        let shape = [Point::new(0.0, 1.0), Point::new(-1.0, 0.0), Point::new(1.0, 0.0)];
        assert!(spiral_guide(EXTENT, spiral, &[]).is_none());
        assert!(spiral_guide(EXTENT, spiral, &shape).is_none());
        assert!(polygonal_guide(EXTENT, PolygonalSpec { spiral, sides: 128, ..polygon }).is_none());
        assert!(polygonal_guide(EXTENT, PolygonalSpec { spiral, ..polygon }).is_some());
        let many_sides = PolygonalSpec { spiral: SpiralSpec { gap: span / 80.0, ..spiral }, sides: 128, ..polygon };
        assert!(polygonal_guide(EXTENT, many_sides).is_some());
        assert!(polygonal_guide(EXTENT, PolygonalSpec { corner: 0.2, ..many_sides }).is_none());
    }

    fn line_points(path: BezPath) -> Vec<Point> {
        path.elements()
            .iter()
            .map(|element| match *element {
                PathEl::MoveTo(point) | PathEl::LineTo(point) => point,
                _ => panic!("expected a straight guide segment"),
            })
            .collect()
    }

    #[test]
    fn shaped_spiral_merges_vertices_with_samples_and_keeps_its_partial_endpoint() {
        let shape = [Point::new(0.0, 1.0), Point::new(-1.0, 0.0), Point::new(1.0, 0.0)];
        let turns = 1.25;
        let spec = SpiralSpec { gap: 32.0, decay: 1.0, clockwise: false, ..SPIRAL };
        let forward = line_points(spiral_guide(EXTENT, spec, &shape).unwrap());
        // The first two vertices fall between samples. The full turn coincides
        // with a regular sample, and the next vertex is beyond the endpoint.
        assert_eq!(forward.len(), spiral_guide(EXTENT, spec, &[]).unwrap().elements().len() + 2);
        for (index, &vertex) in (1..=3).zip(shape.iter().rev()) {
            let radius = radial_at(EXTENT, f64::from(index) / (3.0 * turns), spec.decay);
            assert!(forward.iter().any(|point| point.distance(Point::ZERO + vertex.to_vec2() * radius) < 1e-9));
        }
        let end = shape[2].lerp(shape[0], 0.25);
        assert!(forward.last().unwrap().distance(Point::ZERO + end.to_vec2() * EXTENT.outer) < 1e-9);
        let reverse = line_points(spiral_guide(EXTENT, SpiralSpec { reversed: true, ..spec }, &shape).unwrap());
        assert!(reverse.iter().eq(forward.iter().rev()));
        let mut work = forward.len() - 1;
        assert!(checked_spiral_guide(EXTENT, spec, &shape, &mut work).is_none());
    }

    #[test]
    fn shaped_spiral_uses_the_outline_and_polygonal_joins_can_curve() {
        let shape = [Point::new(0.0, 1.0), Point::new(-1.0, 0.0), Point::new(1.0, 0.0)];
        assert_eq!(spiral_guide(EXTENT, SPIRAL, &shape).unwrap().elements().first(), Some(&PathEl::MoveTo(Point::new(0.0, 10.0))));
        let polygon = polygonal_guide(EXTENT, PolygonalSpec { spiral: SPIRAL, sides: 4, bending: 0.2, spinning: 0.0, corner: 0.2 }).unwrap();
        assert!(polygon.elements().iter().any(|element| matches!(element, PathEl::QuadTo(..))));
    }

    #[test]
    fn polygonal_spiral_applies_negative_spin_along_the_guide() {
        let spiral = SpiralSpec { gap: EXTENT.outer - EXTENT.inner, ..SPIRAL };
        let spec = PolygonalSpec { spiral, sides: 4, bending: 0.0, spinning: -PI / 2.0, corner: 0.0 };
        let path = polygonal_guide(EXTENT, spec).unwrap();
        let PathEl::LineTo(midpoint) = path.elements()[2] else { panic!("missing middle vertex") };
        assert!(midpoint.x < 0.0 && midpoint.y > 0.0);
        assert!((midpoint.x + midpoint.y).abs() < 1e-9);

        let path = polygonal_guide(EXTENT, PolygonalSpec { spinning: -TAU, ..spec }).unwrap();
        assert!(
            path.elements()[1..].iter().all(|element| matches!(element, PathEl::LineTo(point) if point.x > EXTENT.inner && point.y.abs() < 1e-9))
        );
    }

    #[test]
    fn polygonal_spiral_keeps_triangle_vertices_before_the_final_partial_edge() {
        let spiral = SpiralSpec { gap: 32.0, ..SPIRAL };
        let spec = PolygonalSpec { spiral, sides: 3, bending: 0.0, spinning: 0.0, corner: 0.0 };
        let forward = line_points(polygonal_guide(EXTENT, spec).unwrap());
        assert_eq!(forward.len(), 5);
        for (point, angle) in forward.iter().zip([0.0, TAU / 3.0, 2.0 * TAU / 3.0, 0.0]) {
            assert!((point.x / point.to_vec2().hypot() - angle.cos()).abs() < 1e-9);
            assert!((point.y / point.to_vec2().hypot() - angle.sin()).abs() < 1e-9);
        }
        assert_eq!(forward[0], Point::new(EXTENT.inner, 0.0));
        assert!(forward[4].distance(Point::new(0.0, EXTENT.outer)) < 1e-9);
        let reversed = line_points(polygonal_guide(EXTENT, PolygonalSpec { spiral: SpiralSpec { reversed: true, ..spiral }, ..spec }).unwrap());
        assert!(reversed.iter().eq(forward.iter().rev()));
    }

    #[test]
    fn a_polygonal_spiral_with_an_overflowing_bend_is_refused() {
        // A side of the triangle is longer than the largest number, and its ends are not.
        let extent = RadialExtent { inner: 1.6e308, outer: 1.7e308, ..EXTENT };
        let spec = |bending| PolygonalSpec { spiral: SpiralSpec { gap: 1e307, ..SPIRAL }, sides: 3, bending, spinning: 0.0, corner: 0.0 };
        assert!(polygonal_guide(extent, spec(0.0)).is_some_and(|path| path.is_finite() && path.elements().len() > 3));
        assert_eq!(polygonal_guide(extent, spec(1.0)), None);
    }

    #[test]
    fn a_reversed_polygonal_spiral_walks_the_same_curved_sides_backward() {
        for corner in [0.0, 0.2] {
            let spec = |reversed| PolygonalSpec { spiral: SpiralSpec { reversed, ..SPIRAL }, sides: 5, bending: 0.25, spinning: 0.0, corner };
            let forward = polygonal_guide(EXTENT, spec(false)).unwrap();
            let backward = polygonal_guide(EXTENT, spec(true)).unwrap();
            let expected: Vec<_> = forward.segments().map(|segment| segment.reverse()).collect();
            let found: Vec<_> = backward.segments().collect();
            assert_eq!(found.len(), expected.len());
            for (at, (found, expected)) in found.iter().zip(expected.iter().rev()).enumerate() {
                for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let gap = found.eval(t).distance(expected.eval(t));
                    assert!(gap < 1e-9, "corner {corner}: segment {at} is {gap} pt off the forward guide at t = {t}");
                }
            }
        }
    }

    #[test]
    fn swirling_lines_with_no_radial_span_draw_no_arms() {
        // An inner radius past the outer one is a valid setting that leaves nothing to draw.
        let past = RadialExtent { inner: 15.0, outer: 10.0_f64.hypot(10.0), ..EXTENT };
        assert_eq!(swirling_guides(past, 4, TAU, 0.0).map(|arms| arms.len()), Some(0));
        let touching = RadialExtent { inner: EXTENT.outer, ..EXTENT };
        assert_eq!(swirling_guides(touching, 4, TAU, 0.0).map(|arms| arms.len()), Some(0));
        // A negative inner radius or a number that is not finite is still refused.
        assert!(swirling_guides(RadialExtent { inner: -1.0, ..EXTENT }, 4, TAU, 0.0).is_none());
        assert!(swirling_guides(RadialExtent { inner: f64::NAN, ..EXTENT }, 4, TAU, 0.0).is_none());
        assert!(swirling_guides(RadialExtent { outer: f64::INFINITY, ..EXTENT }, 4, TAU, 0.0).is_none());
        assert!(swirling_guides(EXTENT, 4, f64::NAN, 0.0).is_none());
    }

    #[test]
    fn swirl_and_sunflower_fill_the_extent_with_bounded_output() {
        let arms = swirling_guides(EXTENT, 5, TAU, 0.0).unwrap();
        assert_eq!(arms.len(), 5);
        assert_eq!(arms[0].elements().len(), 65);
        let points = sunflower_positions(EXTENT, usize::MAX, 1.0);
        assert_eq!(points.len(), MAX_GUIDE_POINTS);
        assert!(points.iter().all(|point| (10.0..50.0).contains(&point.distance(Point::ZERO))));
        assert!(spiral_guide(EXTENT, SpiralSpec { gap: 0.0, ..SPIRAL }, &[]).unwrap().elements().is_empty());
    }

    #[test]
    fn high_twirl_arms_keep_their_revolutions_and_are_built_on_demand() {
        let mut work = MAX_GUIDE_POINTS;
        let mut arms = 0;
        visit_swirling_guides(EXTENT, 252, 64.0 * TAU, 0.0, &mut work, |path, work| {
            arms += 1;
            let points = line_points(path);
            let swept: f64 = points
                .windows(2)
                .map(|pair| {
                    let (a, b) = (pair[0].to_vec2(), pair[1].to_vec2());
                    a.cross(b).atan2(a.dot(b))
                })
                .sum();
            assert!((swept - 64.0 * TAU).abs() < 1e-8);
            assert_eq!(*work, MAX_GUIDE_POINTS - points.len());
            Some(false)
        })
        .unwrap();
        assert_eq!(arms, 1);
        assert!(swirling_guides(EXTENT, 252, 64.0 * TAU, 0.0).is_none());
        assert!(swirling_guides(EXTENT, 1, MAX_GUIDE_POINTS as f64 * TAU, 0.0).is_none());
    }

    #[test]
    fn filtered_sunflower_keeps_its_count_and_reaches_the_outer_radius() {
        let points = sunflower_positions_in(EXTENT, 96, 1.0, |point| point.x > 0.0);
        assert_eq!(points.len(), 96);
        assert!(points.iter().all(|point| point.x > 0.0));
        assert!(points.iter().any(|point| point.distance(EXTENT.center) > 47.0));
    }

    #[test]
    fn sunflower_stops_at_the_candidate_budget_when_every_center_is_rejected() {
        let mut attempted = 0;
        let points = sunflower_positions_in(EXTENT, 500, 1.0, |_| {
            attempted += 1;
            false
        });
        assert!(points.is_empty());
        assert_eq!(attempted, MAX_SUNFLOWER_CANDIDATES);
    }

    #[test]
    fn dense_sunflower_fills_a_circle_inside_the_candidate_disk() {
        let extent = RadialExtent { inner: 0.0, outer: 100.0, ..EXTENT };
        let keep = |point: Point| point.distance(extent.center) < 70.0;
        let plain = sunflower_positions_in(extent, 1000, 1.0, keep);
        let dense = sunflower_positions_in(extent, 1000, 8.0, keep);
        assert_eq!(plain.len(), 1000);
        assert_eq!(dense.len(), 1000);
        assert!(dense.iter().all(|&point| keep(point)));
        assert!(dense.windows(2).all(|pair| pair[0].distance(extent.center) < pair[1].distance(extent.center)));
        assert!(dense[500].distance(extent.center) > plain[500].distance(extent.center));
    }
}
