//! Remove physical-width bridges from a closed contour while keeping its original curves on either side.

use std::collections::HashSet;

use craft_geom::PathData;
use craft_geom::bez::{has_length, subpaths, tangent};
use craft_geom::kurbo::{self, Affine, BezPath, ParamCurve, ParamCurveArclen, ParamCurveExtrema, PathSeg, Point, Rect, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Dash, LineCap, LineJoin, Node, StrokeAlign, StrokeGradientMode, StrokeLayer, WidthProfile};
use vectorcraft_render::effects::{
    draws_effects,
    stroke::{line_outline, round_cap_support},
};

use super::DEFAULT_CUT_STROKE_WIDTH;

const ACCURACY: f64 = 1e-6;
const MAX_BRIDGES: usize = 512;
const OUTLINE_TOL: f64 = 1e-4;
// Bound the geometry checks for one command, independently of its copy count.
const MAX_PAINT_CHECKS: usize = 262_144;
const COMPLEX_PAINT: &str = "the stroke geometry is too complex to check the bridges";

pub(super) struct StrokeEnd {
    cap: LineCap,
    left: f64,
    right: f64,
    join: LineJoin,
    miter_limit: f64,
    profiled: bool,
}

/// Validate paint that survives opening the contour and collect the painted stroke ends.
pub(super) fn collect_stroke_ends(node: &Node, remove_fills: bool, ends: &mut Vec<StrokeEnd>) -> Result<(), &'static str> {
    let appearance = &node.appearance;
    if !remove_fills && appearance.has_drawn_fill() {
        return Err("bridges cannot have an inherited fill");
    }
    // A surviving paint row can draw effects even when its source paint contributes no pixels.
    if appearance.effects.iter().any(|effect| effect.visible)
        || appearance
            .items
            .iter()
            .any(|item| (!remove_fills || !item.is_fill()) && draws_effects(node, item) && item.effects().iter().any(|effect| effect.visible))
    {
        return Err("bridges need a cut path without live effects");
    }
    if remove_fills && !appearance.has_drawn_stroke() {
        ends.push(stroke_end(&StrokeLayer::new(Paint::None, DEFAULT_CUT_STROKE_WIDTH))?);
    }
    for stroke in appearance.painted_strokes().filter(|stroke| stroke.width > 0.0 && stroke.opacity > 0.0) {
        let end = stroke_end(stroke)?;
        if end.left > 0.0 || end.right > 0.0 {
            ends.push(end);
        }
    }
    Ok(())
}

fn stroke_end(stroke: &StrokeLayer) -> Result<StrokeEnd, &'static str> {
    if stroke.brush.is_some() || stroke.start_arrow.is_some() || stroke.end_arrow.is_some() {
        return Err("bridges need a cut path without brushes or arrowheads");
    }
    if stroke.align != StrokeAlign::Center || stroke.dash.as_ref().is_some_and(Dash::is_dashed) {
        return Err("bridges need centered, undashed strokes");
    }
    if let Paint::Gradient(gradient) = &stroke.paint
        && stroke.path_gradient().map_or(!gradient.is_placed(), |_| stroke.gradient_mode == StrokeGradientMode::Along)
    {
        return Err("bridges need gradients that keep their placement when the contour opens");
    }
    let (left, right) = stroke.profile.as_ref().map_or(Ok((1.0, 1.0)), |profile| {
        let (left, right) = profile.at(0.0);
        if profile.points.iter().any(|&(_, l, r)| l != left || r != right) {
            return Err("bridges need constant stroke width profiles");
        }
        Ok((left.max(0.0), right.max(0.0)))
    })?;
    let half_width = stroke.width / 2.0;
    let (left, right) = (half_width * left, half_width * right);
    if !left.is_finite() || !right.is_finite() {
        return Err("bridges need finite stroke widths");
    }
    Ok(StrokeEnd {
        cap: stroke.cap,
        left,
        right,
        join: stroke.join,
        miter_limit: if stroke.join == LineJoin::Miter { stroke.miter_limit } else { 0.0 },
        profiled: stroke.profile.is_some(),
    })
}

