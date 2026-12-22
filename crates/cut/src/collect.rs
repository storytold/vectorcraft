//! The paths a cut traces: every visible path's line among the objects, flattened.

use std::collections::HashSet;

use craft_geom::{BezPath, PathData};
use kurbo::common::solve_quadratic;
use kurbo::{CubicBez, ParamCurve, PathEl, Point, QuadBez, Shape};
use vectorcraft_doc::{Node, NodeKind};

use crate::Error;

const TEXT_ART: &str = "colour glyphs and inline graphics are left out: only text outlines are cut";
const IMAGES: &str = "placed images are left out: a cutter traces only lines";
const CLIPPED: &str = "clipping masks are not applied: the art they clip is cut whole, and the clipping path is cut too";
const MASKS: &str = "opacity masks are not applied: the art they mask is cut whole";
const EFFECTS: &str = "effects are not applied: each path is cut along its own line; expand the appearance to cut what the effects draw";
const LIVE: &str = "symbols, blends, envelopes, repeats, gradient meshes and placed documents are left out: expand them to cut them";
const COMPOUND_SHAPES: &str =
    "compound shapes are not combined: each of their paths is cut along its own line; expand them to cut the combined outline";

/// The paths of a design, document points, in paint order. A closed path ends at its first point.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Design {
    pub paths: Vec<Vec<Point>>,
    /// Whether collecting the visible artwork consulted text layout.
    pub uses_text_layout: bool,
    /// What was left out.
    pub warnings: Vec<String>,
}

/// Warnings for clipping, opacity masks, visible live effects and compound shapes that cutting
/// ignores on `n`.
pub fn ignored_appearance(n: &Node) -> impl Iterator<Item = &'static str> {
    let a = &n.appearance;
    let rows = a.items.iter().filter(|i| i.visible()).flat_map(|i| i.effects());
    [
        n.extras().mask.as_ref().is_some_and(|m| !m.disabled).then_some(MASKS),
        a.effects.iter().chain(rows).any(|e| e.visible).then_some(EFFECTS),
        matches!(&n.kind, NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. }).then_some(CLIPPED),
        n.is_compound_shape().then_some(COMPOUND_SHAPES),
    ]
    .into_iter()
    .flatten()
}

