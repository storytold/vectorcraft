//! The document walk: each visible object becomes DXF entities on its layer's DXF layer, in paint
//! order. Fills are their outlines then solid hatches (the outlines alone in R12 or with
//! hatches left out), placed images are linked image files unless left out, strokes
//! polylines (with bulges for circular arcs) and cubic splines with a lineweight and dashes, or
//! filled outlines where the look needs them. With [`DxfOptions::group_blocks`] each group is a
//! block, placed by an INSERT.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, ParamCurve, PathData, Point, Rect, Shape, SubPath, Vec2};
use craft_pathops::addons::pathtools;
use kurbo::{Line, ParamCurveArclen, PathEl, PathSeg};
use vectorcraft_color::{GradientPaint, Paint};
use vectorcraft_doc::coverage::gradient_has_positive_opacity;
use vectorcraft_doc::inks::shown_rgb8;
use vectorcraft_doc::{
    AppearanceItem, Dash, Document, ImageObject, Node, NodeKind, RepeatKind, StrokeLayer, SymbolBoxes, TextKind, TextObject, Unit,
};
use vectorcraft_effects::preview::encloses_area;
use vectorcraft_effects::stroke;

use crate::aci::nearest_aci;
use crate::{ColorDepth, DxfImage, DxfOptions, DxfOutput, MAX_NEST, Preserve, RasterFormat, cap_height};
use craft_dxf::drawing::{Block, Codes, Drawing, EntityStyle, Handle, ImageDef, Layer, LineType, STANDARD_STYLE, fixed};

/// Curves are flattened to within this distance (points) where DXF needs straight segments
/// (hatch boundaries, R12 polylines).
pub(crate) const FLATNESS: f64 = 0.05;
/// Longest text value older DXF versions read.
const MAX_TEXT: usize = 250;
/// The lineweights DXF knows (hundredths of a millimetre).
const LINEWEIGHTS: [i32; 24] = [0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158, 200, 211];

const NO_TRUE_COLOR: &str = "true colour needs DXF 2004 or later: colours are written as the nearest of the 256 indexed colours";
const NO_TRANSPARENCY: &str = "transparency needs DXF 2004 or later: transparent objects are written opaque";
const NO_FILLS: &str = "DXF R12 has no fills: filled areas are written as their outlines";
const NO_IMAGES: &str = "DXF R12 has no images: placed images are left out";
const NO_UNITS: &str =
    "DXF before 2000 records no drawing unit: an app that opens the file reads its numbers in the unit it assumes (VectorCraft assumes millimeters)";

/// The warning for a 1:1 drawing in `unit`, which has no `$INSUNITS` code: the file is unitless,
/// and VectorCraft reads it in millimeters when it reads as `metric`, else in inches.
fn no_unit_code(unit: Unit, metric: bool) -> String {
    let name = match unit {
        Unit::Q | Unit::Ha => unit.label().to_string(),
        _ => unit.label().to_lowercase(),
    };
    let assumed = if metric { "millimeters" } else { "inches" };
    format!(
        "the file has no unit code for {name}: the drawing is written without a unit, and an app that opens it reads its numbers in the unit it assumes (VectorCraft assumes {assumed})"
    )
}

const IMAGES_OFF: &str = "placed images are left out (Include Placed Images is off)";
const HATCHES_OFF: &str = "fill hatches are left out: filled areas are written as their outlines (Include Fill Hatches is off)";
/// The warning for a fill written with a hatch whose overlaps could not be united.
pub(crate) const UNRESOLVED_FILLS: &str =
    "fills that could not be united are written with every outline they are made of, and their hatches may leave the overlaps unfilled";
/// [`UNRESOLVED_FILLS`] for a fill written without a hatch.
pub(crate) const UNRESOLVED_OUTLINES: &str = "fills that could not be united are written with every outline they are made of";
/// The warning for a line of an R12 fill with more points or crossings than are searched.
pub(crate) const UNCUT_LINES: &str = "lines too complex to cut at the edge of the fill they belong to are written or left out as a whole";
const WIDE_LINES: &str =
    "lines wider than 2.11 mm (the widest lineweight) are written at 2.11 mm: Alter Paths for Appearance writes their true width";
const STROKE_EXTRAS: &str = "stroke alignment, width profiles, arrowheads and brushes are left out (Maximize Editability writes strokes as lines)";
const STROKE_TRIMMED_LOBES: &str = "strokes on tight curves are written as lines, which paint the inner lobes that stroke trimming leaves out (Alter Paths for Appearance keeps them out)";
const STROKE_TRIMMED_LOBES_FALLBACK: &str = "a stroke whose trimmed outline could not be filled was written as a line";
const CLIPPING: &str = "clipping masks are not applied: the art they clip is written whole";
const RASTER_FX: &str = "raster effects (shadows, glows, blurs, feathering) are left out";
const DISTORTED_IMAGES: &str = "images changed by Perspective Distort or Free Distort are written as the nearest parallelogram";
const TYPE_ITEMS: &str = "fills and strokes added to whole type objects are left out of text entities (outline the text to keep them)";
/// The warning for type that is outlined because text entities lose its order ([`loses_typed_order`]).
pub(crate) const TYPED_ORDER: &str =
    "type is written as outlines because an app that opens the file would change the character order kept by a Standard composer";
/// The warning for an image left out because it can't be decoded: the note raster exports give
/// (`vectorcraft-engine`'s `rasterfx::undecoded_warning`).
const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// One segment of a subpath, cubics for every curve.
#[derive(Clone, Copy)]
enum Seg {
    Line(Point),
    Cubic(Point, Point, Point),
}

impl Seg {
    fn end(self) -> Point {
        match self {
            Seg::Line(p) | Seg::Cubic(_, _, p) => p,
        }
    }
}

/// A subpath: its start, its segments and whether it closes.
struct Sub {
    start: Point,
    segs: Vec<Seg>,
    closed: bool,
}

impl Sub {
    fn open_path(&self) -> BezPath {
        let mut path = BezPath::new();
        path.move_to(self.start);
        for &seg in &self.segs {
            match seg {
                Seg::Line(p) => path.line_to(p),
                Seg::Cubic(a, b, p) => path.curve_to(a, b, p),
            }
        }
        path
    }
}

/// A subpath close enough to a circle to preserve as a native DXF CIRCLE/ARC. VectorCraft's
/// ellipse helper uses the standard four-cubic circle approximation, so recognition needs a small
/// relative tolerance rather than exact control-point tests.
struct CircularSub {
    centre: Point,
    radius: f64,
    samples: Vec<Point>,
    /// The signed angle (radians) the curve turns through about `centre` in document space.
    turn: f64,
}

fn cubic_point(p0: Point, p1: Point, p2: Point, p3: Point, t: f64) -> Point {
    let u = 1.0 - t;
    let a = u * u * u;
    let b = 3.0 * u * u * t;
    let c = 3.0 * u * t * t;
    let d = t * t * t;
    Point::new(a * p0.x + b * p1.x + c * p2.x + d * p3.x, a * p0.y + b * p1.y + c * p2.y + d * p3.y)
}

/// Conservatively fit a curved subpath to one circle. Straight segments are never promoted. The
/// 5e-4 radial tolerance is just above the maximum radial error of the usual kappa cubic circle
/// approximation (~2.7e-4 r), while rejecting visibly elliptical or arbitrary cubic curves.
fn circular_subpath(sub: &Sub) -> Option<CircularSub> {
    if sub.segs.is_empty() || sub.segs.iter().any(|s| matches!(s, Seg::Line(_))) {
        return None;
    }
    let mut samples = vec![sub.start];
    let mut from = sub.start;
    for seg in &sub.segs {
        let Seg::Cubic(a, b, to) = *seg else { return None };
        for i in 1..=8 {
            samples.push(cubic_point(from, a, b, to, f64::from(i) / 8.0));
        }
        from = to;
    }
    if samples.len() < 4 {
        return None;
    }
    let mut anchors = vec![sub.start];
    anchors.extend(sub.segs.iter().map(|s| s.end()));
    if sub.closed && anchors.last().is_some_and(|p| p.distance(sub.start) <= 1e-9) {
        anchors.pop();
    }
    let (p0, p1, p2) = if anchors.len() >= 3 {
        (anchors[0], anchors[anchors.len() / 3], anchors[anchors.len() * 2 / 3])
    } else {
        (samples[0], samples[samples.len() / 2], *samples.last()?)
    };
    let d = 2.0 * (p0.x * (p1.y - p2.y) + p1.x * (p2.y - p0.y) + p2.x * (p0.y - p1.y));
    let scale2 = p0.distance(p1).max(p1.distance(p2)).max(p2.distance(p0)).powi(2);
    if !d.is_finite() || d.abs() <= scale2 * 1e-9 {
        return None;
    }
    let q0 = p0.x * p0.x + p0.y * p0.y;
    let q1 = p1.x * p1.x + p1.y * p1.y;
    let q2 = p2.x * p2.x + p2.y * p2.y;
    let centre = Point::new(
        (q0 * (p1.y - p2.y) + q1 * (p2.y - p0.y) + q2 * (p0.y - p1.y)) / d,
        (q0 * (p2.x - p1.x) + q1 * (p0.x - p2.x) + q2 * (p1.x - p0.x)) / d,
    );
    let radius = centre.distance(p0);
    if !centre.x.is_finite() || !centre.y.is_finite() || !radius.is_finite() || radius <= 1e-9 {
        return None;
    }
    // The tolerance is a fraction of the smaller of the radius and the curve's extent, so the large
    // radius of a shallow curve does not loosen it.
    let (lo, hi) = samples
        .iter()
        .fold((samples[0], samples[0]), |(lo, hi), p| (Point::new(lo.x.min(p.x), lo.y.min(p.y)), Point::new(hi.x.max(p.x), hi.y.max(p.y))));
    let tolerance = (radius.min(lo.distance(hi)) * 5e-4).max(1e-6);
    if samples.iter().any(|p| (centre.distance(*p) - radius).abs() > tolerance) {
        return None;
    }
    // Verify that the curve progresses monotonically around the circle without reversing,
    // both along each cubic segment's angular derivative and across sampled intervals,
    // and that closed subpaths make exactly one full turn while open subpaths do not exceed one turn.
    let mut total_turn = 0.0;
    let mut dir: Option<bool> = None;
    let ang_threshold = radius * radius * 1e-9;
    let mut seg_from = sub.start;
    for seg in &sub.segs {
        let Seg::Cubic(a, b, to) = *seg else { return None };
        for step in 0..=32 {
            let t = f64::from(step) / 32.0;
            let p = cubic_point(seg_from, a, b, to, t);
            let u = 1.0 - t;
            let dx = 3.0 * u * u * (a.x - seg_from.x) + 6.0 * u * t * (b.x - a.x) + 3.0 * t * t * (to.x - b.x);
            let dy = 3.0 * u * u * (a.y - seg_from.y) + 6.0 * u * t * (b.y - a.y) + 3.0 * t * t * (to.y - b.y);
            let cross = (p.x - centre.x) * dy - (p.y - centre.y) * dx;
            if cross.abs() > ang_threshold {
                let is_ccw = cross > 0.0;
                if let Some(expected_ccw) = dir {
                    if is_ccw != expected_ccw {
                        return None;
                    }
                } else {
                    dir = Some(is_ccw);
                }
            }
        }
        seg_from = to;
    }
    for w in samples.windows(2) {
        let (p0, p1) = (w[0], w[1]);
        let (v0x, v0y) = (p0.x - centre.x, p0.y - centre.y);
        let (v1x, v1y) = (p1.x - centre.x, p1.y - centre.y);
        let cross = v0x * v1y - v0y * v1x;
        let dot = v0x * v1x + v0y * v1y;
        let d_theta = cross.atan2(dot);
        if d_theta.abs() > 1e-9 {
            let is_ccw = d_theta > 0.0;
            if let Some(expected_ccw) = dir {
                if is_ccw != expected_ccw {
                    return None;
                }
            } else {
                dir = Some(is_ccw);
            }
            total_turn += d_theta;
        }
    }
    if sub.closed {
        if (total_turn.abs() - std::f64::consts::TAU).abs() > 1e-3 {
            return None;
        }
    } else if total_turn.abs() < 1e-6 || total_turn.abs() >= std::f64::consts::TAU - 1e-3 {
        return None;
    }
    Some(CircularSub { centre, radius, samples, turn: total_turn })
}

/// The points of the circle about `centre` of `radius` furthest left, right, up and down that lie on
/// its arc from `from` through `turn` radians, for the drawing extents.
fn arc_extrema(centre: Point, radius: f64, from: Point, turn: f64) -> Vec<Point> {
    let start = (from.y - centre.y).atan2(from.x - centre.x);
    (0..4)
        .map(|k| f64::from(k) * std::f64::consts::FRAC_PI_2)
        .filter(|a| ((a - start) * turn.signum()).rem_euclid(std::f64::consts::TAU) <= turn.abs())
        .map(|a| Point::new(centre.x + radius * a.cos(), centre.y + radius * a.sin()))
        .collect()
}

/// The most cubics one bulge arc is fitted to; the cubics after them start the next arc.
const MAX_ARC_RUN: usize = 64;

/// A subpath of straight segments and circular arcs as polyline vertices, in document space.
struct BulgedSub {
    /// The anchors, without a closed subpath's repeated start.
    pts: Vec<Point>,
    /// For each anchor, the angle (radians, document space) the segment that starts there turns
    /// through: 0 for a straight segment.
    turns: Vec<f64>,
    /// The arcs' extreme points ([`arc_extrema`]), for the drawing extents.
    extrema: Vec<Point>,
}

