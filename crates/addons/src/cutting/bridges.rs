//! Remove physical-width bridges from a closed contour while keeping its original curves on either side.

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI, SQRT_2, TAU};
use std::hash::Hash;

use craft_geom::PathData;
use craft_geom::bez::{has_length, subpaths, tangent};
use craft_geom::kurbo::{self, Affine, BezPath, ParamCurve, ParamCurveArclen, ParamCurveExtrema, ParamCurveNearest, PathSeg, Point, Rect, Vec2};
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientSpread, Paint};
use vectorcraft_cut::{Language, MM_PER_PT};
use vectorcraft_doc::{
    AppearanceItem, Dash, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeGradientMode, StrokeLayer, WidthProfile,
};
use vectorcraft_render::effects::{
    draws_effects,
    stroke::{OUTLINE_TOL as EXPORT_OUTLINE_TOL, is_plain, line_outline, round_cap_support},
};

/// The width of a cut line that has no stroke of its own, in points.
pub const DEFAULT_CUT_STROKE_WIDTH: f64 = 1.0;
const ACCURACY: f64 = 1e-6;
const MAX_BRIDGES: usize = 512;
const OUTLINE_TOL: f64 = 1e-4;
/// How far SVG export, which keeps three decimals of each coordinate by default, can move a
/// gradient vector against a point on the cut.
const SVG_COORDINATE_TOLERANCE: f64 = 0.002;
/// How far rounding a matrix's coefficients to three decimals can move a point, as a fraction of
/// its distance from the matrix's origin.
const SVG_COEFFICIENT_TOLERANCE: f64 = 0.001;
/// When a radial gradient's perpendicular radius is smaller than this fraction of its vector's
/// length, SVG can round its matrix to a singular one that paints nothing.
const SVG_MIN_ASPECT: f64 = 0.002;
/// How far SVG export can move a stroke's edge at three decimals: up to 0.00071 pt for a point
/// rounded on both axes and 0.00025 pt for half a rounded width, plus [`OUTLINE_TOL`].
const SVG_EDGE_TOLERANCE: f64 = 0.0011;
/// How far SVG rounding can move a gap's center, half the diagonal of the rounding grid.
const SVG_CENTER_TOLERANCE: f64 = SQRT_2 * SVG_POINT_SPACING / 2.0;
/// Two points at most this far apart on both axes can share their rounded SVG coordinates.
const SVG_POINT_SPACING: f64 = 0.001;
/// Maximum displacement of a rounded vertex, plus stroke outline tolerance.
const ROUNDED_JOIN_CLEARANCE: f64 = SQRT_2 * SVG_POINT_SPACING / 2.0 + OUTLINE_TOL;
/// SVG writes some strokes as outlines. The two edges of an outline wider than this stay apart
/// at any angle, since it exceeds the diagonal of the rounding grid.
const SVG_OUTLINE_WIDTH: f64 = 0.0015;
// Bound geometry and paint checks per layout. The command tries at most two layouts.
const MAX_PAINT_CHECKS: usize = 262_144;
const COMPLEX_PAINT: &str = "the stroke coverage is too complex to check the bridges";
const CAPS_CLOSE: &str = "the stroke caps can close a painted bridge";
const CAP_TOUCHES_BODY: &str = "a stroke cap touches the neighboring stroke across a bridge";
const STROKE_COVERS_GAP: &str = "a retained stroke covers the center of a painted bridge";
const CUT_TOO_SHORT: &str = "a cut between bridges is too short for SVG export to keep";
const BRIDGE_BELOW_HPGL_STEP: &str = "a bridge needs more than one HP-GL step (0.025 mm) of separation on at least one axis";
const CUT_BELOW_HPGL_STEP: &str = "a cut between bridges needs more than one HP-GL step (0.025 mm) of length on at least one axis";
const CUT_WITHOUT_PAINT: &str = "cannot verify paint on every retained cut";
/// The error for bridges that split the copies into too many cuts.
pub const TOO_MANY_CUT_ANCHORS: &str = "the repeated bridges would create too many cut anchors (limit 1,000,000)";
const BRIDGE_LIMIT: &str = "use between 1 and 512 bridges per contour";

/// What a stroke of the contour draws at the ends of its cuts, on the canvas and in exports.
pub struct StrokeEnd<'a> {
    cap: LineCap,
    left: f64,
    right: f64,
    join: LineJoin,
    miter_limit: f64,
    profiled: bool,
    svg_centerline: bool,
    center_gradient: Option<&'a GradientPaint>,
    cut_paint: CutPaint<'a>,
}

enum CutPaint<'a> {
    Absent,
    Present,
    Gradient { paint: &'a GradientPaint, follows_cut: bool },
    Unverified,
}

impl<'a> CutPaint<'a> {
    /// `across` is the painted width of a stroke whose gradient runs along or across it.
    fn new(doc: &Document, paint: &'a Paint, across: Option<f64>, follows_cut: bool) -> Self {
        match paint {
            // Tile art can miss the stroke after placement. Keep checking the stroke for
            // gap coverage, but require independent evidence that the retained cut is painted.
            Paint::Pattern { pattern, xf } => {
                if PatternPaint::new(doc, false).can_draw(pattern, *xf, 0) {
                    Self::Unverified
                } else {
                    Self::Absent
                }
            }
            // SVG writes the slices across a stroke as linear gradients with every repeat's stops, so
            // the stroke paints each retained cut when those stops leave some offsets painted.
            Paint::Gradient(g) if let Some(width) = across => {
                // SVG rounds a slice's gradient apart from the outline that clips it, so the
                // offsets nearest the stroke's edges can fall outside the outline.
                let lost = SVG_OUTLINE_WIDTH / width;
                let exported = exported_stops(&g.gradient.unrolled());
                if exported.iter().all(|&(_, opacity)| opacity > 0.0) || exported_stops_paint(&exported, lost, 1.0 - lost) {
                    Self::Present
                } else {
                    Self::Absent
                }
            }
            Paint::Gradient(g) => {
                let (low, high) = if g.gradient.is_spread() {
                    (0.0, 1.0)
                } else if g.gradient.kind == GradientKind::Radial {
                    (0.0, f64::INFINITY)
                } else {
                    (f64::NEG_INFINITY, f64::INFINITY)
                };
                let exported = exported_stops(&g.gradient);
                if g.gradient.kind == GradientKind::Freeform {
                    Self::Unverified
                } else if exports_as_pixels(g) {
                    if g.gradient.stops.is_empty() {
                        return if stopless_conic_draws_as_wedges(g, false) { Self::Present } else { Self::Absent };
                    }
                    // SVG can rasterize these even with Classic interpolation. Every sample
                    // must round to nonzero RGBA8 alpha for coverage to be independent of the grid.
                    let opaque = |opacity: f64| opacity > 0.5 / 255.0;
                    if g.gradient.stops.iter().all(|stop| opaque(f64::from(stop.opacity)) && opaque(exported_opacity(stop.opacity))) {
                        Self::Present
                    } else {
                        Self::Unverified
                    }
                } else if !exported_stops_paint(&exported, low, high) {
                    Self::Absent
                } else if g.gradient.kind == GradientKind::Radial && g.geom.is_some_and(|geom| geom.aspect.abs() < SVG_MIN_ASPECT) {
                    Self::Unverified
                } else if gradient_has_transparency(g) || exported.iter().any(|&(_, opacity)| opacity <= 0.0) {
                    Self::Gradient { paint: g, follows_cut }
                } else {
                    Self::Present
                }
            }
            _ => Self::Present,
        }
    }
}

fn gradient_has_transparency(g: &GradientPaint) -> bool {
    if g.gradient.kind == GradientKind::Freeform
        && let Some(points) = g.freeform.as_ref().filter(|f| !f.points.is_empty())
    {
        return points.points.iter().any(|point| point.opacity <= 0.0);
    }
    g.gradient.stops.iter().any(|stop| stop.opacity <= 0.0)
}

/// The opacity that SVG export writes, which keeps three decimals.
pub fn exported_opacity(opacity: f32) -> f64 {
    svg_number(f64::from(opacity), 3)
}

/// Whether SVG export keeps both the opacity and the width of a stroke row above zero. A row that
/// fails can still draw on the canvas.
pub fn stroke_exports(stroke: &StrokeLayer) -> bool {
    let keeps_width = if svg_writes_outline(stroke) { painted_width(stroke) > SVG_OUTLINE_WIDTH } else { svg_number(stroke.width, 3) > 0.0 };
    exported_opacity(stroke.opacity) > 0.0 && keeps_width
}

fn svg_writes_outline(stroke: &StrokeLayer) -> bool {
    // SVG also uses the stroke outline to clip rasterized or split vector gradients.
    !is_plain(stroke) || matches!(&stroke.paint, Paint::Gradient(g) if exports_as_pixels(g))
}

/// The width of a stroke whose profile is constant.
fn painted_width(stroke: &StrokeLayer) -> f64 {
    let (left, right) = stroke.profile.as_ref().map_or((1.0, 1.0), |profile| profile.at(0.0));
    stroke.width * left.max(0.0).midpoint(right.max(0.0))
}

/// Whether SVG export clips a stroke's gradient to its outline as an image or vector pieces.
fn exports_as_pixels(g: &GradientPaint) -> bool {
    g.draws_as_pixels(false) || matches!(g.gradient.kind, GradientKind::Conic | GradientKind::Diamond)
}

fn stopless_conic_draws_as_wedges(g: &GradientPaint, fill: bool) -> bool {
    g.gradient.kind == GradientKind::Conic && !g.draws_as_pixels(fill)
}

fn svg_number(value: f64, decimals: u8) -> f64 {
    vectorcraft_svg::fmt_num(value, decimals).parse().unwrap_or(0.0)
}

/// The stops that SVG export writes: midpoints expanded, offsets kept to four decimals and
/// made nondecreasing as SVG reads them, and opacities kept to three decimals.
fn exported_stops(g: &Gradient) -> Vec<(f64, f64)> {
    let mut previous = 0.0_f64;
    g.expanded()
        .map(|(offset, _, opacity, _)| {
            let offset = svg_number(f64::from(offset), 4).clamp(0.0, 1.0).max(previous);
            previous = offset;
            (offset, exported_opacity(opacity))
        })
        .collect()
}

/// Whether the exported stops paint a range of offsets wider than a point between `low` and
/// `high`, the offsets that the stroke shows. Stops that SVG rounds to one offset leave an opaque
/// stop between clear ones with nothing to paint. The first and last stops extend outward.
fn exported_stops_paint(stops: &[(f64, f64)], low: f64, high: f64) -> bool {
    let (Some(&(first, first_opacity)), Some(&(last, last_opacity))) = (stops.first(), stops.last()) else { return false };
    let shows = |start: f64, end: f64| end.min(high) > start.max(low);
    (first_opacity > 0.0 && shows(f64::NEG_INFINITY, first))
        || (last_opacity > 0.0 && shows(last, f64::INFINITY))
        || stops.windows(2).any(|pair| matches!(pair, [(start, from), (end, to)] if shows(*start, *end) && (*from > 0.0 || *to > 0.0)))
}

/// The opacity of exported stops at gradient parameter `t`, interpolated linearly as SVG does.
fn exported_opacity_at_param(stops: &[(f64, f64)], t: f64) -> Option<f64> {
    let (&(first_offset, first), &(last_offset, last)) = (stops.first()?, stops.last()?);
    if t <= first_offset {
        return Some(first);
    }
    if t >= last_offset {
        return Some(last);
    }
    let next = stops.partition_point(|&(offset, _)| offset <= t);
    let (&(start, from), &(end, to)) = (stops.get(next.checked_sub(1)?)?, stops.get(next)?);
    Some(if end > start { from + (to - from) * (t - start) / (end - start) } else { to })
}

fn drawn_fills<'a>(doc: &Document, node: &'a Node) -> impl Iterator<Item = &'a Paint> {
    node.appearance.items.iter().rev().filter_map(move |item| match item {
        AppearanceItem::Fill(fill) if fill.visible && fill.opacity > 0.0 && fill_can_draw(doc, &fill.paint) => Some(&fill.paint),
        _ => None,
    })
}