impl StrokeEnd {
    fn cap(&self, outward: Vec2, at_start: bool) -> Cap {
        // In the cap frame the tangent points away from the span. Reversing it at a start
        // also reverses the normal, so the right width comes first there.
        let (first, last) = if at_start { (self.right, self.left) } else { (self.left, self.right) };
        Cap { style: self.cap, outward, side: Vec2::new(outward.y, -outward.x), first, last }
    }

    fn body_style(&self) -> StrokeLayer {
        let mut stroke = StrokeLayer::new(Paint::None, self.left * 2.0);
        stroke.join = self.join;
        stroke.miter_limit = self.miter_limit;
        if self.profiled {
            stroke.width = 2.0;
            stroke.profile = Some(WidthProfile { points: vec![(0.0, self.left, self.right)] });
        }
        stroke
    }
}

struct Cap {
    style: LineCap,
    outward: Vec2,
    side: Vec2,
    first: f64,
    last: f64,
}

impl Cap {
    fn support(&self, direction: Vec2) -> Vec2 {
        let edge = self.side * if direction.dot(self.side) >= 0.0 { self.first } else { -self.last };
        match self.style {
            LineCap::Butt => edge,
            LineCap::Square if direction.dot(self.outward) > 0.0 => edge + self.outward * self.first.midpoint(self.last),
            LineCap::Square => edge,
            LineCap::Round => round_cap_support(self.side, self.outward, self.first, self.last, direction),
        }
    }
}

/// Search for a separating axis with the Gilbert–Johnson–Keerthi algorithm. The difference of
/// two convex shapes contains the origin exactly when they touch or overlap. Each shape's origin
/// lies on or inside it, so the displacement between the origins gives the first simplex vertex.
fn convex_shapes_touch(gap: Vec2, support_difference: impl Fn(Vec2) -> Vec2) -> bool {
    let mut edge = [-gap; 2];
    let mut closest = -gap;
    // Try the direction between the two origins first. If it cannot separate the shapes,
    // the closest point on the current simplex gives the next direction to try.
    for _ in 0..64 {
        let distance = closest.hypot();
        if distance <= ACCURACY {
            return true;
        }
        let toward = -closest / distance;
        let point = support_difference(toward) - gap;
        if point.dot(toward) < -ACCURACY {
            return false;
        }
        let [a, b] = edge;
        let edges = [[a, b], [b, point], [point, a]];
        let winding = (b - a).cross(point - a);
        if winding != 0.0 && edges.iter().all(|&[start, end]| (end - start).cross(-start) * winding.signum() >= 0.0) {
            return true;
        }
        // Continue from the closest edge or vertex, including when the triangle is collinear.
        (edge, closest) = edges
            .map(|[start, end]| {
                let line = end - start;
                let length_sq = line.hypot2();
                let t = if length_sq > 0.0 { (-start.dot(line) / length_sq).clamp(0.0, 1.0) } else { 0.0 };
                ([start, end], start + line * t)
            })
            .into_iter()
            .min_by(|(_, a), (_, b)| a.hypot2().total_cmp(&b.hypot2()))
            .unwrap_or_default();
    }
    // A near-tangent pair can converge slowly. Require a separation larger than the cut tolerance.
    true
}

struct PaintChecks(usize);

impl PaintChecks {
    fn spend(&mut self, checks: usize) -> Result<(), &'static str> {
        self.0 = self.0.checked_sub(checks).ok_or(COMPLEX_PAINT)?;
        Ok(())
    }
}