/// Fit a subpath with curves to straight segments and circular arcs: each run of cubics on one
/// circle, turning one way and less than a whole turn, becomes one arc ([`circular_subpath`]'s
/// tolerance). `None` when the subpath has no curves or a curve that is not a circular arc.
fn bulged_subpath(sub: &Sub) -> Option<BulgedSub> {
    if !sub.segs.iter().any(|s| matches!(s, Seg::Cubic(..))) {
        return None;
    }
    let mut pts = vec![sub.start];
    let mut turns = vec![];
    let mut extrema = vec![];
    let mut from = sub.start;
    let mut i = 0;
    while let Some(seg) = sub.segs.get(i) {
        if let Seg::Line(p) = *seg {
            turns.push(0.0);
            pts.push(p);
            from = p;
            i += 1;
            continue;
        }
        let mut best = None;
        let mut j = i;
        while j < sub.segs.len() && j - i < MAX_ARC_RUN && matches!(sub.segs[j], Seg::Cubic(..)) {
            let run = Sub { start: from, segs: sub.segs[i..=j].to_vec(), closed: false };
            let Some(arc) = circular_subpath(&run) else { break };
            best = Some((j, arc));
            j += 1;
        }
        let (j, arc) = best?;
        turns.push(arc.turn);
        extrema.extend(arc_extrema(arc.centre, arc.radius, from, arc.turn));
        from = sub.segs[j].end();
        pts.push(from);
        i = j + 1;
    }
    if sub.closed && pts.last().is_some_and(|p| p.distance(sub.start) <= 1e-9) {
        pts.pop();
    } else {
        // The segment from the last anchor: the straight closing edge, or none for an open subpath.
        turns.push(0.0);
    }
    (pts.len() >= 2).then_some(BulgedSub { pts, turns, extrema })
}

/// A closed subpath that is the four-cubic circle under an affine map: an ellipse, or a circle
/// scaled out of proportion. `u` and `v` are the conjugate semi-diameters through its first two
/// anchors.
struct EllipticalSub {
    centre: Point,
    u: Vec2,
    v: Vec2,
}

/// Fit a closed subpath of four cubics to one ellipse. Its anchors give the center and two
/// conjugate semi-diameters; the subpath mapped by their inverse must pass [`circular_subpath`] as
/// the unit circle, so the same tolerance and turn checks apply.
fn elliptical_subpath(sub: &Sub) -> Option<EllipticalSub> {
    if !sub.closed || sub.segs.len() != 4 {
        return None;
    }
    let (a0, a1, a2) = (sub.start, sub.segs.first()?.end(), sub.segs.get(1)?.end());
    let centre = a0.midpoint(a2);
    let (u, v) = (a0 - centre, a1 - centre);
    let det = u.cross(v);
    let scale2 = u.hypot2().max(v.hypot2());
    if !det.is_finite() || !scale2.is_finite() || det.abs() <= scale2 * 1e-9 {
        return None;
    }
    let unit = |p: Point| {
        let d = p - centre;
        Point::new(d.cross(v) / det, u.cross(d) / det)
    };
    let mut segs = Vec::with_capacity(4);
    for seg in &sub.segs {
        let Seg::Cubic(a, b, to) = *seg else { return None };
        segs.push(Seg::Cubic(unit(a), unit(b), unit(to)));
    }
    let circle = circular_subpath(&Sub { start: unit(sub.start), segs, closed: true })?;
    if circle.centre.to_vec2().hypot() > 5e-4 || (circle.radius - 1.0).abs() > 5e-4 {
        return None;
    }
    Some(EllipticalSub { centre, u, v })
}

fn angle_deg(p: Point, centre: Point) -> f64 {
    (p.y - centre.y).atan2(p.x - centre.x).to_degrees().rem_euclid(360.0)
}

fn on_ccw_arc(start: f64, end: f64, angle: f64) -> bool {
    (angle - start).rem_euclid(360.0) <= (end - start).rem_euclid(360.0) + 1e-7
}

/// The subpaths of `bp` (quadratics raised to cubics).
fn subpaths(bp: &BezPath) -> Vec<Sub> {
    let mut out = vec![];
    let mut cur: Option<Sub> = None;
    let mut last = Point::ZERO;
    for el in bp.elements() {
        let seg = match *el {
            PathEl::MoveTo(p) => {
                out.extend(cur.replace(Sub { start: p, segs: vec![], closed: false }));
                last = p;
                continue;
            }
            PathEl::ClosePath => {
                if let Some(mut s) = cur.take() {
                    s.closed = true;
                    last = s.start;
                    out.push(s);
                }
                continue;
            }
            PathEl::LineTo(p) => Seg::Line(p),
            PathEl::QuadTo(q, p) => Seg::Cubic(last + (q - last) * (2.0 / 3.0), p + (q - p) * (2.0 / 3.0), p),
            PathEl::CurveTo(a, b, p) => Seg::Cubic(a, b, p),
        };
        last = seg.end();
        cur.get_or_insert_with(|| Sub { start: last, segs: vec![], closed: false }).segs.push(seg);
    }
    out.extend(cur);
    out
}

/// `bp` with each open subpath that can enclose an area closed, as a fill closes it: two or more
/// segments, or one curve. A single straight segment stays open.
fn closed_fill(bp: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let (mut segs, mut curved) = (0usize, false);
    let close = |out: &mut BezPath, segs: usize, curved: bool| {
        if segs >= 2 || (segs == 1 && curved) {
            out.close_path();
        }
    };
    for el in bp.elements() {
        match *el {
            PathEl::MoveTo(_) => {
                close(&mut out, segs, curved);
                (segs, curved) = (0, false);
            }
            PathEl::ClosePath => (segs, curved) = (0, false),
            PathEl::LineTo(_) => segs += 1,
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => (segs, curved) = (segs + 1, true),
        }
        out.push(*el);
    }
    close(&mut out, segs, curved);
    out
}

/// Unites the outlines of a non-zero fill. Returns `None` for a single subpath without overlaps,
/// and an error if the union fails or cleanup removes the entire outline of a single subpath.
fn united_fill(bp: &BezPath) -> Option<Result<BezPath, craft_pathops::PathOpsError>> {
    let several = bp.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count() > 1;
    if !vectorcraft_render::may_overlap(bp) {
        return None;
    }
    if !several && !overlaps_itself(bp) {
        return None;
    }
    let united = craft_pathops::try_normalize_in_parts(&PathData::from_bezpath(bp), FillRule::NonZero)
        .and_then(|path| if !several && path.is_empty() { Err(craft_pathops::PathOpsError::Degenerate) } else { Ok(path.to_bezpath()) });
    Some(united)
}

/// Checks whether the closed subpath of `bp` winds around any area more than once.
/// Returns true if the area calculation fails.
fn overlaps_itself(bp: &BezPath) -> bool {
    let closed = closed_fill(bp);
    let around = closed.control_box().inflate(1.0, 1.0);
    let frame = around.to_path(0.1);
    // A frame around the path adds a turn to every area in it. It is empty where the path goes around
    // once the other way, and filled elsewhere.
    let once_against = |frame: &BezPath| {
        let mut framed = closed.clone();
        framed.extend(frame.iter());
        non_zero_area(&framed).map(|filled| around.area() - filled)
    };
    let areas = (non_zero_area(&closed), once_against(&frame), once_against(&frame.reverse_subpaths()));
    let (Ok(all), Ok(one_way), Ok(other_way)) = areas else { return true };
    // Allow a small absolute error and roundoff proportional to the frame's area.
    let slack = 1e-6 + 1e-14 * around.area();
    all - one_way - other_way > slack
}

/// The area that a non-zero fill of `bp` covers.
fn non_zero_area(bp: &BezPath) -> Result<f64, craft_pathops::PathOpsError> {
    craft_pathops::try_area(&PathData::from_bezpath(bp), FillRule::NonZero)
}

/// How far from the outline of a fill a point still counts as on it.
const ON_OUTLINE: f64 = craft_pathops::DEFAULT_PRECISION;
/// The most times that [`thin_subpaths`] measures a line of a subpath from a line of the outline.
const MAX_MEASURED: usize = 50_000_000;

/// The lines of `segments` that have a length, with the curves flattened. `None` for more than `most`.
fn straight_lines(segments: impl Iterator<Item = PathSeg>, most: usize) -> Option<Vec<Line>> {
    let mut lines = vec![];
    for seg in segments {
        let mut from = seg.start();
        craft_geom::flatten([PathEl::MoveTo(from), seg.as_path_el()], ON_OUTLINE / 8.0, |el| {
            if let PathEl::LineTo(to) = el
                && from.distance_squared(to) > 0.0
            {
                lines.push(Line::new(from, to));
                from = to;
            }
        });
        if lines.len() > most {
            return None;
        }
    }
    Some(lines)
}

/// The stretch of `line` within [`ON_OUTLINE`] of `edge`, from 0 at the start of `line` to 1 at its end.
fn stretch_beside(line: Line, edge: Line) -> Option<(f64, f64)> {
    let (step, side) = (line.p1 - line.p0, edge.p1 - edge.p0);
    // Where a number that is `from` at the start of the line and grows by `by` along it goes from `low` to `high`.
    let between = |from: f64, by: f64, low: f64, high: f64| {
        if by == 0.0 {
            return (low <= from && from <= high).then_some((0.0, 1.0));
        }
        let (a, b) = ((low - from) / by, (high - from) / by);
        Some((a.min(b), a.max(b)))
    };
    // The points within a distance of the edge are a strip along it and a disk around each of its ends.
    let strip = || {
        let (start, length) = (line.p0 - edge.p0, side.hypot());
        let along = between(start.dot(side), step.dot(side), 0.0, length * length)?;
        let across = between(start.cross(side), step.cross(side), -ON_OUTLINE * length, ON_OUTLINE * length)?;
        Some((along.0.max(across.0), along.1.min(across.1)))
    };
    let disk = |center: Point| {
        let start = line.p0 - center;
        let (a, b, c) = (step.hypot2(), step.dot(start), start.hypot2() - ON_OUTLINE * ON_OUTLINE);
        let inside = b * b - a * c;
        (a > 0.0 && inside >= 0.0).then(|| ((-b - inside.sqrt()) / a, (-b + inside.sqrt()) / a))
    };
    let parts = [strip(), disk(edge.p0), disk(edge.p1)].into_iter().flatten();
    let on_line = parts.map(|(from, to)| (from.max(0.0), to.min(1.0))).filter(|(from, to)| from <= to);
    on_line.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// The first point of `piece` at which more than [`ON_OUTLINE`] of its length is not on `edges`, the lines of the
/// outline around it. `None` for a piece that is on them all along but for that much.
fn off_outline(piece: &[Line], edges: &[Line]) -> Option<Point> {
    let mut off = 0.0;
    for line in piece {
        let mut beside: Vec<(f64, f64)> = edges.iter().filter_map(|edge| stretch_beside(*line, *edge)).collect();
        beside.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reached = 0.0;
        for (from, to) in beside.into_iter().chain([(1.0, 1.0)]) {
            if from > reached {
                off += (from - reached) * line.length();
                if off > ON_OUTLINE {
                    return Some(line.eval(f64::midpoint(reached, from)));
                }
            }
            reached = f64::max(reached, to);
        }
    }
    None
}

/// What the subpaths of `bp` with no area, or an area too thin to survive cleanup, draw outside the
/// united `outline`, closed as [`closed_fill`] closes them. Each is cut where it crosses the outline, and
/// the first stretch of a piece that is not on the outline tells whether the piece lies outside. A piece on
/// the outline is left out. A subpath too complex to find its crossings is one piece, and one with a piece too
/// complex to compare with the outline is kept whole. The flag beside the result is then false.
fn thin_subpaths(bp: &BezPath, outline: &BezPath) -> (BezPath, bool) {
    let contours: Vec<(BezPath, PathData, Rect)> = outline
        .elements()
        .chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_)))
        .map(|c| {
            let contour: BezPath = c.iter().copied().collect();
            let (data, bounds) = (PathData::from_bezpath(&contour), contour.bounding_box());
            (contour, data, bounds)
        })
        .collect();
    let winding = |p: Point| {
        let around = contours.iter().filter(|(_, _, b)| b.x0 <= p.x && p.x <= b.x1 && b.y0 <= p.y && p.y <= b.y1);
        around.map(|(contour, ..)| contour.winding(p)).sum::<i32>()
    };
    let has_length = |seg: &PathSeg| seg.arclen(1e-3) > 0.0;
    let mut left = MAX_MEASURED;
    // `None` for a piece that is too complex to compare with the outline.
    let mut is_outside = |piece: SubPath| {
        let piece = straight_lines(PathData::single(piece).to_bezpath().segments(), MAX_POINTS)?;
        let Some(bounds) = piece.iter().map(Shape::bounding_box).reduce(|a, b| a.union(b)) else { return Some(false) };
        let around = bounds.inflate(ON_OUTLINE, ON_OUTLINE);
        let near = contours.iter().filter(|(_, _, b)| around.overlaps(*b)).flat_map(|(contour, ..)| contour.segments());
        let near = near.filter(|seg| around.overlaps(Shape::bounding_box(seg)));
        let edges = straight_lines(near, (left / piece.len()).min(MAX_POINTS))?;
        left -= piece.len() * edges.len();
        Some(off_outline(&piece, &edges).is_some_and(|p| winding(p) == 0))
    };
    let (mut work, mut all_cut) = (pathtools::Work::default(), true);
    let mut outside = |path: BezPath| {
        let (around, data) = (path.bounding_box().inflate(ON_OUTLINE, ON_OUTLINE), PathData::from_bezpath(&path));
        let Some(sp) = data.subpaths.first().filter(|_| path.segments().any(|seg| has_length(&seg))) else { return BezPath::new() };
        let edges: Vec<&PathData> = contours.iter().filter(|(_, _, b)| around.overlaps(*b)).map(|(_, edge, _)| edge).collect();
        if edges.is_empty() {
            return path;
        }
        let places = pathtools::crossings_on_within(&data, &edges, &mut work);
        all_cut &= places.is_some();
        let places: Vec<_> = places.into_iter().flatten().map(|(_, segment, t)| (segment, t)).collect();
        let stretches = pathtools::spans(sp, &places);
        let inside: Option<Vec<bool>> = stretches.iter().map(|&stretch| Some(!is_outside(pathtools::slice(sp, stretch))?)).collect();
        all_cut &= inside.is_some();
        let pieces = inside.and_then(|inside| pathtools::without_spans(sp, &stretches, &inside));
        pieces.map_or(path, |pieces| PathData::new(pieces).to_bezpath())
    };
    let mut out = BezPath::new();
    for sub in subpaths(bp) {
        let path = sub.open_path();
        // The area of an open path depends on where the path lies, so a single line is closed here too.
        let mut closed = path.clone();
        closed.close_path();
        let path = if sub.closed { closed.clone() } else { closed_fill(&path) };
        let wide = 2.0 * closed.area().abs() >= craft_pathops::DEFAULT_PRECISION * closed.perimeter(1e-3);
        let thin = || craft_pathops::try_normalize(&PathData::from_bezpath(&closed), FillRule::NonZero).is_ok_and(|area| area.is_empty());
        if !wide && thin() {
            out.extend(outside(path));
        }
    }
    (out, all_cut)
}