/// The lines of the visible paths and text outlines among `nodes` and inside them (groups, compound paths, layers),
/// in paint order, each curve flattened to straight moves no further than `tolerance_pt` from it.
/// Each node is visited only where first reached, even if also named in `nodes`.
/// Guides, hidden objects and objects of other kinds are left out; [`Design::warnings`] names the
/// kinds left out. [`Error::Invalid`] when `tolerance_pt` is not a positive number,
/// [`Error::NothingToCut`] when no path has a length, [`Error::TooManyPoints`] past craft-plotter's
/// point limit.
pub fn collect(nodes: &[&Node], tolerance_pt: f64) -> Result<Design, Error> {
    if !(tolerance_pt.is_finite() && tolerance_pt > 0.0) {
        return Err(Error::Invalid("the curve tolerance must be a positive number of points".to_string()));
    }
    let mut design = Design::default();
    let mut points = 0usize;
    // Depth first, in paint order, without recursion: a selection can nest groups deeply.
    let mut stack: Vec<&Node> = nodes.iter().rev().copied().collect();
    let mut visited = HashSet::new();
    let mut bez = BezPath::new();
    let mut trace = |path: &PathData, design: &mut Design| -> Result<(), Error> {
        for sub in &path.subpaths {
            bez.truncate(0);
            sub.to_bezpath_into(&mut bez);
            for line in flatten(&bez, tolerance_pt, craft_plotter::MAX_POINTS - points)? {
                points = points.saturating_add(line.len());
                design.paths.push(line);
            }
        }
        Ok(())
    };
    while let Some(n) = stack.pop() {
        if !n.visible || !visited.insert(std::ptr::from_ref(n)) {
            continue;
        }
        for warning in ignored_appearance(n) {
            warn(warning, &mut design);
        }
        match &n.kind {
            NodeKind::Path { path, guide: false, .. } => {
                trace(path, &mut design)?;
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                stack.extend(children.iter().rev().map(|c| &**c));
            }
            NodeKind::Compound { children, .. } | NodeKind::Intertwine { children } => stack.extend(children.iter().rev().map(|c| &**c)),
            NodeKind::Text(t) => {
                design.uses_text_layout = true;
                // Only a painted frame is artwork. A bare baseline or text box is a layout aid.
                if let Some(frame) = n.type_path_shape()
                    && frame.appearance.items.iter().any(|item| item.visible() && !item.paint().is_none())
                    && let Some(path) = frame.path_data()
                {
                    for warning in ignored_appearance(&frame) {
                        warn(warning, &mut design);
                    }
                    trace(path, &mut design)?;
                }
                let db = vectorcraft_text::FontDb::global();
                let layout = vectorcraft_text::layout(db, t);
                if layout.overflow {
                    warn("overflow text is left out: only visible characters are cut", &mut design);
                }
                if layout.ruby_omitted {
                    warn("ruby readings are left out: the text exceeded the ruby layout limit", &mut design);
                }
                if !layout.inlines.is_empty() || layout.glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some()) {
                    warn(TEXT_ART, &mut design);
                }
                let bars = vectorcraft_text::decorations(&layout, db, t);
                let glyphs = layout.glyphs.iter().chain(&layout.ruby).map(|g| &g.outline);
                let outlines = glyphs.chain(bars.iter().map(|(_, bar)| bar));
                // Match Create Outlines: subdivide relative to the whole flat artwork, then
                // project each contour before applying the cut tolerance in document space.
                // Edit Text temporarily flattens the view. The stored map still places the
                // current text on its plane, including the shift made when editing began.
                let projection = n.extras().perspective.as_deref().and_then(|a| a.homography()).map(|h| {
                    let bounds =
                        outlines.clone().filter(|bp| !bp.elements().is_empty()).map(|bp| (t.xf * bp).bounding_box()).reduce(|a, b| a.union(b));
                    let piece = bounds.map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25));
                    (h, piece)
                });
                for bp in outlines {
                    let mut path = PathData::from_bezpath(bp).transformed(t.xf);
                    if let Some((h, piece)) = projection {
                        path = vectorcraft_doc::live::map_nonlinear(&path, piece, |p| h.apply(p).unwrap_or(p));
                    }
                    trace(&path, &mut design)?;
                }
            }
            NodeKind::Image(_) => warn(IMAGES, &mut design),
            NodeKind::SymbolInstance { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_) => warn(LIVE, &mut design),
        }
    }
    if design.paths.is_empty() {
        return Err(Error::NothingToCut);
    }
    Ok(design)
}

/// Adds `w` to the design's warnings, once.
fn warn(w: &str, design: &mut Design) {
    if !design.warnings.iter().any(|x| x == w) {
        design.warnings.push(w.to_string());
    }
}

/// The polylines of `bez` within `tolerance` of it: one per subpath, a closed one ending at its
/// first point, with repeated points dropped. A polyline with no length is left out. Each curve is
/// flattened on its own, and [`Error::TooManyPoints`] stops the work once the polylines hold more
/// than `budget` points, or before a curve whose flattening would take far more steps than the
/// points left. A single point that is left out does not count against `budget`.
pub(crate) fn flatten(bez: &BezPath, tolerance: f64, budget: usize) -> Result<Vec<Vec<Point>>, Error> {
    let mut out: Vec<Vec<Point>> = vec![];
    let mut line: Vec<Point> = vec![];
    let mut held = 0usize;
    let finish = |line: &mut Vec<Point>, out: &mut Vec<Vec<Point>>| {
        let done = std::mem::take(line);
        if done.len() >= 2 {
            out.push(done);
        }
    };
    let add = |line: &mut Vec<Point>, p: Point| {
        if line.last() != Some(&p) {
            line.push(p);
        }
    };
    for el in bez.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                held = held.saturating_add(kept(&line));
                finish(&mut line, &mut out);
                line.push(p);
            }
            PathEl::LineTo(p) => add(&mut line, p),
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {
                let from = line.last().copied().unwrap_or_default();
                // kurbo's flatten gives a curve along one line only its end, so such a curve is
                // traced through the points where it turns back.
                if let Some(turns) = straight_curve(from, *el, tolerance) {
                    for p in turns {
                        add(&mut line, p);
                    }
                } else {
                    // kurbo's flatten runs to the end of the curve once started, so a curve whose
                    // flattening would far exceed the points left is refused before it starts.
                    let left = budget.saturating_sub(held).saturating_sub(line.len());
                    let limit = WORK_PER_POINT * (left as f64 + WORK_FLOOR);
                    if flattening_work(from, *el, tolerance, limit) > limit {
                        return Err(Error::TooManyPoints);
                    }
                    // Points past the budget are not kept: the check after this element refuses them.
                    let room = budget.saturating_sub(held).saturating_add(1);
                    kurbo::flatten([PathEl::MoveTo(from), *el], tolerance, |e| {
                        if let PathEl::LineTo(p) = e
                            && line.len() <= room
                        {
                            add(&mut line, p);
                        }
                    });
                }
            }
            PathEl::ClosePath => {
                if let Some(&first) = line.first() {
                    add(&mut line, first);
                }
                held = held.saturating_add(kept(&line));
                finish(&mut line, &mut out);
            }
        }
        if held.saturating_add(kept(&line)) > budget {
            return Err(Error::TooManyPoints);
        }
    }
    finish(&mut line, &mut out);
    Ok(out)
}