fn validate_painted_gaps(path: &BezPath, strokes: &[StrokeEnd], single_span_bodies: Option<&[BezPath; 2]>) -> Result<(), &'static str> {
    if strokes.is_empty() {
        return Ok(());
    }
    let mut seen_caps = HashSet::new();
    let caps: Vec<_> = strokes.iter().filter(|s| seen_caps.insert((s.cap, s.left.to_bits(), s.right.to_bits()))).collect();
    let spans: Vec<_> = subpaths(path)
        .into_iter()
        .filter_map(|(range, _)| {
            let elements = &path.elements()[range];
            let mut segments = kurbo::segments(elements.iter().copied()).filter(has_length);
            let first = segments.next()?;
            let last = segments.last().unwrap_or(first);
            Some((elements, first, last))
        })
        .collect();
    let mut checks = PaintChecks(MAX_PAINT_CHECKS);
    checks.spend(spans.len().saturating_mul(caps.len().saturating_pow(2)))?;
    let mut seen_bodies = HashSet::new();
    let bodies: Vec<_> =
        strokes.iter().filter(|s| seen_bodies.insert((s.left.to_bits(), s.right.to_bits(), s.profiled, s.join, s.miter_limit.to_bits()))).collect();
    // Each body needs at least one check at both ends of every gap.
    if spans.len().saturating_mul(bodies.len()).saturating_mul(2) > checks.0 {
        return Err(COMPLEX_PAINT);
    }
    let bodies: Vec<_> = bodies.into_iter().map(StrokeEnd::body_style).collect();
    for ((before_path, _, before), (after_path, after, _)) in spans.iter().zip(spans.iter().cycle().skip(1)) {
        let gap = after.start() - before.end();
        let before_caps: Vec<_> = caps.iter().map(|stroke| stroke.cap(tangent(before, 1.0), false)).collect();
        let after_caps: Vec<_> = caps.iter().map(|stroke| stroke.cap(-tangent(after, 0.0), true)).collect();
        if before_caps.iter().any(|a| after_caps.iter().any(|b| convex_shapes_touch(gap, |d| a.support(d) - b.support(-d)))) {
            return Err("the stroke caps can close a painted bridge");
        }
        let neighboring_bodies;
        let [after_body, before_body] = if let Some(halves) = single_span_bodies {
            halves
        } else {
            neighboring_bodies = [BezPath::from_vec(after_path.to_vec()), BezPath::from_vec(before_path.to_vec())];
            &neighboring_bodies
        };
        check_neighboring_body(before.end(), &before_caps, after_body, &bodies, &mut checks)?;
        check_neighboring_body(after.start(), &after_caps, before_body, &bodies, &mut checks)?;
    }
    Ok(())
}

fn check_neighboring_body(
    endpoint: Point,
    caps: &[Cap],
    path: &BezPath,
    bodies: &[StrokeLayer],
    checks: &mut PaintChecks,
) -> Result<(), &'static str> {
    for stroke in bodies {
        checks.spend(path.elements().len())?;
        // Butt ends cover the retained body and joins. The actual caps were checked separately.
        let outline = line_outline(path, stroke, stroke.width, OUTLINE_TOL);
        checks.spend(outline.elements().len())?;
        let bounds = kurbo::Shape::bounding_box(&outline);
        for cap in caps {
            checks.spend(1)?;
            // A square cap's half-diagonal is the greatest possible reach for these styles.
            let radius = cap.first.max(cap.last).hypot(cap.first.midpoint(cap.last)) + ACCURACY;
            let near = Rect::new(endpoint.x - radius, endpoint.y - radius, endpoint.x + radius, endpoint.y + radius);
            if !bounds.overlaps(near) {
                continue;
            }
            checks.spend(outline.elements().len())?;
            // The cap's origin can lie wholly within the body without crossing its boundary.
            if kurbo::Shape::winding(&outline, endpoint) != 0 {
                return Err("a stroke cap touches the neighboring stroke across a bridge");
            }
            for segment in outline.segments().filter(|segment| segment.bounding_box().inflate(ACCURACY, ACCURACY).overlaps(near)) {
                if cap_touches_curve(endpoint, cap, segment, checks, 0)? {
                    return Err("a stroke cap touches the neighboring stroke across a bridge");
                }
            }
        }
    }
    Ok(())
}

fn cap_touches_curve(endpoint: Point, cap: &Cap, segment: PathSeg, checks: &mut PaintChecks, depth: u8) -> Result<bool, &'static str> {
    checks.spend(1)?;
    let start = segment.start();
    let controls = match segment {
        PathSeg::Line(line) => [line.p0, line.p0, line.p1, line.p1],
        PathSeg::Quad(quad) => [quad.p0, quad.p1, quad.p1, quad.p2],
        PathSeg::Cubic(cubic) => [cubic.p0, cubic.p1, cubic.p2, cubic.p3],
    }
    .map(|p| p - start);
    let touches = convex_shapes_touch(start - endpoint, |d| {
        let offset = controls.into_iter().min_by(|a, b| a.dot(d).total_cmp(&b.dot(d))).unwrap_or_default();
        cap.support(d) - offset
    });
    // A curve stays within its control hull. Refine a possible hit until the curve is
    // localized, retaining contact when the separation is too small to establish.
    if !touches || matches!(segment, PathSeg::Line(_)) || depth == 24 {
        return Ok(touches);
    }
    let bounds = segment.bounding_box();
    if bounds.width().max(bounds.height()) <= ACCURACY {
        return Ok(true);
    }
    let (a, b) = segment.subdivide();
    Ok(cap_touches_curve(endpoint, cap, a, checks, depth + 1)? || cap_touches_curve(endpoint, cap, b, checks, depth + 1)?)
}