/// The most pixels of an image written (it is held decoded, as RGBA and encoded at once).
const MAX_IMAGE_PIXELS: u64 = 64 << 20;

/// The most entities (handles) a drawing is written with.
const MAX_ENTITIES: u32 = 10_000_000;

/// The largest x or y a path may have to be flattened, and the most points its polygons keep.
const MAX_COORD: f64 = 1e9;
const MAX_POINTS: usize = if cfg!(test) { 100_000 } else { 4_000_000 };
/// The most segments flattening one path makes, kept or not (repeats of a point are dropped).
const MAX_FLATTEN_SEGMENTS: usize = 4 * MAX_POINTS;

const SYMBOLS_LEFT_OUT: &str = "symbols placed inside symbols hold too many objects for DXF: the instances past that were left out";
/// The warning for symbol instances past [`MAX_NEST`].
pub(crate) const NESTED: &str = "symbols nested more than 8 deep in symbols and brush art are left out";
/// The warning for brush art past [`MAX_NEST`] that [`DEEP_BRUSH_WORK`] ends the check of.
pub(crate) const NESTED_UNCHECKED: &str =
    "symbols nested more than 8 deep in brush art may have been left out: the brush art is too large to check in full";

/// The most objects, anchors and bytes of type an export makes of brush art past [`MAX_NEST`] to find
/// the symbols in it, the evaluated art of the live objects in it included.
const DEEP_BRUSH_WORK: usize = 100_000;

/// Do the dashes of `d` start at the start of their pattern, as a linetype's do? A pattern of
/// odd length repeats twice in its linetype.
fn starts_with_pattern(d: &Dash) -> bool {
    if !d.is_dashed() || !d.offset.is_finite() {
        return true;
    }
    let period = d.pattern.iter().sum::<f64>() * if d.pattern.len() % 2 == 1 { 2.0 } else { 1.0 };
    let phase = d.offset.rem_euclid(period);
    phase.min(period - phase) <= period * 1e-9
}

/// `bp` flattened into polygons (each closing implicitly), consecutive repeats dropped.
fn polygons(bp: &BezPath) -> Vec<Vec<Point>> {
    // Far outside any drawing, a curve flattens to millions of points at this tolerance.
    let b = bp.control_box();
    if !matches!(
        b.x0.abs().max(b.x1.abs()).max(b.y0.abs()).max(b.y1.abs()).partial_cmp(&MAX_COORD),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    ) {
        return vec![];
    }
    let mut out: Vec<Vec<Point>> = vec![];
    let mut cur: Vec<Point> = vec![];
    // Points kept, and segments made: once either budget is spent, no further curve is flattened.
    let points = std::cell::Cell::new(0usize);
    let segments = std::cell::Cell::new(0usize);
    let push = |p: Point, cur: &mut Vec<Point>| {
        segments.set(segments.get() + 1);
        if points.get() < MAX_POINTS && cur.last().is_none_or(|q| q.distance(p) > 1e-9) {
            points.set(points.get() + 1);
            cur.push(p);
        }
    };
    let elements = bp.iter().take_while(|_| points.get() < MAX_POINTS && segments.get() < MAX_FLATTEN_SEGMENTS);
    // Each curve is flattened into a bounded number of segments, however large it is.
    craft_geom::flatten(elements, FLATNESS, |el| match el {
        PathEl::MoveTo(p) => {
            out.push(std::mem::take(&mut cur));
            push(p, &mut cur);
        }
        PathEl::LineTo(p) => push(p, &mut cur),
        PathEl::ClosePath => out.push(std::mem::take(&mut cur)),
        _ => {}
    });
    out.push(cur);
    for poly in &mut out {
        if poly.len() > 1 && poly.first().zip(poly.last()).is_some_and(|(a, b)| a.distance(*b) <= 1e-9) {
            poly.pop();
        }
    }
    out.retain(|p| p.len() >= 2);
    out
}

/// A DXF symbol name (layer, text style) from `name`: from DXF 2000 up to 255 characters
/// without `<>/\":;?*|=`` ` ``; before, up to 31 letters, digits, `$`, `-` and `_`, in capitals.
fn symbol_name(name: &str, long: bool) -> String {
    let s: String = if long {
        let bad = |c: char| c.is_control() || "<>/\\\":;?*|=`".contains(c);
        name.trim().chars().map(|c| if bad(c) { '_' } else { c }).take(255).collect()
    } else {
        name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || "$-_".contains(c) { c.to_ascii_uppercase() } else { '_' }).take(31).collect()
    };
    s.trim().to_string()
}

/// The names a DXF table holds (compared in any case), and the next suffix to try for each base,
/// so identical names don't each search the suffixes before.
#[derive(Default)]
struct Names {
    taken: std::collections::HashSet<String>,
    next: HashMap<String, usize>,
}

impl Names {
    /// Names that are there already.
    fn with(names: &[&str]) -> Self {
        Self { taken: names.iter().map(|n| n.to_lowercase()).collect(), next: HashMap::new() }
    }

    /// `base` made unique by `_2`, `_3`…, within `max` characters; the name is taken from now on.
    fn unique(&mut self, base: &str, max: usize) -> String {
        let base = if base.is_empty() { "Layer".to_string() } else { base.to_string() };
        if self.taken.insert(base.to_lowercase()) {
            return base;
        }
        let next = self.next.entry(base.to_lowercase()).or_insert(2);
        loop {
            let suffix = format!("_{next}");
            *next += 1;
            let keep: String = base.chars().take(max.saturating_sub(suffix.len())).collect();
            let name = format!("{keep}{suffix}");
            if self.taken.insert(name.to_lowercase()) {
                return name;
            }
        }
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Does a clipping path with this `outline` ([`vectorcraft_effects::clip_outline`]) show the art it
/// clips, in `region` when one is given? Without an outline that encloses an area it clips to
/// nothing. Making the outline here reports no stroke lobes, as nothing is written from it.
fn clip_shows(region: Option<Rect>, outline: impl FnOnce() -> Option<(BezPath, FillRule)>) -> bool {
    let shows = |path: &BezPath, rule| region.is_none_or(|r| overlaps(path.bounding_box(), r)) && encloses_area(path, rule);
    stroke::without_lobe_fallback(outline).is_some_and(|(path, rule)| shows(&path, rule))
}

/// The layer flags art inherits from the layers around it.
#[derive(Clone, Copy)]
struct LayerFlags {
    off: bool,
    locked: bool,
    plot: bool,
}

pub(crate) struct Scene<'a> {
    doc: &'a Document,
    /// The art boxes of `doc`'s symbols, which the walk measures symbol instances by when it
    /// crops to the region ([`SymbolBoxes::quick`]).
    symbols: SymbolBoxes<'a>,
    /// `symbols` with room for brush art ([`SymbolBoxes::with_brush_art`]).
    brushed_symbols: SymbolBoxes<'a>,
    o: &'a DxfOptions,
    /// Document space → drawing units (y up, origin at the region's bottom-left).
    to_dxf: Affine,
    /// Drawing units per point.
    k: f64,
    /// The entities written so far: those of model space, or of the group block being written.
    e: Codes,
    /// The owner of the entities in `e`: model space, or the group block's record.
    owner: Handle,
    /// Group blocks written so far ([`DxfOptions::group_blocks`]), each after the blocks it inserts.
    blocks: Vec<Block>,
    block_names: Names,
    next: u32,
    layers: Vec<Layer>,
    layer_names: Names,
    /// The DXF layer art goes on, and its flags.
    layer: String,
    flags: LayerFlags,
    linetypes: Vec<LineType>,
    /// (style name, font family).
    styles: Vec<(String, String)>,
    style_names: Names,
    images: Vec<ImageDef>,
    files: Vec<DxfImage>,
    /// Image keys, and whether they show through the CMYK profile they embed → index into `images`
    /// (`None`: left out).
    by_key: HashMap<(String, bool), Option<usize>>,
    warnings: Vec<String>,
    /// What was left out because an option asked for it ([`DxfOutput::setting_notes`]).
    setting_notes: Vec<String>,
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in brush art.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    extents: Option<[f64; 4]>,
    /// How many points the entities written so far have placed: art that adds none wrote no entity.
    points: u64,
    /// How many objects that draw something were left out off the region, counted inside an object
    /// with a raster effect.
    cropped: usize,
    /// Whether the current object is inside one with a raster effect, or has one.
    raster: bool,
    /// Objects left to look at for `cropped` and the raster effects warning.
    look_left: usize,
    /// The opacity of the containers around the current object.
    opacity: f32,
    /// Symbols and brush art being written inside one another.
    nest: u32,
    /// Objects the symbol instances written held, together
    /// ([`vectorcraft_doc::MAX_SYMBOL_NODES`]).
    symbol_nodes: u64,
    /// What is left of [`DEEP_BRUSH_WORK`].
    deep_brush_left: usize,
    /// Whether the own art of each brush met past [`MAX_NEST`] shows a symbol, by the address of the
    /// brush, which is kept with it ([`Self::brush_shows_symbol`]).
    deep_brushes: HashMap<*const vectorcraft_brush::Brush, (Arc<vectorcraft_brush::Brush>, bool)>,
}

/// What one text entity holds of laid-out type: the glyphs of one run on one line, or those of a list
/// marker without its tab.
struct TextPiece<'a> {
    glyphs: Vec<&'a vectorcraft_text::PositionedGlyph>,
    /// The characters that the glyphs stand for, without the white space that ends a run's.
    text: Cow<'a, str>,
}

/// The text entities of type with the text `plain`, laid out as `layout`, line by line. A piece that
/// holds only white space is left out.
fn text_pieces<'a>(plain: &'a str, layout: &'a vectorcraft_text::TextLayout) -> impl Iterator<Item = TextPiece<'a>> {
    layout.lines.iter().flat_map(move |line| {
        let mut pieces = vec![];
        let Some(glyphs) = layout.glyphs.get(line.glyph_start..line.glyph_end) else { return pieces };
        let marked: Vec<(usize, &vectorcraft_text::PositionedGlyph, Option<&vectorcraft_text::ListMarker>)> =
            glyphs.iter().enumerate().map(|(k, g)| (line.glyph_start + k, g, layout.marker_of(line.glyph_start + k))).collect();
        for chunk in marked.chunk_by(|x, y| x.1.run == y.1.run && x.2.is_some() == y.2.is_some()) {
            let glyphs: Vec<&vectorcraft_text::PositionedGlyph> =
                chunk.iter().filter(|(k, _, m)| m.is_none_or(|m| m.tab != *k)).map(|(_, g, _)| *g).collect();
            let text = match chunk.first().and_then(|(_, _, m)| *m) {
                // A right-to-left paragraph's marker is drawn with its number's period at the
                // number's left; the entity holds the characters in that order.
                Some(m) => match m.text.strip_suffix('.') {
                    Some(number) if layout.glyphs.get(m.tab).is_some_and(|g| g.rtl) => Cow::Owned(format!(".{number}")),
                    _ => Cow::Borrowed(m.text.as_str()),
                },
                None => {
                    let from = glyphs.iter().map(|g| g.byte).min().unwrap_or_default();
                    let to = glyphs.iter().map(|g| g.byte + g.len).max().unwrap_or_default();
                    Cow::Borrowed(plain.get(from..to).unwrap_or_default().trim_end())
                }
            };
            if !glyphs.is_empty() && !text.trim().is_empty() {
                pieces.push(TextPiece { glyphs, text });
            }
        }
        pieces
    })
}

/// Does an app that opens the file put the characters of a text entity of type `t` in another order than
/// the Standard composer of their paragraph, which sets them in typed order?
fn loses_typed_order(t: &TextObject) -> bool {
    if !vectorcraft_text::typed_order_can_change(t) {
        return false;
    }
    let plain = t.plain_text();
    let breaks: Vec<usize> = plain.match_indices('\n').map(|(at, _)| at).collect();
    let layout = vectorcraft_text::laid_out(t);
    text_pieces(&plain, &layout).any(|piece| {
        let paragraph = piece.glyphs.first().map_or(0, |g| breaks.partition_point(|at| *at < g.byte));
        if t.para_at(paragraph).composer.shapes_complex_scripts() {
            return false;
        }
        // A text entity has a space for a tab and a break and leaves out other control characters, and an
        // app can take its direction from its first letter.
        let breaks_to_spaces = piece.text.chars().map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c });
        let written: String = breaks_to_spaces.filter(|c| !c.is_control()).collect();
        vectorcraft_text::has_rtl_letter(&written) || vectorcraft_text::reader_sets_rtl(&written)
    })
}