/// Validate paint that survives opening the contour, recording canvas and export coverage.
pub fn collect_stroke_ends<'a>(
    doc: &Document,
    node: &'a Node,
    remove_fills: bool,
    paint_follows_cut: bool,
    ends: &mut Vec<StrokeEnd<'a>>,
) -> Result<(), &'static str> {
    let appearance = &node.appearance;
    if !remove_fills && drawn_fills(doc, node).next().is_some() {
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
    let strokes = appearance.painted_strokes().filter(|stroke| stroke_can_draw(doc, remove_fills.then_some(node), stroke));
    for stroke in strokes {
        let path_gradient = stroke.path_gradient().is_some();
        let center = (paint_follows_cut && !path_gradient).then(|| center_gradient(&stroke.paint)).flatten();
        let across = path_gradient.then(|| painted_width(stroke));
        let paint = if stroke_exports(stroke) { CutPaint::new(doc, &stroke.paint, across, paint_follows_cut) } else { CutPaint::Absent };
        let end = stroke_end(stroke, center, paint)?;
        if end.left > 0.0 || end.right > 0.0 {
            ends.push(end);
        }
    }
    Ok(())
}

/// Whether one of the strokes can draw the retained cuts.
pub fn has_candidate_paint(ends: &[StrokeEnd<'_>]) -> bool {
    ends.iter().any(|end| matches!(end.cut_paint, CutPaint::Present | CutPaint::Gradient { .. }))
}

/// Verify coverage on each retained cut. Only vector gradients can use interior point
/// probes here, since a raster grid may miss or quantize away those samples.
pub fn verify_cut_paint(open: &PathData, ends: &[StrokeEnd<'_>], placements: impl Iterator<Item = Affine>) -> Result<(), &'static str> {
    if ends.iter().any(|end| matches!(end.cut_paint, CutPaint::Present)) {
        return Ok(());
    }
    let (mut moving, mut fixed) = (Vec::new(), Vec::new());
    for end in ends {
        if let CutPaint::Gradient { paint, follows_cut } = end.cut_paint {
            if follows_cut { moving.push(paint) } else { fixed.push(paint) }
        }
    }
    let mut checks = PaintChecks(MAX_PAINT_CHECKS);
    let path = open.to_bezpath();
    let spans: Vec<_> = subpaths(&path).into_iter().map(|(range, _)| BezPath::from_vec(path.elements()[range].to_vec())).collect();
    // A sample must keep opacity on the canvas and in SVG, whose numbers are rounded.
    let mut paints = |gradients: &[&GradientPaint], span: &BezPath, place: Affine| -> Result<bool, &'static str> {
        for g in gradients {
            for seg in span.segments() {
                for t in [0.25, 0.5, 0.75] {
                    checks.spend(g.gradient.stops.len().max(1))?;
                    if gradient_band(g, place * seg.eval(t)).is_some_and(|band| band.painted) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    };
    // Paint that follows the cut lies the same way on every copy, so check it once per span.
    let mut unpainted = Vec::new();
    for span in &spans {
        if !paints(&moving, span, Affine::IDENTITY)? {
            unpainted.push(span);
        }
    }
    if unpainted.is_empty() {
        return Ok(());
    }
    for place in placements {
        for span in &unpainted {
            if !paints(&fixed, span, place)? {
                return Err(CUT_WITHOUT_PAINT);
            }
        }
    }
    Ok(())
}

/// Validate and add the replacement stroke after all surviving strokes have been checked.
pub fn add_fallback_stroke<'a>(doc: &Document, node: &'a Node, ends: &mut Vec<StrokeEnd<'a>>) -> Result<StrokeLayer, &'static str> {
    let fill = drawn_fills(doc, node)
        .map(|paint| (paint, CutPaint::new(doc, paint, None, true)))
        .find(|(_, cut_paint)| !matches!(cut_paint, CutPaint::Absent));
    let (top_fill, cut_paint) = fill.map_or((None, CutPaint::Present), |(paint, cut_paint)| (Some(paint), cut_paint));
    let paint = top_fill.cloned().unwrap_or_else(|| Paint::solid(Color::BLACK));
    let stroke = StrokeLayer::new(paint, DEFAULT_CUT_STROKE_WIDTH);
    ends.push(stroke_end(&stroke, top_fill.and_then(center_gradient), cut_paint)?);
    Ok(stroke)
}

/// Whether `stroke`, of the object `owner`, draws anything on the canvas.
pub fn stroke_can_draw(doc: &Document, owner: Option<&Node>, stroke: &StrokeLayer) -> bool {
    PatternPaint::new(doc, true).stroke_can_draw(owner, stroke, 0)
}

fn fill_can_draw(doc: &Document, paint: &Paint) -> bool {
    PatternPaint::new(doc, true).paint_can_draw(paint, true, false, 0)
}

struct PatternPaint<'a> {
    doc: &'a Document,
    canvas: bool,
    tiles: HashMap<(&'a str, usize), bool>,
    brushes: BrushLookup,
}

impl<'a> PatternPaint<'a> {
    fn new(doc: &'a Document, canvas: bool) -> Self {
        Self { doc, canvas, tiles: HashMap::new(), brushes: BrushLookup::default() }
    }

    fn stroke_can_draw(&mut self, owner: Option<&Node>, stroke: &StrokeLayer, depth: usize) -> bool {
        stroke.visible
            && stroke.opacity > 0.0
            && stroke.width > 0.0
            && (self.canvas || svg_writes_outline(stroke) || stroke_exports(stroke))
            && if stroke.brush.is_some() {
                // A brush can draw its own artwork even when the stroke paint is transparent.
                !stroke.paint.is_none()
            } else {
                stroke.reach() > 0.0
                    && self.paint_can_draw(&stroke.paint, false, stroke.path_gradient().is_some(), depth)
                    && freeform_stroke_can_draw(owner, stroke)
            }
    }

    fn paint_can_draw(&mut self, paint: &Paint, fill: bool, path_gradient: bool, depth: usize) -> bool {
        match paint {
            Paint::None => false,
            Paint::Gradient(g) => {
                let freeform = g.gradient.kind == GradientKind::Freeform;
                let draws = |opacity| if self.canvas { opacity > 0.0 } else { exported_opacity(opacity) > 0.0 };
                if freeform && let Some(f) = g.freeform.as_ref().filter(|f| !f.points.is_empty()) {
                    return f.points.iter().any(|point| draws(point.opacity));
                }
                // Automatic freeform points, conic wedges, and along/across slices sample opaque
                // black without stops.
                let stops = &g.gradient.stops;
                (stops.is_empty() && (freeform || stopless_conic_draws_as_wedges(g, fill) || path_gradient))
                    || stops.iter().any(|stop| draws(stop.opacity))
            }
            Paint::Pattern { pattern, xf } => self.can_draw(pattern, *xf, depth),
            Paint::Solid { .. } => true,
        }
    }

    fn can_draw(&mut self, name: &str, xf: Affine, depth: usize) -> bool {
        let Some(def) = self.doc.pattern(name) else { return self.canvas };
        if def.art.is_empty() || !xf.inverse().is_finite() {
            return false;
        }
        let key = (def.name.as_str(), depth);
        if let Some(&draws) = self.tiles.get(&key) {
            return draws;
        }
        // The canvas and SVG draw one color for tiles nested deeper. The limit also bounds cyclic
        // pattern references.
        let draws = if depth >= vectorcraft_doc::pattern::MAX_TILE_DEPTH as usize {
            // `None` is the gray for art whose color isn't looked up.
            let found = def.stand_in_paint(false, &|st| self.brushes.stroke(self.doc, st).is_some());
            found.is_none_or(|found| !found.paint.is_none() && (self.canvas || exported_opacity(found.opacity) > 0.0))
        } else {
            def.art.iter().any(|node| self.tile_art_can_draw(node, depth + 1, false))
        };
        self.tiles.insert(key, draws);
        draws
    }

    fn tile_art_can_draw(&mut self, node: &Node, depth: usize, inherited_paint: bool) -> bool {
        if !node.visible || node.opacity <= 0.0 || (!self.canvas && exported_opacity(node.opacity) <= 0.0) {
            return false;
        }
        let appearance_can_draw = |this: &mut Self| {
            node.appearance.effects.iter().any(|effect| effect.visible)
                || node.appearance.items.iter().any(|item| {
                    if !this.canvas && exported_opacity(item.opacity()) <= 0.0 {
                        return false;
                    }
                    draws_effects(node, item) && item.effects().iter().any(|effect| effect.visible)
                        || match item {
                            AppearanceItem::Fill(fill) => fill.visible && fill.opacity > 0.0 && this.paint_can_draw(&fill.paint, true, false, depth),
                            AppearanceItem::Stroke(stroke) => this.stroke_can_draw(Some(node), stroke, depth),
                        }
                })
        };
        match &node.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } | NodeKind::Layer { template: true, .. } => false,
            NodeKind::Path { path, .. } => !path.is_empty() && (inherited_paint || appearance_can_draw(self)),
            NodeKind::Compound { children, .. } => {
                children.iter().any(|child| child.visible && child.path_data().is_some_and(|path| !path.is_empty()))
                    && (inherited_paint || appearance_can_draw(self))
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let painted = inherited_paint || appearance_can_draw(self);
                children.iter().any(|child| self.tile_art_can_draw(child, depth, painted))
            }
            _ => true,
        }
    }
}

// A half-turn pins an automatic freeform gradient. Evaluate the same generated points
// on the source instead of treating an opaque stop between those points as painted.
fn freeform_stroke_can_draw(owner: Option<&Node>, stroke: &StrokeLayer) -> bool {
    if let Paint::Gradient(g) = &stroke.paint
        && g.gradient.kind == GradientKind::Freeform
        && !g.has_freeform_points()
        && gradient_has_transparency(g)
        && let Some(bounds) = owner.and_then(Node::geometric_bounds)
    {
        return g.freeform_on(stroke.paint_bounds(bounds)).points.iter().any(|point| point.opacity > 0.0);
    }
    true
}

fn center_gradient(paint: &Paint) -> Option<&GradientPaint> {
    // An exact point sample cannot establish transparency for gradients drawn as pixels.
    // The canvas rasterizes diamonds, and SVG rasterizes conic gradients with transparent stops.
    match paint {
        Paint::Gradient(g)
            if matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial)
                && !g.draws_as_pixels(false)
                && g.gradient.stops.iter().any(|stop| stop.opacity == 0.0) =>
        {
            Some(g.as_ref())
        }
        _ => None,
    }
}

fn stroke_end<'a>(stroke: &StrokeLayer, center_gradient: Option<&'a GradientPaint>, cut_paint: CutPaint<'a>) -> Result<StrokeEnd<'a>, &'static str> {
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
        svg_centerline: !svg_writes_outline(stroke) && stroke_exports(stroke),
        center_gradient,
        cut_paint,
    })
}