type MeasuredSegment = (f64, f64, PathSeg);

pub(super) enum Frequency {
    Count(usize),
    Spacing(f64),
}

/// A bridge's width is measured along the contour in document points.
pub(super) struct Bridges {
    pub width: f64,
    pub frequency: Frequency,
    pub at_extremes: bool,
}

impl Bridges {
    pub(super) fn cut(&self, contour: &PathData, stroke_ends: &[StrokeEnd]) -> Result<PathData, &'static str> {
        let [shape] = contour.subpaths.as_slice() else { return Err("choose one closed contour for bridges") };
        if !shape.closed {
            return Err("choose one closed contour for bridges");
        }
        let mut segments = Vec::new();
        let mut total = 0.0;
        for segment in contour.to_bezpath().segments() {
            let length = segment.arclen(ACCURACY);
            if !length.is_finite() {
                return Err("the cut contour has an invalid length");
            }
            if length > ACCURACY {
                segments.push((total, length, segment));
                total += length;
            }
        }
        let count = match self.frequency {
            Frequency::Count(count) => count,
            Frequency::Spacing(spacing) => (total / spacing).ceil().max(1.0) as usize,
        };
        if !(1..=MAX_BRIDGES).contains(&count) {
            return Err("use between 1 and 512 bridges per contour");
        }
        if !total.is_finite() || !self.width.is_finite() || self.width <= 0.0 || self.width * count as f64 >= total {
            return Err("the bridges must leave room to cut the contour");
        }
        let centers = self.centers(&segments, total, count)?;
        let mut output = BezPath::new();
        let mut single_span_bodies = None;
        for (i, center) in centers.iter().enumerate() {
            let next = centers.get(i + 1).copied().unwrap_or(centers[0] + total);
            let start = center + self.width / 2.0;
            let end = next - self.width / 2.0;
            if end - start <= ACCURACY {
                return Err("the bridges overlap on the contour");
            }
            append_wrapped_range(&mut output, &segments, total, start, end);
            if centers.len() == 1 && !stroke_ends.is_empty() {
                // The two ends border the same retained span. Check each cap against the half
                // toward the other end so its own attached stroke cannot count as contact.
                let middle = start.midpoint(end);
                let mut halves = [BezPath::new(), BezPath::new()];
                append_wrapped_range(&mut halves[0], &segments, total, start, middle);
                append_wrapped_range(&mut halves[1], &segments, total, middle, end);
                single_span_bodies = Some(halves);
            }
        }
        validate_painted_gaps(&output, stroke_ends, single_span_bodies.as_ref())?;
        Ok(PathData::from_bezpath(&output))
    }

    fn centers(&self, segments: &[MeasuredSegment], total: f64, count: usize) -> Result<Vec<f64>, &'static str> {
        if !self.at_extremes {
            return Ok((0..count).map(|i| (i as f64 + 0.5) * total / count as f64).collect());
        }
        let mut centers = Vec::with_capacity(count);
        // Map top, bottom, left and right to minimum y. Exact axis swaps keep flat edges level.
        for axis in [
            Affine::IDENTITY,
            Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]),
            Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]),
            Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]),
        ] {
            if centers.len() == count {
                break;
            }
            if let Some(at) = extreme_center(segments, total, axis) {
                let at = at.rem_euclid(total);
                if centers.iter().all(|old: &f64| (old - at).abs().min(total - (old - at).abs()) > ACCURACY) {
                    centers.push(at);
                }
            }
        }
        if centers.is_empty() {
            centers.push(0.0);
        }
        centers.sort_by(f64::total_cmp);
        loop {
            let end = centers[0] + total;
            let (start, end) = centers
                .iter()
                .copied()
                .zip(centers.iter().skip(1).copied().chain([end]))
                .max_by(|&(a, b), &(c, d)| (b - a).total_cmp(&(d - c)))
                .unwrap_or((0.0, total));
            let fits_spacing = match self.frequency {
                Frequency::Count(_) => true,
                Frequency::Spacing(spacing) => end - start <= spacing + ACCURACY,
            };
            if centers.len() >= count && fits_spacing {
                return Ok(centers);
            }
            if centers.len() == MAX_BRIDGES {
                return Err("use between 1 and 512 bridges per contour");
            }
            let at = start.midpoint(end).rem_euclid(total);
            centers.insert(centers.partition_point(|old| *old < at), at);
        }
    }
}