/// How many estimated flattening steps a curve may take for each point left in the budget.
const WORK_PER_POINT: f64 = 16.0;

/// Points added to the budget left before [`WORK_PER_POINT`] applies, so a curve of a few hundred
/// steps is always flattened.
const WORK_FLOOR: f64 = 64.0;

/// The points `line` adds to the polylines: none for a single point, which is left out.
fn kept(line: &[Point]) -> usize {
    if line.len() >= 2 { line.len() } else { 0 }
}

/// For a curve `el` from `from` whose control points lie within half of `tolerance` of one line,
/// the points to trace it by: where it turns back along the line, in order, then its end. `None`
/// for any other curve, and for a move or a line. [`collect`] traces such a curve through these
/// points instead of flattening it.
pub fn straight_curve(from: Point, el: PathEl, tolerance: f64) -> Option<Vec<Point>> {
    let (points, end) = match el {
        PathEl::QuadTo(p1, p2) => (vec![from, p1, p2], p2),
        PathEl::CurveTo(p1, p2, p3) => (vec![from, p1, p2, p3], p3),
        PathEl::MoveTo(_) | PathEl::LineTo(_) | PathEl::ClosePath => return None,
    };
    let curve = |t: f64| match el {
        PathEl::CurveTo(p1, p2, p3) => CubicBez::new(from, p1, p2, p3).eval(t),
        PathEl::QuadTo(p1, p2) => QuadBez::new(from, p1, p2).eval(t),
        PathEl::MoveTo(_) | PathEl::LineTo(_) | PathEl::ClosePath => end,
    };
    // The line through `from` and the control point farthest from it. `f64::hypot` keeps the
    // distances from overflowing or underflowing where the squares of the coordinates would.
    let distance = |p: Point| (p.x - from.x).hypot(p.y - from.y);
    let far = points.iter().fold(from, |far, &p| if distance(p) > distance(far) { p } else { far });
    let length = distance(far);
    if length.is_nan() || length <= 0.0 {
        return Some(vec![end]);
    }
    let along = (far - from) / length;
    // Each point's distance from the line is measured against `far - from` itself, not the rounded
    // `along`, so a point on the line is not put off it by rounding. Both are scaled by a power of
    // two near `length`, which loses no digits, and the cross product is taken as a difference of
    // products with fused multiply-adds.
    let e = length.log2().round();
    let scale = 2.0_f64.powi(if e.is_finite() { -(e as i32) } else { 0 });
    let v = (far - from) * scale;
    let off_line = |p: Point| {
        let u = (p - from) * scale;
        let w = u.y * v.x;
        let cross = u.x.mul_add(v.y, -w) + (-u.y).mul_add(v.x, w);
        let off = cross.abs() / (length * scale) / scale;
        off.is_nan() || off > tolerance / 2.0
    };
    if points.iter().any(|&p| off_line(p)) {
        return None;
    }
    // The curve's speed along the line is a + 2(b - a)t + (a - 2b + c)t² for a cubic, from the
    // steps a, b and c between its control points, and a + (b - a)t for a quadratic.
    let s: Vec<f64> = points.iter().map(|&p| (p - from).dot(along)).collect();
    let mut turns: Vec<f64> = match s[..] {
        [s0, s1, s2] => {
            let (a, b) = (s1 - s0, s2 - s1);
            vec![a / (a - b)]
        }
        [s0, s1, s2, s3] => {
            let (a, b, c) = (s1 - s0, s2 - s1, s3 - s2);
            solve_quadratic(a, 2.0 * (b - a), a - 2.0 * b + c).to_vec()
        }
        _ => vec![],
    };
    turns.retain(|t| *t > 0.0 && *t < 1.0);
    turns.sort_by(f64::total_cmp);
    let mut trace: Vec<Point> = turns.into_iter().map(curve).collect();
    // Rounding can split a pause into two roots a hair apart. Such a pair is left out when it
    // lies between the ends or when the steps show the curve never turns back (b² ≤ ac).
    // A curve that never turns back also loses a lone root within a few rounding steps of an end.
    let end_slack = 4.0 * f64::EPSILON * end.x.abs().max(end.y.abs());
    let from_slack = 4.0 * f64::EPSILON * from.x.abs().max(from.y.abs());
    let threshold = (length * 1e-9).min(tolerance / 2.0);
    let forward = if s[s.len() - 1] < 0.0 { -1.0 } else { 1.0 };
    let between = |p: Point| {
        let past_end = (p - end).dot(along) * forward;
        let before_from = (p - from).dot(along) * forward;
        past_end <= tolerance / 2.0 && before_from >= -tolerance / 2.0
    };
    let turns_back = match el {
        PathEl::CurveTo(p1, p2, p3) => {
            // Each step along the line, with the size of the rounding error in it: the exact
            // errors of the subtraction, the two products and their sum, taken with error-free
            // transformations, so a step computed exactly carries none.
            let two_sum = |x: f64, y: f64| {
                let s = x + y;
                let t = s - x;
                (s, (x - (s - t)) + (y - t))
            };
            let step = |p: Point, q: Point| {
                let (dx, ex) = two_sum(q.x, -p.x);
                let (dy, ey) = two_sum(q.y, -p.y);
                let (px, py) = (dx * along.x, dy * along.y);
                let (s, es) = two_sum(px, py);
                let error = dx.mul_add(along.x, -px) + dy.mul_add(along.y, -py) + es + ex * along.x + ey * along.y;
                (s, error.abs() * (1.0 + 8.0 * f64::EPSILON))
            };
            let ((a, da), (b, db), (c, dc)) = (step(from, p1), step(p1, p2), step(p2, p3));
            // Scaled by a power of two near the largest step, which loses no digits, so the
            // squares neither overflow nor underflow. Two factors keep each one in range.
            let e = a.abs().max(b.abs()).max(c.abs()).log2().round();
            let e = if e.is_finite() { e as i32 } else { 0 };
            let (f, g) = (2.0_f64.powi(-e / 2), 2.0_f64.powi(-e - -e / 2));
            let (a, b, c) = (a * f * g, b * f * g, c * f * g);
            let (da, db, dc) = (da * f * g, db * f * g, dc * f * g);
            // b² - ac with fused multiply-adds, so products that round to the same value are
            // still told apart. A curve counts as never turning back only when b² - ac lies below
            // zero by more than the errors in the steps could make up. Steps computed exactly
            // leave no such margin, and b² - ac = 0 is then a pause.
            let ac = a * c;
            let bound = (2.0 * b.abs() + db) * db + a.abs() * dc + c.abs() * da + da * dc;
            b.mul_add(b, -ac) - a.mul_add(c, -ac) > -bound
        }
        PathEl::QuadTo(..) | PathEl::MoveTo(_) | PathEl::LineTo(_) | PathEl::ClosePath => true,
    };
    let paused = |trace: &[Point]| match trace[..] {
        [p, q] => {
            end != from && {
                let apart = (p - q).dot(along).abs();
                (!turns_back && apart <= threshold.max(end_slack).max(from_slack)) || (apart <= threshold && between(p) && between(q))
            }
        }
        _ => false,
    };
    if paused(&trace) {
        trace.clear();
    }
    if !turns_back {
        trace.retain(|&p| {
            let past_end = (p - end).dot(along) * forward;
            let before_from = (p - from).dot(along) * forward;
            !((past_end > 0.0 && past_end <= end_slack) || (before_from < 0.0 && before_from >= -from_slack))
        });
    }
    // A point the curve passes through without turning back is not a turn.
    let mut out: Vec<Point> = Vec::with_capacity(trace.len() + 1);
    for (i, &p) in trace.iter().enumerate() {
        let before = out.last().copied().unwrap_or(from);
        let after = trace.get(i + 1).copied().unwrap_or(end);
        let incoming = (p - before).dot(along);
        let outgoing = (after - p).dot(along);
        if (incoming < 0.0 && outgoing > 0.0) || (incoming > 0.0 && outgoing < 0.0) {
            out.push(p);
        }
    }
    out.push(end);
    Some(out)
}