impl StrokeEnd<'_> {
    /// The cap where `segment` ends a span, or where it starts one.
    fn cap(&self, segment: &PathSeg, at_start: bool, turn: f64) -> Cap {
        // In the cap frame the tangent points away from the span. Reversing it at a start
        // also reverses the normal, so the right width comes first there.
        let direction = endpoint_tangent(*segment, at_start);
        let (outward, first, last) = if at_start { (-direction, self.right, self.left) } else { (direction, self.left, self.right) };
        // A square cap's half-diagonal bounds the reach of all supported cap styles.
        let radius = first.max(last).hypot(first.midpoint(last));
        Cap { style: self.cap, outward, side: Vec2::new(outward.y, -outward.x), first, last, radius, rounding: SVG_EDGE_TOLERANCE + radius * turn }
    }

    fn body_style(&self, join: LineJoin, miter_limit: f64, widening: f64) -> StrokeLayer {
        let (left, right) = (self.left + widening, self.right + widening);
        let mut stroke = StrokeLayer::new(Paint::None, left * 2.0);
        stroke.join = join;
        stroke.miter_limit = miter_limit;
        if self.profiled {
            stroke.width = 2.0;
            stroke.profile = Some(WidthProfile { points: vec![(0.0, left, right)] });
        }
        stroke
    }

    fn join_coverage(&self, prev: PathSeg, next: PathSeg, limit: f64) -> Option<JoinCoverage> {
        let dot = endpoint_tangent(prev, false).dot(endpoint_tangent(next, true));
        let ratio = (2.0 / (1.0 + dot).max(1e-6)).sqrt();
        let slope = (ratio * ratio - 1.0).max(0.0).sqrt();
        if slope <= ACCURACY {
            // An almost straight native join can still acquire a miter in SVG.
            if self.svg_centerline && self.join == LineJoin::Miter {
                return self.rounded_join(prev, next, limit).map(JoinCoverage::Rounded);
            }
            return None;
        }
        let turn = rounding_turn(handle_vector(&prev, false)).max(rounding_turn(handle_vector(&next, true)));
        let miter_slack = slope * turn;
        let (join, miter_limit, reach_ratio, slack) = if self.join == LineJoin::Miter && ratio * (1.0 - miter_slack) <= limit {
            (LineJoin::Miter, limit.max(ratio * (1.0 + ACCURACY)), ratio, miter_slack.min(limit))
        } else {
            (LineJoin::Bevel, limit, 1.0, ((slope / ratio) * turn).min(1.0))
        };
        let half_width = self.left.max(self.right);
        let widening = half_width * slack;
        if widening < OUTLINE_TOL {
            return None;
        }
        // Limit the extra widening to the part of each segment that the join can reach.
        let reach = half_width * reach_ratio + widening;
        let start = 1.0 - prev.reverse().inv_arclen(reach, ACCURACY).min(1.0);
        let end = next.inv_arclen(reach, ACCURACY).min(1.0);
        let tail = prev.subsegment(start..1.0);
        let mut path = BezPath::new();
        path.move_to(tail.start());
        path.push(tail.as_path_el());
        path.push(next.subsegment(0.0..end).as_path_el());
        let style = self.body_style(join, miter_limit, SVG_EDGE_TOLERANCE + widening);
        Some(JoinCoverage::Outline { outline: line_outline(&path, &style, style.width, OUTLINE_TOL), clearance: 0.0 })
    }

    fn rounded_join(&self, prev: PathSeg, next: PathSeg, limit: f64) -> Option<RoundedJoin> {
        let incoming = -handle_vector(&prev, false);
        let outgoing = handle_vector(&next, true);
        let heading = incoming.atan2();
        let turn = signed_angle(outgoing.atan2() - heading);
        let change = rounded_direction_error(&prev, incoming) + rounded_direction_error(&next, outgoing);
        if turn == 0.0 && change == 0.0 {
            return None;
        }
        let half_width = self.left.max(self.right) + SVG_POINT_SPACING / 4.0;
        let sectors = if self.join == LineJoin::Miter && limit > 1.0 { miter_tip_sectors(heading, turn, change, limit) } else { Vec::new() };
        Some(RoundedJoin { vertex: prev.end(), half_width, turn, spread: change / 2.0, sectors })
    }

    /// The part of a native join between the adjacent butt ends. Away from a split,
    /// only a profile miter omitted by the finer body outline needs this check.
    fn native_join(&self, prev: PathSeg, next: PathSeg, split: bool) -> Option<BezPath> {
        let incoming = endpoint_tangent(prev, false);
        let outgoing = endpoint_tangent(next, true);
        let cross = incoming.cross(outgoing);
        let dot = incoming.dot(outgoing);
        let turn = cross.atan2(dot);
        let (a, b) = (Vec2::new(incoming.y, -incoming.x), Vec2::new(outgoing.y, -outgoing.x));
        let (a, b, width, turn) = if self.join == LineJoin::Round && cross == 0.0 && dot < 0.0 {
            // Both profile rims round through the incoming direction. The wider rim
            // contains the narrower one and sets the full reach of the join.
            (a, b, self.left.max(self.right), PI)
        } else if turn > 0.0 {
            (a, b, self.left, turn)
        } else {
            (-a, -b, self.right, turn)
        };
        if turn == 0.0 || width == 0.0 {
            return None;
        }
        let cosine = (a + b).hypot() / 2.0;
        let ratio = cosine.recip();
        // The profiled stroker also uses a miter for round and bevel joins when its
        // tip lies within the outline tolerance of the stroke radius.
        let excess = width * (ratio - 1.0);
        let shallow_profile_miter = self.profiled && cosine > 1e-9 && excess <= EXPORT_OUTLINE_TOL;
        if !split && (!shallow_profile_miter || ratio <= self.miter_limit || excess <= OUTLINE_TOL) {
            return None;
        }
        let vertex = prev.end();
        let mut outline = BezPath::new();
        outline.move_to(vertex);
        outline.line_to(vertex + a * width);
        if cosine > 1e-9 && (ratio <= self.miter_limit || shallow_profile_miter) {
            outline.line_to(vertex + (a + b) * (width / (2.0 * cosine * cosine)));
            outline.line_to(vertex + b * width);
        } else if self.join == LineJoin::Round {
            let arc = kurbo::Arc::new(vertex, Vec2::new(width, width), a.atan2(), turn, 0.0);
            outline.extend(arc.append_iter(OUTLINE_TOL.max(width * 1e-12)));
        } else {
            outline.line_to(vertex + b * width);
        }
        outline.close_path();
        Some(outline)
    }
}

fn signed_angle(angle: f64) -> f64 {
    (angle + PI).rem_euclid(TAU) - PI
}

/// Each pair gives the nominal outer bisector and the maximum miter ratio in its sector.
/// Direction error can change the turn's sign or wrap it across a reversal.
fn miter_tip_sectors(heading: f64, turn: f64, change: f64, limit: f64) -> Vec<(f64, f64)> {
    let max_turn = 2.0 * limit.recip().acos();
    [-TAU, 0.0, TAU]
        .into_iter()
        .flat_map(|wrap| [-1.0, 1.0].map(move |side| (turn + wrap, side)))
        .filter_map(|(turn, side)| {
            let min = (side * turn - change).max(0.0);
            let max = (side * turn + change).min(max_turn);
            // The outer bisector is normal to the mean tangent on this side.
            (max > 0.0 && min <= max).then(|| (heading + turn / 2.0 - side * FRAC_PI_2, (max / 2.0).cos().recip().min(limit)))
        })
        .collect()
}

struct RoundedJoin {
    vertex: Point,
    half_width: f64,
    turn: f64,
    spread: f64,
    sectors: Vec<(f64, f64)>,
}

impl RoundedJoin {
    fn can_switch_sides(&self) -> bool {
        let change = 2.0 * self.spread;
        let turn = self.turn.abs();
        change > 0.0 && turn.min(PI - turn) <= change
    }

    // The support of the convex hull is the farthest point on the rounded stroke-radius disk
    // or the possible outer tips. Evaluating it directly avoids adding polygon error to the
    // rounding clearance, especially at shallow joins on wide strokes.
    fn support(&self, direction: Vec2) -> Vec2 {
        let heading = direction.atan2();
        self.sectors.iter().fold(direction * self.half_width, |best, &(bisector, ratio)| {
            let angle = signed_angle(heading - bisector).clamp(-self.spread, self.spread);
            let tip = Vec2::from_angle(bisector + angle) * (self.half_width * ratio);
            if tip.dot(direction) > best.dot(direction) { tip } else { best }
        })
    }

    fn bounds(&self) -> Rect {
        let x = Vec2::new(1.0, 0.0);
        let y = Vec2::new(0.0, 1.0);
        Rect::new(
            self.vertex.x + self.support(-x).x,
            self.vertex.y + self.support(-y).y,
            self.vertex.x + self.support(x).x,
            self.vertex.y + self.support(y).y,
        )
        .inflate(ROUNDED_JOIN_CLEARANCE + ACCURACY, ROUNDED_JOIN_CLEARANCE + ACCURACY)
    }
}

struct Cap {
    style: LineCap,
    outward: Vec2,
    side: Vec2,
    first: f64,
    last: f64,
    radius: f64,
    /// How far SVG's rounded numbers can move any point of the cap. Rounding a short segment also
    /// turns the cap at its end.
    rounding: f64,
}

fn endpoint_tangent(segment: PathSeg, at_start: bool) -> Vec2 {
    // A nonzero straight run has a direction even below the general tangent
    // helper's normalization cutoff.
    if let PathSeg::Line(line) = axis_aligned_segment(segment) {
        let direction = line.p1 - line.p0;
        let scale = direction.x.abs().max(direction.y.abs());
        if scale > 0.0 {
            let direction = Vec2::new(direction.x / scale, direction.y / scale);
            return direction / direction.hypot();
        }
    }
    tangent(&segment, if at_start { 0.0 } else { 1.0 })
}

/// The endpoint direction vector for SVG rounding checks.
fn handle_vector(segment: &PathSeg, at_start: bool) -> Vec2 {
    let segment = if at_start { *segment } else { segment.reverse() };
    // Rounding can erase an endpoint handle on a monotone axis-aligned curve. The
    // remaining controls still follow the same axis, so use the full chord as for a line.
    if let PathSeg::Line(line) = axis_aligned_segment(segment) {
        return line.p1 - line.p0;
    }
    // For a quadratic, use the cubic that the path stores.
    let cubic = segment.to_cubic();
    // Even a very small nonzero handle can cross a rounding boundary.
    [cubic.p1, cubic.p2, cubic.p3].into_iter().map(|p| p - cubic.p0).find(|&handle| handle != Vec2::ZERO).unwrap_or(Vec2::ZERO)
}

fn rounding_turn(handle: Vec2) -> f64 {
    let length = handle.hypot();
    if length <= 2.0 * SVG_EDGE_TOLERANCE {
        // A handle that rounds away may leave the stroke pointing in any direction.
        2.0
    } else if handle.x == 0.0 || handle.y == 0.0 {
        // Equal coordinates stay equal after rounding.
        0.0
    } else {
        2.0 * SVG_EDGE_TOLERANCE / length
    }
}

/// Segments point into the span from the cap. Short axis-aligned pieces may disappear
/// in SVG, but a surviving piece of the same straight run preserves the cap direction.
fn cap_rounding_turn(segments: impl Iterator<Item = PathSeg>, first: PathSeg) -> f64 {
    let handle = handle_vector(&first, true);
    let turn = rounding_turn(handle);
    if turn == 0.0 || !matches!(axis_aligned_segment(first), PathSeg::Line(_)) || (handle.x != 0.0 && handle.y != 0.0) {
        return turn;
    }
    let origin = first.start();
    let mut end = first.end();
    if handle.hypot() > SVG_POINT_SPACING + ACCURACY {
        return 0.0;
    }
    for segment in segments {
        let PathSeg::Line(line) = axis_aligned_segment(segment) else { break };
        if line.p0 != end || !same_axis_direction(handle, line.p1 - line.p0) {
            break;
        }
        end = line.p1;
        if (end - origin).hypot() > SVG_POINT_SPACING + ACCURACY {
            return 0.0;
        }
    }
    turn
}

/// Maximum angular change of a surviving SVG segment at the join.
fn rounded_direction_error(segment: &PathSeg, handle: Vec2) -> f64 {
    let mut bound = PI;
    if matches!(axis_aligned_segment(*segment), PathSeg::Line(_)) {
        if handle.x == 0.0 || handle.y == 0.0 {
            return 0.0;
        }
        // Rounding is monotone on each axis, so a surviving line stays in its quadrant.
        let angle = handle.y.abs().atan2(handle.x.abs());
        bound = angle.max(FRAC_PI_2 - angle);
    }
    let relative_error = SQRT_2 * SVG_POINT_SPACING / handle.hypot();
    if relative_error < 1.0 { bound.min(relative_error.asin()) } else { bound }
}