impl<'a> Scene<'a> {
    pub fn new(doc: &'a Document, o: &'a DxfOptions) -> Self {
        let k = o.scale / o.unit.points();
        let r = o.region;
        Self {
            doc,
            symbols: doc.symbol_boxes().quick(),
            brushed_symbols: doc.symbol_boxes().quick().with_brush_art(vectorcraft_brush::instance_reach),
            o,
            to_dxf: Affine::new([k, 0.0, 0.0, -k, -r.x0 * k, r.y1 * k]),
            k,
            e: Codes::new(o.version.into()),
            owner: fixed::MODEL_RECORD,
            blocks: vec![],
            block_names: Names::with(&["*Model_Space", "*Paper_Space"]),
            next: fixed::FIRST_FREE,
            layers: vec![],
            layer_names: Names::with(&["0", "Defpoints"]),
            layer: "0".into(),
            flags: LayerFlags { off: false, locked: false, plot: true },
            linetypes: vec![],
            styles: vec![],
            style_names: Names::with(&[STANDARD_STYLE]),
            images: vec![],
            files: vec![],
            by_key: HashMap::new(),
            warnings: vec![],
            setting_notes: vec![],
            brushes: Default::default(),
            brush_effects: vectorcraft_effects::BrushArtBaker::with_unclipped_slices(),
            extents: None,
            points: 0,
            cropped: 0,
            raster: false,
            look_left: vectorcraft_effects::MAX_LOOKED_AT,
            opacity: 1.0,
            nest: 0,
            #[cfg(test)]
            symbol_nodes: crate::expansion_test::initial_used(),
            #[cfg(not(test))]
            symbol_nodes: 0,
            deep_brush_left: DEEP_BRUSH_WORK,
            deep_brushes: HashMap::new(),
        }
    }

    pub fn run(mut self) -> DxfOutput {
        if self.o.colors == ColorDepth::True && !self.o.version.true_color() {
            self.warn(NO_TRUE_COLOR);
        }
        let doc = self.doc;
        // DXF clips nothing, so the art of 9-sliced symbols has no clipped cells, also in the art that
        // live objects and type are written as.
        vectorcraft_effects::without_slice_clips(|| {
            for l in &doc.layers {
                self.node(l, false);
            }
        });
        let r = self.o.region;
        let limits = [0.0, 0.0, r.width() * self.k, r.height() * self.k];
        let one = (self.o.scale - 1.0).abs() < 1e-12;
        let insunits = if one { crate::insunits_code(self.o.unit).unwrap_or(0) } else { 0 };
        if insunits != 0 && !self.o.version.r2000() {
            self.warn(NO_UNITS);
        }
        let metric = matches!(self.o.unit, Unit::Millimeters | Unit::Centimeters | Unit::Meters | Unit::Q | Unit::Ha);
        if one && crate::insunits_code(self.o.unit).is_none() {
            // Before 2000 the file has no `$MEASUREMENT` either, and reads back in millimeters.
            self.warn(&no_unit_code(self.o.unit, metric || !self.o.version.r2000()));
        }
        let drawing = Drawing {
            version: self.o.version.into(),
            layers: self.layers,
            linetypes: self.linetypes,
            styles: self.styles,
            images: self.images,
            blocks: self.blocks,
            entities: self.e.into_string(),
            extents: self.extents.unwrap_or(limits),
            limits,
            insunits,
            metric,
            next: self.next,
        };
        DxfOutput { bytes: drawing.write().into_bytes(), images: self.files, warnings: self.warnings, setting_notes: self.setting_notes }
    }

    /// Note `w`, once, about something of the document that the drawing leaves out or that reaches
    /// it changed. A note about an option goes to [`Self::note_setting`].
    fn warn(&mut self, w: &str) {
        if !self.warned(w) {
            self.warnings.push(w.to_string());
        }
    }

    fn warned(&self, w: &str) -> bool {
        self.warnings.iter().any(|x| x == w)
    }

    /// Note `w`, once, about something left out because an option turns it off.
    fn note_setting(&mut self, w: &str) {
        if !self.setting_notes.iter().any(|x| x == w) {
            self.setting_notes.push(w.to_string());
        }
    }

    fn handle(&mut self) -> Handle {
        let h = Handle(self.next);
        self.next = self.next.saturating_add(1);
        h
    }

    /// A document point in drawing units, counted in the extents and in [`Self::points`].
    fn pt(&mut self, p: Point) -> Point {
        self.points += 1;
        let q = self.to_dxf * p;
        let e = self.extents.get_or_insert([q.x, q.y, q.x, q.y]);
        *e = [e[0].min(q.x), e[1].min(q.y), e[2].max(q.x), e[3].max(q.y)];
        q
    }