/// Pick a true extreme, preferring the midpoint of the longest continuous, nearly level run.
fn extreme_center(segments: &[MeasuredSegment], total: f64, axis: Affine) -> Option<f64> {
    let mut bounds: Vec<_> = segments.iter().map(|&(_, _, segment)| (axis * segment).bounding_box()).collect();
    let contour = bounds.iter().copied().reduce(|a, b| a.union(b))?;
    let (best, _) = bounds.iter().enumerate().min_by(|(_, a), (_, b)| a.y0.total_cmp(&b.y0))?;
    // Allow rounding from the size of the contour and from its distance to the origin.
    let near = (1e-9 * (contour.width() + contour.height())).max(64.0 * f64::EPSILON * contour.y0.abs().max(contour.y1.abs()));
    let is_flat_extreme = |bounds: &Rect| bounds.y1 - contour.y0 <= near;
    // Start after any run that crosses the contour seam, so each run stays contiguous.
    let start = bounds.iter().position(|bounds| !is_flat_extreme(bounds)).unwrap_or(0);
    bounds.rotate_left(start);
    let mut index = start;
    let mut longest = 0.0;
    let mut center = None;
    for run in bounds.chunk_by(|a, b| is_flat_extreme(a) == is_flat_extreme(b)) {
        if is_flat_extreme(&run[0]) {
            let length: f64 = segments[index..].iter().chain(&segments[..index]).take(run.len()).map(|&(_, length, _)| length).sum();
            if length > longest {
                longest = length;
                center = Some((segments[index].0 + length / 2.0).rem_euclid(total));
            }
        }
        index = (index + run.len()) % segments.len();
    }
    let (at, length, segment) = segments[best];
    Some(center.unwrap_or_else(|| at + segment.subsegment(0.0..extreme_parameter(axis * segment)).arclen(ACCURACY).min(length)))
}

fn extreme_parameter(segment: PathSeg) -> f64 {
    [(segment.start().y, 0.0), (segment.end().y, 1.0)]
        .into_iter()
        .chain(segment.extrema().into_iter().map(|t| (segment.eval(t).y, t)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(0.0, |(_, t)| t)
}

fn append_wrapped_range(out: &mut BezPath, segments: &[MeasuredSegment], total: f64, start: f64, end: f64) {
    let mut first = true;
    if start < total {
        append_range(out, segments, start, end.min(total), &mut first);
    }
    if end > total {
        append_range(out, segments, (start - total).max(0.0), end - total, &mut first);
    }
}

fn append_range(out: &mut BezPath, segments: &[MeasuredSegment], start: f64, end: f64, first: &mut bool) {
    let i = segments.partition_point(|(at, length, _)| at + length <= start);
    for &(at, length, segment) in &segments[i..] {
        if at >= end {
            break;
        }
        let low = (start - at).max(0.0);
        let high = (end - at).min(length);
        let t0 = segment.inv_arclen(low, ACCURACY);
        let t1 = segment.inv_arclen(high, ACCURACY);
        let part = segment.subsegment(t0..t1);
        if std::mem::take(first) {
            out.move_to(part.start());
        }
        match part {
            PathSeg::Line(line) => out.line_to(line.p1),
            PathSeg::Quad(quad) => out.quad_to(quad.p1, quad.p2),
            PathSeg::Cubic(cubic) => out.curve_to(cubic.p1, cubic.p2, cubic.p3),
        }
    }
}