impl Cap {
    fn nearby_bounds(&self, endpoint: Point) -> Rect {
        let radius = self.radius + self.rounding + ACCURACY;
        Rect::new(endpoint.x - radius, endpoint.y - radius, endpoint.x + radius, endpoint.y + radius)
    }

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
/// Shapes no farther apart than `clearance` count as touching.
fn convex_shapes_touch(gap: Vec2, clearance: f64, support_difference: impl Fn(Vec2) -> Vec2) -> bool {
    let mut edge = [-gap; 2];
    let mut closest = -gap;
    // Try the direction between the two origins first. If it cannot separate the shapes,
    // the closest point on the current simplex gives the next direction to try.
    for _ in 0..64 {
        let distance = closest.hypot();
        if distance <= clearance {
            return true;
        }
        let toward = -closest / distance;
        let point = support_difference(toward) - gap;
        if point.dot(toward) < -clearance {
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
    // A near-tangent pair can converge slowly. Require a separation larger than the clearance.
    true
}

struct PaintChecks(usize);

impl PaintChecks {
    fn spend(&mut self, checks: usize) -> Result<(), &'static str> {
        self.0 = self.0.checked_sub(checks).ok_or(COMPLEX_PAINT)?;
        Ok(())
    }
}

struct RetainedSpan {
    start_gap: usize,
    path: BezPath,
    first: PathSeg,
    last: PathSeg,
    start_turn: f64,
    end_turn: f64,
}

type CapCheck<'a> = (Point, &'a [Cap]);

enum JoinCoverage {
    Outline { outline: BezPath, clearance: f64 },
    Rounded(RoundedJoin),
    MidpointJoin { outline: BezPath, clearance: f64 },
    MidpointRounded(RoundedJoin),
}

struct StrokeBody<'s, 'a> {
    stroke: &'s StrokeEnd<'a>,
    paint: CenterPaint<'a>,
}

// None means at least one stroke paints everywhere or needs a geometric coverage check.
struct CenterPaint<'a>(Option<Vec<&'a GradientPaint>>);

fn group_strokes<'s, 'a, K: Eq + Hash>(strokes: &'s [StrokeEnd<'a>], key: impl Fn(&StrokeEnd<'a>) -> K) -> Vec<(&'s StrokeEnd<'a>, CenterPaint<'a>)> {
    let mut indices = HashMap::new();
    let mut groups: Vec<(&StrokeEnd<'_>, CenterPaint<'_>)> = Vec::new();
    for stroke in strokes {
        let index = *indices.entry(key(stroke)).or_insert(groups.len());
        let gradient = stroke.center_gradient;
        if let Some((_, paint)) = groups.get_mut(index) {
            match (&mut paint.0, gradient) {
                (Some(gradients), Some(gradient)) => gradients.push(gradient),
                (_, None) => paint.0 = None,
                (None, Some(_)) => {}
            }
        } else {
            groups.push((stroke, CenterPaint(gradient.map(|g| vec![g]))));
        }
    }
    groups
}

fn stroke_bodies<'s, 'a>(strokes: &'s [StrokeEnd<'a>]) -> Vec<StrokeBody<'s, 'a>> {
    group_strokes(strokes, |s| (s.left.to_bits(), s.right.to_bits(), s.profiled, s.svg_centerline, s.join, s.miter_limit.to_bits()))
        .into_iter()
        .map(|(stroke, paint)| StrokeBody { stroke, paint })
        .collect()
}