    fn node(&mut self, n: &Node, force: bool) {
        // Ruler guides draw on screen only: no entity and no loss warning.
        if n.is_ruler_guide() || n.is_template() {
            return;
        }
        // Symbols that hold symbols are written in full for each instance: depth alone doesn't
        // bound how many entities that is.
        if self.next.saturating_sub(fixed::FIRST_FREE) > MAX_ENTITIES {
            self.warn("the drawing is too large for DXF: what follows 10 million entities was left out");
            return;
        }
        // Hidden layers are written, switched off.
        let layer = n.is_layer();
        if !force && !n.visible && !layer {
            return;
        }
        // Whether the visual box of `n` is off the region, so only what paints past it is written.
        // A layer without a clipping path is not measured, as its members are tested one by one.
        let mut off = false;
        if self.o.crop && !matches!(n.kind, NodeKind::Layer { clip: false, .. }) {
            match n.visual_bounds_with(&self.symbols) {
                Some(b) if !overlaps(b, self.o.region) => {
                    off = true;
                    // A layer off the region is still a DXF layer.
                    if !layer && !self.type_reaches_region(n, b) && !self.brush_art_reaches_region(n) {
                        self.count_cropped(n);
                        return;
                    }
                }
                None if !n.is_container() => return,
                _ => {}
            }
        }
        // A layer whose art is left out keeps its DXF layer, and its look loses nothing.
        let left_out = self.left_out(n.opacity);
        if left_out && !layer {
            return;
        }
        let (points, cropped) = (self.points, self.cropped);
        let opacity = self.opacity;
        self.opacity *= n.opacity.clamp(0.0, 1.0);
        let raster = self.raster;
        self.raster = raster || vectorcraft_effects::has_raster_effects(n);
        match &n.kind {
            NodeKind::Layer { children, clip, .. } => {
                let outer = self.open_layer(n);
                self.children(children, *clip);
                (self.layer, self.flags) = outer;
            }
            NodeKind::Group { children, clip } if self.o.group_blocks => self.group_block(n, children, *clip),
            NodeKind::Group { children, clip } => self.children(children, *clip),
            NodeKind::Path { path, rule, guide, .. } => {
                if !*guide {
                    self.shape(n, &path.to_bezpath(), *rule, off);
                }
            }
            NodeKind::Compound { children, rule } => {
                let mut bp = BezPath::new();
                for child in children {
                    if let Some(path) = child.path_data() {
                        bp.extend(path.to_bezpath());
                    }
                }
                self.shape(n, &bp, *rule, off);
            }
            NodeKind::Text(t) => self.text(n, t),
            // An image paints no brush art, so nothing of it reaches past its frame.
            NodeKind::Image(_) if off => {}
            NodeKind::Image(im) => match vectorcraft_doc::image_quad::nearest_affine(n) {
                // DXF clips nothing, so a distorted image is written at the affine placement nearest
                // its corners, with the warning once it is written.
                Some(xf) => {
                    if self.image(
                        &ImageObject { xf, ..self.doc.shown_image(n, im).into_owned() },
                        vectorcraft_render::shows_embedded_profile(self.doc, n),
                    ) {
                        self.warn(DISTORTED_IMAGES);
                    }
                }
                None => {
                    self.image(&self.doc.shown_image(n, im), vectorcraft_render::shows_embedded_profile(self.doc, n));
                }
            },
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                if self.symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES {
                    // Spent: no more instances are looked at, so what's left costs nothing.
                    self.warn(SYMBOLS_LEFT_OUT);
                } else if let Some(sym) = doc.symbols.iter().find(|s| &s.name == symbol)
                    && self.fits_nesting()
                {
                    // Symbols holding instances of symbols are written in full for each instance,
                    // empty or not: every instance's art counts against one budget for the export.
                    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                    let count = art.count_with_masks() as u64;
                    // Counted as `place_symbol_art_unclipped` places it: no clip groups.
                    let most = doc.symbol_slice_map(symbol, *xf).map_or(count, |m| m.most_placed_unclipped(&art, doc));
                    let placed = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
                        let placed = doc.place_symbol_art_unclipped(symbol, &art, *xf);
                        let n = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
                        (placed, n)
                    });
                    match placed {
                        Some(Some(art)) => {
                            self.nest += 1;
                            self.node(&art, true);
                            self.nest -= 1;
                        }
                        Some(None) => {}
                        None => {
                            self.warn(SYMBOLS_LEFT_OUT);
                        }
                    }
                }
            }
            // Live blends, envelopes, meshes and repeats are written as their evaluated art.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. } => {
                let written = vectorcraft_effects::WrittenArt { masks: false, ..Default::default() };
                let (g, undistorted) = vectorcraft_effects::expand_finding_undistorted(self.doc, n, written, || self.live_art(n));
                for c in g.children().into_iter().flatten() {
                    self.node(c, false);
                }
                if undistorted && self.points > points {
                    self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                }
            }
            // Ruler guides draw on screen only.
            NodeKind::RulerGuide { .. } => {}
        }
        self.opacity = opacity;
        self.raster = raster;
        let written = self.points > points;
        // Off the region, a look loses nothing unless some of its art was written.
        if !left_out && (!off || written) {
            stroke::note_baked_lobe_fallback(n);
            stroke::note_baked_compound_lobe_fallback(n);
            self.note_losses(n, written, self.cropped > cropped);
        }
        if off && !written && self.cropped == cropped {
            self.count_cropped(n);
        }
    }

    /// Whether the art of one more symbol can be written inside the art being written: not past
    /// [`MAX_NEST`], with a warning.
    fn fits_nesting(&mut self) -> bool {
        let fits = self.nest < MAX_NEST;
        if !fits {
            self.warn(NESTED);
        }
        fits
    }

    /// The art that live object `n` is written as, with the fills and strokes of the groups in it as
    /// paths ([`vectorcraft_effects::expand_painted`]).
    fn live_art(&mut self, n: &Node) -> Node {
        let expand = || vectorcraft_effects::expand_live_deep(Some(self.doc), n);
        let (art, painted) = vectorcraft_effects::expand_painted(self.doc, expand);
        if !painted {
            self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
        }
        art
    }

    /// Count `n`, left out off the region, in [`Self::cropped`] when it is inside an object with a
    /// raster effect and draws something.
    fn count_cropped(&mut self, n: &Node) {
        if self.raster && !self.warned(RASTER_FX) && !self.left_out(n.opacity) {
            // Art at 0% opacity counts in the versions that write it.
            let (doc, clear_counts, mut left) = (self.doc, self.o.version.true_color(), self.look_left);
            let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| self.brushes.art_along(doc, path, st, left);
            let draws = vectorcraft_effects::art_draws(doc, n, clear_counts, &mut left, &mut art);
            self.look_left = left;
            self.cropped += usize::from(draws);
        }
    }

    /// Can the type in `n`, whose visual box `b` is off the region, paint past that box onto the
    /// region ([`vectorcraft_effects::type_reach_within`])? The pieces of outlined type are tested
    /// again one by one. Type written as text entities counts its glyphs alone: a text entity has no
    /// stroke, and the ruby and the inline graphics in the type are not written.
    fn type_reaches_region(&self, n: &Node, b: Rect) -> bool {
        let outlines_reach = || {
            let reach = vectorcraft_effects::type_reach_within(&self.symbols, n);
            reach > 0.0 && overlaps(b.inflate(reach, reach), self.o.region)
        };
        if let NodeKind::Text(t) = &n.kind
            && self.keeps_text(t)
        {
            let on_region = |glyphs: Rect| overlaps(t.xf.transform_rect_bbox(glyphs), self.o.region);
            // The layout's box holds the glyphs, so type whose known box is off the region is laid out
            // only to find whether it is outlined, where its outlines can reach the region.
            let off = t.cached_bounds.is_some_and(|b| !on_region(b));
            if off && !outlines_reach() {
                return false;
            }
            if !loses_typed_order(t) {
                let db = vectorcraft_text::FontDb::global();
                // One by one: the region can lie between two glyphs.
                return !off && vectorcraft_text::laid_out(&db.font_heights_resolved(t)).glyph_inks().any(on_region);
            }
        }
        outlines_reach()
    }

    /// Can the brush art along the strokes in `n` reach the region
    /// ([`vectorcraft_brush::reach_within`], `brushed_symbols` for symbol art, and
    /// [`vectorcraft_effects::BrushArtBaker::reach`] for live effects)? Along glyphs
    /// outside a type area it reaches that much past the type's own reach. Its pieces are tested
    /// again one by one. Only [`Preserve::Appearance`] writes brush art.
    fn brush_art_reaches_region(&self, n: &Node) -> bool {
        if self.o.preserve != Preserve::Appearance {
            return false;
        }
        let reach = vectorcraft_brush::reach_within(&self.brushed_symbols, n)
            + vectorcraft_effects::type_reach_within(&self.brushed_symbols, n)
            + self.brush_effects.reach(&self.brushed_symbols, &self.brushes, n);
        n.visual_bounds_with(&self.brushed_symbols).is_some_and(|b| overlaps(b.inflate(reach, reach), self.o.region))
    }

    /// Do the options keep type `t` as text entities? Preserve Appearance and Outline Text write all
    /// type as glyph outlines, and type on a path is always outlined.
    fn keeps_text(&self, t: &TextObject) -> bool {
        self.o.preserve != Preserve::Appearance && !self.o.outline_text && !matches!(t.kind, TextKind::OnPath { .. })
    }

    /// Is type `t` written as glyph outlines? The options ask for them, or text entities would lose
    /// the order that a Standard composer sets its characters in ([`loses_typed_order`]).
    fn outlines_type(&self, t: &TextObject) -> bool {
        !self.keeps_text(t) || loses_typed_order(t)
    }

    /// A container's children; a clipping container's clipping path paints its fills below the
    /// others and its strokes over them. The fills and the clipped art are written only if the
    /// outline of the clipping path encloses an area, on the region when the drawing is cropped to
    /// it. Otherwise the container's sublayers are written as empty DXF layers.
    fn children(&mut self, children: &[std::sync::Arc<Node>], clip: bool) {
        let Some((clip_path, rest)) = clip.then(|| vectorcraft_doc::split_clipping_path(children)).flatten() else {
            children.iter().for_each(|c| self.node(c, false));
            return;
        };
        let paint = clip_path.clip_paint();
        if let Some(background) = &paint.background {
            self.node(background, false);
        }
        let mut has_region = false;
        let outline = || {
            let outline = vectorcraft_effects::clip_outline(clip_path);
            has_region = outline.is_some();
            outline
        };
        if clip_shows(self.o.crop.then_some(self.o.region), outline) {
            if let Some(f) = &paint.fill {
                self.node(f, false);
            }
            let before = self.points;
            rest.for_each(|c| self.node(c, false));
            // Clipped art off the region is left out, not written whole.
            if self.points > before {
                self.warn(CLIPPING);
            }
        } else {
            self.empty_layers(rest);
        }
        if let Some(s) = clip_path.strokes_over_clip(paint.stroke, || has_region) {
            self.node(&s, false);
        }
    }

    /// The layers among `nodes`, their sublayers and the layers in their groups, as DXF layers
    /// without their art. As in [`Self::node`], a group that is hidden, left out or off the region
    /// gives none.
    fn empty_layers<'n>(&mut self, nodes: impl Iterator<Item = &'n std::sync::Arc<Node>>) {
        for n in nodes.filter(|n| !n.is_template()) {
            let (NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip }) = &n.kind else { continue };
            let layer = n.is_layer();
            if !layer && (!n.visible || self.left_out(n.opacity) || self.off_region(n)) {
                continue;
            }
            let outer = layer.then(|| self.open_layer(n));
            let opacity = self.opacity;
            self.opacity *= n.opacity.clamp(0.0, 1.0);
            // A layer that clips the others is no DXF layer.
            match clip.then(|| vectorcraft_doc::split_clipping_path(children)).flatten() {
                Some((_, rest)) => self.empty_layers(rest),
                None => self.empty_layers(children.iter()),
            }
            self.opacity = opacity;
            if let Some(outer) = outer {
                (self.layer, self.flags) = outer;
            }
        }
    }

    /// Is everything `n` paints off the region that the drawing is cropped to?
    fn off_region(&self, n: &Node) -> bool {
        self.o.crop
            && n.visual_bounds_with(&self.symbols)
                .is_some_and(|b| !overlaps(b, self.o.region) && !self.type_reaches_region(n, b) && !self.brush_art_reaches_region(n))
    }

    /// Group `n` as a block of its children's entities and an INSERT that places it on the current
    /// layer ([`DxfOptions::group_blocks`]). The block's base point is the drawing's origin, so its
    /// entities keep their coordinates. A group that writes no entity writes no block.
    fn group_block(&mut self, n: &Node, children: &[std::sync::Arc<Node>], clip: bool) {
        let (record, begin, end, insert) = (self.handle(), self.handle(), self.handle(), self.handle());
        let outer = std::mem::replace(&mut self.e, Codes::new(self.o.version.into()));
        let owner = std::mem::replace(&mut self.owner, record);
        self.children(children, clip);
        let entities = std::mem::replace(&mut self.e, outer).into_string();
        self.owner = owner;
        if entities.is_empty() {
            return;
        }
        let long = self.o.version.r2000();
        let base = symbol_name(n.name.as_deref().unwrap_or_default(), long);
        let base = if base.is_empty() { symbol_name("Group", long) } else { base };
        let name = self.block_names.unique(&base, if long { 255 } else { 31 });
        self.e.insert(insert, self.owner, &self.layer, &name);
        self.blocks.push(Block { name, record, begin, end, entities });
    }

    /// Warn about what DXF can't hold in `n`'s look, `written` being whether its art wrote any
    /// entity: a look changes nothing in the drawing without one, except a shadow or a glow that
    /// reaches the region from art `cropped` off it.
    fn note_losses(&mut self, n: &Node, written: bool, cropped: bool) {
        if written && n.blend != vectorcraft_color::BlendMode::Normal {
            self.warn("blending modes are left out");
        }
        if written && n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            self.warn("opacity masks are left out");
        }
        // Asked until the first warning: it can take the art of brushes.
        if !self.warned(RASTER_FX) {
            let (doc, mut left) = (self.doc, self.look_left);
            let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| self.brushes.art_along(doc, path, st, left);
            let draw = vectorcraft_effects::raster_effects_draw(doc, n, written || cropped, &mut left, &mut art);
            self.look_left = left;
            if draw {
                self.warn(RASTER_FX);
            }
        }
    }

    /// Make the DXF layer of document layer `n` the current one. Returns the layer that was current,
    /// with its flags.
    fn open_layer(&mut self, n: &Node) -> (String, LayerFlags) {
        let outer = self.flags;
        let printable = matches!(n.kind, NodeKind::Layer { printable: true, .. });
        self.flags = LayerFlags { off: outer.off || !n.visible, locked: outer.locked || n.locked, plot: outer.plot && printable };
        let layer = self.add_layer(n);
        (std::mem::replace(&mut self.layer, layer), outer)
    }

    /// A DXF layer for document layer `n`, with a name no other layer has.
    fn add_layer(&mut self, n: &Node) -> String {
        let long = self.o.version.r2000();
        let base = symbol_name(n.name.as_deref().unwrap_or("Layer"), long);
        let name = self.layer_names.unique(&base, if long { 255 } else { 31 });
        let aci = match n.kind {
            NodeKind::Layer { color, .. } => nearest_aci(color.rgb(), ColorDepth::Aci256),
            _ => 7,
        };
        let f = self.flags;
        self.layers.push(Layer { name: name.clone(), aci, off: f.off, locked: f.locked, plot: f.plot });
        name
    }

    /// One colour for a paint: a solid colour, the average of a gradient's stops, or a pattern's
    /// first solid fill. `None` for no paint and for a gradient whose every colour is at 0% opacity.
    fn paint_rgb(&mut self, p: &Paint) -> Option<[u8; 3]> {
        match p {
            Paint::None => None,
            Paint::Solid { color, .. } => Some(shown_rgb8(self.doc, color)),
            Paint::Gradient(g) if !g.gradient.stops.is_empty() && !gradient_has_positive_opacity(g) => None,
            Paint::Gradient(g) => Some(self.gradient_rgb(g)),
            Paint::Pattern { pattern, .. } => {
                self.warn("pattern fills are written as one colour");
                let first = self.doc.pattern(pattern).and_then(|def| def.first_solid());
                Some(first.map_or([128; 3], |c| shown_rgb8(self.doc, &c)))
            }
        }
    }

    /// The average colour of a gradient's stops, whatever their opacity, with a warning.
    fn gradient_rgb(&mut self, g: &GradientPaint) -> [u8; 3] {
        self.warn("gradients are written as one colour, the average of their stops");
        let stops = &g.gradient.stops;
        let n = stops.len().max(1) as f64;
        let sum = stops.iter().map(|s| shown_rgb8(self.doc, &s.color)).fold([0.0; 3], |a, c| [0, 1, 2].map(|i| a[i] + f64::from(c[i])));
        sum.map(|v| (v / n).round().clamp(0.0, 255.0) as u8)
    }

    /// Whether art at `opacity` (times the containers') is left out: it draws nothing, and the
    /// version has no transparency to write it with (before 2004), so it would be opaque.
    fn left_out(&self, opacity: f32) -> bool {
        !self.o.version.true_color() && self.opacity * opacity <= 0.0
    }

    /// The transparency of an entity at `opacity` (times the containers'): `None` when it is opaque,
    /// and before 2004, which has none, with a warning.
    fn alpha(&mut self, opacity: f32) -> Option<u8> {
        let opacity = (self.opacity * opacity).clamp(0.0, 1.0);
        if opacity >= 0.998 {
            None
        } else if self.o.version.true_color() {
            Some((opacity * 255.0).round() as u8)
        } else {
            self.warn(NO_TRANSPARENCY);
            None
        }
    }

    /// The entity style of colour `rgb` at `opacity` (times the containers'), with an optional
    /// stroke weight (points) and linetype.
    fn style(&mut self, rgb: [u8; 3], opacity: f32, weight: Option<f64>, linetype: Option<String>) -> EntityStyle {
        let v = self.o.version;
        let alpha = self.alpha(opacity);
        EntityStyle {
            aci: nearest_aci(rgb, self.o.colors),
            rgb: (self.o.colors == ColorDepth::True).then(|| u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]])),
            lineweight: weight.filter(|_| v.r2000()).map(|w| self.lineweight(w)),
            linetype,
            alpha,
        }
    }

    /// The DXF lineweight nearest to `width` points (scaled with the drawing when asked).
    fn lineweight(&mut self, width: f64) -> i32 {
        let hundredths = self.hundredths(width);
        if hundredths > f64::from(LINEWEIGHTS[LINEWEIGHTS.len() - 1]) + 5.0 {
            self.warn(WIDE_LINES);
        }
        Self::nearest_lineweight(hundredths)
    }

    /// The DXF lineweight nearest to `hundredths` of a millimeter.
    fn nearest_lineweight(hundredths: f64) -> i32 {
        let max = LINEWEIGHTS[LINEWEIGHTS.len() - 1];
        LINEWEIGHTS.into_iter().min_by(|a, b| (f64::from(*a) - hundredths).abs().total_cmp(&(f64::from(*b) - hundredths).abs())).unwrap_or(max)
    }

    /// `width` points in hundredths of a millimetre, the unit of DXF lineweights (scaled with
    /// the drawing when asked).
    fn hundredths(&self, width: f64) -> f64 {
        let scale = if self.o.scale_lineweights { self.o.scale } else { 1.0 };
        width * 2540.0 / 72.0 * scale
    }

    /// Can a CAD line draw a plain stroke `width` points wide in this version? R12 polylines
    /// carry their width, R13 and R14 have no lineweights, and from 2000 a lineweight holds up
    /// to 2.11 mm, to the hundredth.
    fn line_keeps_width(&self, width: f64) -> bool {
        let v = self.o.version;
        !v.handles() || (v.r2000() && self.hundredths(width).round() <= f64::from(LINEWEIGHTS[LINEWEIGHTS.len() - 1]))
    }

    /// The written lineweight or polyline width in document points.
    fn written_line_width(&self, style: &EntityStyle, polyline_width: Option<f64>) -> Option<f64> {
        style.lineweight.map(|weight| f64::from(weight) * 72.0 / (2540.0 * self.o.scale)).or(polyline_width)
    }

    /// A linetype for dash pattern `d` (one per distinct pattern).
    fn linetype(&mut self, d: &Dash) -> String {
        let mut lengths: Vec<f64> = d.pattern.iter().map(|v| v * self.k).collect();
        if lengths.len() % 2 == 1 {
            lengths.extend(lengths.clone());
        }
        let pattern: Vec<f64> = lengths.iter().enumerate().map(|(i, v)| if i % 2 == 0 { *v } else { -v }).collect();
        let same = |l: &LineType| l.pattern.len() == pattern.len() && l.pattern.iter().zip(&pattern).all(|(a, b)| (a - b).abs() < 1e-9);
        if let Some(l) = self.linetypes.iter().find(|l| same(l)) {
            return l.name.clone();
        }
        let name = format!("DASHED{}", self.linetypes.len() + 1);
        self.linetypes.push(LineType { name: name.clone(), pattern });
        name
    }

    /// A path's fills and strokes, in paint order. One without a paint draws nothing, not even its
    /// brush art. `off`: the path's visual box, which holds all of them but brush art, is off the
    /// region, so only brush art is written.
    fn shape(&mut self, n: &Node, bp: &BezPath, rule: FillRule, off: bool) {
        if bp.elements().is_empty() {
            return;
        }
        // An open path that Document Setup leaves unfilled, with no stroke: the drawing keeps it as
        // plain lines, which stay open. Off the region they are left out.
        if n.appearance.keeps_outline() {
            if !off {
                let style = self.style([0; 3], 1.0, None, None);
                self.lines(bp, &style, 0.0, None);
            }
            return;
        }
        for item in &n.appearance.items {
            match item {
                i if i.paint().is_none() || self.left_out(i.opacity()) => {}
                AppearanceItem::Stroke(st) if off && st.visible && st.width > 0.0 && st.width.is_finite() => {
                    self.brush_stroke(bp, st);
                }
                _ if off => {}
                AppearanceItem::Fill(f) if f.visible => {
                    if let Some(rgb) = self.paint_rgb(&f.paint) {
                        let style = self.style(rgb, f.opacity, None, None);
                        self.area(bp, rule, &style, false);
                    }
                }
                AppearanceItem::Stroke(st) if st.visible && st.width > 0.0 && st.width.is_finite() => self.stroke(bp, rule, st),
                _ => {}
            }
        }
    }

    fn stroke(&mut self, bp: &BezPath, rule: FillRule, st: &StrokeLayer) {
        self.stroke_with_outline(bp, rule, st, stroke::outline_region);
    }

    fn stroke_with_outline(
        &mut self,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        outline: impl FnOnce(&PathData, FillRule, &StrokeLayer) -> PathData,
    ) {
        if self.brush_stroke(bp, st) {
            return;
        }
        let appearance = self.o.preserve == Preserve::Appearance;
        let rgb = match &st.paint {
            // A brush's own art draws under a gradient with only clear stops too: the line that
            // stands for the art is written.
            Paint::Gradient(g) if self.brushes.stroke(self.doc, st).is_some_and(|b| b.has_art()) => Some(self.gradient_rgb(g)),
            paint => self.paint_rgb(paint),
        };
        let Some(rgb) = rgb else { return };
        let plain = stroke::is_plain(st);
        // A linetype has no phase: dashes that start part way into their pattern need outlines. A
        // line can also paint the inner lobes of tight turns that stroke trimming leaves out.
        let plain_along = stroke::is_plain_along(bp, st);
        let dash_starts_with_pattern = st.dash.as_ref().is_none_or(starts_with_pattern);
        let lined = plain_along && dash_starts_with_pattern;
        // Alter Paths for Appearance outlines a stroke only when a line can't draw it.
        let width_needs_outline = self.o.alter_paths && !self.line_keeps_width(st.width);
        if width_needs_outline || ((self.o.alter_paths || appearance) && !lined) {
            let region = outline(&PathData::from_bezpath(bp), rule, st);
            if !region.is_empty() || !plain || !dash_starts_with_pattern || width_needs_outline {
                let style = self.style(rgb, st.opacity, None, None);
                self.area(&region.to_bezpath(), FillRule::NonZero, &style, true);
                return;
            }
            self.warn(STROKE_TRIMMED_LOBES_FALLBACK);
        } else if !plain {
            self.warn(STROKE_EXTRAS);
        }
        let lobe_stroke = (st.brush.is_none() && stroke::trims_inner_lobes()).then_some(st);
        let linetype = st.dash.as_ref().filter(|d| d.is_dashed()).map(|d| self.linetype(d));
        let style = self.style(rgb, st.opacity, Some(st.width), linetype);
        self.lines(bp, &style, st.width, lobe_stroke);
    }

    /// Warn when the line written for subpath `sub` at `width` points, with the dash pattern a
    /// DXF linetype keeps, paints an inner lobe that stroke trimming leaves out.
    fn warn_line_lobes(&mut self, sub: &Sub, st: &StrokeLayer, width: f64) {
        let mut line = sub.open_path();
        if sub.closed {
            line.close_path();
        }
        let mut st = std::borrow::Cow::Borrowed(st);
        if st.dash.as_ref().is_some_and(|d| d.offset != 0.0 || d.align_corners)
            && let Some(dash) = &mut st.to_mut().dash
        {
            dash.offset = 0.0;
            dash.align_corners = false;
        }
        if stroke::centered_stroke_loses_inner_lobe(&line, &st, width) {
            self.warn(STROKE_TRIMMED_LOBES);
        }
    }

    /// Write stroke `st` along `bp` as its brush art, piece by piece. `false`: it is not written as
    /// brush art (no brush the document has, [`Preserve::Editability`], art nested too deep, with a
    /// warning when that art holds symbols).
    fn brush_stroke(&mut self, bp: &BezPath, st: &StrokeLayer) -> bool {
        if self.o.preserve != Preserve::Appearance || st.brush.is_none() {
            return false;
        }
        if self.nest >= MAX_NEST {
            self.warn_deep_brush_symbols(bp, st);
            return false;
        }
        let Some(art) = self.brush_art(bp, st) else { return false };
        let opacity = self.opacity;
        self.opacity *= st.opacity.clamp(0.0, 1.0);
        self.nest += 1;
        art.iter().for_each(|piece| self.node(piece, true));
        self.nest -= 1;
        self.opacity = opacity;
        true
    }

    fn brush_art(&mut self, bp: &BezPath, st: &StrokeLayer) -> Option<Vec<Node>> {
        let doc = self.doc;
        let b = self.brushes.stroke(doc, st)?;
        Some(self.brush_effects.bake(doc, vectorcraft_brush::stroke_pieces(doc, &b, bp, st)))
    }

    /// Warn when the brush art of stroke `st` along `bp`, left out past [`MAX_NEST`], would write a
    /// symbol. The pieces are made only for a brush whose own art shows an instance of a symbol the
    /// document has. When [`DEEP_BRUSH_WORK`] is spent before a symbol is found, the warning is
    /// [`NESTED_UNCHECKED`], and later strokes are not checked.
    fn warn_deep_brush_symbols(&mut self, bp: &BezPath, st: &StrokeLayer) {
        let opacity = st.opacity.clamp(0.0, 1.0);
        if self.warned(NESTED) || self.deep_brush_left == 0 || self.left_out(opacity) {
            return;
        }
        let doc = self.doc;
        let Some(brush) = self.brushes.stroke(doc, st) else { return };
        let found = self.brush_shows_symbol(&brush) && {
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, bp, st, &mut self.deep_brush_left);
            pieces.iter().any(|piece| self.shows_symbol(piece, self.opacity * opacity, true, true))
        };
        if found {
            self.warn(NESTED);
        } else if self.deep_brush_left == 0 {
            self.warn(NESTED_UNCHECKED);
        }
    }

    /// Whether the own art of `brush` shows a symbol ([`Self::shows_symbol`]), looked at once for all
    /// the strokes that draw with it.
    fn brush_shows_symbol(&mut self, brush: &Arc<vectorcraft_brush::Brush>) -> bool {
        let key = Arc::as_ptr(brush);
        if let Some((_, shows)) = self.deep_brushes.get(&key) {
            return *shows;
        }
        let shows = brush.art().into_iter().any(|art| self.shows_symbol(art, 1.0, true, false));
        self.deep_brushes.insert(key, (brush.clone(), shows));
        shows
    }

    /// Whether `n`, brush art in containers at `opacity`, shows an instance of a symbol the document
    /// has. `force` as in [`Self::node`]. `placed`: `n` is a piece along a stroke, so clipping paths and
    /// the region of a cropped drawing can hide the instance. They are not tested in the brush's own art.
    fn shows_symbol(&mut self, n: &Node, opacity: f32, force: bool, placed: bool) -> bool {
        #[cfg(test)]
        crate::expansion_test::look_at();
        let opacity = opacity * n.opacity.clamp(0.0, 1.0);
        // As in [`Self::left_out`], and hidden layers are written, switched off.
        let clear = !self.o.version.true_color() && opacity <= 0.0;
        if (!force && !n.visible && !n.is_layer()) || n.is_template() || clear {
            return false;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => self.doc.symbols.iter().any(|s| &s.name == symbol) && !(placed && self.off_region(n)),
            _ if vectorcraft_doc::live::is_live(n) => self.live_shows_symbol(n, opacity, placed),
            _ => {
                let children = n.children().map_or(&[][..], |c| c);
                let region = self.o.crop.then_some(self.o.region);
                let shows = |c: &Arc<Node>| self.shows_symbol(c, opacity, false, placed);
                match (placed && n.clips()).then(|| vectorcraft_doc::split_clipping_path(children)).flatten() {
                    Some((clip, mut rest)) => rest.any(shows) && clip_shows(region, || vectorcraft_effects::clip_outline(clip)),
                    None => children.iter().any(shows),
                }
            }
        }
    }

    /// [`Self::shows_symbol`] for live object `n`, whose members are at `opacity`. It is written as its
    /// evaluated art, which is made within [`DEEP_BRUSH_WORK`] where the members do not tell: copies and
    /// steps can lie on the region when the members do not, a blend's steps show its hidden members, a
    /// Repeater does not draw every member, an envelope holds its symbols as bent paths, and a placed
    /// file has no members here.
    fn live_shows_symbol(&mut self, n: &Node, opacity: f32, placed: bool) -> bool {
        let mut holds = false;
        n.walk(&mut |c| holds |= matches!(c.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_)));
        if !holds || (placed && self.off_region(n)) {
            return false;
        }
        let draws_members = match &n.kind {
            NodeKind::Envelope { .. } => false,
            NodeKind::Repeat(r) => !matches!(r.kind, RepeatKind::Repeater(_)),
            _ => true,
        };
        if draws_members && !(placed && self.o.crop) {
            if n.children().into_iter().flatten().any(|c| self.shows_symbol(c, opacity, false, placed)) {
                return true;
            }
            if !matches!(n.kind, NodeKind::Blend { .. } | NodeKind::PlacedDocument(_)) {
                return false;
            }
        }
        let Some(art) = self.deep_live_art(n) else { return false };
        art.children().into_iter().flatten().any(|c| self.shows_symbol(c, opacity, false, placed))
    }

    /// The evaluated art of live object `n` in brush art past [`MAX_NEST`], taken off what is left of
    /// [`DEEP_BRUSH_WORK`]. `None`, with nothing left, when it does not fit.
    fn deep_live_art(&mut self, n: &Node) -> Option<Node> {
        /// The bytes of the type in `n`, and those of the longest type object.
        fn type_bytes(n: &Node) -> (usize, usize) {
            let (mut all, mut longest) = (0usize, 0usize);
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    let size = vectorcraft_brush::type_size(t);
                    all = all.saturating_add(size);
                    longest = longest.max(size);
                }
            });
            (all, longest)
        }
        // The evaluation counts objects and anchors, and any object it makes can be the longest type.
        let each = type_bytes(n).1.saturating_add(1);
        let room = self.deep_brush_left / each;
        let mut left = room;
        let art = vectorcraft_effects::expand_live_deep_to_check(self.doc, n, &mut left);
        self.deep_brush_left = art.as_ref().map_or(0, |art| {
            // The type of placed files is known once their art is made.
            let spent = ((room - left) * each).max(type_bytes(art).0);
            self.deep_brush_left.saturating_sub(spent)
        });
        art
    }

    /// A filled area as its outlines followed by a solid hatch (R12, or with hatches left out: the
    /// outlines alone). Laser and cutter software reads the outlines and skips hatches. The overlaps
    /// of a non-zero fill are united when possible. If the union fails, writes the original path
    /// with a warning. `clean` marks paths that already work with the hatch's even-odd rule.
    fn area(&mut self, bp: &BezPath, rule: FillRule, style: &EntityStyle, clean: bool) {
        let united = if rule == FillRule::NonZero && !clean { united_fill(bp) } else { None };
        if !self.o.version.handles() {
            self.warn(NO_FILLS);
            if matches!(united, Some(Err(_))) {
                self.warn(UNRESOLVED_OUTLINES);
            }
            match united {
                Some(Ok(outline)) => {
                    let mut drawn = closed_fill(&outline);
                    let (lines, all_cut) = thin_subpaths(bp, &outline);
                    drawn.extend(lines);
                    if !all_cut {
                        self.warn(UNCUT_LINES);
                    }
                    self.lines(&drawn, style, 0.0, None);
                }
                _ => self.lines(&closed_fill(bp), style, 0.0, None),
            }
            return;
        }
        let outline = united.as_ref().and_then(|u| u.as_ref().ok()).unwrap_or(bp);
        // A fill with no loop of three points or more encloses no area: no outline and no hatch.
        let loops: Vec<Vec<Point>> = polygons(outline).into_iter().filter(|p| p.len() >= 3).collect();
        if loops.is_empty() {
            return;
        }
        if matches!(united, Some(Err(_))) {
            self.warn(if self.o.include_hatches { UNRESOLVED_FILLS } else { UNRESOLVED_OUTLINES });
        }
        // The outlines close as the fill does, so an open path's fill keeps its closing edge.
        self.lines(&closed_fill(outline), style, 0.0, None);
        if !self.o.include_hatches {
            self.note_setting(HATCHES_OFF);
            return;
        }
        let h = self.handle();
        let layer = self.layer.clone();
        self.e.entity("HATCH", h, self.owner, &layer, style, "AcDbHatch");
        self.e.xyz(10, 0.0, 0.0);
        self.e.normal();
        self.e.raw(2, "SOLID");
        self.e.int(70, 1);
        self.e.int(71, 0);
        self.e.int(91, loops.len() as i64);
        for l in &loops {
            // An external polyline boundary, closed, without bulges.
            self.e.int(92, 3);
            self.e.int(72, 0);
            self.e.int(73, 1);
            self.e.int(93, l.len() as i64);
            for p in l {
                let q = self.pt(*p);
                self.e.xy(10, q.x, q.y);
            }
            self.e.int(97, 0);
        }
        self.e.int(75, 0);
        self.e.int(76, 1);
        self.e.int(98, 0);
    }

    /// Path `bp` as lines: a line for an open subpath of one straight segment, polylines for
    /// other straight subpaths, circles, arcs and ellipses where the curves are one, polylines
    /// with bulges for subpaths of straight segments and circular arcs, and cubic splines for
    /// other curved ones (flattened polylines in R12).
    /// `width`: the stroke weight, which DXF before 2000 gives polylines as a width.
    fn lines(&mut self, bp: &BezPath, style: &EntityStyle, width: f64, lobe_stroke: Option<&StrokeLayer>) {
        let v = self.o.version;
        let width = (!v.r2000() && width > 0.0).then_some(width * self.k);
        for sub in subpaths(bp) {
            if sub.segs.is_empty() {
                continue;
            }
            if sub.segs.iter().all(|s| matches!(s, Seg::Line(_))) {
                let mut pts: Vec<Point> = std::iter::once(sub.start).chain(sub.segs.iter().map(|s| s.end())).collect();
                if sub.closed && pts.len() > 2 && pts.last().is_some_and(|p| p.distance(sub.start) <= 1e-9) {
                    pts.pop();
                }
                // A LINE has no width, so a stroke before 2000 keeps its polyline width.
                match (sub.closed, width, pts.as_slice()) {
                    (false, None, &[a, b]) => self.line(a, b, style),
                    _ => self.polyline(&pts, &[], sub.closed, style, width),
                }
                continue;
            }
            // R12 keeps stroked curves as polylines so groups 40 and 41 retain their width.
            let polyline = if ((v.handles() || width.is_none()) && self.circular(&sub, style)) || (v.handles() && self.elliptical(&sub, style)) {
                false
            } else if let Some(b) = bulged_subpath(&sub) {
                // Straight segments and circular arcs: one polyline whose bulges draw the arcs.
                b.extrema.iter().for_each(|p| _ = self.pt(*p));
                let flip = if self.to_dxf.determinant() < 0.0 { -1.0 } else { 1.0 };
                let bulges: Vec<f64> = b.turns.iter().map(|t| flip * (t / 4.0).tan()).collect();
                self.polyline(&b.pts, &bulges, sub.closed, style, width);
                true
            } else if v.handles() {
                self.spline(&sub, style);
                false
            } else {
                for pts in polygons(&sub.open_path()) {
                    self.polyline(&pts, &[], sub.closed, style, width);
                }
                true
            };
            if let Some(st) = lobe_stroke
                && let Some(written) = self.written_line_width(style, width.filter(|_| polyline).map(|_| st.width))
            {
                self.warn_line_lobes(&sub, st, written);
            }
        }
    }

    /// A line from `a` to `b` (document space).
    fn line(&mut self, a: Point, b: Point, style: &EntityStyle) {
        let (a, b) = (self.pt(a), self.pt(b));
        let layer = self.layer.clone();
        let h = self.handle();
        self.e.entity("LINE", h, self.owner, &layer, style, "AcDbLine");
        self.e.xyz(10, a.x, a.y);
        self.e.xyz(11, b.x, b.y);
    }

    /// A polyline through `pts` (document space): lightweight from R14, else a polyline with a
    /// vertex entity per point. `bulges`: the bulge (group 42) of the segment that starts at each
    /// point, in drawing space; empty for straight segments only.
    fn polyline(&mut self, pts: &[Point], bulges: &[f64], closed: bool, style: &EntityStyle, width: Option<f64>) {
        if pts.len() < 2 {
            return;
        }
        let pts: Vec<Point> = pts.iter().map(|p| self.pt(*p)).collect();
        let layer = self.layer.clone();
        let h = self.handle();
        // Bit 128: a linetype runs on through the vertices instead of restarting at each one.
        let flags = i64::from(closed) | if style.linetype.is_some() { 128 } else { 0 };
        if self.o.version.lwpolyline() {
            self.e.entity("LWPOLYLINE", h, self.owner, &layer, style, "AcDbPolyline");
            self.e.int(90, pts.len() as i64);
            self.e.int(70, flags);
            if let Some(w) = width {
                self.e.num(43, w);
            }
            for (i, p) in pts.iter().enumerate() {
                self.e.xy(10, p.x, p.y);
                if let Some(&b) = bulges.get(i).filter(|b| **b != 0.0) {
                    self.e.num(42, b);
                }
            }
            return;
        }
        self.e.entity("POLYLINE", h, self.owner, &layer, style, "AcDb2dPolyline");
        self.e.int(66, 1);
        self.e.xyz(10, 0.0, 0.0);
        self.e.int(70, flags);
        if let Some(w) = width {
            self.e.num(40, w);
            self.e.num(41, w);
        }
        for (i, p) in pts.iter().enumerate() {
            let vh = self.handle();
            self.e.entity("VERTEX", vh, h, &layer, style, "AcDbVertex");
            if self.o.version.handles() {
                self.e.raw(100, "AcDb2dVertex");
            }
            self.e.xyz(10, p.x, p.y);
            if let Some(&b) = bulges.get(i).filter(|b| **b != 0.0) {
                self.e.num(42, b);
            }
        }
        let end = self.handle();
        self.e.entity("SEQEND", end, h, &layer, style, "");
    }

    /// Write a safely recognized circular subpath as a native DXF CIRCLE or ARC. Returns false
    /// when the curve is not circular enough, leaving the caller to write it as a spline/polyline.
    fn circular(&mut self, sub: &Sub, style: &EntityStyle) -> bool {
        let Some(last) = sub.segs.last().map(|s| s.end()) else { return false };
        let geometrically_closed = last.distance(sub.start) <= 1e-9;
        // ClosePath can add an implicit straight closing edge. Do not replace that geometry with
        // a full CIRCLE; likewise, an open curve that returns to its start is not an ARC. Check
        // before fitting, updating extents or allocating an entity handle.
        if sub.closed != geometrically_closed {
            return false;
        }
        let Some(circle) = circular_subpath(sub) else { return false };
        let centre = self.to_dxf * circle.centre;
        let radius = circle.radius * self.k.abs();
        if !centre.x.is_finite() || !centre.y.is_finite() || !radius.is_finite() || radius <= 1e-12 {
            return false;
        }

        // Count the curve's extreme points in the drawing extents: all four cardinal points of a
        // full circle; an arc's ends and the cardinal points on it.
        if sub.closed {
            let r = circle.radius;
            for p in [
                Point::new(circle.centre.x - r, circle.centre.y),
                Point::new(circle.centre.x + r, circle.centre.y),
                Point::new(circle.centre.x, circle.centre.y - r),
                Point::new(circle.centre.x, circle.centre.y + r),
            ] {
                self.pt(p);
            }
        } else {
            for p in [sub.start, last].into_iter().chain(arc_extrema(circle.centre, circle.radius, sub.start, circle.turn)) {
                self.pt(p);
            }
        }

        let layer = self.layer.clone();
        let h = self.handle();
        if sub.closed {
            self.e.entity("CIRCLE", h, self.owner, &layer, style, "AcDbCircle");
            self.e.xyz(10, centre.x, centre.y);
            self.e.num(40, radius);
            self.e.normal();
            return true;
        }

        let start = self.to_dxf * sub.start;
        let end = self.to_dxf * last;
        let middle = self.to_dxf * circle.samples[circle.samples.len() / 2];
        let mut a0 = angle_deg(start, centre);
        let mut a1 = angle_deg(end, centre);
        let am = angle_deg(middle, centre);
        if !on_ccw_arc(a0, a1, am) {
            std::mem::swap(&mut a0, &mut a1);
        }
        self.e.entity("ARC", h, self.owner, &layer, style, "AcDbCircle");
        self.e.xyz(10, centre.x, centre.y);
        self.e.num(40, radius);
        self.e.normal();
        if self.o.version.handles() {
            self.e.raw(100, "AcDbArc");
        }
        self.e.num(50, a0);
        self.e.num(51, a1);
        true
    }

    /// Write a recognized elliptical subpath as a native DXF ELLIPSE (R13 and later): its center,
    /// the end of its major axis relative to the center, and the minor to major ratio. Returns
    /// false when the curve is not an ellipse, leaving the caller to write it as a spline.
    fn elliptical(&mut self, sub: &Sub, style: &EntityStyle) -> bool {
        let Some(last) = sub.segs.last().map(|s| s.end()) else { return false };
        if !sub.closed || last.distance(sub.start) > 1e-9 {
            return false;
        }
        let Some(ellipse) = elliptical_subpath(sub) else { return false };
        let centre = self.to_dxf * ellipse.centre;
        let u = self.to_dxf * (ellipse.centre + ellipse.u) - centre;
        let v = self.to_dxf * (ellipse.centre + ellipse.v) - centre;
        // The semi-axes are the square roots of the eigenvalues of [[a, b], [b, d]] = u u^T + v v^T.
        let (a, b, d) = (u.x * u.x + v.x * v.x, u.x * u.y + v.x * v.y, u.y * u.y + v.y * v.y);
        let mean = (a + d) / 2.0;
        let spread = ((a - d) / 2.0).hypot(b);
        let (major, minor) = ((mean + spread).sqrt(), (mean - spread).max(0.0).sqrt());
        let angle = 0.5 * (2.0 * b).atan2(a - d);
        let axis = Vec2::new(major * angle.cos(), major * angle.sin());
        let ratio = (minor / major).min(1.0);
        // A thinner ellipse stays a spline: DXF readers such as ezdxf need a ratio of 1e-6 or more.
        if !centre.x.is_finite() || !centre.y.is_finite() || !axis.x.is_finite() || !axis.y.is_finite() || !ratio.is_finite() || ratio < 1e-6 {
            return false;
        }

        // The drawing extents take the ellipse's bounding box: half-widths hypot(u.x, v.x) and
        // hypot(u.y, v.y) about the center.
        let (c, eu, ev) = (ellipse.centre, ellipse.u, ellipse.v);
        let (hx, hy) = (eu.x.hypot(ev.x), eu.y.hypot(ev.y));
        for p in [Point::new(c.x - hx, c.y), Point::new(c.x + hx, c.y), Point::new(c.x, c.y - hy), Point::new(c.x, c.y + hy)] {
            self.pt(p);
        }

        let layer = self.layer.clone();
        let h = self.handle();
        self.e.entity("ELLIPSE", h, self.owner, &layer, style, "AcDbEllipse");
        self.e.xyz(10, centre.x, centre.y);
        self.e.xyz(11, axis.x, axis.y);
        self.e.normal();
        // The ratio and the end parameter are written in full: rounded to six decimals, a thin
        // ellipse's minor axis would change size, and a whole turn would read back as an open curve.
        self.e.raw(40, &ratio.to_string());
        self.e.num(41, 0.0);
        self.e.raw(42, &std::f64::consts::TAU.to_string());
        true
    }

    /// A curved subpath as one cubic B-spline whose clamped knots repeat at every joint, so it
    /// passes through every anchor (straight segments become straight cubics).
    fn spline(&mut self, sub: &Sub, style: &EntityStyle) {
        let end = sub.segs.last().map_or(sub.start, |s| s.end());
        let closing = (sub.closed && end.distance(sub.start) > 1e-9).then_some(Seg::Line(sub.start));
        let mut ctrl = vec![sub.start];
        let mut last = sub.start;
        for seg in sub.segs.iter().copied().chain(closing) {
            match seg {
                Seg::Line(p) => ctrl.extend([last.lerp(p, 1.0 / 3.0), last.lerp(p, 2.0 / 3.0), p]),
                Seg::Cubic(a, b, p) => ctrl.extend([a, b, p]),
            }
            last = seg.end();
        }
        let n = (ctrl.len() - 1) / 3;
        let mut knots = vec![0.0; 4];
        for i in 1..n {
            knots.extend([i as f64; 3]);
        }
        knots.extend([n as f64; 4]);
        let ctrl: Vec<Point> = ctrl.iter().map(|p| self.pt(*p)).collect();
        let layer = self.layer.clone();
        let h = self.handle();
        self.e.entity("SPLINE", h, self.owner, &layer, style, "AcDbSpline");
        self.e.normal();
        // Planar (bit 3) and, if the subpath is closed, also closed (bit 0). A geometrically
        // closed cut needs the closed flag set so CAM/CAM tools (e.g. VCarve) treat it as a
        // pocket/profile rather than asking the operator to join endpoints. (#1299)
        self.e.int(70, if sub.closed { 8 | 1 } else { 8 });
        self.e.int(71, 3);
        self.e.int(72, knots.len() as i64);
        self.e.int(73, ctrl.len() as i64);
        self.e.int(74, 0);
        for k in knots {
            self.e.num(40, k);
        }
        for p in ctrl {
            self.e.xyz(10, p.x, p.y);
        }
    }

    /// Type: glyph outlines ([`Self::outlines_type`]), else one text entity per run of each line,
    /// whose height (group 40) is the cap height of its run's font ([`cap_height`]: the font the
    /// document carries for it, where one draws it) at the em size its run is drawn at
    /// ([`vectorcraft_text::FontDb::font_heights_resolved`]).
    fn text(&mut self, n: &Node, t: &TextObject) {
        if self.outlines_type(t) {
            if self.keeps_text(t) {
                self.warn(TYPED_ORDER);
            }
            if let Some(o) = vectorcraft_effects::outline_text_with_graphics(self.doc, n) {
                self.node(&o, true);
            }
            return;
        }
        if let Some(frame) = n.type_path_shape() {
            self.node(&frame, true);
        }
        if !n.appearance.items.is_empty() {
            self.warn(TYPE_ITEMS);
        }
        // Laid out as it is drawn. The styles are read from the runs as layout sets them: each run
        // that a font the document carries draws is bound to that font, whose face is kept until
        // the heights are written, and takes its em size in it.
        let db = vectorcraft_text::FontDb::global();
        let layout = vectorcraft_text::laid_out(t);
        let carried = vectorcraft_text::in_file_fonts(db, t);
        let t = carried.as_ref().map_or(t, |(bound, _)| bound);
        let resolved = db.font_heights_resolved(t);
        let t = &*resolved;
        let plain = t.plain_text();
        let xf = self.to_dxf * t.xf;
        let [a, b, c, d, _, _] = xf.as_coeffs();
        // Along and across the baseline, in drawing units per text-space unit.
        let along = a.hypot(b);
        if along <= 1e-12 {
            return;
        }
        let across = (a * d - b * c).abs() / along;
        let angle = b.atan2(a).to_degrees();
        for piece in text_pieces(&plain, &layout) {
            let Some(&first) = piece.glyphs.first() else { continue };
            let Some(cs) = t.runs.get(first.run).map(|r| &r.style) else { continue };
            let stroke = if cs.has_stroke() { &cs.stroke } else { &Paint::None };
            let Some(rgb) = self.paint_rgb(&cs.fill).or_else(|| self.paint_rgb(stroke)) else { continue };
            let style = self.style(rgb, 1.0, None, None);
            let text_style = self.text_style(&cs.font_family);
            // The height is that of the size the layout draws: Shrink Text to Fit scales the size by `layout.fit_scale`.
            let height = cs.size * layout.fit_scale * cs.v_scale / 100.0 * cap_height(cs) * across;
            let width = if cs.v_scale > 0.0 { cs.h_scale / cs.v_scale } else { 1.0 };
            let origin = piece.glyphs.iter().map(|g| g.origin).min_by(|p, q| p.x.total_cmp(&q.x)).unwrap_or(first.origin);
            let p = self.pt(t.xf * origin);
            let layer = self.layer.clone();
            let h = self.handle();
            self.e.entity("TEXT", h, self.owner, &layer, &style, "AcDbText");
            self.e.xyz(10, p.x, p.y);
            self.e.num(40, height);
            let s: String = piece.text.chars().take(MAX_TEXT).collect();
            self.e.str(1, &s);
            if angle.abs() > 1e-9 {
                self.e.num(50, angle);
            }
            if (width - 1.0).abs() > 1e-9 {
                self.e.num(41, width);
            }
            self.e.str(7, &text_style);
            if self.o.version.handles() {
                self.e.raw(100, "AcDbText");
            }
        }
    }

    /// The text style for font `family` (one per family).
    fn text_style(&mut self, family: &str) -> String {
        if let Some((name, _)) = self.styles.iter().find(|(_, f)| f == family) {
            return name.clone();
        }
        let long = self.o.version.r2000();
        let name = self.style_names.unique(&symbol_name(family, long), if long { 255 } else { 31 });
        self.styles.push((name.clone(), family.to_string()));
        name
    }

    /// A placed image, linked to its file (written once per image). False when no `IMAGE` entity is
    /// written. `embedded` as in [`Self::encode_image`].
    fn image(&mut self, im: &ImageObject, embedded: bool) -> bool {
        if !self.o.version.handles() {
            self.warn(NO_IMAGES);
            return false;
        }
        if !self.o.include_images {
            self.note_setting(IMAGES_OFF);
            return false;
        }
        let Some(i) = self.image_def(im, embedded) else { return false };
        let Some((dw, dh)) = self.images.get(i).map(|d| (f64::from(d.size.0), f64::from(d.size.1))) else { return false };
        let (w, h) = (f64::from(im.width.max(1)), f64::from(im.height.max(1)));
        let map = self.to_dxf * im.xf;
        let lin = |v: kurbo::Vec2| (map * v.to_point()) - (map * Point::ZERO);
        // Insertion at the bottom-left corner; u along one file pixel, v one pixel up.
        let u = lin(kurbo::Vec2::new(w / dw, 0.0));
        let v = lin(kurbo::Vec2::new(0.0, -h / dh));
        for corner in [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(0.0, h), Point::new(w, h)] {
            self.pt(im.xf * corner);
        }
        let at = map * Point::new(0.0, h);
        let handle = self.handle();
        let reactor = self.handle();
        let Some(def) = self.images.get_mut(i) else { return false };
        def.reactors.push((reactor, handle));
        let def = def.handle;
        let layer = self.layer.clone();
        let style = EntityStyle { aci: 7, alpha: self.alpha(1.0), ..EntityStyle::default() };
        self.e.entity("IMAGE", handle, self.owner, &layer, &style, "AcDbRasterImage");
        self.e.int(90, 0);
        self.e.xyz(10, at.x, at.y);
        self.e.xyz(11, u.x, u.y);
        self.e.xyz(12, v.x, v.y);
        self.e.xy(13, dw, dh);
        self.e.handle(340, def);
        // Shown, also when not aligned with the screen; PNG with its transparency.
        self.e.int(70, if self.o.raster == RasterFormat::Png { 11 } else { 3 });
        self.e.int(280, 0);
        self.e.int(281, 50);
        self.e.int(282, 50);
        self.e.int(283, 0);
        self.e.handle(360, reactor);
        self.e.int(71, 1);
        self.e.int(91, 2);
        self.e.xy(14, -0.5, -0.5);
        self.e.xy(14, dw - 0.5, dh - 0.5);
        if self.o.version >= crate::DxfVersion::R2010 {
            self.e.int(290, 0);
        }
        true
    }

    /// The image file for image `im`, encoded once in the chosen format (`None`: left out).
    fn image_def(&mut self, im: &ImageObject, embedded: bool) -> Option<usize> {
        let key = (im.key.clone(), embedded);
        if let Some(i) = self.by_key.get(&key) {
            return *i;
        }
        let made = self.encode_image(im, embedded);
        let i = match made {
            Ok((file, size)) => {
                let handle = self.handle();
                self.images.push(ImageDef { name: file.name.clone(), size, handle, reactors: vec![] });
                // Shown through its own profile or the document's, an image can come out the same.
                if !self.files.iter().any(|f| f.name == file.name) {
                    self.files.push(file);
                }
                Some(self.images.len() - 1)
            }
            Err(e) => {
                self.warn(&e);
                None
            }
        };
        self.by_key.insert(key, i);
        i
    }

    /// Image `im` as a file in the chosen format, and its size in pixels. The file holds the colors
    /// the image shows, in sRGB, and carries no profile; a CMYK image shows through the profile its
    /// file embeds with `embedded`.
    fn encode_image(&self, im: &ImageObject, embedded: bool) -> Result<(DxfImage, (u32, u32)), String> {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image as CodecImage, SampleType};
        let blob = self.doc.image_blob(im).filter(|b| !b.bytes.is_empty()).ok_or_else(|| "an image has no pixels and was left out".to_string())?;
        // The pixels it converts to (RGBA, 4 bytes each) are read from its header before decoding.
        let (w, h) = vectorcraft_doc::header_size(&blob.bytes).ok_or_else(|| UNDECODED.to_string())?;
        let too_large = || "an image is too large for DXF and was left out".to_string();
        if u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            return Err(too_large());
        }
        let shown = vectorcraft_render::cmyk_rgba(blob, embedded).map_err(|_| too_large())?;
        let converted = shown.is_some();
        let (w, h, mut rgba) = match shown {
            Some(shown) => shown,
            None => {
                let decoded = vectorcraft_doc::decode::decode_stored(&blob.bytes, &Default::default()).map_err(|_| UNDECODED.to_string())?;
                (decoded.width(), decoded.height(), vectorcraft_doc::source_icc::shown_rgba8(&decoded))
            }
        };
        let size = (w, h);
        let bytes = match self.o.raster {
            RasterFormat::Png => {
                let img = CodecImage::from_raw(size.0, size.1, ChannelLayout::Rgba, SampleType::U8, rgba)
                    .map_err(|e| format!("an image could not be written: {e}"))?;
                craft_image_codecs::encode(&img, Format::Png, &EncodeOptions::default())
            }
            RasterFormat::Jpeg => {
                // No alpha in JPEG: transparent pixels over white.
                let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
                for p in rgba.as_chunks_mut::<4>().0 {
                    let a = u32::from(p[3]);
                    for c in &p[..3] {
                        rgb.push(((u32::from(*c) * a + 255 * (255 - a)) / 255) as u8);
                    }
                }
                let img = CodecImage::from_raw(size.0, size.1, ChannelLayout::Rgb, SampleType::U8, rgb)
                    .map_err(|e| format!("an image could not be written: {e}"))?;
                craft_image_codecs::encode(&img, Format::Jpeg, &EncodeOptions { jpeg_quality: 90, ..EncodeOptions::default() })
            }
        }
        .map_err(|e| format!("an image could not be written: {e}"))?;
        // Name the encoded bytes. An SVG can link the source image in the same folder, and two
        // drawings can encode different pixels from the same source through different profiles.
        let key = vectorcraft_doc::links::hash_bytes(&bytes);
        let prefix = if converted { "cmyk-" } else { "" };
        Ok((DxfImage { name: format!("{prefix}{key}.{}", self.o.raster.extension()), bytes }, size))
    }
}