/// The share of the tolerance kurbo's flatten spends splitting a cubic into quadratics.
const TO_QUAD_TOL: f64 = 0.1;

/// The steps kurbo's flatten (0.13) takes on the curve `el` from `from` within `tolerance`: the
/// straight moves it emits, counted as it counts them, plus, for a cubic, the quadratics it first
/// splits the cubic into. A cubic split into more than `limit` quadratics gives that count without
/// looking at them. 0 for a move or a line.
fn flattening_work(from: Point, el: PathEl, tolerance: f64, limit: f64) -> f64 {
    let sqrt_tol = tolerance.sqrt();
    match el {
        PathEl::QuadTo(p1, p2) => steps(subdivisions(QuadBez::new(from, p1, p2), sqrt_tol), sqrt_tol),
        PathEl::CurveTo(p1, p2, p3) => {
            let cubic = CubicBez::new(from, p1, p2, p3);
            let quads = cubic.to_quads(tolerance * TO_QUAD_TOL);
            let count = quads.size_hint().0 as f64;
            if count > limit {
                return count;
            }
            let sqrt_tol = sqrt_tol * (1.0 - TO_QUAD_TOL).sqrt();
            count + steps(quads.map(|(_, _, q)| subdivisions(q, sqrt_tol)).sum(), sqrt_tol)
        }
        PathEl::MoveTo(_) | PathEl::LineTo(_) | PathEl::ClosePath => 0.0,
    }
}