impl CenterPaint<'_> {
    fn paints_center(&self, center: Point, checks: &mut PaintChecks) -> Result<bool, &'static str> {
        let Some(gradients) = &self.0 else { return Ok(true) };
        for g in gradients {
            checks.spend(g.gradient.stops.len())?;
            if gradient_paints_center(g, center) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The center counts as clear only when the canvas and SVG export both leave its whole
/// [`gradient_band`] clear.
fn gradient_paints_center(g: &GradientPaint, center: Point) -> bool {
    gradient_band(g, center).is_none_or(|band| !band.clear)
}

/// Whether a gradient's opacity is zero, or above zero, everywhere near a point.
struct Band {
    clear: bool,
    painted: bool,
}

/// The gradient's opacity on the canvas and in SVG export at every parameter that the numbers
/// SVG rounds can give `point`, with the stop offsets and opacities SVG writes. `None` when the
/// vector is degenerate, the parameters are not finite, or they can span half a run of a repeat.
fn gradient_band(g: &GradientPaint, point: Point) -> Option<Band> {
    let kind = g.gradient.kind;
    let geom = g.geom?.drawn_as(kind);
    let (spread, runs) = g.gradient.painted_spread();
    let runs = f64::from(runs);
    let length = geom.length();
    let period = length / runs;
    // Leave degenerate vectors to the geometric check. The renderer substitutes a minimum
    // vector or radius and clamps the radial aspect in these cases.
    if !period.is_finite()
        || (kind == GradientKind::Linear && period < 1e-9)
        || (kind == GradientKind::Radial && (period < 1e-6 || geom.aspect < 1e-3))
    {
        return None;
    }
    // A radial parameter changes fastest along the short axis, and faster still toward a focal
    // point near the edge.
    let scale = if kind == GradientKind::Radial {
        let focal = geom.focal.zip(geom.unit_frame()).map_or(0.0, |(focal, frame)| (frame.inverse() * focal).to_vec2().hypot());
        geom.aspect.min(1.0) * (1.0 - focal).max(1e-3)
    } else {
        1.0
    };
    let raw = geom.param_at(kind, point);
    // Rounding one run's endpoints can turn its vector, so the error grows with distance from
    // the start, including distance perpendicular to the axis.
    let mut displacement = SVG_COORDINATE_TOLERANCE * (1.0 + (point - geom.start).hypot() / period);
    if kind == GradientKind::Radial && geom.aspect != 1.0 {
        // SVG writes an ellipse as a matrix whose rounded coefficients multiply the distance
        // from the center.
        displacement += SVG_COEFFICIENT_TOLERANCE * raw.abs() * length;
    }
    let reach = displacement / (length * scale);
    let (low, high) = ((raw - reach) * runs, (raw + reach) * runs);
    if !(low.is_finite() && high.is_finite()) || (!spread.is_pad() && reach * runs >= 0.25) {
        return None;
    }
    let mut parts = [Some((low, high)), None];
    if !spread.is_pad() {
        let (first, last) = (low.floor(), high.floor());
        let offsets = |run: f64, low, high| {
            if spread == GradientSpread::Reflect && run.rem_euclid(2.0) == 1.0 { (1.0 - high, 1.0 - low) } else { (low, high) }
        };
        // A band can cross at most one run boundary. Include both limits of the seam or fold.
        if first == last {
            parts[0] = Some(offsets(first, low - first, high - first));
        } else {
            parts = [Some(offsets(first, low - first, 1.0)), Some(offsets(last, 0.0, high - last))];
        }
    }
    let exported = exported_stops(&g.gradient);
    let mut opacities = Vec::with_capacity(6 * parts.iter().flatten().count());
    for (low, high) in parts.into_iter().flatten() {
        for t in [low, low.midpoint(high), high] {
            opacities.push(f64::from(g.gradient.sample_with(t as f32, |a, _, _| *a).1));
            opacities.push(exported_opacity_at_param(&exported, t)?);
        }
        let inside = |offset: f64| offset > low && offset < high;
        opacities.extend(g.gradient.stops.iter().filter(|stop| inside(f64::from(stop.offset))).map(|stop| f64::from(stop.opacity)));
        opacities.extend(exported.iter().filter(|&&(offset, _)| inside(offset)).map(|&(_, opacity)| opacity));
    }
    Some(Band { clear: opacities.iter().all(|&opacity| opacity == 0.0), painted: opacities.iter().all(|&opacity| opacity > 0.0) })
}

#[derive(Clone, Copy)]
struct GapCenter {
    index: usize,
    point: Point,
}

struct GapCenters {
    by_x: Vec<GapCenter>,
    by_y: Vec<GapCenter>,
}

impl GapCenters {
    fn new(centers: &[Point]) -> Self {
        let mut by_x: Vec<_> = centers.iter().copied().enumerate().map(|(index, point)| GapCenter { index, point }).collect();
        let mut by_y = by_x.clone();
        by_x.sort_unstable_by(|a, b| a.point.x.total_cmp(&b.point.x));
        by_y.sort_unstable_by(|a, b| a.point.y.total_cmp(&b.point.y));
        Self { by_x, by_y }
    }

    fn candidates(&self, bounds: Rect) -> &[GapCenter] {
        fn in_range(centers: &[GapCenter], min: f64, max: f64, coord: impl Fn(Point) -> f64) -> &[GapCenter] {
            let centers = &centers[centers.partition_point(|c| coord(c.point) < min)..];
            &centers[..centers.partition_point(|c| coord(c.point) <= max)]
        }
        // On a long straight edge many centers share one coordinate. Use the axis
        // that yields fewer candidates so the work budget follows the local geometry.
        let by_x = in_range(&self.by_x, bounds.x0, bounds.x1, |p| p.x);
        let by_y = in_range(&self.by_y, bounds.y0, bounds.y1, |p| p.y);
        if by_x.len() <= by_y.len() { by_x } else { by_y }
    }
}

fn validate_painted_gaps(
    path: &BezPath,
    gap_centers: &[Point],
    strokes: &[StrokeEnd<'_>],
    single_span_bodies: Option<&[BezPath; 2]>,
    checks: &mut PaintChecks,
) -> Result<(), &'static str> {
    if strokes.is_empty() {
        return Ok(());
    }
    let caps = group_strokes(strokes, |s| (s.cap, s.left.to_bits(), s.right.to_bits()));
    // Each retained span starts just after the gap at the same index.
    let spans: Vec<_> = subpaths(path)
        .into_iter()
        .enumerate()
        .filter_map(|(start_gap, (range, _))| {
            let elements = &path.elements()[range];
            let segments: Vec<_> = kurbo::segments(elements.iter().copied()).filter(has_length).collect();
            let (&first, &last) = (segments.first()?, segments.last()?);
            let start_turn = cap_rounding_turn(segments.iter().copied().skip(1), first);
            let end_turn = cap_rounding_turn(segments.iter().rev().skip(1).map(PathSeg::reverse), last.reverse());
            Some(RetainedSpan { start_gap, path: BezPath::from_vec(elements.to_vec()), first, last, start_turn, end_turn })
        })
        .collect();
    // SVG can write every point of a shorter span at one place, which paints nothing with butt caps.
    if spans.iter().any(|span| {
        let bounds = kurbo::Shape::bounding_box(&span.path);
        bounds.width().max(bounds.height()) <= SVG_POINT_SPACING
    }) {
        return Err(CUT_TOO_SHORT);
    }
    checks.spend(spans.len().saturating_mul(caps.len().saturating_pow(2)))?;
    let bodies = stroke_bodies(strokes);
    // Each body needs at least one check at both ends of every gap.
    if spans.len().saturating_mul(bodies.len()).saturating_mul(2) > checks.0 {
        return Err(COMPLEX_PAINT);
    }
    let centers = GapCenters::new(gap_centers);
    let mut covered = false;
    for (before, after) in spans.iter().zip(spans.iter().cycle().skip(1)) {
        let gap = after.first.start() - before.last.end();
        let before_caps: Vec<_> = caps.iter().map(|(stroke, _)| stroke.cap(&before.last, false, before.end_turn)).collect();
        let after_caps: Vec<_> = caps.iter().map(|(stroke, _)| stroke.cap(&after.first, true, after.start_turn)).collect();
        let caps_touch = |a: &Cap, b: &Cap| convex_shapes_touch(gap, a.rounding + b.rounding, |d| a.support(d) - b.support(-d));
        if before_caps.iter().any(|a| after_caps.iter().any(|b| caps_touch(a, b))) {
            return Err(CAPS_CLOSE);
        }
        if !covered {
            let end_gap = (before.start_gap + 1) % gap_centers.len();
            covered = caps_cover_center(before.last.end(), end_gap, &before_caps, &caps, &centers, checks)?
                || caps_cover_center(after.first.start(), after.start_gap, &after_caps, &caps, &centers, checks)?;
        }
        let cap_checks = [(before.last.end(), before_caps.as_slice()), (after.first.start(), after_caps.as_slice())];
        if let Some(halves) = single_span_bodies {
            covered |= check_body(&after.path, &bodies, &cap_checks, Some(halves), Some(&centers), checks)?;
        } else {
            covered |= check_body(&after.path, &bodies, &cap_checks[..1], None, Some(&centers), checks)?;
            check_body(&before.path, &bodies, &cap_checks[1..], None, None, checks)?;
        }
    }
    if covered { Err(STROKE_COVERS_GAP) } else { Ok(()) }
}

fn caps_cover_center(
    endpoint: Point,
    own_gap: usize,
    caps: &[Cap],
    styles: &[(&StrokeEnd<'_>, CenterPaint<'_>)],
    centers: &GapCenters,
    checks: &mut PaintChecks,
) -> Result<bool, &'static str> {
    for (cap, (_, paint)) in caps.iter().zip(styles) {
        let bounds = cap.nearby_bounds(endpoint).inflate(SVG_CENTER_TOLERANCE, SVG_CENTER_TOLERANCE);
        let candidates = centers.candidates(bounds);
        checks.spend(candidates.len())?;
        for &GapCenter { index, point } in candidates.iter().filter(|c| bounds.contains(c.point)) {
            // Other gap centers can round independently of the cap's endpoint.
            let clearance = if index == own_gap { cap.rounding } else { cap.rounding + SVG_CENTER_TOLERANCE };
            if convex_shapes_touch(point - endpoint, clearance, |d| cap.support(d)) && paint.paints_center(point, checks)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn check_body(
    path: &BezPath,
    bodies: &[StrokeBody<'_, '_>],
    caps: &[CapCheck<'_>],
    halves: Option<&[BezPath; 2]>,
    centers: Option<&GapCenters>,
    checks: &mut PaintChecks,
) -> Result<bool, &'static str> {
    let segment_count = |path: &BezPath| path.elements().len().saturating_sub(1);
    let split = halves.map(|[first, last]| (segment_count(first), segment_count(path).saturating_sub(segment_count(last))));
    let mut covered = false;
    for body in bodies {
        checks.spend(path.elements().len())?;
        // Butt ends cover the retained body and joins. The actual caps are tested separately.
        let limit = body.stroke.miter_limit + SVG_EDGE_TOLERANCE;
        let style = body.stroke.body_style(body.stroke.join, limit, SVG_EDGE_TOLERANCE);
        if let Some(halves) = halves {
            for (half, cap) in halves.iter().zip(caps) {
                checks.spend(half.elements().len())?;
                let outline = line_outline(half, &style, style.width, OUTLINE_TOL);
                check_body_outline(&outline, body, std::slice::from_ref(cap), 0.0, None, checks)?;
            }
        }
        let outline = line_outline(path, &style, style.width, OUTLINE_TOL);
        let centers = |covered| if covered { None } else { centers };
        covered |= check_body_outline(&outline, body, if halves.is_some() { &[] } else { caps }, 0.0, centers(covered), checks)?;
        check_joins(path, body.stroke, limit, split, checks, |coverage, [prev, next], checks| {
            // Use the original segment indices, even after coalescing straight runs. A join
            // crossing the midpoint can reach either cap, including when a run there vanishes.
            let caps = split.map_or(caps, |(past_first_half, first_in_last_half)| {
                // If the midpoint divides a segment, its index belongs to both halves.
                let start = usize::from(prev >= first_in_last_half);
                let end = 1 + usize::from(next >= past_first_half);
                &caps[start..end]
            });
            covered |= match coverage {
                JoinCoverage::Outline { outline, clearance } => check_body_outline(&outline, body, caps, clearance, centers(covered), checks)?,
                JoinCoverage::Rounded(join) => check_rounded_join(&join, body, caps, centers(covered), checks)?,
                JoinCoverage::MidpointJoin { outline, clearance } => check_body_outline(&outline, body, caps, clearance, None, checks)?,
                JoinCoverage::MidpointRounded(join) => check_rounded_join(&join, body, caps, None, checks)?,
            };
            Ok(())
        })?;
    }
    Ok(covered)
}

fn check_body_outline(
    outline: &BezPath,
    body: &StrokeBody<'_, '_>,
    caps: &[CapCheck<'_>],
    clearance: f64,
    centers: Option<&GapCenters>,
    checks: &mut PaintChecks,
) -> Result<bool, &'static str> {
    checks.spend(outline.elements().len().max(1))?;
    let bounds = kurbo::Shape::bounding_box(outline);
    for &(endpoint, caps) in caps {
        check_caps_against_body(endpoint, caps, outline, bounds, clearance, checks)?;
    }
    centers.map_or(Ok(false), |centers| outline_covers_center(outline, bounds, clearance, centers, body, checks))
}

fn check_rounded_join(
    join: &RoundedJoin,
    body: &StrokeBody<'_, '_>,
    caps: &[CapCheck<'_>],
    centers: Option<&GapCenters>,
    checks: &mut PaintChecks,
) -> Result<bool, &'static str> {
    checks.spend(1)?;
    let bounds = join.bounds();
    for &(endpoint, caps) in caps {
        for cap in caps {
            checks.spend(1)?;
            if bounds.overlaps(cap.nearby_bounds(endpoint))
                && convex_shapes_touch(endpoint - join.vertex, ROUNDED_JOIN_CLEARANCE + cap.rounding, |d| join.support(d) - cap.support(-d))
            {
                return Err(CAP_TOUCHES_BODY);
            }
        }
    }
    if let Some(centers) = centers {
        let clearance = ROUNDED_JOIN_CLEARANCE + SVG_CENTER_TOLERANCE;
        let bounds = bounds.inflate(clearance, clearance);
        let candidates = centers.candidates(bounds);
        checks.spend(candidates.len())?;
        for &GapCenter { point: center, .. } in candidates.iter().filter(|c| bounds.contains(c.point)) {
            if convex_shapes_touch(center - join.vertex, clearance, |d| join.support(d)) && body.paint.paints_center(center, checks)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn check_joins(
    path: &BezPath,
    stroke: &StrokeEnd<'_>,
    limit: f64,
    split: Option<(usize, usize)>,
    checks: &mut PaintChecks,
    mut check: impl FnMut(JoinCoverage, [usize; 2], &mut PaintChecks) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if !stroke.svg_centerline && !stroke.profiled && split.is_none() && stroke.join == LineJoin::Round {
        return Ok(());
    }
    let segments: Vec<_> = path
        .segments()
        .enumerate()
        .filter(|(_, segment)| has_length(segment))
        .map(|(i, segment)| JoinSegment { segment, first: i, last: i })
        .collect();
    for pair in segments.windows(2) {
        let [prev, next] = [pair[0].last, pair[1].first];
        if matches!(stroke.join, LineJoin::Miter | LineJoin::Bevel)
            && let Some(coverage) = stroke.join_coverage(pair[0].segment, pair[1].segment, limit)
        {
            check(coverage, [prev, next], checks)?;
        }
        if split.is_some_and(|(past_first_half, first_in_last_half)| prev < first_in_last_half && next >= past_first_half) {
            check_midpoint_join(stroke, pair, limit, checks, &mut check)?;
        } else if stroke.profiled
            && let Some(outline) = stroke.native_join(pair[0].segment, pair[1].segment, false)
        {
            check(JoinCoverage::Outline { outline, clearance: SVG_EDGE_TOLERANCE }, [prev, next], checks)?;
        }
    }
    if !stroke.svg_centerline {
        return Ok(());
    }

    // A partly collapsed straight run still meets its neighbors in the same direction.
    let runs = axis_aligned_runs(segments);
    for (i, prev) in runs.iter().enumerate() {
        // Any consecutive run whose points fit in one rounding grid cell can
        // disappear. Check the joins it could create at any translation of the cut.
        let mut bounds = Rect::from_points(prev.segment.end(), prev.segment.end());
        for pair in runs[i + 1..].windows(2) {
            let curve = pair[0].segment.to_cubic();
            bounds = bounds.union_pt(curve.p1).union_pt(curve.p2).union_pt(curve.p3);
            if bounds.width().max(bounds.height()) > SVG_POINT_SPACING + ACCURACY {
                break;
            }
            checks.spend(1)?;
            if let Some(join) = stroke.rounded_join(prev.segment, pair[1].segment, limit) {
                check(JoinCoverage::Rounded(join), [prev.last, pair[1].first], checks)?;
            }
        }
    }
    Ok(())
}

fn check_midpoint_join(
    stroke: &StrokeEnd<'_>,
    pair: &[JoinSegment],
    limit: f64,
    checks: &mut PaintChecks,
    check: &mut impl FnMut(JoinCoverage, [usize; 2], &mut PaintChecks) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // The two half outlines end in butt caps and omit the join at the split.
    let (prev, next) = (pair[0].segment, pair[1].segment);
    let indices = [pair[0].last, pair[1].first];
    let mut clearance = SVG_EDGE_TOLERANCE;
    if stroke.svg_centerline
        && let Some(join) = stroke.rounded_join(prev, next, limit)
    {
        if !join.sectors.is_empty() || join.can_switch_sides() {
            return check(JoinCoverage::MidpointRounded(join), indices, checks);
        }
        // SVG rounds the centerline before stroking it. Within the same side of the
        // turn, the normals and the arc between them can rotate by at most this much.
        clearance += join.half_width * (2.0 * join.spread).min(2.0);
    }
    if let Some(outline) = stroke.native_join(prev, next, true) {
        check(JoinCoverage::MidpointJoin { outline, clearance }, indices, checks)?;
    }
    Ok(())
}

struct JoinSegment {
    segment: PathSeg,
    first: usize,
    last: usize,
}

fn axis_aligned_runs(mut segments: Vec<JoinSegment>) -> Vec<JoinSegment> {
    for segment in &mut segments {
        segment.segment = axis_aligned_segment(segment.segment);
    }
    segments.dedup_by(|next, prev| {
        let (PathSeg::Line(a), PathSeg::Line(b)) = (&mut prev.segment, next.segment) else { return false };
        if a.p1 == b.p0 && same_axis_direction(a.p1 - a.p0, b.p1 - b.p0) {
            a.p1 = b.p1;
            prev.last = next.last;
            true
        } else {
            false
        }
    });
    segments
}

fn axis_aligned_segment(segment: PathSeg) -> PathSeg {
    if matches!(segment, PathSeg::Line(_)) {
        return segment;
    }
    let c = segment.to_cubic();
    let axis = c.p3 - c.p0;
    // Monotone controls stay ordered after rounding, even when some round onto an endpoint.
    if axis != Vec2::ZERO && [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2].into_iter().all(|leg| same_axis_direction(axis, leg)) {
        PathSeg::Line(kurbo::Line::new(c.p0, c.p3))
    } else {
        segment
    }
}

fn same_axis_direction(axis: Vec2, leg: Vec2) -> bool {
    (axis.x == 0.0 && leg.x == 0.0 && (leg.y == 0.0 || axis.y.signum() == leg.y.signum()))
        || (axis.y == 0.0 && leg.y == 0.0 && (leg.x == 0.0 || axis.x.signum() == leg.x.signum()))
}

fn outline_covers_center(
    outline: &BezPath,
    bounds: Rect,
    clearance: f64,
    centers: &GapCenters,
    body: &StrokeBody<'_, '_>,
    checks: &mut PaintChecks,
) -> Result<bool, &'static str> {
    // The outline allows for its own edge moving in SVG. The gap's center can move toward it too.
    let clearance = clearance + SVG_CENTER_TOLERANCE;
    let bounds = bounds.inflate(clearance, clearance);
    let candidates = centers.candidates(bounds);
    checks.spend(candidates.len())?;
    for &GapCenter { point: center, .. } in candidates.iter().filter(|c| bounds.contains(c.point)) {
        checks.spend(outline.elements().len())?;
        let mut inside = kurbo::Shape::winding(outline, center) != 0;
        if !inside {
            checks.spend(outline.elements().len())?;
            inside = outline.segments().any(|segment| segment.nearest(center, ACCURACY).distance_sq <= clearance * clearance);
        }
        if inside && body.paint.paints_center(center, checks)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn check_caps_against_body(
    endpoint: Point,
    caps: &[Cap],
    outline: &BezPath,
    bounds: Rect,
    clearance: f64,
    checks: &mut PaintChecks,
) -> Result<(), &'static str> {
    for cap in caps {
        checks.spend(1)?;
        let near = cap.nearby_bounds(endpoint).inflate(clearance, clearance);
        if !bounds.overlaps(near) {
            continue;
        }
        checks.spend(outline.elements().len())?;
        // The cap's origin can lie wholly within the body without crossing its boundary.
        if kurbo::Shape::winding(outline, endpoint) != 0 {
            return Err(CAP_TOUCHES_BODY);
        }
        for segment in outline.segments().filter(|segment| segment.bounding_box().inflate(ACCURACY, ACCURACY).overlaps(near)) {
            if cap_touches_curve(endpoint, cap, segment, clearance, checks, 0)? {
                return Err(CAP_TOUCHES_BODY);
            }
        }
    }
    Ok(())
}

fn cap_touches_curve(
    endpoint: Point,
    cap: &Cap,
    segment: PathSeg,
    clearance: f64,
    checks: &mut PaintChecks,
    depth: u8,
) -> Result<bool, &'static str> {
    checks.spend(1)?;
    let start = segment.start();
    let controls = match segment {
        PathSeg::Line(line) => [line.p0, line.p0, line.p1, line.p1],
        PathSeg::Quad(quad) => [quad.p0, quad.p1, quad.p1, quad.p2],
        PathSeg::Cubic(cubic) => [cubic.p0, cubic.p1, cubic.p2, cubic.p3],
    }
    .map(|p| p - start);
    // A widened body outline already includes its own rounding. A midpoint join
    // is drawn at its original width and supplies the extra clearance separately.
    let touches = convex_shapes_touch(start - endpoint, cap.rounding + clearance, |d| {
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
    Ok(cap_touches_curve(endpoint, cap, a, clearance, checks, depth + 1)? || cap_touches_curve(endpoint, cap, b, clearance, checks, depth + 1)?)
}

type MeasuredSegment = (f64, f64, PathSeg);

struct Interval {
    start: f64,
    length: f64,
    pieces: usize,
}

/// How many bridges a contour gets.
pub enum Frequency {
    /// This many.
    Count(usize),
    /// As many as keep each cut and its gap within this length.
    Spacing(f64),
}

fn spacing_pieces(length: f64, spacing: f64, roundoff: f64) -> usize {
    ((length - roundoff) / spacing).ceil().max(1.0) as usize
}

fn center_intervals(centers: &[f64], total: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
    centers.iter().copied().zip(centers.iter().skip(1).copied().chain([centers[0] + total]))
}

/// A bridge's width is measured along the contour in document points.
pub struct Bridges {
    /// How long each gap is.
    pub width: f64,
    /// How many bridges there are.
    pub frequency: Frequency,
    /// Whether the bridges start at the extremes of the contour and not at even distances.
    pub at_extremes: bool,
}

impl Bridges {
    /// The open cuts that are left when the gaps are taken out of the closed `contour`. An error when a stroke of
    /// `stroke_ends` would close a gap, or when `validate_output` refuses the result.
    pub fn cut(
        &self,
        contour: &PathData,
        stroke_ends: &[StrokeEnd<'_>],
        validate_output: impl Fn(&PathData) -> Result<(), &'static str>,
    ) -> Result<PathData, &'static str> {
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
            // Arc-length accuracy controls the solver. Short segments still add to the contour.
            if length > 0.0 {
                segments.push((total, length, segment));
                total += length;
            }
        }
        if !total.is_finite() || !self.width.is_finite() || self.width <= 0.0 {
            return Err("the bridges must leave room to cut the contour");
        }
        // Allow floating-point roundoff in the sum of segment lengths and in subtracting
        // interval endpoints. Apply it once to the measured length.
        let roundoff = total * f64::EPSILON * (segments.len() as f64 + 4.0);
        let count = match self.frequency {
            Frequency::Count(count) => count,
            Frequency::Spacing(spacing) => spacing_pieces(total, spacing, roundoff),
        };
        if !(1..=MAX_BRIDGES).contains(&count) {
            return Err(BRIDGE_LIMIT);
        }
        if self.width * count as f64 >= total {
            return Err("the bridges must leave room to cut the contour");
        }
        let try_layout = |centers: &[f64]| {
            let open = self.cut_at_centers(&segments, total, centers, stroke_ends)?;
            validate_output(&open)?;
            Ok(open)
        };
        if !self.at_extremes {
            let centers: Vec<_> = (0..count).map(|i| (i as f64 + 0.5) * total / count as f64).collect();
            return try_layout(&centers);
        }
        let extremes = extreme_centers(&segments, total, count);
        let centers = self.subdivide_extremes(&extremes, total, count, roundoff)?;
        match try_layout(&centers) {
            Err(
                CAPS_CLOSE
                | CAP_TOUCHES_BODY
                | STROKE_COVERS_GAP
                | CUT_TOO_SHORT
                | COMPLEX_PAINT
                | BRIDGE_BELOW_HPGL_STEP
                | CUT_BELOW_HPGL_STEP
                | CUT_WITHOUT_PAINT
                | TOO_MANY_CUT_ANCHORS,
            ) if centers.len() > extremes.len() => {
                // Midpoints can move a bridge off a corner or cut away enough geometry to fit
                // the paint and anchor budgets, which apply separately to each layout.
                let centers = self.midpoint_centers(extremes, total, count, roundoff)?;
                try_layout(&centers)
            }
            result => result,
        }
    }

    fn cut_at_centers(
        &self,
        segments: &[MeasuredSegment],
        total: f64,
        centers: &[f64],
        stroke_ends: &[StrokeEnd<'_>],
    ) -> Result<PathData, &'static str> {
        let mut output = BezPath::new();
        let mut single_span_bodies = None;
        for (i, center) in centers.iter().enumerate() {
            let next = centers.get(i + 1).copied().unwrap_or(centers[0] + total);
            let start = center + self.width / 2.0;
            let end = next - self.width / 2.0;
            if end - start <= ACCURACY {
                return Err("the bridges overlap on the contour");
            }
            append_wrapped_range(&mut output, segments, total, start, end);
            if centers.len() == 1 && !stroke_ends.is_empty() {
                // The two ends border the same retained span. Check each cap against the half
                // toward the other end so its own attached stroke cannot count as contact.
                let middle = start.midpoint(end);
                let mut halves = [BezPath::new(), BezPath::new()];
                append_wrapped_range(&mut halves[0], segments, total, start, middle);
                append_wrapped_range(&mut halves[1], segments, total, middle, end);
                single_span_bodies = Some(halves);
            }
        }
        // Check the measured midpoint of each removed arc against all retained strokes.
        // Checking at the endpoints would count each end's own attached stroke as contact.
        let gap_centers: Vec<_> = centers.iter().map(|&at| point_at_length(segments, at.rem_euclid(total))).collect();
        validate_painted_gaps(&output, &gap_centers, stroke_ends, single_span_bodies.as_ref(), &mut PaintChecks(MAX_PAINT_CHECKS))?;
        Ok(PathData::from_bezpath(&output))
    }

    fn subdivide_extremes(&self, centers: &[f64], total: f64, count: usize, roundoff: f64) -> Result<Vec<f64>, &'static str> {
        let mut intervals: Vec<_> = center_intervals(centers, total).map(|(start, end)| Interval { start, length: end - start, pieces: 1 }).collect();
        match self.frequency {
            Frequency::Count(_) => {
                // Take the subdivision that leaves the longest interval after adding a center.
                for _ in intervals.len()..count {
                    if let Some(interval) =
                        intervals.iter_mut().max_by(|a, b| (a.length / (a.pieces + 1) as f64).total_cmp(&(b.length / (b.pieces + 1) as f64)))
                    {
                        interval.pieces += 1;
                    }
                }
            }
            Frequency::Spacing(spacing) => {
                let mut remaining = MAX_BRIDGES;
                for interval in &mut intervals {
                    interval.pieces = spacing_pieces(interval.length, spacing, roundoff);
                    remaining = remaining.checked_sub(interval.pieces).ok_or(BRIDGE_LIMIT)?;
                }
            }
        }
        let mut centers: Vec<_> = intervals
            .into_iter()
            .flat_map(|interval| {
                (0..interval.pieces).map(move |i| (interval.start + interval.length * (i as f64 / interval.pieces as f64)).rem_euclid(total))
            })
            .collect();
        centers.sort_by(f64::total_cmp);
        Ok(centers)
    }

    fn midpoint_centers(&self, mut centers: Vec<f64>, total: f64, count: usize, roundoff: f64) -> Result<Vec<f64>, &'static str> {
        loop {
            let (start, end) = center_intervals(&centers, total).max_by(|&(a, b), &(c, d)| (b - a).total_cmp(&(d - c))).unwrap_or((0.0, total));
            let fits_spacing = match self.frequency {
                Frequency::Count(_) => true,
                Frequency::Spacing(spacing) => spacing_pieces(end - start, spacing, roundoff) == 1,
            };
            if centers.len() >= count && fits_spacing {
                return Ok(centers);
            }
            if centers.len() == MAX_BRIDGES {
                return Err(BRIDGE_LIMIT);
            }
            let at = start.midpoint(end).rem_euclid(total);
            centers.insert(centers.partition_point(|old| *old < at), at);
        }
    }
}

/// Checks that a cutter language with steps of 0.025 mm keeps each bridge open and each cut longer than a step.
pub fn check_hpgl_bridges(open: &PathData) -> Result<(), &'static str> {
    let step_pt = Language::Hpgl.step_mm() / MM_PER_PT;
    let exceeds_step = |delta: Vec2| delta.x.abs().max(delta.y.abs()) > step_pt + ACCURACY;
    for (before, after) in open.subpaths.iter().zip(open.subpaths.iter().cycle().skip(1)) {
        let (Some(end), Some(start)) = (before.anchors.last(), after.anchors.first()) else { return Err(CUT_TOO_SHORT) };
        // A whole step on either axis keeps the rounded endpoints distinct at any origin.
        // Allow for arc-length calculations and exclude exact ties at half-step boundaries.
        if !exceeds_step(start.p - end.p) {
            return Err(BRIDGE_BELOW_HPGL_STEP);
        }
        // The same rule keeps each retained cut from rounding to a single plotter point.
        let mut bounds = after.anchors.iter().skip(1).fold(Rect::from_points(start.p, start.p), |bounds, anchor| bounds.union_pt(anchor.p));
        if exceeds_step(Vec2::new(bounds.width(), bounds.height())) {
            continue;
        }

        // Measure the cut after flattening at the cutter's maximum curve tolerance. The cutter
        // traces a curve along one line through the points where it turns back, and counts it
        // that way at every tolerance when it does so at the finest one.
        // Placement rounding can change the farthest point and tilt the reference line. No
        // point is farther from the start than the new farthest point, so the tilt can add at
        // most that point's distance from the old line. Use a quarter of the finest tolerance
        // as the off-line limit and subtract a margin for rounding.
        let mut cut = BezPath::new();
        after.to_bezpath_into(&mut cut);
        // A tilt of the reference line within the off-line limit moves where the curve turns
        // back by less than this margin on each axis.
        let turn_margin_pt = *vectorcraft_cut::TOLERANCE_MM.start() / (2.0 * MM_PER_PT);
        let straight_tolerance_pt = turn_margin_pt - 2.0 * ACCURACY;
        let tolerance_pt = *vectorcraft_cut::TOLERANCE_MM.end() / MM_PER_PT;
        let mut from = start.p;
        for element in cut.elements().iter().copied() {
            let trace = vectorcraft_cut::straight_curve(from, element, straight_tolerance_pt)
                .and_then(|_| vectorcraft_cut::straight_curve(from, element, tolerance_pt));
            match trace {
                Some(trace) => {
                    for point in trace.into_iter().rev().skip(1) {
                        bounds.x0 = bounds.x0.min(point.x + turn_margin_pt);
                        bounds.x1 = bounds.x1.max(point.x - turn_margin_pt);
                        bounds.y0 = bounds.y0.min(point.y + turn_margin_pt);
                        bounds.y1 = bounds.y1.max(point.y - turn_margin_pt);
                    }
                }
                None => kurbo::flatten([kurbo::PathEl::MoveTo(from), element], tolerance_pt, |element| {
                    if let kurbo::PathEl::LineTo(point) = element {
                        bounds = bounds.union_pt(point);
                    }
                }),
            }
            from = element.end_point().unwrap_or(from);
        }
        if !exceeds_step(Vec2::new(bounds.width(), bounds.height())) {
            return Err(CUT_BELOW_HPGL_STEP);
        }
    }
    Ok(())
}

fn point_at_length(segments: &[MeasuredSegment], distance: f64) -> Point {
    let index = segments.partition_point(|(at, _, _)| *at <= distance).saturating_sub(1);
    let (at, length, segment) = segments[index];
    segment.eval(segment.inv_arclen((distance - at).min(length), ACCURACY))
}

fn extreme_centers(segments: &[MeasuredSegment], total: f64, count: usize) -> Vec<f64> {
    let mut centers = Vec::with_capacity(count.min(4));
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
    centers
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

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    #[test]
    fn svg_clearance_accepts_a_narrow_bridge_before_the_cutter_check() {
        let contour = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V30H0Z").unwrap());
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bridges = Bridges { width: 0.004, frequency: Frequency::Count(1), at_extremes: true };
        let open = bridges.cut(&contour, &ends, |_| Ok(())).unwrap();
        let [span] = open.subpaths.as_slice() else { panic!("one bridge leaves one open cut") };
        assert_ne!(svg_number(span.anchors[0].p.x, 3), svg_number(span.anchors.last().unwrap().p.x, 3));
        assert_eq!(check_hpgl_bridges(&open), Err(BRIDGE_BELOW_HPGL_STEP));
    }

    #[test]
    fn hpgl_requires_retained_cuts_to_span_more_than_one_step() {
        let contour = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V30H0Z").unwrap());
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bridges = Bridges { width: 39.99, frequency: Frequency::Count(4), at_extremes: true };
        let open = bridges.cut(&contour, &ends, |_| Ok(())).unwrap();
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        let bridges = Bridges { width: 39.8, ..bridges };
        let open = bridges.cut(&contour, &ends, |_| Ok(())).unwrap();
        assert_eq!(check_hpgl_bridges(&open), Ok(()));
    }

    #[test]
    fn hpgl_measures_the_full_extent_of_retained_cuts() {
        let open = PathData::from_bezpath(&BezPath::from_svg("M10 0L9.94 0L10.06 0M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Ok(()));

        let open = PathData::from_bezpath(&BezPath::from_svg("M10 0L9.98 0L10.02 0M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        let open = PathData::from_bezpath(&BezPath::from_svg("M0 20C.025 30 .025 30 .05 20M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Ok(()));

        let open = PathData::from_bezpath(&BezPath::from_svg("M0 20L.05 20M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        // The curve's bounds span more than a step, but its flattened chord does not.
        let open = PathData::from_bezpath(&BezPath::from_svg("M0 0Q.1 -.1 .055 .055M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        // A curve along one line is cut through the point where it turns back, past its end.
        let open = PathData::from_bezpath(&BezPath::from_svg("M0 0Q.2 0 .05 0M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Ok(()));
        let open = PathData::from_bezpath(&BezPath::from_svg("M0 0Q.08 0 .05 0M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));
        // Moving a copy into its cell can round a curve this close to the limit off the line.
        let open = PathData::from_bezpath(&BezPath::from_svg("M0 0C.2 0 .2 .00709106699750377 0 0M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        // Placement rounding can change which control point defines the cutter's reference line.
        let open = PathData::from_bezpath(&BezPath::from_svg("M0 0C.135 0 -.1349666625504238 .003 .059 .0065M30 0L30 0.5").unwrap());
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));

        let open = PathData::from_bezpath(
            &BezPath::from_svg(concat!(
                "M0 0C.060482134866648746 -.02930174266422932 -.05892512744000146 .03231888174685999",
                " -.05359789449348058 .022184241352605452M30 0L30 0.5",
            ))
            .unwrap(),
        );
        assert_eq!(check_hpgl_bridges(&open), Err(CUT_BELOW_HPGL_STEP));
    }

    /// A radial gradient with a negative aspect ratio, which a file can hold, is checked as the ellipse
    /// it draws: clear inside half its radius of 100 pt along the vector and 50 pt across it.
    #[test]
    fn a_negative_radial_aspect_is_checked_as_its_size() {
        use vectorcraft_color::{GradientGeom, GradientStop};
        let radial = |aspect: f64| {
            let stop = |offset, opacity| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) };
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Radial, vec![stop(0.0, 0.0), stop(0.4, 0.0), stop(0.6, 1.0), stop(1.0, 1.0)]));
            g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect, focal: None });
            g
        };
        let band = |y: f64| gradient_band(&radial(-0.5), Point::new(0.0, y)).map(|band| (band.clear, band.painted));
        assert_eq!([band(10.0), band(45.0)], [Some((true, false)), Some((false, true))]);

        let doc = Document::new(200.0, 200.0);
        let thin = [-0.5, -0.001].map(|aspect| {
            let paint = Paint::Gradient(Box::new(radial(aspect)));
            matches!(CutPaint::new(&doc, &paint, None, false), CutPaint::Unverified)
        });
        assert_eq!(thin, [false, true]);
    }

    #[test]
    fn body_clearance_includes_svg_gap_center_rounding() {
        let path = BezPath::from_svg("M-100 0H100").unwrap();
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bodies = stroke_bodies(&ends);
        let check = |distance| {
            let centers = GapCenters::new(&[Point::new(0.0, distance)]);
            check_body(&path, &bodies, &[], None, Some(&centers), &mut PaintChecks(MAX_PAINT_CHECKS))
        };
        assert_eq!(check(5.0 + SVG_EDGE_TOLERANCE + SVG_CENTER_TOLERANCE / 2.0), Ok(true));
        assert_eq!(check(5.0 + SVG_EDGE_TOLERANCE + SVG_CENTER_TOLERANCE + 0.0002), Ok(false));
    }

    #[test]
    fn native_midpoint_joins_cover_the_space_between_half_outlines() {
        let path = BezPath::from_svg("M-2 3.4641016L0 0L2 3.4641016").unwrap();
        let halves = [BezPath::from_svg("M-2 3.4641016L0 0").unwrap(), BezPath::from_svg("M0 0L2 3.4641016").unwrap()];
        let cap =
            Cap { style: LineCap::Butt, outward: Vec2::new(1.0, 0.0), side: Vec2::new(0.0, -1.0), first: 0.0, last: 0.0, radius: 0.0, rounding: 0.0 };
        let caps = [cap];
        for (join, left, painted, clear) in
            [(LineJoin::Bevel, 1.0, Some(0.4), 0.6), (LineJoin::Round, 1.0, Some(0.9), 1.05), (LineJoin::Round, 0.0, None, 0.4)]
        {
            let profile = WidthProfile { points: vec![(0.0, left, 1.0)] };
            let stroke = StrokeLayer { join, profile: Some(profile), ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0) };
            let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
            let bodies = stroke_bodies(&ends);
            let probe = |distance: f64| {
                let points = [(Point::new(0.0, -distance), caps.as_slice()); 2];
                check_body(&path, &bodies, &points, Some(&halves), None, &mut PaintChecks(MAX_PAINT_CHECKS))
            };
            assert_eq!(probe(clear), Ok(false), "{join:?}");
            if let Some(painted) = painted {
                assert_eq!(probe(painted), Err(CAP_TOUCHES_BODY), "{join:?}");
            }
        }
    }

    #[test]
    fn native_round_reversal_checks_the_wider_profile_side() {
        let path = BezPath::from_svg("M-4 0H0H-4").unwrap();
        let halves = [BezPath::from_svg("M-4 0H0").unwrap(), BezPath::from_svg("M0 0H-4").unwrap()];
        let caps = [Cap {
            style: LineCap::Butt,
            outward: Vec2::new(1.0, 0.0),
            side: Vec2::new(0.0, -1.0),
            first: 0.0,
            last: 0.0,
            radius: 0.0,
            rounding: 0.0,
        }];
        for (left, right) in [(0.0_f64, 1.0_f64), (1.0, 0.0), (0.5, 1.0), (1.0, 0.5), (1.0, 1.0)] {
            let stroke = StrokeLayer {
                join: LineJoin::Round,
                profile: Some(WidthProfile { points: vec![(0.0, left, right)] }),
                ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)
            };
            let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
            let bodies = stroke_bodies(&ends);
            let rendered = line_outline(&path, &stroke, stroke.width, OUTLINE_TOL);
            for x in [0.25, 0.9, 1.05] {
                let touches = x < left.max(right);
                let point = Point::new(x, 0.0);
                assert_eq!(rendered.winding(point) != 0, touches, "{left}, {right}, {x}");
                let points = [(point, caps.as_slice()); 2];
                let expected = if touches { Err(CAP_TOUCHES_BODY) } else { Ok(false) };
                assert_eq!(
                    check_body(&path, &bodies, &points, Some(&halves), None, &mut PaintChecks(MAX_PAINT_CHECKS)),
                    expected,
                    "{left}, {right}, {x}"
                );
            }
        }
    }

    #[test]
    fn midpoint_profile_joins_cover_shallow_miters() {
        use vectorcraft_render::effects::stroke::OUTLINE_TOL as EXPORT_TOL;

        for join in [LineJoin::Bevel, LineJoin::Round] {
            let stroke = StrokeLayer {
                join,
                profile: Some(WidthProfile { points: vec![(0.0, 1.0, 0.5)] }),
                ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)
            };
            let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
            let bodies = stroke_bodies(&ends);
            for (angle, touches) in [(15.0_f64, true), (24.0, false)] {
                let (sin, cos) = (angle.to_radians() / 2.0).sin_cos();
                let [start, end] = [Point::new(-4.0 * cos, 4.0 * sin), Point::new(4.0 * cos, 4.0 * sin)];
                let halves = [kurbo::Line::new(start, Point::ORIGIN).to_path(OUTLINE_TOL), kurbo::Line::new(Point::ORIGIN, end).to_path(OUTLINE_TOL)];
                let mut path = halves[0].clone();
                path.line_to(end);
                let probe = Point::new(0.0, -1.005);
                let rendered = line_outline(&path, &stroke, stroke.width, EXPORT_TOL);
                assert_eq!(rendered.winding(probe) != 0, touches, "{join:?}, {angle}");
                let caps = [ends[0].cap(&PathSeg::Line(kurbo::Line::new(probe, probe - Vec2::new(0.0, 4.0))), true, 0.0)];
                let expected = if touches { Err(CAP_TOUCHES_BODY) } else { Ok(false) };
                for split in [Some(&halves), None] {
                    assert_eq!(
                        check_body(&path, &bodies, &[(probe, caps.as_slice()); 2], split, None, &mut PaintChecks(MAX_PAINT_CHECKS)),
                        expected,
                        "{join:?}, {angle}, split={}",
                        split.is_some()
                    );
                }
                let centers = GapCenters::new(&[probe]);
                assert_eq!(check_body(&path, &bodies, &[], None, Some(&centers), &mut PaintChecks(MAX_PAINT_CHECKS)), Ok(touches));
            }
        }
    }

    #[test]
    fn midpoint_round_and_bevel_joins_allow_for_svg_rounding() {
        let width = 1.00151;
        let vertex = Point::new(0.0, 0.00049);
        let path = BezPath::from_svg("M-40 40.00049L0 .00049L40 40.00049").unwrap();
        let halves = [BezPath::from_svg("M-40 40.00049L0 .00049").unwrap(), BezPath::from_svg("M0 .00049L40 40.00049").unwrap()];
        for join in [LineJoin::Round, LineJoin::Bevel] {
            let stroke = StrokeLayer { join, ..StrokeLayer::new(Paint::solid(Color::BLACK), width) };
            let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
            let bodies = stroke_bodies(&ends);
            let reach = if join == LineJoin::Round { width / 2.0 } else { width / (2.0 * SQRT_2) };
            for (gap, expected) in [(0.0012, Err(CAP_TOUCHES_BODY)), (0.004, Ok(false))] {
                let probe = vertex - Vec2::new(0.0, reach + gap);
                if join == LineJoin::Round && gap < 0.002 {
                    assert_eq!(svg_number(probe.y, 3), svg_number(vertex.y, 3) - svg_number(width, 3) / 2.0);
                }
                let caps = [ends[0].cap(&PathSeg::Line(kurbo::Line::new(probe, probe - Vec2::new(0.0, 4.0))), true, 0.0)];
                assert_eq!(
                    check_body(&path, &bodies, &[(probe, caps.as_slice()); 2], Some(&halves), None, &mut PaintChecks(MAX_PAINT_CHECKS)),
                    expected,
                    "{join:?}, {gap}"
                );
            }
        }
    }

    #[test]
    fn midpoint_join_preserves_short_straight_directions() {
        for (first, last, probe) in
            [("M0 -.0000000000001V0", "M0 0V4", Point::new(0.4, -0.4)), ("M0 -4V0", "M0 0V.0000000000001", Point::new(-0.4, 0.4))]
        {
            let halves = [BezPath::from_svg(first).unwrap(), BezPath::from_svg(last).unwrap()];
            let mut path = halves[0].clone();
            path.push(halves[1].elements()[1]);
            for join in [LineJoin::Bevel, LineJoin::Round, LineJoin::Miter] {
                let stroke = StrokeLayer { join, ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0) };
                let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
                let bodies = stroke_bodies(&ends);
                let caps = [Cap {
                    style: LineCap::Butt,
                    outward: Vec2::new(1.0, 0.0),
                    side: Vec2::new(0.0, -1.0),
                    first: 0.0,
                    last: 0.0,
                    radius: 0.0,
                    rounding: 0.0,
                }];
                assert_eq!(
                    check_body(&path, &bodies, &[(probe, caps.as_slice()); 2], Some(&halves), None, &mut PaintChecks(MAX_PAINT_CHECKS)),
                    Ok(false),
                    "{first}, {last}, {join:?}"
                );
            }
        }
    }

    #[test]
    fn midpoint_rounding_can_create_a_round_or_bevel_join() {
        let path = BezPath::from_svg("M-.0006 -.0004L0 .0002L.0004 .0006").unwrap();
        let halves = [BezPath::from_svg("M-.0006 -.0004L0 .0002").unwrap(), BezPath::from_svg("M0 .0002L.0004 .0006").unwrap()];
        let rounded = BezPath::from_svg("M-.001 0H0V.001").unwrap();
        for join in [LineJoin::Round, LineJoin::Bevel] {
            let stroke = StrokeLayer { join, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
            let bodies = stroke_bodies(&ends);
            let rendered = line_outline(&rounded, &stroke, stroke.width, OUTLINE_TOL);
            for (probe, touches) in [(Point::new(0.15, -0.25), true), (Point::new(0.45, -0.55), false)] {
                assert_eq!(rendered.winding(probe) != 0, touches, "{join:?}");
                let caps = [Cap {
                    style: LineCap::Butt,
                    outward: Vec2::new(1.0, 0.0),
                    side: Vec2::new(0.0, -1.0),
                    first: 0.0,
                    last: 0.0,
                    radius: 0.0,
                    rounding: SVG_EDGE_TOLERANCE,
                }];
                assert_eq!(
                    check_body(&path, &bodies, &[(probe, caps.as_slice()); 2], Some(&halves), None, &mut PaintChecks(MAX_PAINT_CHECKS)),
                    if touches { Err(CAP_TOUCHES_BODY) } else { Ok(false) },
                    "{join:?}, {probe:?}"
                );
            }
        }
    }

    #[test]
    fn a_cap_only_keeps_its_axis_if_the_straight_run_survives_svg_rounding() {
        let first = BezPath::from_svg("M0 0H0.0000005").unwrap().segments().next().unwrap();
        for (tail, keeps_direction) in [
            ("M0.0000005 0H0.0006H0.0012", true),
            ("M0.0000005 0Q0.0006 0 0.0012 0", true),
            ("M0.0000005 0H0.0006V1", false),
            ("M0.0000005 0H-1", false),
            ("M0.0000005 0L1 0.0001", false),
        ] {
            let tail = BezPath::from_svg(tail).unwrap();
            assert_eq!(cap_rounding_turn(tail.segments(), first) == 0.0, keeps_direction, "{tail:?}");
        }
    }

    #[test]
    fn axis_aligned_curves_leave_room_beside_the_miter() {
        let stroke = StrokeLayer { join: LineJoin::Miter, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bodies = stroke_bodies(&ends);
        for svg in ["M-10 0H0C0 .0000000001 0 5 0 10", "M0 10Q0 .0000000001 0 0H-10"] {
            let path = BezPath::from_svg(svg).unwrap();
            for (distance, painted) in [(0.45, true), (0.75, false)] {
                let centers = GapCenters::new(&[Point::new(distance, -distance)]);
                assert_eq!(
                    check_body(&path, &bodies, &[], None, Some(&centers), &mut PaintChecks(MAX_PAINT_CHECKS)).unwrap(),
                    painted,
                    "{svg}, distance {distance}"
                );
            }
        }
    }

    #[test]
    fn axis_aligned_curves_leave_room_beside_the_square_cap() {
        let stroke = StrokeLayer { cap: LineCap::Square, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let stroke = stroke_end(&stroke, None, CutPaint::Present).unwrap();
        let styles = [(&stroke, CenterPaint(None))];
        let cases = [("M0 0C0 .0000000001 0 5 0 10", true, Vec2::new(0.0, -1.0)), ("M10 0Q.0000000001 0 0 0", false, Vec2::new(-1.0, 0.0))];
        for (svg, at_start, outward) in cases {
            let path = BezPath::from_svg(svg).unwrap();
            let segment = path.segments().next().unwrap();
            let facing_in = if at_start { segment } else { segment.reverse() };
            let caps = [stroke.cap(&segment, at_start, cap_rounding_turn(std::iter::empty(), facing_in))];
            let check = |distance| {
                let centers = GapCenters::new(&[Point::ORIGIN + outward * distance]);
                caps_cover_center(Point::ORIGIN, 0, &caps, &styles, &centers, &mut PaintChecks(MAX_PAINT_CHECKS)).unwrap()
            };
            assert!(check(0.45), "{svg}");
            assert!(!check(0.75), "{svg}");
        }
    }

    #[test]
    fn caps_allow_for_svg_rounding_of_other_gap_centers() {
        let stroke = StrokeLayer { cap: LineCap::Round, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let stroke = stroke_end(&stroke, None, CutPaint::Present).unwrap();
        let styles = [(&stroke, CenterPaint(None))];
        let caps = [Cap {
            style: LineCap::Round,
            outward: Vec2::new(1.0, 0.0),
            side: Vec2::new(0.0, -1.0),
            first: 0.5,
            last: 0.5,
            radius: 0.5,
            rounding: SVG_EDGE_TOLERANCE,
        }];
        let near = Point::new(caps[0].radius + caps[0].rounding + SVG_CENTER_TOLERANCE / 2.0, 0.0);
        let centers = GapCenters::new(&[Point::new(10.0, 0.0), near]);
        let check = |own_gap| caps_cover_center(Point::ORIGIN, own_gap, &caps, &styles, &centers, &mut PaintChecks(MAX_PAINT_CHECKS));
        assert_eq!(check(0), Ok(true));
        assert_eq!(check(1), Ok(false));
    }

    #[test]
    fn long_collinear_segments_leave_room_beside_the_rounded_join() {
        let heading = PI / 16.0;
        let tangent = Vec2::from_angle(heading);
        let normal = Vec2::from_angle(heading + FRAC_PI_2);
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bodies = stroke_bodies(&ends);
        let mut native = BezPath::new();
        native.move_to(Point::ORIGIN - tangent * 100.0);
        native.line_to(Point::ORIGIN);
        native.line_to(Point::ORIGIN + tangent * 100.0);
        let rounded = BezPath::from_svg("M-98.079 -19.509L0 0L98.079 19.509").unwrap();
        for side in [-1.0, 1.0] {
            for (distance, painted) in [(4.99, true), (5.002, false), (5.05, false)] {
                let center = Point::ORIGIN + normal * (side * distance);
                for path in [&native, &rounded] {
                    assert_eq!(line_outline(path, &stroke, stroke.width, OUTLINE_TOL).winding(center) != 0, painted);
                }
                let centers = GapCenters::new(&[center]);
                assert_eq!(
                    check_body(&native, &bodies, &[], None, Some(&centers), &mut PaintChecks(MAX_PAINT_CHECKS)).unwrap(),
                    painted,
                    "side {side}, distance {distance}"
                );
            }
        }
    }

    #[test]
    fn rounded_turns_can_miter_on_a_straight_native_run() {
        let center = Point::new(0.45, -0.45);
        let clear = Point::new(0.55, -0.55);
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let rounded = BezPath::from_svg("M-.001 0H0V.001").unwrap();
        let outline = line_outline(&rounded, &stroke, stroke.width, OUTLINE_TOL);
        assert_ne!(outline.winding(center), 0);
        assert_eq!(outline.winding(clear), 0);
        let ends = [stroke_end(&stroke, None, CutPaint::Present).unwrap()];
        let bodies = stroke_bodies(&ends);
        let centers = GapCenters::new(&[center]);
        let clear_centers = GapCenters::new(&[clear]);
        for svg in ["M-.0006 -.0004L-.0004 -.0002L.0002 .0004L.0004 .0006", "M-.0006 -.0004L0 .0002L.0004 .0006"] {
            let native = BezPath::from_svg(svg).unwrap();
            assert_eq!(line_outline(&native, &stroke, stroke.width, OUTLINE_TOL).winding(center), 0);
            assert!(check_body(&native, &bodies, &[], None, Some(&centers), &mut PaintChecks(MAX_PAINT_CHECKS)).unwrap(), "{svg}");
            assert!(!check_body(&native, &bodies, &[], None, Some(&clear_centers), &mut PaintChecks(MAX_PAINT_CHECKS)).unwrap(), "{svg}");
        }
    }

    #[test]
    fn cut_bridges_respect_micropoint_spacing_maxima() {
        use craft_geom::kurbo::{BezPath, ParamCurveArclen as _};

        let square = PathData::from_bezpath(&BezPath::from_svg("M0 0H0.00001V0.00001H0Z").unwrap());
        for (placement, expected_count) in [("even", 10), ("extremes", 12)] {
            let (spacing, width) = (4.1e-6, 1.9e-6);
            // Stroke checks refuse gaps this small, so measure the spacing without a stroke.
            let bridges = Bridges { width, frequency: Frequency::Spacing(spacing), at_extremes: placement == "extremes" };
            let path = bridges.cut(&square, &[], |_| Ok(())).unwrap();
            assert_eq!(path.subpaths.len(), expected_count, "{placement}");
            for span in &path.subpaths {
                let length: f64 = PathData::single(span.clone()).to_bezpath().segments().map(|seg| seg.arclen(1e-12)).sum();
                assert!(!span.closed && length + width <= spacing + 1e-12, "{placement} must leave open spans within the requested spacing");
            }
        }
    }
}