#[cfg(test)]
#[test]
fn failed_trimmed_stroke_outline_writes_a_line_and_warning() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::LineCap;

    let k = 30.0 * craft_geom::shapes::KAPPA;
    let mut arc = BezPath::new();
    arc.move_to((60.0, 30.0));
    arc.curve_to((60.0, 30.0 + k), (30.0 + k, 60.0), (30.0, 60.0));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    st.cap = LineCap::Butt;
    let doc = Document::new(100.0, 100.0);
    for (version, entity, paints_lobes) in [(crate::DxfVersion::R2018, "ARC", false), (crate::DxfVersion::R12, "POLYLINE", true)] {
        let o = DxfOptions { region: doc.artboards[0].rect, version, ..DxfOptions::default() };
        let mut scene = Scene::new(&doc, &o);
        stroke::with_trim_inner_lobes(true, || {
            scene.stroke_with_outline(&arc, FillRule::NonZero, &st, |_, _, _| PathData::default());
        });
        let out = scene.run();
        let dxf = std::str::from_utf8(&out.bytes).unwrap();
        let lines: Vec<_> = dxf.lines().collect();
        assert!(lines.as_chunks::<2>().0.iter().any(|[code, value]| code.trim() == "0" && *value == entity));
        assert!(out.warnings.iter().any(|w| w == STROKE_TRIMMED_LOBES_FALLBACK));
        assert_eq!(out.warnings.iter().any(|w| w == STROKE_TRIMMED_LOBES), paints_lobes, "{version:?}");
    }
}