/// The straight moves kurbo emits for curves whose [`subdivisions`] add up to `val`: at least one.
fn steps(val: f64, sqrt_tol: f64) -> f64 {
    let n = (0.5 * val / sqrt_tol).ceil();
    // Not a number when the curve is a straight line through repeated points: kurbo then emits
    // only the end.
    if n >= 1.0 { n } else { 1.0 }
}

/// kurbo's measure of how many moves a quadratic needs, from its map onto the parabola `y = x²`:
/// 0 for a quadratic whose points lie on one line, however unevenly its parameter runs along it.
///
/// Adapted from `QuadBez::estimate_subdiv` in kurbo 0.13 (crate-private there), Copyright 2018 the
/// Kurbo Authors, licensed under Apache-2.0 OR MIT (https://github.com/linebender/kurbo).
fn subdivisions(q: QuadBez, sqrt_tol: f64) -> f64 {
    let d01 = q.p1 - q.p0;
    let d12 = q.p2 - q.p1;
    let dd = d01 - d12;
    let cross = (q.p2 - q.p0).cross(dd);
    let x0 = d01.dot(dd) * cross.recip();
    let x2 = d12.dot(dd) * cross.recip();
    let scale = (cross / (dd.hypot() * (x2 - x0))).abs();
    if !scale.is_finite() {
        return 0.0;
    }
    let (a0, a2) = (parabola_integral(x0), parabola_integral(x2));
    let da = (a2 - a0).abs();
    let sqrt_scale = scale.sqrt();
    if x0.signum() == x2.signum() {
        da * sqrt_scale
    } else {
        // The quadratic passes its sharpest bend.
        let xmin = sqrt_tol / sqrt_scale;
        sqrt_tol * da / parabola_integral(xmin)
    }
}

/// kurbo's approximation of the integral of `(1 + 4x²)^-¼`, adapted from
/// `approx_parabola_integral` in kurbo 0.13 under the same notice as [`subdivisions`].
fn parabola_integral(x: f64) -> f64 {
    const D: f64 = 0.67;
    x / (1.0 - D + (D.powi(4) + 0.25 * x * x).sqrt().sqrt())
}