/// Testing whether a clipping outline reaches the region reports no kept stroke lobes, whether it
/// does or not.
#[cfg(test)]
#[test]
fn testing_a_clip_against_the_region_reports_no_lobes() {
    let region = Rect::new(0.0, 0.0, 100.0, 100.0);
    for (x, reaches) in [(50.0, true), (150.0, false)] {
        let (reached, reported) = stroke::with_lobe_fallback(|| {
            clip_shows(Some(region), || {
                stroke::note_lobe_fallback();
                Some((Rect::new(x, 10.0, x + 40.0, 40.0).to_path(0.1), FillRule::NonZero))
            })
        });
        assert_eq!(reached, reaches, "x={x}");
        assert!(!reported, "x={x}");
    }
}

/// The stretch of a line beside an edge holds just the points of the line within reach of the edge.
#[cfg(test)]
#[test]
fn the_stretch_beside_an_edge_ends_where_the_line_leaves_its_reach() {
    use kurbo::ParamCurveNearest as _;

    let edge = Line::new((3.0, 2.0), (3.1, 2.05));
    let mut beside = 0;
    for turn in 0..24 {
        let step = 0.06 * Vec2::from_angle(f64::from(turn) * std::f64::consts::TAU / 24.0);
        // Both ends and the middle of the edge, a point 0.0107 pt beside the middle, and a point far past the end.
        for middle in [(3.0, 2.0), (3.1, 2.05), (3.05, 2.025), (3.05, 2.037), (3.2, 2.0)] {
            let line = Line::new(Point::from(middle) - step, Point::from(middle) + step);
            let stretch = stretch_beside(line, edge);
            for t in (0..=200).map(|i| f64::from(i) / 200.0) {
                let distance = edge.nearest(line.eval(t), 1e-9).distance_sq.sqrt();
                let held = stretch.is_some_and(|(from, to)| from <= t && t <= to);
                beside += usize::from(held);
                let at_limit = (distance - ON_OUTLINE).abs() < 1e-9;
                assert!(at_limit || held == (distance < ON_OUTLINE), "{line:?} at {t} is {distance} away, {stretch:?}");
            }
        }
    }
    assert!(beside > 1000, "{beside} points beside the edge");
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use vectorcraft_doc::{CharStyle, NodeId, RepeatSpec};

    /// A line near more edges than a piece is compared with is kept whole and counts as not cut. So is one with other
    /// pieces that can be compared.
    #[test]
    fn a_thin_subpath_beside_too_many_edges_is_kept() {
        for (edges, all_cut) in [(100, true), (MAX_POINTS as u32 + 1, false)] {
            let mut outline = BezPath::new();
            outline.move_to((10.0, 10.0));
            (1..=edges).for_each(|i| outline.line_to((10.0 + 50.0 * f64::from(i) / f64::from(edges), 10.0)));
            outline.line_to((60.0, 60.0));
            outline.line_to((10.0, 60.0));
            outline.close_path();
            let mut line = BezPath::new();
            line.move_to((0.0, 0.0));
            line.line_to((70.0, 9.99));
            assert_eq!(thin_subpaths(&line, &outline), (line, all_cut), "{edges} edges");

            // Ten of the 95 points of this line are in a square in front of these edges.
            outline.extend(Rect::new(-20.0, 0.0, -10.0, 20.0).to_path(0.1));
            let mut through = BezPath::new();
            through.move_to((-25.0, 9.995));
            through.line_to((70.0, 9.995));
            let (drawn, cut) = thin_subpaths(&through, &outline);
            let length = if all_cut { 85.0 } else { 95.0 };
            assert!(cut == all_cut && (drawn.perimeter(1e-3) - length).abs() < 1e-6, "{edges} edges: {cut}, {drawn:?}");
        }
    }

    /// The copies of type in brush art past the nesting limit come off the work limit of the check with
    /// their bytes. Copies that do not fit are not made, and leave nothing for later strokes.
    #[test]
    fn copies_of_type_in_deep_brush_art_come_off_the_work_limit() {
        let (doc, options) = (Document::new(100.0, 100.0), DxfOptions::default());
        let made = |bytes: usize, rows: u32| {
            let text = TextObject::point(Point::ZERO, &"a".repeat(bytes), CharStyle::default());
            let source = vec![Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))))];
            let (h_spacing, v_spacing, cols) = (0.0, 0.0, 1);
            let kind = RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type: Default::default(), flip_rows: false, flip_cols: false };
            let repeat = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec { kind, source }));
            let mut scene = Scene::new(&doc, &options);
            let copies = scene.deep_live_art(&repeat).map(|art| art.children().map_or(0, Vec::len));
            (copies, DEEP_BRUSH_WORK - scene.deep_brush_left)
        };
        let (copies, spent) = made(1000, 10);
        assert_eq!(copies, Some(10));
        assert!((10_000..DEEP_BRUSH_WORK).contains(&spent), "{spent} spent on 10 copies of 1000 bytes");
        assert_eq!(made(1000, 200), (None, DEEP_BRUSH_WORK));
    }

    #[test]
    fn flattening_a_path_of_huge_curves_stops_at_its_budget() {
        // Each curve, a hundred million points across, flattens to thousands of segments at
        // FLATNESS; a small square after them is past the budget and left out.
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        for i in 0..20_000 {
            let y = if i % 2 == 0 { 1e8 } else { -1e8 };
            bp.curve_to((1e8, y), (-1e8, y), (0.0, 0.0));
        }
        bp.move_to((10.0, 10.0));
        bp.line_to((20.0, 10.0));
        bp.line_to((20.0, 20.0));
        bp.close_path();
        let polys = polygons(&bp);
        let points: usize = polys.iter().map(Vec::len).sum();
        assert!(points <= MAX_POINTS, "{points} points");
        assert!(!polys.iter().any(|p| p.contains(&Point::new(20.0, 20.0))), "the square past the budget is left out");
    }

    #[test]
    fn flattening_a_path_of_repeated_points_stops_at_its_segment_budget() {
        // Repeats of a point are dropped, so these keep one point but still count as segments:
        // the segment budget, not the point budget, leaves out the square after them.
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        for _ in 0..MAX_FLATTEN_SEGMENTS {
            bp.line_to((0.0, 0.0));
        }
        bp.move_to((10.0, 10.0));
        bp.line_to((20.0, 10.0));
        bp.line_to((20.0, 20.0));
        bp.close_path();
        let polys = polygons(&bp);
        let points: usize = polys.iter().map(Vec::len).sum();
        assert!(points < MAX_POINTS, "{points} points");
        assert!(!polys.iter().any(|p| p.contains(&Point::new(20.0, 20.0))), "the square past the budget is left out");
    }
}
