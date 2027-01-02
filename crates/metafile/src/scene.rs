//! The document walk both writers share: each visible object over the region becomes drawing
//! operations ([`Op`]) in paint order, in document space. What a format can't hold is decided
//! here once: with clipping (EMF), gradients other than contour become images clipped to what
//! they paint and patterns become tiles clipped to the shape. Without clipping (WMF), clipped
//! art is written whole and gradients and patterns as one colour. Contour gradients are written
//! as one colour in both formats. For a writer that can invert, opaque white art in Difference or
//! Exclusion becomes an inversion of the art below it under the conditions in `docs/mcp.md`. All other
//! art in a blending mode is written as it shows over nothing, with a warning.

mod backdrop;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape};
use kurbo::PathEl;
use vectorcraft_color::freeform::painted_box;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::coverage::gradient_has_positive_opacity;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::inks::{freeform_pixels, ink_ramp, shown_gradient, shown_rgb8, shown_solid};
use vectorcraft_doc::{
    AppearanceItem, ColorMode, Dash, Document, ImageBlob, ImageObject, Knockout, LineCap, LineJoin, MAX_INLINE_DEPTH, Node, NodeId, NodeKind,
    PatternDef, StrokeAlign, StrokeLayer, SymbolBoxes, WidthProfile,
};
use vectorcraft_effects::preview::encloses_area;
use vectorcraft_effects::{DashPen, TILES_TOO_DETAILED, TileWork, TileWriter, stroke};

use craft_metafile::write::Image;

use backdrop::{Backdrop, Device};

/// How deep symbols, brush art and pattern tiles may nest in one another (deeper art is left out).
const MAX_NEST: u32 = 8;
/// Most pattern tiles written in all. One fill tiles at most 250,000 (`PatternDef::offsets_covering`),
/// but a tile whose art is filled with a pattern again multiplies that at every level of nesting.
const MAX_TILES: usize = 250_000;
/// The most dashes and gaps in the pattern of an EMF pen, and the shortest of them in points: half
/// a device unit of 0.01 mm, which rounds to one (`craft_metafile::write::Dash::emf_pen_draws`).
pub(crate) const PEN_DASHES: usize = 16;
pub(crate) const PEN_SHORTEST_DASH: f64 = 0.5 * 72.0 / 2540.0;
/// Most pixels along a side of a gradient's image (its colours are smooth).
const MAX_GRADIENT_PX: f64 = 512.0;
/// Most pixels of gradient images written in all (about 256 MB of RGBA). One gradient's image is
/// at most [`MAX_GRADIENT_PX`] a side, but the images of every gradient are held until the walk ends.
const MAX_GRADIENT_PIXELS: usize = 64_000_000;
/// Most shown gradient ramps kept for reuse across pattern tiles.
const MAX_GRADIENT_RAMPS: usize = 8;
/// Opacity at or above this is written as opaque.
const OPAQUE: f32 = 0.998;
const WHITE: [u8; 3] = [255; 3];

const TRANSPARENCY: &str = "transparency is left out of paths: transparent fills and strokes are written opaque";
/// The warning for art whose blending mode is left out, which is then drawn over what is below it. White art
/// in Difference or Exclusion has it too where it is not written as an inversion ([`Scene::invert`]).
pub(crate) const BLENDING: &str = "blending modes are left out";
/// The warning for inversions ([`Op::Invert`]) written for a CMYK document, which blends its inks.
pub(crate) const INK_INVERSIONS: &str =
    "shapes that invert the art below them are written as inversions of its RGB colors: a CMYK document inverts each ink";
/// The warning for art with an opacity mask that is turned on, which is written without the mask.
pub(crate) const MASKS: &str = "opacity masks are left out";
const RASTER_FX: &str = "raster effects (shadows, glows, blurs, feathering) are left out";
/// The warning for art inside a clipping path, in a format that doesn't clip.
pub(crate) const CLIPPING: &str = "clipping masks are not applied: the art they clip is written whole";
const DISTORTED_IMAGES: &str = "images changed by Perspective Distort or Free Distort are written as the nearest parallelogram";
const FLAT_GRADIENTS: &str = "gradients are written as one colour, the average of their stops";
const FLAT_CONTOUR_GRADIENTS: &str = "contour gradients in metafile output are converted to one colour, the average of their stops";
const FLAT_PATTERNS: &str = "pattern fills are written as one colour";
const TOO_MANY_TILES: &str = "pattern fills past 250,000 tiles in all are written as one colour";
const DENSE_PATTERNS: &str = "pattern fills with more tiles than a fill places are written as one color";
const TOO_MANY_GRADIENT_PIXELS: &str = "gradients past 64,000,000 pixels in all are written as one color";
const TEXT_OUTLINES: &str = "type is written as outlines: it can't be searched, selected or read aloud as text";
const PATTERN_TILES: &str = "pattern fills are written as their tiles, one shape each";
const PATTERN_SHAPES: &str = "pattern fills are written as their tiles, one shape for each part of the tile";
const OVERLAPPING_IMAGES: &str = "the opacity of overlapping images or gradients in one object is applied to each of them";
const KNOCKOUT: &str = "knockout groups, and distorted images with clear pixels, are written without their knockout";
const NESTED: &str = "symbols nested more than 8 deep are left out, and brush strokes that deep are written plain";
/// The warning for symbol instances past [`vectorcraft_doc::MAX_SYMBOL_NODES`].
pub(crate) const SYMBOLS_LEFT_OUT: &str =
    "symbol instances are left out where the art of all the symbol instances written would pass 16,000,000 objects";
/// Most images compared with one another for [`OVERLAPPING_IMAGES`]; more count as overlapping.
pub(crate) const MAX_COMPARED_IMAGES: usize = 1_000;
/// The least width in device units of a stroke that is written as its outline: a little over √2. The sides of an
/// outline so wide never round to the same units, whichever way the stroke runs.
pub(crate) const LEAST_WIDTH: f64 = std::f64::consts::SQRT_2 * (1.0 + 1e-6);
/// The parts that a span of a width profile is divided into where the stroke is too thin between its points.
const SPAN_PARTS: u32 = 16;
/// A span of a width profile shorter than this part of the path is not divided. Its points would be as close together
/// as the two points of a step.
const SHORTEST_SPAN: f64 = 2e-5;
/// How much wider than the least width the points of a divided span are. The curve between them can be a little
/// narrower than they are.
const BETWEEN_POINTS: f64 = 1.05;
/// How often a width profile is looked through for places that are too thin ([`divided`]). New points in one span change
/// the curve in the spans beside it.
const MOST_ROUNDS: u32 = 32;
/// A stroke whose outline could not be filled was drawn with the original pen settings.
const STROKE_PEN: &str = "a stroke whose outline could not be filled was written with a plain pen";
/// How far (points) art may lie past a convex clip, or a pattern's art past its tile, and still
/// count as inside (what the device units round away).
const INSIDE_TOL: f64 = 1e-6;
/// The warning for an image left out because it can't be decoded: the note raster exports give
/// (`vectorcraft-engine`'s `rasterfx::undecoded_warning`).
const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";
/// The warnings about how images are written, which don't apply where images are left out.
pub(crate) const IMAGE_NOTES: [&str; 1] = [DISTORTED_IMAGES];

/// Whether a picture written with `warning` shows the art as it looks: type written as outlines and
/// patterns written as their tiles are drawn the same. Any other warning counts as a difference that
/// can be seen, an image that can't be decoded included: the renderer reads larger ones.
pub(crate) fn keeps_look(warning: &str) -> bool {
    [TEXT_OUTLINES, PATTERN_TILES, PATTERN_SHAPES].contains(&warning)
}

/// A stroke as a pen draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pen {
    pub rgb: [u8; 3],
    /// The solid paint `rgb` comes from (`None`: a gradient's or pattern's one colour).
    pub paint: Option<Paint>,
    /// Points.
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter: f64,
    /// A dash pattern that draws dashes (points).
    pub dash: Option<Dash>,
}

impl Pen {
    /// The stroke this pen draws, `width` points wide and without a paint.
    pub fn layer(&self, width: f64) -> StrokeLayer {
        let mut st = StrokeLayer::new(Paint::None, width);
        st.cap = self.cap;
        st.join = self.join;
        st.miter_limit = self.miter;
        st.dash = self.dash.clone();
        st
    }

    /// The outline of the line that this pen draws along `path`, to fill with the non-zero rule: at least `least`
    /// device units of `unit` points wide, with its curves flattened to within a quarter of a unit.
    pub fn outline(&self, path: &BezPath, least: f64, unit: f64) -> BezPath {
        let width = self.width.max(least * unit);
        stroke::line_outline(path, &self.layer(width), width, unit / 4.0)
    }
}

/// One drawing operation, in document space.
#[derive(Clone, Debug)]
pub(crate) enum Op {
    Fill {
        path: BezPath,
        rule: FillRule,
        rgb: [u8; 3],
        /// The solid paint `rgb` comes from (`None`: a gradient's or pattern's one colour).
        paint: Option<Paint>,
    },
    Stroke {
        path: BezPath,
        pen: Pen,
    },
    /// The colors below the path, inverted: each RGB channel `d` becomes `255 - d`. Only writers that
    /// can invert get these ([`Scene::with_inversions`]).
    Invert {
        /// The outline of the area in document space, including the outline of a stroke.
        path: BezPath,
        /// The fill rule that determines which parts of the outline are inverted.
        rule: FillRule,
    },
    /// An open path that Document Setup leaves unfilled and nothing else paints: its outline, for
    /// the formats that hold an unpainted path.
    Unpainted {
        path: BezPath,
    },
    /// An image: its pixel space (0..w, 0..h) maps into the document by `xf`; its alpha times
    /// `opacity`.
    Image {
        image: Arc<Image>,
        xf: Affine,
        opacity: f32,
    },
    /// What follows, up to the matching [`Op::Unclip`], is clipped to `path` (inside the clips
    /// around it). Formats with clipping get these, and writers that can invert, which leave them out if they
    /// don't clip.
    Clip {
        path: BezPath,
        rule: FillRule,
    },
    Unclip,
}

impl Op {
    /// Is this a fill, a stroke, an inversion or an unpainted path with a line or curve in it?
    fn is_drawn_path(&self) -> bool {
        match self {
            Op::Fill { path, .. } | Op::Stroke { path, .. } | Op::Invert { path, .. } | Op::Unpainted { path } => path.segments().next().is_some(),
            Op::Image { .. } | Op::Clip { .. } | Op::Unclip => false,
        }
    }

    /// Place this operation, drawn in the space of a pattern's tile, by the tile's placement `m`.
    fn place(&mut self, m: Affine) {
        match self {
            Op::Fill { path, .. } | Op::Invert { path, .. } | Op::Clip { path, .. } | Op::Unpainted { path } => path.apply_affine(m),
            Op::Stroke { path, pen } => {
                path.apply_affine(m);
                let k = m.determinant().abs().sqrt();
                pen.width *= k;
                if let Some(dash) = &mut pen.dash {
                    dash.scale(k);
                }
            }
            Op::Image { xf, .. } => *xf = m * *xf,
            Op::Unclip => {}
        }
    }
}

/// Can `n` be see-through where its art is opaque? A mask and a raster effect can make it so, and so can a
/// clear element of a knockout group, which cuts a hole in the others. The picture has none of these.
fn fades(n: &Node) -> bool {
    n.knockout == Knockout::On || n.extras().mask.as_ref().is_some_and(|m| !m.disabled) || vectorcraft_effects::has_raster_effects(n)
}

/// Does white in `mode` invert the colors below it?
fn white_inverts(mode: BlendMode) -> bool {
    matches!(mode, BlendMode::Difference | BlendMode::Exclusion)
}

/// The area that `op` paints white, and its fill rule. A stroke is at least [`LEAST_WIDTH`] device units of
/// `unit` points wide. Lobes that the area of a stroke keeps are noted ([`stroke::note_lobe_fallback`]). `None` for
/// an operation that paints another color or no area.
fn white_area(op: &Op, unit: f64) -> Option<(BezPath, FillRule)> {
    match op {
        Op::Fill { path, rule, rgb: WHITE, .. } => Some((path.clone(), *rule)),
        Op::Stroke { path, pen } if pen.rgb == WHITE && pen.width > 0.0 => {
            let area = pen.outline(path, LEAST_WIDTH, unit);
            (!area.is_empty()).then_some((area, FillRule::NonZero))
        }
        _ => None,
    }
}

/// `st` at least `least` points wide, with arrowheads of the same size as before. With a width profile, the profile is
/// widened ([`profile_at_least`]). `closed` tells whether the path of the stroke is closed, so that its alignment cuts
/// one side away. `None` for a stroke that is so wide already, and for one without a width.
fn at_least(st: &StrokeLayer, least: f64, closed: bool) -> Option<StrokeLayer> {
    if !(st.width > 0.0 && st.width.is_finite()) {
        return None;
    }
    let width = st.width.max(least);
    let profile = match st.profile.as_ref().filter(|p| !p.points.is_empty()) {
        Some(profile) => Some(profile_at_least(profile, st.width / width, least / width, closed && st.align != StrokeAlign::Center)?),
        None if st.width < least => st.profile.clone(),
        None => return None,
    };
    let head = |end: bool| 100.0 * st.arrow_weight(end) / width;
    Some(StrokeLayer { width, profile, arrow_scale: (head(false), head(true)), ..st.clone() })
}

/// Profile `p`, its widths multiplied by `scale`, with a width of at least `need` wherever the stroke has a width: where
/// a point of the profile has none, the stroke still narrows to nothing. The two sides keep their proportion.
/// Of a stroke that is cut to one side of its path (`one_side`), each side that has a width is that wide by itself.
/// `None` for a profile that is so wide already.
fn profile_at_least(p: &WidthProfile, scale: f64, need: f64, one_side: bool) -> Option<WidthProfile> {
    let side = |width: f64| if width > 0.0 { width.max(need) } else { width };
    let wide_enough = |&(t, left, right): &(f64, f64, f64)| if one_side { (t, side(left), side(right)) } else { widened((t, left, right), need) };
    let smooth = p.smooth_seam();
    let rejoined = |mut points: Vec<(f64, f64, f64)>| {
        if smooth {
            WidthProfile::snap_seam(&mut points);
        }
        WidthProfile { points }
    };
    let scaled: Vec<(f64, f64, f64)> = p.points.iter().map(|&(t, left, right)| (t, left * scale, right * scale)).collect();
    let mut changed = scaled.iter().any(|q| wide_enough(q) != *q);
    let mut profile = if changed { rejoined(scaled.iter().map(wide_enough).collect()) } else { WidthProfile { points: scaled } };
    if one_side {
        return changed.then_some(profile);
    }
    let mut best = None;
    let mut best_thin = Vec::new();
    for round in 0..=MOST_ROUNDS {
        let (points, thin) = divided(&profile, need);
        let done = points.len() == profile.points.len() || round == MOST_ROUNDS;
        if thin > best_thin {
            best_thin = thin;
            best = changed.then_some(profile);
        }
        if done {
            break;
        }
        profile = rejoined(points);
        changed = true;
    }
    best
}

/// The width of a stroke at a place where its profile has the widths `left` and `right`.
fn full_width(left: f64, right: f64) -> f64 {
    (left.max(0.0) + right.max(0.0)) / 2.0
}

/// A point of a width profile, widened to `need` where the stroke has a smaller width. Its two sides keep their
/// proportion.
fn widened((t, left, right): (f64, f64, f64), need: f64) -> (f64, f64, f64) {
    let now = full_width(left, right);
    if now > 0.0 && now < need { (t, left / now * need, right / now * need) } else { (t, left, right) }
}

/// The points of `p`, with new ones in each span that is narrower than `need` between its points, and the least widths of
/// those spans in `p`: the smallest first, also those of spans too short to divide, and infinity at the end. Of two
/// profiles, the one with the greater list is wider where they first differ.
fn divided(p: &WidthProfile, need: f64) -> (Vec<(f64, f64, f64)>, Vec<f64>) {
    let mut points = Vec::with_capacity(p.points.len());
    let mut thin = vec![f64::INFINITY];
    points.extend(p.points.first());
    for (&from, &to) in p.points.iter().zip(p.points.iter().skip(1)) {
        let crossing = (to.1 - from.1) * (to.2 - from.2) < 0.0 && full_width(from.1, from.2) > 0.0 && full_width(to.1, to.2) > 0.0;
        let span = to.0 - from.0;
        if crossing && span > 0.0 {
            let width = narrowest(p, from, to);
            if width < need * (1.0 - 1e-6) {
                thin.push(width);
                if span >= SHORTEST_SPAN {
                    points.extend((1..SPAN_PARTS).map(|k| {
                        let t = from.0 + span * f64::from(k) / f64::from(SPAN_PARTS);
                        let (left, right) = p.at(t);
                        widened((t, left, right), need * BETWEEN_POINTS)
                    }));
                }
            }
        }
        points.push(to);
    }
    thin.sort_unstable_by(f64::total_cmp);
    (points, thin)
}

/// The least width in a span, checking where the clamped sum turns or a side crosses zero.
fn narrowest(p: &WidthProfile, from: (f64, f64, f64), to: (f64, f64, f64)) -> f64 {
    let at = |part: f64| p.at(from.0 + (to.0 - from.0) * part);
    let b = at(1.0 / 3.0);
    let c = at(2.0 / 3.0);
    let cubic = |a: f64, b: f64, c: f64, d: f64| {
        let f1 = (-11.0 * a + 18.0 * b - 9.0 * c + 2.0 * d) / 2.0;
        let f2 = (18.0 * a - 45.0 * b + 36.0 * c - 9.0 * d) / 2.0;
        let f3 = (-9.0 * a + 27.0 * b - 27.0 * c + 9.0 * d) / 2.0;
        [a, f1, f2, f3]
    };
    let left = cubic(from.1, b.0, c.0, to.1);
    let right = cubic(from.2, b.1, c.1, to.2);
    let sum: [f64; 4] = std::array::from_fn(|i| left[i] + right[i]);
    let turns = [sum, left, right].into_iter().flat_map(|[_, b, c, d]| kurbo::common::solve_quadratic(b, 2.0 * c, 3.0 * d));
    let zeros = [left, right].into_iter().flat_map(|[a, b, c, d]| kurbo::common::solve_cubic(a, b, c, d));
    let value = |[a, b, c, d]: [f64; 4], u: f64| a + u * (b + u * (c + u * d));
    let ends = full_width(from.1, from.2).min(full_width(to.1, to.2));
    turns.chain(zeros).filter(|&u| 0.0 < u && u < 1.0).map(|u| full_width(value(left, u), value(right, u))).fold(ends, f64::min)
}

/// The area that `parts` cover together, and its fill rule. `None` for no parts, and for parts too
/// complex to unite.
fn united(mut parts: Vec<(BezPath, FillRule)>) -> Option<(BezPath, FillRule)> {
    if parts.len() < 2 {
        return parts.pop();
    }
    let paths: Vec<(PathData, FillRule)> = parts.iter().map(|(path, rule)| (PathData::from_bezpath(path), *rule)).collect();
    let shapes: Vec<(&PathData, FillRule)> = paths.iter().map(|(path, rule)| (path, *rule)).collect();
    let area = craft_pathops::try_unite_all(&shapes).ok()?;
    (!area.is_empty()).then(|| (area.to_bezpath(), FillRule::NonZero))
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Whether two images of `ops` may cover the same place, by their boxes (clips not considered).
/// More than [`MAX_COMPARED_IMAGES`] count as overlapping.
pub(crate) fn images_overlap(ops: &[Op]) -> bool {
    let mut boxes: Vec<Rect> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Image { image, xf, .. } => Some(xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height)))),
            _ => None,
        })
        .take(MAX_COMPARED_IMAGES + 1)
        .collect();
    if boxes.len() > MAX_COMPARED_IMAGES {
        return true;
    }
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    boxes.iter().enumerate().any(|(i, a)| {
        let mut beside = boxes.iter().skip(i + 1).take_while(|b| b.x0 + INSIDE_TOL < a.x1);
        beside.any(|b| a.y0 + INSIDE_TOL < b.y1 && b.y0 + INSIDE_TOL < a.y1)
    })
}

/// Whether an image of `ops` has a pixel that is not opaque.
fn images_have_clear_pixels(ops: &[Op]) -> bool {
    ops.iter().any(|op| matches!(op, Op::Image { image, .. } if image.rgba.iter().skip(3).step_by(4).any(|a| *a < u8::MAX)))
}

/// The `outline` of a clipping path ([`vectorcraft_effects::clip_outline_for_output`]) if it shows
/// the art it clips, in `region` when one is given, and whether making it kept a stroke's inner
/// lobes, which is not reported here. Nothing to clip by hides the clipped art (as on the canvas),
/// and so does an outline that encloses no area.
fn shown_clip(region: Option<Rect>, outline: impl FnOnce() -> Option<(BezPath, FillRule)>) -> (Option<(BezPath, FillRule)>, bool) {
    let (outline, lobes) = stroke::without_lobe_fallback(|| stroke::with_lobe_fallback(outline));
    let shows = |path: &BezPath, rule| region.is_none_or(|r| overlaps(path.bounding_box(), r)) && encloses_area(path, rule);
    (outline.filter(|(path, rule)| shows(path, *rule)), lobes)
}

/// The RGBA pixels of gradient `g` over `area`, with its geometry and sample positions enlarged by
/// `up`. The colors follow `shown`, prepared by [`Scene::gradient_ramp`]. In a CMYK document a
/// sample that is Gray with 100% black ink in the original gradient is written as plain black with
/// its opacity.
fn gradient_pixels(mode: ColorMode, g: &Gradient, shown: &Gradient, geom: GradientGeom, area: Rect, (cols, rows): (u16, u16), up: f64) -> Vec<u8> {
    let enlarged = |p: Point| (p.to_vec2() * up).to_point();
    let geom = GradientGeom { start: enlarged(geom.start), end: enlarged(geom.end), focal: geom.focal.map(enlarged), aspect: geom.aspect };
    let (sample, spread) = (shown.sampler(), g.spreader());
    let gray_black = |color| matches!(color, Color::Gray { k } if k >= 1.0);
    let has_gray_black = mode == ColorMode::Cmyk && g.stops.iter().any(|stop| gray_black(stop.color));
    let original = has_gray_black.then(|| g.sampler_keep_model());
    let last = g.stops.last();
    let (cw, ch) = (area.width() / f64::from(cols), area.height() / f64::from(rows));
    (0..usize::from(rows) * usize::from(cols))
        .flat_map(|i| {
            let (x, y) = (i % usize::from(cols), i / usize::from(cols));
            let p = Point::new(area.x0 + (x as f64 + 0.5) * cw, area.y0 + (y as f64 + 0.5) * ch);
            let t = spread(geom.param_at(g.kind, enlarged(p)));
            let t = if t.is_finite() { t.clamp(0.0, 1.0) as f32 } else { 0.0 };
            let (color, opacity) = sample(t);
            if original.as_ref().is_some_and(|sample| {
                // Mixing two models can lose the last stop's Gray even at its exact offset.
                let color = last.filter(|stop| t >= stop.offset).map_or_else(|| sample(t).0, |stop| stop.color);
                gray_black(color)
            }) {
                return [0, 0, 0, q(opacity)];
            }
            color.to_rgba8(opacity)
        })
        .collect()
}

/// `p` when it is a solid paint.
fn solid(p: &Paint) -> Option<Paint> {
    matches!(p, Paint::Solid { .. }).then(|| p.clone())
}

/// Whether every color of gradient `g` is at 0% opacity, so that it paints nothing.
fn is_clear_gradient(g: &GradientPaint) -> bool {
    !g.gradient.stops.is_empty() && !gradient_has_positive_opacity(g)
}

fn q(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(crate) struct Scene<'a> {
    doc: &'a Document,
    /// The art boxes of `doc`'s symbols, which the walk measures symbol instances by when it
    /// leaves out objects outside the region ([`SymbolBoxes::quick`]).
    symbols: SymbolBoxes<'a>,
    /// `symbols` with room for brush art ([`SymbolBoxes::with_brush_art`]).
    brushed_symbols: SymbolBoxes<'a>,
    /// The region objects off it are left out by, in the space being drawn in: the document's, or
    /// a pattern tile's own ([`Self::tile`]).
    region: Rect,
    /// Maps the space being drawn in into the document: the placements of the pattern tiles around
    /// the current object.
    placed: Affine,
    /// Maps the page to the space the canvas draws the image of the pattern tiles around the current
    /// object in ([`vectorcraft_doc::PatternDef::drawn_space`]): the identity outside of tiles.
    drawn_space: Affine,
    /// The format clips (EMF).
    clips: bool,
    /// The writer outlines plain strokes at a minimum device width (PICT).
    outline_pen: bool,
    /// The size in points of the device units that the writer rounds the points of a path to, if it rounds them.
    unit: Option<f64>,
    /// For a writer that can invert what is below a path ([`Op::Invert`]): its device units, which the document
    /// is mapped to.
    inverts: Option<Device>,
    ops: Vec<Op>,
    /// What lies under the current object in its transparency group.
    backdrop: Backdrop,
    /// Whether the current object is an element of a knockout group: it does not mix with the elements
    /// below it.
    knockout: bool,
    /// Whether the current fill or stroke, its object or an object around that has a blending mode in which white
    /// inverts ([`white_inverts`]).
    inverting: bool,
    warnings: Vec<String>,
    /// Counts each warning about a change in appearance, each object that [`fades`] and each stroke that is too thin
    /// to invert ([`Self::widened`]). It counts repeated warnings and excludes clipping warnings. Clip operations
    /// record the clipping.
    changes: usize,
    /// How many strokes were written wider than they are ([`Self::widened`]).
    widened_strokes: usize,
    /// Decoded images by key, the color they are written in ([`ImageColor::key`]), if a fill gives
    /// them one, and whether they show through the CMYK profile they embed (`None`: can't be
    /// decoded, left out).
    images: HashMap<(String, Option<String>, bool), Option<Arc<Image>>>,
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in brush art.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// The opacity of the containers around the current object.
    opacity: f32,
    /// Symbols, brush art and pattern tiles being written inside one another.
    nest: u32,
    /// Objects that the symbol instances written held, together ([`Self::symbol_art`]).
    symbol_nodes: u64,
    /// How many symbol instances did not fit in what `symbol_nodes` may reach.
    symbols_left_out: usize,
    /// Pattern tiles being written inside one another.
    pattern_depth: u32,
    /// Pattern tiles left to write ([`MAX_TILES`]).
    tiles_left: usize,
    /// What the pattern tiles in the file may still hold.
    tile_work: TileWork,
    /// Pixels of gradient images left to write ([`MAX_GRADIENT_PIXELS`]).
    gradient_px_left: usize,
    /// Gradients and their shown ramps in insertion order (`None` when shown as-is).
    gradient_ramps: VecDeque<(Gradient, Option<Gradient>)>,
    #[cfg(test)]
    gradient_ramps_built: usize,
    /// Pattern tiles being written that may be merged: their parts aren't left out off the page,
    /// so each tile draws the same parts (the fill's clip still trims them).
    whole_tiles: bool,
    /// While the pieces of a distorted image are written: the box of the clips around the current
    /// object (`Some(None)` before the first), to which each piece's image is cropped. It is in the
    /// document's space, also inside a tile.
    crop: Option<Option<Rect>>,
    /// How many fills, strokes and images were written: art that adds none draws nothing.
    painted: usize,
    /// How many objects that draw something were left out off the region, counted inside an object
    /// with a raster effect.
    cropped: usize,
    /// Whether the current object is inside one with a raster effect, or has one.
    raster: bool,
    /// Objects left to look at for `cropped` and the raster effects warning.
    look_left: usize,
    /// The groups to tell of ([`Self::with_groups`]).
    groups: HashSet<NodeId>,
    /// Whether a fill, a stroke or an unpainted path was written for one of `groups`.
    group_written: bool,
}

impl<'a> Scene<'a> {
    pub fn new(doc: &'a Document, region: Rect, clips: bool) -> Self {
        Self {
            doc,
            symbols: doc.symbol_boxes().quick(),
            brushed_symbols: doc.symbol_boxes().quick().with_brush_art(vectorcraft_brush::instance_reach),
            region,
            placed: Affine::IDENTITY,
            drawn_space: Affine::IDENTITY,
            clips,
            outline_pen: false,
            unit: None,
            inverts: None,
            ops: vec![],
            backdrop: Backdrop::default(),
            knockout: false,
            inverting: false,
            warnings: vec![],
            changes: 0,
            widened_strokes: 0,
            images: HashMap::new(),
            brushes: Default::default(),
            brush_effects: if clips { Default::default() } else { vectorcraft_effects::BrushArtBaker::with_unclipped_slices() },
            opacity: 1.0,
            nest: 0,
            symbol_nodes: 0,
            symbols_left_out: 0,
            pattern_depth: 0,
            tiles_left: MAX_TILES,
            tile_work: TileWork::default(),
            gradient_px_left: MAX_GRADIENT_PIXELS,
            gradient_ramps: VecDeque::new(),
            #[cfg(test)]
            gradient_ramps_built: 0,
            whole_tiles: false,
            crop: None,
            painted: 0,
            cropped: 0,
            raster: false,
            look_left: vectorcraft_effects::MAX_LOOKED_AT,
            groups: HashSet::new(),
            group_written: false,
        }
    }

    /// The scene that tells whether it writes paths of `groups`, by their ids in the document
    /// ([`Self::run_by_layer`]).
    pub fn with_groups(mut self, groups: HashSet<NodeId>) -> Self {
        self.groups = groups;
        self
    }

    /// The scene with plain strokes left to the writer's pen, for a writer that outlines them
    /// itself (PICT).
    pub fn with_outlined_pen(mut self, outline_pen: bool) -> Self {
        self.outline_pen = outline_pen;
        self
    }

    /// The scene for a writer that rounds the points of a path to device units, `units` a point. A stroke that is
    /// written as its filled outline is at least [`LEAST_WIDTH`] of them wide ([`Self::widened`]).
    pub fn with_units(mut self, units: f64) -> Self {
        self.unit = Some(1.0 / units);
        self
    }

    /// The scene for a writer that can invert what is below a path ([`Op::Invert`]) and rounds the points of a
    /// path to device units ([`Self::with_units`]), counted from the top left corner of the region. The writer
    /// limits each coordinate to `most` units on either side of that corner. The scene has the clips of the art
    /// ([`Op::Clip`]) for a writer that doesn't clip too.
    pub fn with_inversions(mut self, units: f64, most: f64) -> Self {
        let to_dev = Affine::scale(units) * Affine::translate(-self.region.origin().to_vec2());
        self.inverts = Some(Device { unit: 1.0 / units, to_dev, most });
        self.with_units(units)
    }

    /// The scene with `px` pixels of gradient images to write in place of [`MAX_GRADIENT_PIXELS`].
    #[cfg(test)]
    pub fn with_gradient_pixels(mut self, px: usize) -> Self {
        self.gradient_px_left = px;
        self
    }

    /// The scene with `tiles` pattern tiles to write in place of [`MAX_TILES`].
    #[cfg(test)]
    pub fn with_tiles(mut self, tiles: usize) -> Self {
        self.tiles_left = tiles;
        self
    }

    /// The scene with `used` objects of symbol instances written already.
    #[cfg(test)]
    pub fn with_symbol_nodes(mut self, used: u64) -> Self {
        self.symbol_nodes = used;
        self
    }

    /// The scene with pattern tiles of at most `limit` objects and points.
    #[cfg(test)]
    pub fn with_tile_work(mut self, limit: usize) -> Self {
        self.tile_work = TileWork::with_limit(limit);
        self
    }

    /// The operations (clipped to the region when the format clips) and the warnings.
    pub fn run(mut self) -> (Vec<Op>, Vec<String>) {
        if self.clips {
            self.ops.push(Op::Clip { path: self.region.to_path(0.1), rule: FillRule::NonZero });
        }
        self.walk_layers(|_| {});
        if self.clips {
            self.ops.push(Op::Unclip);
        }
        (self.ops, self.warnings)
    }

    /// Writes the top-level layers of the document in paint order, and calls `after_layer` after each. The
    /// layers of an opacity mask and a pattern that are being edited are looked up once.
    fn walk_layers(&mut self, mut after_layer: impl FnMut(&mut Self)) {
        let doc = self.doc;
        let knockout = doc.layers_in_knockout_page();
        let edited = [doc.mask_edit.map(|edit| edit.layer), doc.pattern_edit.as_ref().map(|edit| edit.layer)]
            .map(|id| id.filter(|id| doc.is_edited_apart(*id)));
        for l in &doc.layers {
            self.layer(l, knockout(l.id), edited.contains(&Some(l.id)));
            after_layer(self);
        }
    }

    /// Writes top-level layer `l`, whose objects knock each other out with `knockout`. In a format that does
    /// not clip, the art of 9-sliced symbols has no clipped cells, also in the art that live objects and type
    /// are written as. A layer that is `edited_apart` from the page does not mix with the other layers: its
    /// art lies over none of theirs, and theirs over none of its art.
    fn layer(&mut self, l: &Node, knockout: bool, edited_apart: bool) {
        let first = self.ops.len();
        self.knockout = knockout;
        let page = edited_apart.then(|| std::mem::replace(&mut self.backdrop, Backdrop::starting_at(first)));
        if self.clips {
            self.node(l, false);
        } else {
            vectorcraft_effects::without_slice_clips(|| self.node(l, false));
        }
        if let Some(page) = page {
            self.backdrop = page;
            self.doubt(first);
        }
    }

    /// The operations of each top-level layer of the document, in its paint order, the warnings, and
    /// whether paths of a group given to [`Self::with_groups`] were written. Unlike [`Scene::run`],
    /// nothing is clipped to the region.
    pub fn run_by_layer(mut self) -> (Vec<Vec<Op>>, Vec<String>, bool) {
        let mut layers = Vec::with_capacity(self.doc.layers.len());
        self.walk_layers(|scene| layers.push(std::mem::take(&mut scene.ops)));
        (layers, self.warnings, self.group_written)
    }

    fn warned(&self, w: &str) -> bool {
        self.warnings.iter().any(|x| x == w)
    }

    fn warn(&mut self, w: &str) {
        self.changes += usize::from(w != CLIPPING && !keeps_look(w));
        if !self.warned(w) {
            self.warnings.push(w.to_string());
        }
    }

    /// Write a fill, a stroke or an image.
    fn paint(&mut self, op: Op) {
        self.painted += 1;
        self.ops.push(op);
    }

    fn node(&mut self, n: &Node, force: bool) {
        // Ruler guides draw on screen only: no record and no loss warning.
        if n.is_ruler_guide() || n.is_template() {
            return;
        }
        if !force && !n.visible {
            return;
        }
        // Whether the visual box of `n` is off the region, so only what paints past it is written.
        // A layer without a clipping path is not measured, as its members are tested one by one.
        let mut off = false;
        if !matches!(n.kind, NodeKind::Layer { clip: false, .. }) && !self.whole_tiles {
            match n.visual_bounds_with(&self.symbols) {
                Some(b) if !overlaps(b, self.region) => {
                    // Off the region, an object is still written when its type, or the brush art along
                    // its strokes or those of the objects in it, can paint past its box onto the region.
                    off = true;
                    let reach = vectorcraft_effects::type_reach_within(&self.symbols, n);
                    if !overlaps(b.inflate(reach, reach), self.region) && !self.brush_art_reaches_region(n) {
                        self.count_cropped(n);
                        return;
                    }
                }
                None if !n.is_container() => return,
                _ => {}
            }
        }
        if self.is_clear(n.opacity) {
            return;
        }
        let (first, painted, cropped, changes) = (self.ops.len(), self.painted, self.cropped, self.changes);
        let around = self.start_art(n);
        let opacity = self.opacity;
        self.opacity *= n.opacity.clamp(0.0, 1.0);
        let raster = self.raster;
        self.raster = raster || vectorcraft_effects::has_raster_effects(n);
        let inverting = self.inverting;
        self.inverting = inverting || white_inverts(n.blend);
        match &n.kind {
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => self.children(children, *clip),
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
            NodeKind::Text(_) => {
                if let Some(o) = vectorcraft_effects::outline_text_with_graphics(self.doc, n) {
                    self.node(&o, true);
                    if self.painted > painted {
                        self.warn(TEXT_OUTLINES);
                    }
                }
            }
            // An image paints no brush art, so nothing of it reaches past its frame.
            NodeKind::Image(_) if off => {}
            NodeKind::Image(im) => match vectorcraft_doc::image_quad::nearest_affine(n) {
                // A format that clips writes a distorted image as the pieces of its mesh; one that
                // doesn't, at the affine placement nearest its corners.
                // Each piece stores only the pixels inside its clips.
                Some(_) if self.clips => {
                    let g = vectorcraft_effects::expand_live_deep_placed(self.doc, n, self.placed);
                    let outer = self.crop.replace(None);
                    for c in g.children().into_iter().flatten() {
                        self.node(c, false);
                    }
                    self.crop = outer;
                }
                Some(xf) => {
                    self.warn(DISTORTED_IMAGES);
                    self.image(n, &ImageObject { xf, ..self.doc.shown_image(n, im).into_owned() });
                }
                None => self.image(n, &self.doc.shown_image(n, im)),
            },
            NodeKind::SymbolInstance { symbol, xf } => {
                if let Some(art) = self.symbol_art(n, symbol, *xf) {
                    self.nest += 1;
                    self.node(&art, true);
                    self.nest -= 1;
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
                if undistorted && self.painted > painted {
                    self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                }
            }
            // Ruler guides draw on screen only.
            NodeKind::RulerGuide { .. } => {}
        }
        self.opacity = opacity;
        self.raster = raster;
        self.inverting = inverting;
        self.end_art(around);
        // The art of a symbol, a brush or a pattern (`nest`) is not the document's own group.
        if !self.group_written && self.nest == 0 && self.groups.contains(&n.id) {
            self.group_written = self.ops.get(first..).is_some_and(|ops| ops.iter().any(Op::is_drawn_path));
        }
        let written = self.painted > painted;
        // Off the region, a look loses nothing unless some of its art was written.
        if !off || written {
            stroke::note_baked_lobe_fallback(n);
            stroke::note_baked_compound_lobe_fallback(n);
            self.note_losses(n, (first, changes), written, self.cropped > cropped);
            self.note_group_losses(n, first, self.painted - painted);
        }
        if off && !written && self.cropped == cropped {
            self.count_cropped(n);
        }
    }

    /// Does the art of `n` get a backdrop of its own? An isolated object does, and one with a blending mode,
    /// one that [`fades`] and an element of a knockout group.
    fn is_apart(&self, n: &Node) -> bool {
        self.knockout || n.isolate || n.blend != BlendMode::Normal || fades(n)
    }

    /// Start the art of `n`. → what [`Self::end_art`] takes.
    fn start_art(&mut self, n: &Node) -> (bool, Option<Backdrop>) {
        let backdrop = self.is_apart(n).then(|| std::mem::replace(&mut self.backdrop, Backdrop::starting_at(self.ops.len())));
        let inside = n.knockout.resolve(self.knockout);
        (std::mem::replace(&mut self.knockout, inside), backdrop)
    }

    /// End the art of an object, with what [`Self::start_art`] gave for it.
    fn end_art(&mut self, (knockout, backdrop): (bool, Option<Backdrop>)) {
        self.knockout = knockout;
        if let Some(backdrop) = backdrop {
            self.backdrop = backdrop;
        }
    }

    /// Leave the art of operations `first` on out of the backdrop: it looks different in the picture, and the
    /// document may show through it.
    fn doubt(&mut self, first: usize) {
        if self.inverts.is_some()
            && let Some((below, _)) = self.ops.split_at_checked(first)
        {
            self.backdrop.read(below);
            self.backdrop.read_clips(&self.ops);
        }
    }

    /// The art of `n`, an instance of `symbol` placed by `xf`, within the objects that the symbol
    /// instances of the picture may hold together ([`vectorcraft_doc::MAX_SYMBOL_NODES`]). `None`, with
    /// a warning, past that and past [`MAX_NEST`]. An instance that does not fit takes nothing from what
    /// the later ones have left.
    fn symbol_art(&mut self, n: &Node, symbol: &str, xf: Affine) -> Option<Node> {
        let (doc, clips) = (self.doc, self.clips);
        if self.symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES {
            self.leave_out_symbol();
            return None;
        }
        let sym = doc.symbols.iter().find(|s| s.name == symbol)?;
        if self.nest >= MAX_NEST {
            self.warn(NESTED);
            return None;
        }
        let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
        let most = match doc.symbol_slice_map(symbol, xf) {
            Some(map) if clips => map.most_placed(&art, doc),
            Some(map) => map.most_placed_unclipped(&art, doc),
            None => art.count_with_masks() as u64,
        };
        let placed = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
            let placed = if clips { doc.place_symbol_art(symbol, &art, xf) } else { doc.place_symbol_art_unclipped(symbol, &art, xf) };
            let count = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
            (placed, count)
        });
        if placed.is_none() {
            self.leave_out_symbol();
        }
        placed.flatten()
    }

    /// Count and report a symbol instance past the objects they may hold together.
    fn leave_out_symbol(&mut self) {
        self.symbols_left_out += 1;
        self.warn(SYMBOLS_LEFT_OUT);
    }

    /// The art that live object `n` is written as, with the fills and strokes of the groups in it as
    /// paths ([`vectorcraft_effects::expand_painted`]).
    fn live_art(&mut self, n: &Node) -> Node {
        let expand = || vectorcraft_effects::expand_live_deep_placed(self.doc, n, self.placed);
        let (art, painted) = vectorcraft_effects::expand_painted(self.doc, expand);
        if !painted {
            self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
        }
        art
    }

    /// Warn when the writer draws the parts of `n`, `painted` of them from operation `first` on,
    /// one over another where the renderer first makes one picture of them: a see-through object
    /// whose images show through one another, and a knockout group.
    fn note_group_losses(&mut self, n: &Node, first: usize, painted: usize) {
        // An element at 0% opacity is left out, but it still cuts its shape out of the art below it.
        let cut = painted > 0
            && n.knockout == Knockout::On
            && n.children().is_some_and(|c| Node::knockout_elements(c).iter().any(|c| self.is_clear(c.opacity) && !c.knockout_shape));
        if painted < 2 && !cut {
            return;
        }
        self.note_overlapping_images(n.opacity, first);
        // The overlapping pieces of a distorted image are a knockout group too.
        if n.knockout == Knockout::On
            && !self.warned(KNOCKOUT)
            && (vectorcraft_doc::blend::knockout_shows(n) || self.ops.get(first..).is_some_and(images_have_clear_pixels))
        {
            self.warn(KNOCKOUT);
        }
    }

    /// Warn when images written from operation `first` on, as one object, fill or stroke at
    /// `opacity`, show through one another. Paths are written opaque, with their own warning, and a
    /// format without clips writes images opaque too.
    fn note_overlapping_images(&mut self, opacity: f32, first: usize) {
        if self.clips && opacity < OPAQUE && !self.warned(OVERLAPPING_IMAGES) && self.ops.get(first..).is_some_and(images_overlap) {
            self.warn(OVERLAPPING_IMAGES);
        }
    }

    /// Count `n`, left out off the region, in [`Self::cropped`] when it is inside an object with a
    /// raster effect and draws something.
    fn count_cropped(&mut self, n: &Node) {
        if self.raster && !self.warned(RASTER_FX) && !self.is_clear(n.opacity) {
            let (doc, mut left) = (self.doc, self.look_left);
            let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| self.brushes.art_along(doc, path, st, left);
            let draws = vectorcraft_effects::art_draws(doc, n, false, &mut left, &mut art);
            self.look_left = left;
            self.cropped += usize::from(draws);
        }
    }

    /// Can the brush art along the strokes in `n` reach the region
    /// ([`vectorcraft_brush::reach_within`], `brushed_symbols` for symbol art, and
    /// [`vectorcraft_effects::BrushArtBaker::reach`] for live effects)? Along glyphs
    /// outside a type area it reaches that much past the type's own reach. Its pieces are tested
    /// again one by one.
    fn brush_art_reaches_region(&self, n: &Node) -> bool {
        let reach = vectorcraft_brush::reach_within(&self.brushed_symbols, n)
            + vectorcraft_effects::type_reach_within(&self.brushed_symbols, n)
            + self.brush_effects.reach(&self.brushed_symbols, &self.brushes, n);
        n.visual_bounds_with(&self.brushed_symbols).is_some_and(|b| overlaps(b.inflate(reach, reach), self.region))
    }

    /// A container's children. A clipping container's clipping path clips the rest (its fill paints
    /// below them, its stroke over them); without clipping they are written whole. The fill and the
    /// clipped art are written only if the outline of the clipping path encloses an area, on the region
    /// unless pattern tiles are written whole.
    fn children(&mut self, children: &[Arc<Node>], clip: bool) {
        let Some((clip_path, rest)) = clip.then(|| vectorcraft_doc::split_clipping_path(children)).flatten() else {
            children.iter().for_each(|c| self.node(c, false));
            return;
        };
        let paint = clip_path.clip_paint();
        if let Some(background) = &paint.background {
            self.node(background, false);
        }
        // The stroke lobes baked into the outline are reported once art is written inside it.
        let region = (!self.whole_tiles).then_some(self.region);
        let mut has_region = false;
        let (outline, lobes) = shown_clip(region, || {
            let outline = vectorcraft_effects::clip_outline_for_output(clip_path);
            has_region = outline.is_some();
            outline
        });
        if let Some((path, rule)) = outline {
            let start = self.painted;
            let outer_crop = self.crop;
            if self.clips
                && let Some(c) = self.crop
            {
                let b = (self.placed * &path).bounding_box();
                self.crop = Some(Some(c.map_or(b, |c| c.intersect(b))));
            }
            // What lies under an inversion depends on the clips, also where the writer leaves them out.
            let marked = self.clips || self.inverts.is_some();
            if marked {
                self.ops.push(Op::Clip { path, rule });
            }
            if let Some(f) = &paint.fill {
                self.node(f, false);
            }
            let before = self.painted;
            rest.for_each(|c| self.node(c, false));
            // Clipped art off the region is left out, not written whole.
            if !self.clips && self.painted > before {
                self.warn(CLIPPING);
            }
            if self.clips && lobes && self.painted > start {
                stroke::note_lobe_fallback();
            }
            self.crop = outer_crop;
            if marked {
                self.ops.push(Op::Unclip);
            }
        }
        if let Some(s) = clip_path.strokes_over_clip(paint.stroke, || has_region) {
            self.node(&s, false);
        }
    }

    /// Write what operations `first` on hold, art in the blending mode `mode`, as an inversion where the
    /// picture can show the mode so ([`Self::invert`]), and warn about what the picture shows differently.
    /// `changes` is [`Self::changes`] before that art.
    fn blend(&mut self, mode: BlendMode, first: usize, changes: usize) {
        if mode == BlendMode::Normal {
            return;
        }
        if !(white_inverts(mode) && self.invert(first, changes)) {
            self.warn(BLENDING);
        } else if self.doc.color_mode == ColorMode::Cmyk {
            self.warn(INK_INVERSIONS);
        }
    }

    /// Replace the art of operations `first` on with one inversion, inside the clips around all of it. Each of
    /// its paths must be an opaque white fill or stroke that lies wholly over one opaque fill in the same
    /// transparency group ([`Backdrop::covers`]). In a pattern's tile the art must be one filled path. →
    /// whether the art is an inversion now.
    fn invert(&mut self, first: usize, changes: usize) -> bool {
        let Some(device) = self.inverts.filter(|_| !self.knockout && self.changes == changes) else { return false };
        let Some(mut art) = self.ops.get(first..) else { return false };
        let mut start = first;
        while let [Op::Clip { .. }, inside @ .., Op::Unclip] = art {
            start += 1;
            art = inside;
        }
        if self.pattern_depth > 0 && !matches!(art, [Op::Fill { .. }]) {
            return false;
        }
        let end = start + art.len();
        let areas = || art.iter().map(|op| white_area(op, device.unit)).collect::<Option<Vec<_>>>();
        let (Some(areas), lobes) = stroke::without_lobe_fallback(|| stroke::with_lobe_fallback(areas)) else { return false };
        let below = &self.ops[..start];
        self.backdrop.read(below);
        // The art of a pattern's tile is in a space of its own.
        let device = Device { to_dev: device.to_dev * self.placed, ..device };
        if !art.iter().zip(&areas).all(|(op, (area, _))| self.backdrop.covers(below, op, area, &device)) {
            return false;
        }
        let Some((path, rule)) = united(areas) else { return false };
        if lobes {
            stroke::note_lobe_fallback();
        }
        drop(self.ops.splice(start..end, [Op::Invert { path, rule }]));
        true
    }

    /// Warn about what a metafile can't hold in `n`'s look, `painted` being whether its art was
    /// written as anything: a look changes nothing in the picture without it, except a shadow or a
    /// glow that reaches the region from art `cropped` off it. `first` and `changes` are as
    /// [`Self::blend`] takes them.
    fn note_losses(&mut self, n: &Node, (first, changes): (usize, usize), painted: bool, cropped: bool) {
        // An inversion of the whole group would invert what its holes show.
        self.changes += usize::from(n.knockout == Knockout::On);
        let changed = self.changes > changes;
        if painted {
            self.blend(n.blend, first, changes);
        }
        if painted && n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            self.warn(MASKS);
        }
        // Asked until the first warning: it can take the art of brushes.
        if !self.warned(RASTER_FX) {
            let (doc, mut left) = (self.doc, self.look_left);
            let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| self.brushes.art_along(doc, path, st, left);
            let draw = vectorcraft_effects::raster_effects_draw(doc, n, painted || cropped, &mut left, &mut art);
            self.look_left = left;
            if draw {
                self.warn(RASTER_FX);
            }
        }
        self.changes += usize::from(fades(n));
        if (changed || fades(n)) && self.is_apart(n) {
            self.doubt(first);
        }
    }

    /// Whether art at `opacity` (times the containers') draws nothing. It is left out, without a
    /// warning: no format holds a path's opacity, so the path would be written opaque.
    fn is_clear(&self, opacity: f32) -> bool {
        self.opacity * opacity <= 0.0
    }

    /// Warn when a path paints at `opacity` (times the containers') and may not be opaque: below [`OPAQUE`],
    /// or at an opacity that is not a number.
    fn check_opacity(&mut self, opacity: f32) {
        let opacity = self.opacity * opacity;
        if opacity.is_nan() || opacity < OPAQUE {
            self.warn(TRANSPARENCY);
        }
    }

    /// A path's fills and strokes, in paint order. One without a paint draws nothing, not even its
    /// brush art, and gives no warning. `off`: the path's visual box, which holds all of them but
    /// brush art, is off the region, so only brush art is written.
    fn shape(&mut self, n: &Node, bp: &BezPath, rule: FillRule, off: bool) {
        if bp.elements().is_empty() {
            return;
        }
        if !off && n.appearance.keeps_outline() {
            self.ops.push(Op::Unpainted { path: bp.clone() });
        }
        let bounds = bp.bounding_box();
        let inverting = self.inverting;
        for item in &n.appearance.items {
            self.inverting = inverting || white_inverts(item.blend());
            let (first, painted, changes) = (self.ops.len(), self.painted, self.changes);
            match item {
                i if i.paint().is_none() || self.is_clear(i.opacity()) => continue,
                AppearanceItem::Stroke(st) if off && st.visible && st.width > 0.0 && st.width.is_finite() => {
                    self.brush_stroke(bp, st);
                }
                _ if off => continue,
                AppearanceItem::Fill(f) if f.visible => self.fill(bp, rule, &f.paint, f.opacity, bounds),
                AppearanceItem::Stroke(st) if st.visible && st.width > 0.0 && st.width.is_finite() => self.stroke(bp, rule, st, bounds),
                _ => continue,
            }
            let changed = self.changes > changes;
            if self.painted > painted {
                self.blend(item.blend(), first, changes);
            }
            if changed || matches!(item.paint(), Paint::Pattern { .. }) {
                self.doubt(first);
            }
        }
        self.inverting = inverting;
    }

    /// Fill `bp` with `paint` at `opacity`; `bounds` places a gradient that isn't placed.
    fn fill(&mut self, bp: &BezPath, rule: FillRule, paint: &Paint, opacity: f32, bounds: Rect) {
        match paint {
            Paint::None => {}
            Paint::Gradient(g) if is_clear_gradient(g) => {}
            Paint::Gradient(g) if self.clips && g.gradient.kind != GradientKind::Contour => {
                if !self.gradient(bp, rule, g, opacity, bounds) {
                    self.warn(TOO_MANY_GRADIENT_PIXELS);
                    self.flat_fill(bp, rule, paint, opacity);
                }
            }
            Paint::Pattern { pattern, xf }
                if self.clips && self.doc.pattern(pattern).is_some_and(|def| def.nests_too_deep(*xf, self.pattern_depth)) =>
            {
                self.stand_in_fill(bp, rule, pattern, opacity, vectorcraft_doc::pattern::NESTED_WARNING);
            }
            Paint::Pattern { pattern, xf }
                if self.clips
                    && self.nest < MAX_NEST
                    && self.tiles_left > 0
                    && let Some(def) = self.doc.pattern(pattern) =>
            {
                let area = bp.bounding_box().intersect(self.region);
                let offsets = def.offsets_placed(*xf, area);
                let count = offsets.len().saturating_mul(shown_art(def).count());
                if count > self.tiles_left {
                    self.tiles_left = 0;
                    return self.stand_in_fill(bp, rule, pattern, opacity, TOO_MANY_TILES);
                }
                // One fill past the limit takes nothing from what the others have left.
                if offsets.is_empty() && def.exceeds_tile_limit(*xf, area) {
                    return self.stand_in_fill(bp, rule, pattern, opacity, DENSE_PATTERNS);
                }
                if !self.tiles_fit(def, *xf, offsets.len()) {
                    return self.stand_in_fill(bp, rule, pattern, opacity, TILES_TOO_DETAILED);
                }
                self.tiles_left -= count;
                let tiles: Vec<Affine> = offsets.into_iter().map(|o| *xf * def.instance_xf(o)).collect();
                // Tiles that can't overlap one another (grid and brick tilings whose art stays in
                // its tile) may be merged: see `merge_tiles`.
                let apart = tiles_apart(def) && self.brush_art_in_tile(def);
                let (first, outer, painted) = (self.ops.len(), self.opacity, self.painted);
                self.opacity *= opacity.clamp(0.0, 1.0);
                self.ops.push(Op::Clip { path: bp.clone(), rule });
                self.nest += 1;
                self.pattern_depth += 1;
                let drawn = self.drawn_space;
                self.drawn_space = def.drawn_space(self.placed * *xf, drawn);
                let merged = if apart {
                    self.try_merge_tiles(def, &tiles)
                } else {
                    let whole = std::mem::replace(&mut self.whole_tiles, false);
                    tiles.iter().for_each(|m| self.tile(def, *m));
                    self.whole_tiles = whole;
                    false
                };
                self.drawn_space = drawn;
                self.pattern_depth -= 1;
                self.nest -= 1;
                if self.painted > painted {
                    self.warn(if merged { PATTERN_SHAPES } else { PATTERN_TILES });
                }
                self.ops.push(Op::Unclip);
                self.opacity = outer;
                self.note_overlapping_images(opacity, first);
            }
            Paint::Pattern { pattern, .. } => {
                let used_up = self.clips && self.nest < MAX_NEST && self.tiles_left == 0 && self.doc.pattern(pattern).is_some();
                self.stand_in_fill(bp, rule, pattern, opacity, if used_up { TOO_MANY_TILES } else { FLAT_PATTERNS });
            }
            p => self.flat_fill(bp, rule, p, opacity),
        }
    }

    /// The paint and display RGB that stand in for pattern `name` where its tiles aren't written.
    /// A missing pattern or art without a color uses neutral gray. `None` for art that paints nothing.
    fn stand_in(&self, name: &str) -> Option<(vectorcraft_doc::StandIn, [u8; 3])> {
        let doc = self.doc;
        let found = doc.pattern(name).and_then(|def| def.stand_in_paint(false, &|st| self.brushes.stroke(doc, st).is_some()));
        let Some(mut found) = found else {
            return Some((vectorcraft_doc::StandIn::plain(Paint::solid(Color::gray(0.5))), [128; 3]));
        };
        let Paint::Solid { color, .. } = &mut found.paint else { return None };
        *color = shown_solid(doc, color);
        let [r, g, b, _] = color.to_rgba8(1.0);
        Some((found, [r, g, b]))
    }

    /// Fill `bp` with the paint that stands in for pattern `name` ([`Self::stand_in`]), and give
    /// `warning`; nothing for art that paints nothing.
    fn stand_in_fill(&mut self, bp: &BezPath, rule: FillRule, name: &str, opacity: f32, warning: &str) {
        let Some((found, rgb)) = self.stand_in(name) else { return };
        self.warn(warning);
        if found.blend != BlendMode::Normal {
            self.warn(BLENDING);
        }
        self.check_opacity(opacity * found.opacity);
        self.paint(Op::Fill { path: bp.clone(), rule, rgb, paint: Some(found.paint) });
    }

    /// Whether the file has room for `count` tiles of `def`, placed by `paint_xf`
    /// ([`TileWork::reserve`]). No round pen draws the strokes in tiles that are stretched or slanted,
    /// and dashes an EMF pen can't draw are cut into lines when the file is written.
    fn tiles_fit(&mut self, def: &PatternDef, paint_xf: Affine, count: usize) -> bool {
        let placed = self.placed * paint_xf;
        let scale = stroke::placed_width_scale(placed);
        let dash_pen = scale.map(|scale| DashPen::from_start(PEN_DASHES, PEN_SHORTEST_DASH, scale));
        let writer = TileWriter {
            type_outlines: true,
            inline_depth: MAX_INLINE_DEPTH,
            stroke_outlines: scale.is_none(),
            trimmed_outlines: true,
            dash_pen,
            ..TileWriter::default()
        }
        .drawn_under(placed);
        let doc = self.doc;
        let (brushes, effects) = (&self.brushes, &self.brush_effects);
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let (brush, path) = (brushes.stroke(doc, st)?, path?);
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, st, left);
            // Pieces that already hold too much are measured as they are.
            Some(if *left == 0 { pieces } else { effects.measure(doc, pieces) })
        };
        self.tile_work.reserve(doc, def, count, writer, &mut art)
    }

    /// Does the brush art of the objects in a tile of `def`, with the live effects in it, stay in the tile?
    /// Art that can't be measured counts as leaving it.
    fn brush_art_in_tile(&self, def: &PatternDef) -> bool {
        let tile = def.tile.inflate(INSIDE_TOL, INSIDE_TOL);
        let mut left = vectorcraft_effects::MAX_LOOKED_AT;
        let mut brush =
            |path: &BezPath, st: &StrokeLayer, left: &mut usize| self.brush_effects.box_along(&self.symbols, &self.brushes, path, st, left);
        let mut inside = |art: &Node| {
            vectorcraft_effects::brush_art_box(self.doc, art, &mut left, &mut brush).is_some_and(|b| b.is_none_or(|b| tile.contains_rect(b)))
        };
        shown_art(def).all(|art| vectorcraft_brush::reach_within(&self.brushed_symbols, art) <= 0.0 || inside(art))
    }

    /// Try whole tiles of `def`, placed by `tiles`, first. If they cannot merge, or the symbols off the page
    /// took the room of others, replay the visible parts with the original budgets and diagnostics.
    fn try_merge_tiles(&mut self, def: &PatternDef, tiles: &[Affine]) -> bool {
        let (first, whole, left, work, gradient_px, warned, painted) =
            (self.ops.len(), self.whole_tiles, self.tiles_left, self.tile_work.left(), self.gradient_px_left, self.warnings.len(), self.painted);
        let (symbol_nodes, symbols_left_out, changes) = (self.symbol_nodes, self.symbols_left_out, self.changes);
        let widened = self.widened_strokes;
        self.whole_tiles = true;
        let mut chunks = Vec::new();
        let (_, fallback) = stroke::without_lobe_fallback(|| {
            stroke::with_lobe_fallback(|| {
                for m in tiles {
                    chunks.push(self.ops.len());
                    self.tile(def, *m);
                }
            })
        });
        self.whole_tiles = whole;
        let apart = self.widened_strokes == widened || !self.overlaps_next_tile(def, tiles, &chunks);
        if apart && self.symbols_left_out == symbols_left_out && merge_tiles(&mut self.ops, &chunks) {
            if fallback {
                stroke::note_lobe_fallback();
            }
            return true;
        }
        self.ops.truncate(first);
        self.tiles_left = left;
        self.tile_work.give_back(work);
        self.gradient_px_left = gradient_px;
        self.symbol_nodes = symbol_nodes;
        self.warnings.truncate(warned);
        self.changes = changes;
        self.painted = painted;
        tiles.iter().for_each(|m| self.tile(def, *m));
        false
    }

    /// Does a fill of the tiles of `def`, placed by `tiles` and written from each start in `chunks`, reach past its tile
    /// where the order of the tiles shows? It does not show in tiles that hold one fill each.
    fn overlaps_next_tile(&self, def: &PatternDef, tiles: &[Affine], chunks: &[usize]) -> bool {
        let tile = def.tile.inflate(INSIDE_TOL, INSIDE_TOL);
        let ends = chunks.iter().skip(1).copied().chain([self.ops.len()]);
        tiles.iter().zip(chunks.iter().copied().zip(ends)).any(|(m, (start, end))| {
            let back = m.inverse();
            let past = |op: &Op| matches!(op, Op::Fill { path, .. } if !tile.contains_rect((back * path).bounding_box()));
            end - start > 1 && self.ops.get(start..end).is_some_and(|ops| ops.iter().any(past))
        })
    }

    /// Write one tile of the pattern `def`. Its art is drawn in the space it is stored in and what that
    /// wrote is then placed by `m`, as the canvas draws it: its strokes, dashes, brush art and symbols take
    /// the pattern's scale with it. Its objects mix with each other alone.
    fn tile(&mut self, def: &PatternDef, m: Affine) {
        let (region, placed) = (self.region, self.placed);
        self.region = m.inverse().transform_rect_bbox(region);
        self.placed = placed * m;
        let start = self.ops.len();
        let backdrop = std::mem::replace(&mut self.backdrop, Backdrop::starting_at(start));
        let knockout = std::mem::take(&mut self.knockout);
        shown_art(def).for_each(|art| self.node(art, true));
        self.end_art((knockout, Some(backdrop)));
        self.ops.iter_mut().skip(start).for_each(|op| op.place(m));
        (self.region, self.placed) = (region, placed);
    }

    /// Fill `bp` with one colour for `paint` at `opacity`.
    fn flat_fill(&mut self, bp: &BezPath, rule: FillRule, paint: &Paint, opacity: f32) {
        let Some(rgb) = self.flat(paint) else { return };
        self.check_opacity(opacity);
        self.paint(Op::Fill { path: bp.clone(), rule, rgb, paint: solid(paint) });
    }

    /// One colour for a paint: a solid colour or the average of a gradient's stops. `None` for no
    /// paint and for a gradient whose every colour is at 0% opacity.
    fn flat(&mut self, p: &Paint) -> Option<[u8; 3]> {
        match p {
            Paint::None => None,
            Paint::Solid { color, .. } => Some(shown_rgb8(self.doc, color)),
            Paint::Gradient(g) if is_clear_gradient(g) => None,
            Paint::Gradient(g) => {
                self.warn(if g.gradient.kind == GradientKind::Contour { FLAT_CONTOUR_GRADIENTS } else { FLAT_GRADIENTS });
                let stops = &g.gradient.stops;
                let n = stops.len().max(1) as f64;
                let sum = stops.iter().map(|s| shown_rgb8(self.doc, &s.color)).fold([0.0; 3], |a, c| [0, 1, 2].map(|i| a[i] + f64::from(c[i])));
                Some(sum.map(|v| (v / n).round().clamp(0.0, 255.0) as u8))
            }
            // The callers write the paint that stands in for it ([`Self::stand_in`]).
            Paint::Pattern { .. } => None,
        }
    }

    /// The gradient as the document shows it, reused when the same gradient paints again.
    fn gradient_ramp(&mut self, g: &Gradient) -> Option<&Gradient> {
        if let Some(index) = self.gradient_ramps.iter().rposition(|(original, _)| original == g) {
            return self.gradient_ramps.get(index).and_then(|(_, shown)| shown.as_ref());
        }
        let shown = ink_ramp(self.doc, g)
            .map(|mut ramp| {
                for stop in &mut ramp.stops {
                    stop.color = Color::from_display_rgb(stop.color.to_rgb());
                }
                ramp
            })
            .or_else(|| shown_gradient(self.doc, g));
        #[cfg(test)]
        {
            self.gradient_ramps_built += usize::from(shown.is_some());
        }
        if self.gradient_ramps.len() == MAX_GRADIENT_RAMPS {
            self.gradient_ramps.pop_front();
        }
        self.gradient_ramps.push_back((g.clone(), shown));
        self.gradient_ramps.back().and_then(|(_, shown)| shown.as_ref())
    }

    /// A gradient fill: an image of its colours over the shape's box, clipped to the shape,
    /// sampled at the document's raster effects resolution ([`gradient_pixels`], [`freeform_pixels`]).
    /// Returns `false` once the gradients' images would pass [`MAX_GRADIENT_PIXELS`] in all, so this
    /// gradient and those that follow can be written as one color each.
    fn gradient(&mut self, bp: &BezPath, rule: FillRule, g: &GradientPaint, opacity: f32, bounds: Rect) -> bool {
        let area = bp.bounding_box().intersect(self.region);
        // As fine across and down as the size a tile's placement draws the image at asks for.
        let [a, b, c, d, ..] = self.placed.as_coeffs();
        let (width, height) = (area.width() * a.hypot(b), area.height() * c.hypot(d));
        if !(width.max(height) > 1e-9 && area.is_finite() && width.is_finite() && height.is_finite()) {
            return true;
        }
        // The gradient of a tiny tile is sampled enlarged: one this short counts as having no length.
        let side = area.width().max(area.height());
        let up = if side < 1e-6 { side.recip() } else { 1.0 };
        let enlarged = |p: Point| (p.to_vec2() * up).to_point();
        let large = |r: Rect| Rect::from_points(enlarged(r.origin()), enlarged(Point::new(r.x1, r.y1)));
        let painted = painted_box(large(bounds));
        if painted.is_none() && g.gradient.kind == GradientKind::Freeform {
            return true;
        }
        let k = (self.doc.raster_effects_ppi / 72.0).min(MAX_GRADIENT_PX / width.max(height));
        let along = |len: f64| (len * k).ceil().clamp(1.0, MAX_GRADIENT_PX) as u16;
        let (cols, rows) = (along(width), along(height));
        let px = usize::from(cols) * usize::from(rows);
        if px > self.gradient_px_left {
            self.gradient_px_left = 0;
            return false;
        }
        self.gradient_px_left -= px;
        let pixels: Vec<u8> = if let Some(b) = painted.filter(|_| g.gradient.kind == GradientKind::Freeform) {
            let mut placed = g.freeform_on(b);
            if up != 1.0 && g.has_freeform_points() {
                placed.to_mut().transform(Affine::scale(up));
            }
            let scale = (self.drawn_space * self.placed).determinant().abs().sqrt();
            freeform_pixels(&placed, b, scale / up, large(area), (cols, rows), self.doc.color_mode == ColorMode::Cmyk)
        } else {
            let mode = self.doc.color_mode;
            let shown = self.gradient_ramp(&g.gradient).unwrap_or(&g.gradient);
            gradient_pixels(mode, &g.gradient, shown, g.resolve(bounds), area, (cols, rows), up)
        };
        let image = Image { width: u32::from(cols), height: u32::from(rows), rgba: pixels };
        let xf =
            Affine::translate(area.origin().to_vec2()) * Affine::scale_non_uniform(area.width() / f64::from(cols), area.height() / f64::from(rows));
        self.ops.push(Op::Clip { path: bp.clone(), rule });
        self.paint(Op::Image { image: Arc::new(image), xf, opacity: (self.opacity * opacity).clamp(0.0, 1.0) });
        self.ops.push(Op::Unclip);
        true
    }

    /// Stroke `st` as its filled outline is written, when it is too thin for that: the outline is at least
    /// [`LEAST_WIDTH`] device units wide ([`at_least`]), because the writer could round both sides of a thinner one
    /// to the same points. In a tile that is stretched or slanted, a stroke has no one width on the page. One that is
    /// too thin there keeps its width, and a white one that may be inverted counts as a change, so it is not inverted.
    /// `closed` is as in [`at_least`].
    fn widened(&mut self, st: &StrokeLayer, closed: bool) -> Option<StrokeLayer> {
        let least = LEAST_WIDTH * self.unit?;
        if let Some(scale) = stroke::placed_width_scale(self.placed) {
            let wide = at_least(st, least / scale, closed);
            self.widened_strokes += usize::from(wide.is_some());
            return wide;
        }
        // The least that the tile widens a stroke in any direction.
        let scale = self.placed.determinant().abs() / max_stretch(self.placed);
        let may_invert = self.inverts.is_some() && self.inverting && matches!(st.paint, Paint::Solid { .. });
        if may_invert && at_least(st, least / scale, closed).is_some() && self.flat(&st.paint) == Some(WHITE) {
            self.changes += 1;
        }
        None
    }

    fn stroke(&mut self, bp: &BezPath, rule: FillRule, st: &StrokeLayer, bounds: Rect) {
        if self.brush_stroke(bp, st) {
            return;
        }
        if self.nest >= MAX_NEST && self.brushes.stroke(self.doc, st).is_some() {
            self.warn(NESTED);
        }
        // A pen paints one colour along the path itself: anything else is the stroke's outline,
        // filled. So is one in a tile that is stretched or slanted, which no round pen draws.
        let flat_paint = matches!(st.paint, Paint::Solid { .. }) || !self.clips;
        let round = stroke::placed_width_scale(self.placed).is_some();
        let plain = round && if self.outline_pen { stroke::is_plain(st) } else { stroke::is_plain_along_placed(bp, st, self.placed) };
        if !plain || !flat_paint {
            let widened = self.widened(st, stroke::is_closed(bp));
            let outlined = widened.as_ref().unwrap_or(st);
            let region = stroke::outline_region_placed(&PathData::from_bezpath(bp), rule, outlined, self.placed).to_bezpath();
            if !region.elements().is_empty() || !stroke::is_plain(st) || !flat_paint {
                self.fill(&region, FillRule::NonZero, &st.paint, st.opacity, st.paint_bounds(bounds));
                return;
            }
            self.warn(STROKE_PEN);
        }
        let (paint, rgb, opacity) = match &st.paint {
            Paint::Pattern { pattern, .. } => {
                let Some((found, rgb)) = self.stand_in(pattern) else { return };
                self.warn(FLAT_PATTERNS);
                if found.blend != BlendMode::Normal {
                    self.warn(BLENDING);
                }
                (Some(found.paint), rgb, found.opacity)
            }
            p => {
                let Some(rgb) = self.flat(p) else { return };
                (solid(p), rgb, 1.0)
            }
        };
        self.check_opacity(st.opacity * opacity);
        let pen =
            Pen { rgb, paint, width: st.width, cap: st.cap, join: st.join, miter: st.miter_limit, dash: st.dash.clone().filter(|d| d.is_drawn()) };
        self.paint(Op::Stroke { path: bp.clone(), pen });
    }

    /// Write stroke `st` along `bp` as its brush art, piece by piece. `false`: it is not written as
    /// brush art (no brush the document has, art nested too deep).
    fn brush_stroke(&mut self, bp: &BezPath, st: &StrokeLayer) -> bool {
        if st.brush.is_none() || self.nest >= MAX_NEST {
            return false;
        }
        let Some(art) = self.brush_art(bp, st) else { return false };
        let (first, opacity) = (self.ops.len(), self.opacity);
        self.opacity *= st.opacity.clamp(0.0, 1.0);
        self.nest += 1;
        art.iter().for_each(|piece| self.node(piece, true));
        self.nest -= 1;
        self.opacity = opacity;
        self.note_overlapping_images(st.opacity, first);
        true
    }

    fn brush_art(&mut self, bp: &BezPath, st: &StrokeLayer) -> Option<Vec<Node>> {
        let doc = self.doc;
        let b = self.brushes.stroke(doc, st)?;
        Some(self.brush_effects.bake(doc, vectorcraft_brush::stroke_pieces(doc, &b, bp, st)))
    }

    /// Image `im` of node `n`, decoded once for each color it is written in ([`ImageColor`]) and
    /// each profile its own colors show through.
    fn image(&mut self, n: &Node, im: &ImageObject) {
        let color = ImageColor::of(self.doc, n, im);
        let embedded = color.is_none() && vectorcraft_render::shows_embedded_profile(self.doc, n);
        let Some(img) = self.decoded(im, color, embedded) else { return };
        let (dw, dh) = (f64::from(img.width), f64::from(img.height));
        let xf = im.xf * Affine::scale_non_uniform(f64::from(im.width.max(1)) / dw, f64::from(im.height.max(1)) / dh);
        let (img, xf) = match self.crop.flatten() {
            Some(c) => match cropped(&img, self.placed * xf, c) {
                Some((part, x0, y0)) => (Arc::new(part), xf * Affine::translate((f64::from(x0), f64::from(y0)))),
                None => return,
            },
            None => (img, xf),
        };
        stroke::note_raster_lobe_fallback(|| self.doc.image_blob(im).map(|blob| &blob.bytes));
        self.paint(Op::Image { image: img, xf, opacity: self.opacity.clamp(0.0, 1.0) });
    }

    /// Image `im`'s pixels in `color`, or in their own colors without one, in sRGB, converted from
    /// the profile it embeds, as a metafile carries none (scaled down to what a metafile stores).
    /// Without `color`, a CMYK image has the colors the canvas shows, through the CMYK profile its
    /// file embeds with `embedded`. `None` with a warning when it has none or can't be decoded.
    fn decoded(&mut self, im: &ImageObject, color: Option<ImageColor>, embedded: bool) -> Option<Arc<Image>> {
        let key = (im.key.clone(), color.map(ImageColor::key), embedded);
        if let Some(i) = self.images.get(&key).cloned() {
            // Warnings can be cut back after an image was decoded (a pattern's tiles written
            // again), so a cached failure reports itself again.
            if i.is_none() {
                self.warn(UNDECODED);
            }
            return i;
        }
        let blob = self.doc.image_blob(im).filter(|b| !b.bytes.is_empty());
        let img = blob
            .and_then(|b| match color {
                Some(color) => color.pixels(self.doc, b),
                None => {
                    let (w, h, rgba) = vectorcraft_render::cmyk_rgba(b, embedded).ok()?.or_else(|| {
                        let i = vectorcraft_doc::decode::decode_stored(&b.bytes, &Default::default()).ok()?;
                        Some((i.width(), i.height(), vectorcraft_doc::source_icc::shown_rgba8(&i)))
                    })?;
                    image::RgbaImage::from_raw(w, h, rgba)
                }
            })
            .map(crate::dib::fitted)
            .filter(|i| i.width > 0 && i.height > 0)
            .map(Arc::new);
        if img.is_none() {
            self.warn(UNDECODED);
        }
        self.images.insert(key, img.clone());
        img
    }
}

/// The color a fill gives an image ([`vectorcraft_doc::NodeExtras::colorize`]).
#[derive(Clone, Copy, Debug)]
struct ImageColor {
    color: Color,
    /// The image's white pixels are paper white instead of clear ([`Node::colorize_opaque`]), also
    /// where the canvas draws them clear ([`Node::colorize_clear_on_screen`]), as in every export.
    opaque: bool,
}

impl ImageColor {
    /// The color image node `n` of `doc` is drawn in, `im` being the image it shows; `None` when
    /// it shows its own colors, as a preview that doesn't take the paint does
    /// ([`ImageBlob::takes_colorize`]).
    fn of(doc: &Document, n: &Node, im: &ImageObject) -> Option<Self> {
        let color = n.extras().colorize.as_deref()?.color()?;
        doc.image_blob(im).is_none_or(ImageBlob::takes_colorize).then(|| Self { color, opaque: n.colorize_opaque() })
    }

    /// A key that tells apart the colors that give an image different pixels.
    fn key(self) -> String {
        format!("{self:?}")
    }

    /// The pixels of `blob` in this color as `doc` shows it ([`shown_rgb8`]), as a raster export
    /// draws them: each as opaque as it is
    /// dark, or with [`Self::opaque`] in the tint its darkness gives, with its own alpha. The
    /// darkness is that of the pixels in sRGB, converted from the gray or RGB ICC profile the image
    /// embeds. `None` when the image can't be decoded.
    fn pixels(self, doc: &Document, blob: &ImageBlob) -> Option<image::RgbaImage> {
        let img = vectorcraft_doc::decode::decode_stored(&blob.bytes, &Default::default()).ok()?;
        let (w, h) = (img.width(), img.height());
        // Converted and rounded as the canvas does it. Pixels that can't be converted stay as they are.
        let mut rgba = vectorcraft_doc::source_icc::shown_rgba8(&img);
        let pixels = rgba.as_chunks_mut::<4>().0;
        let full = shown_rgb8(doc, &self.color);
        // The color is tinted in its own model, then converted, once for each darkness.
        let tints: Option<[[u8; 3]; 256]> = self.opaque.then(|| std::array::from_fn(|dark| shown_rgb8(doc, &self.color.tinted(dark as f32 / 255.0))));
        for p in pixels {
            let [r, g, b, a] = *p;
            let luma = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            let dark = (255.0 - luma).clamp(0.0, 255.0);
            let ([r, g, b], a) = match &tints {
                Some(tints) => (tints.get(dark.round() as usize).copied().unwrap_or(full), a),
                None => (full, (dark * f32::from(a) / 255.0).round() as u8),
            };
            *p = [r, g, b, a];
        }
        image::RgbaImage::from_raw(w, h, rgba)
    }
}

/// The pixels of `img`, drawn by `xf`, that `clip` (a box in the document) shows, with one pixel
/// more on each side: the part and its top left pixel. The whole image when `xf` cannot be
/// inverted; `None` when `clip` shows none of it.
fn cropped(img: &Image, xf: Affine, clip: Rect) -> Option<(Image, u32, u32)> {
    if xf.determinant().abs() < 1e-12 || !xf.determinant().is_finite() {
        return Some((img.clone(), 0, 0));
    }
    let inv = xf.inverse();
    let corners =
        [Point::new(clip.x0, clip.y0), Point::new(clip.x1, clip.y0), Point::new(clip.x1, clip.y1), Point::new(clip.x0, clip.y1)].map(|p| inv * p);
    let (w, h) = (f64::from(img.width), f64::from(img.height));
    let lo = |f: fn(&Point) -> f64| corners.iter().map(f).fold(f64::INFINITY, f64::min);
    let hi = |f: fn(&Point) -> f64| corners.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
    let (x0, y0) = ((lo(|p| p.x).floor() - 1.0).max(0.0), (lo(|p| p.y).floor() - 1.0).max(0.0));
    let (x1, y1) = ((hi(|p| p.x).ceil() + 1.0).min(w), (hi(|p| p.y).ceil() + 1.0).min(h));
    if !(x0 < x1 && y0 < y1) {
        return None;
    }
    let (x0, y0, x1, y1) = (x0 as u32, y0 as u32, x1 as u32, y1 as u32);
    if (x0, y0, x1, y1) == (0, 0, img.width, img.height) {
        return Some((img.clone(), 0, 0));
    }
    let row = img.width as usize * 4;
    let mut pixels = Vec::with_capacity((x1 - x0) as usize * (y1 - y0) as usize * 4);
    for y in y0..y1 {
        let start = y as usize * row + x0 as usize * 4;
        pixels.extend_from_slice(img.rgba.get(start..start + (x1 - x0) as usize * 4)?);
    }
    Some((Image { width: x1 - x0, height: y1 - y0, rgba: pixels }, x0, y0))
}

/// Do the instances of `def` stay apart? A grid or brick tiling places its tiles side by side, so
/// art that stays in its tile never overlaps another instance's; hex tilings overlap their tiles.
/// Brush art isn't measured ([`Scene::brush_art_in_tile`]).
fn tiles_apart(def: &vectorcraft_doc::PatternDef) -> bool {
    use vectorcraft_doc::TileType;
    let tiling = matches!(def.tile_type, TileType::Grid | TileType::BrickByRow { .. } | TileType::BrickByColumn { .. });
    let inside = shown_art(def).all(|a| painted_bounds(a).is_some_and(|b| def.tile.inflate(INSIDE_TOL, INSIDE_TOL).contains_rect(b)));
    tiling && shown_art(def).next().is_some() && inside
}

/// The objects of a tile of `def`, without hidden ones, as on the canvas.
fn shown_art(def: &vectorcraft_doc::PatternDef) -> impl Iterator<Item = &Node> {
    def.art.iter().map(|a| &**a).filter(|a| a.visible)
}

/// The extent `n` paints: a clipping group's clip path, else its visual bounds.
fn painted_bounds(n: &Node) -> Option<Rect> {
    match &n.kind {
        NodeKind::Group { children, clip: true } => vectorcraft_doc::clipping_path_in(children)
            .and_then(|k| children.get(k))
            .and_then(|c| c.path_data())
            .map(|p| p.to_bezpath().bounding_box()),
        _ => n.visual_bounds(),
    }
}

/// Write a pattern fill's tiles (`ops` from each start in `starts` to the next, the last to the
/// end) with fewer shapes, when every tile drew the same plain fills: each tile's clip is left out
/// where what it clips lies inside it already, then the n-th fill of every tile becomes one path.
/// The tiles don't overlap ([`tiles_apart`]), so the picture is the same. The outline of each tile is
/// dropped once it is in its merged path. → whether they merged; `ops` is unchanged when they did not.
fn merge_tiles(ops: &mut Vec<Op>, starts: &[usize]) -> bool {
    let Some(&first) = starts.first() else { return false };
    let ends = starts.iter().skip(1).copied().chain([ops.len()]);
    let mut tiles: Vec<Range<usize>> = Vec::with_capacity(starts.len());
    for (start, end) in starts.iter().copied().zip(ends) {
        let Some(fills) = ops.get(start..end).and_then(plain_fills) else { return false };
        // A tile off the page draws nothing.
        if !fills.is_empty() {
            tiles.push(start + fills.start..start + fills.end);
        }
    }
    let look = |at: usize| match ops.get(at) {
        Some(Op::Fill { rule, rgb, .. }) => Some((*rule, *rgb)),
        _ => None,
    };
    let Some((shape, rest)) = tiles.split_first() else { return false };
    let same = |t: &Range<usize>| t.len() == shape.len() && t.clone().zip(shape.clone()).all(|(a, b)| look(a) == look(b));
    if !rest.iter().all(same) {
        return false;
    }
    let mut merged: Vec<Op> = Vec::with_capacity(shape.len());
    for tile in tiles {
        for (k, op) in ops.get_mut(tile).into_iter().flatten().enumerate() {
            let Op::Fill { path, rule, rgb, .. } = op else { continue };
            let path = std::mem::take(path);
            match merged.get_mut(k) {
                Some(Op::Fill { path: all, .. }) => all.extend(path),
                _ => merged.push(Op::Fill { path, rule: *rule, rgb: *rgb, paint: None }),
            }
        }
    }
    ops.truncate(first);
    ops.extend(merged);
    true
}

/// Where the fills are in a tile's ops when it draws plain fills: fills alone, or fills inside one clip
/// that lies around them all already (a tile clipped to its cell). `None` for anything else (strokes,
/// images, clips that cut).
fn plain_fills(ops: &[Op]) -> Option<Range<usize>> {
    match ops {
        [Op::Clip { path, .. }, inner @ .., Op::Unclip] => {
            let hull = convex_polygon(path)?;
            let within = |op: &Op| matches!(op, Op::Fill { path, .. } if path.elements().iter().all(|el| el_points(el).all(|p| inside(&hull, p))));
            inner.iter().all(within).then_some(1..1 + inner.len())
        }
        all => all.iter().all(|op| matches!(op, Op::Fill { .. })).then_some(0..all.len()),
    }
}

/// The points of a path element (a curve lies inside its control points' hull).
fn el_points(el: &PathEl) -> impl Iterator<Item = Point> {
    let pts: Vec<Point> = match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
        PathEl::QuadTo(a, b) => vec![a, b],
        PathEl::CurveTo(a, b, c) => vec![a, b, c],
        PathEl::ClosePath => vec![],
    };
    pts.into_iter()
}

/// `bp` as the corners of a convex polygon, counter-clockwise: one closed figure of straight
/// segments that turns one way. `None` for any other path.
fn convex_polygon(bp: &BezPath) -> Option<Vec<Point>> {
    let mut pts = Vec::new();
    for (i, el) in bp.elements().iter().enumerate() {
        match (i, el) {
            (0, PathEl::MoveTo(p)) | (1.., PathEl::LineTo(p)) => pts.push(*p),
            (1.., PathEl::ClosePath) if i + 1 == bp.elements().len() => {}
            _ => return None,
        }
    }
    if pts.len() > 1 && pts.first().zip(pts.last()).is_some_and(|(a, b)| (*a - *b).hypot() <= INSIDE_TOL) {
        pts.pop();
    }
    if pts.len() < 3 {
        return None;
    }
    let n = pts.len();
    let sides = |i: usize| {
        let (a, b, c) = (pts[i], pts[(i + 1) % n], pts[(i + 2) % n]);
        (b - a, c - b)
    };
    let turns: Vec<f64> = (0..n).map(sides).map(|(u, v)| u.cross(v)).collect();
    if turns.iter().any(|t| !t.is_finite()) {
        return None;
    }
    // A star turns one way too, but goes around more than once.
    let around: f64 = (0..n).map(sides).map(|(u, v)| u.cross(v).atan2(u.dot(v))).sum();
    if around.abs() > 3.0 * std::f64::consts::PI {
        return None;
    }
    if turns.iter().all(|t| *t >= -INSIDE_TOL) && turns.iter().any(|t| *t > INSIDE_TOL) {
        Some(pts)
    } else if turns.iter().all(|t| *t <= INSIDE_TOL) && turns.iter().any(|t| *t < -INSIDE_TOL) {
        pts.reverse();
        Some(pts)
    } else {
        None
    }
}

/// Is `p` inside (or on) the counter-clockwise convex polygon `hull`?
fn inside(hull: &[Point], p: Point) -> bool {
    let n = hull.len();
    (0..n).all(|i| {
        let (a, b) = (hull[i], hull[(i + 1) % n]);
        let edge = b - a;
        let len = edge.hypot();
        len > 0.0 && edge.cross(p - a) / len >= -INSIDE_TOL
    })
}

#[cfg(test)]
mod gradient_tests {
    use super::*;
    use vectorcraft_color::GradientStop;

    #[test]
    fn shown_ramps_are_reused_and_the_oldest_is_evicted() {
        let doc = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let mut scene = Scene::new(&doc, doc.artboards[0].rect, true);
        let gradient = |i: u8| Gradient {
            stops: vec![GradientStop::new(0.0, Color::gray(f32::from(i) / 10.0)), GradientStop::new(1.0, Color::BLACK)],
            ..Gradient::default()
        };

        assert!(scene.gradient_ramp(&gradient(0)).is_some());
        assert!(scene.gradient_ramp(&gradient(0)).is_some());
        assert_eq!(scene.gradient_ramps_built, 1);

        for i in 1..8 {
            assert!(scene.gradient_ramp(&gradient(i)).is_some());
        }
        assert!(scene.gradient_ramp(&gradient(0)).is_some());
        assert_eq!(scene.gradient_ramps_built, 8);

        assert!(scene.gradient_ramp(&gradient(8)).is_some());
        assert!(scene.gradient_ramp(&gradient(1)).is_some());
        assert_eq!(scene.gradient_ramps_built, 9);
        assert!(scene.gradient_ramp(&gradient(0)).is_some());
        assert_eq!(scene.gradient_ramps_built, 10);
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn poly(pts: &[(f64, f64)]) -> BezPath {
        let mut bp = BezPath::new();
        for (i, (x, y)) in pts.iter().enumerate() {
            if i == 0 { bp.move_to((*x, *y)) } else { bp.line_to((*x, *y)) }
        }
        bp.close_path();
        bp
    }

    #[test]
    fn convex_polygons_in_either_direction_hold_what_is_inside_them() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let reversed: Vec<(f64, f64)> = square.iter().rev().copied().collect();
        for pts in [&square[..], &reversed[..]] {
            let hull = convex_polygon(&poly(pts)).unwrap();
            assert!(inside(&hull, Point::new(5.0, 5.0)));
            assert!(inside(&hull, Point::new(10.0, 3.0)), "on an edge");
            assert!(!inside(&hull, Point::new(10.5, 3.0)));
        }
        // A rotated square too.
        let diamond = convex_polygon(&poly(&[(5.0, 0.0), (10.0, 5.0), (5.0, 10.0), (0.0, 5.0)])).unwrap();
        assert!(inside(&diamond, Point::new(5.0, 5.0)) && !inside(&diamond, Point::new(1.0, 1.0)));
    }

    #[test]
    fn concave_curved_and_open_clips_are_not_convex_polygons() {
        assert!(convex_polygon(&poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (5.0, 5.0), (0.0, 10.0)])).is_none(), "concave");
        let mut curved = BezPath::new();
        curved.move_to((0.0, 0.0));
        curved.curve_to((5.0, -5.0), (10.0, -5.0), (10.0, 0.0));
        curved.line_to((5.0, 10.0));
        curved.close_path();
        assert!(convex_polygon(&curved).is_none(), "curved");
        let mut two = poly(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]);
        two.extend(poly(&[(5.0, 5.0), (6.0, 5.0), (6.0, 6.0)]));
        assert!(convex_polygon(&two).is_none(), "two figures");
        assert!(convex_polygon(&poly(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)])).is_none(), "a line");
        let star = [(50.0, 0.0), (79.0, 90.0), (2.0, 35.0), (98.0, 35.0), (21.0, 90.0)];
        assert!(convex_polygon(&poly(&star)).is_none(), "a star, whose middle an even-odd fill leaves open");
    }

    /// Testing whether a clipping outline reaches the region reports no kept stroke lobes, whether
    /// it does or not.
    #[test]
    fn testing_a_clip_against_the_region_reports_no_lobes() {
        let region = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (x, reaches) in [(50.0, true), (150.0, false)] {
            let ((shown, lobes), reported) = stroke::with_lobe_fallback(|| {
                shown_clip(Some(region), || {
                    stroke::note_lobe_fallback();
                    Some((poly(&[(x, 10.0), (x + 40.0, 10.0), (x + 40.0, 40.0)]), FillRule::NonZero))
                })
            });
            assert_eq!(shown.is_some(), reaches, "x={x}");
            assert!(lobes, "x={x}");
            assert!(!reported, "x={x}");
        }
    }

    /// A tile whose fill reaches past its clip keeps the clip, so the tiles aren't merged.
    #[test]
    fn a_clip_that_cuts_its_fill_is_kept() {
        let clip = Op::Clip { path: poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]), rule: FillRule::NonZero };
        let past =
            Op::Fill { path: poly(&[(0.0, 0.0), (12.0, 0.0), (12.0, 10.0), (0.0, 10.0)]), rule: FillRule::NonZero, rgb: [255, 0, 0], paint: None };
        assert!(plain_fills(&[clip.clone(), past, Op::Unclip]).is_none());
        let within =
            Op::Fill { path: poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]), rule: FillRule::NonZero, rgb: [255, 0, 0], paint: None };
        assert_eq!(plain_fills(&[clip, within, Op::Unclip]), Some(1..2));
    }

    /// The outlines of tiles that merge move into the merged paths and are not copied. Tiles in other
    /// colors keep theirs.
    #[test]
    fn tiles_merge_without_a_copy_of_their_outlines() {
        let square = |x: f64| poly(&[(x, 0.0), (x + 10.0, 0.0), (x + 10.0, 10.0), (x, 10.0)]);
        let fill = |x: f64, red: u8| Op::Fill { path: square(x), rule: FillRule::NonZero, rgb: [red, 0, 0], paint: None };
        let clip = |x: f64| Op::Clip { path: square(x), rule: FillRule::NonZero };
        let paths = |ops: &[Op]| -> Vec<BezPath> {
            let path = |op: &Op| if let Op::Fill { path, .. } = op { Some(path.clone()) } else { None };
            ops.iter().filter_map(path).collect()
        };
        // What is before the tiles stays, and a tile off the page draws nothing.
        let mut ops = vec![clip(0.0), clip(0.0), fill(0.0, 1), fill(0.0, 2), Op::Unclip, clip(20.0), fill(20.0, 1), fill(20.0, 2), Op::Unclip];
        assert!(merge_tiles(&mut ops, &[1, 5, 9]));
        assert!(matches!(ops.as_slice(), [Op::Clip { .. }, Op::Fill { rgb: [1, 0, 0], .. }, Op::Fill { rgb: [2, 0, 0], .. }]));
        let both: BezPath = square(0.0).into_iter().chain(square(20.0)).collect();
        assert_eq!(paths(&ops), [both.clone(), both]);

        let mut one = vec![fill(0.0, 1)];
        let outline = |ops: &[Op]| if let [Op::Fill { path, .. }] = ops { Some(path.elements().as_ptr()) } else { None };
        let before = outline(&one);
        assert!(before.is_some() && merge_tiles(&mut one, &[0]));
        assert_eq!(outline(&one), before, "the outline is the same memory");

        // Another color, another fill rule and another number of fills.
        let even_odd = Op::Fill { path: square(20.0), rule: FillRule::EvenOdd, rgb: [1, 0, 0], paint: None };
        for second in [vec![fill(20.0, 2)], vec![even_odd], vec![fill(20.0, 1), fill(40.0, 1)]] {
            let mut mixed = vec![fill(0.0, 1)];
            mixed.extend(second);
            let before = paths(&mixed);
            assert!(!merge_tiles(&mut mixed, &[0, 1]));
            assert_eq!(paths(&mixed), before);
        }
    }
}

#[cfg(test)]
mod least_width_tests {
    use super::*;

    /// A stroke gets the least width, with a profile at each point that has a width. Its sides keep their
    /// proportion, and a point without a width stays without one. Any other stroke is left as it is.
    #[test]
    fn a_stroke_is_widened_where_it_is_too_thin() {
        // The positions and the widths left and right of the path, in points, before and after.
        type Widths = &'static [(f64, f64, f64)];
        let rows: [(f64, Widths, Option<Widths>); _] = [
            (1e-310, &[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)], Some(&[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)])),
            (0.5, &[], Some(&[])),
            (2.0, &[], None),
            (3.0, &[], None),
            (0.0, &[], None),
            (0.5, &[(0.0, 1.0, 1.0), (1.0, 0.5, 0.5)], Some(&[(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)])),
            (0.5, &[(0.0, 1.0, 0.0), (1.0, 0.25, 0.75)], Some(&[(0.0, 2.0, 0.0), (1.0, 0.5, 1.5)])),
            (10.0, &[(0.0, 1.0, 1.0), (1.0, 0.1, 0.0)], Some(&[(0.0, 5.0, 5.0), (1.0, 2.0, 0.0)])),
            (10.0, &[(0.0, 0.0, 0.0), (0.5, 0.05, 0.05), (1.0, 1.0, 1.0)], Some(&[(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 5.0, 5.0)])),
            (10.0, &[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)], None),
        ];
        for (width, profile, want) in rows {
            let mut st = StrokeLayer::new(Paint::None, width);
            st.profile = (!profile.is_empty()).then(|| WidthProfile { points: profile.to_vec() });
            let got = at_least(&st, 2.0, false);
            assert_eq!(got.is_some(), want.is_some(), "{width}, {profile:?}: {got:?}");
            let (Some(got), Some(want)) = (got, want) else { continue };
            let half = got.width / 2.0;
            let sides: Vec<_> = got.profile.iter().flat_map(|p| &p.points).map(|&(t, left, right)| (t, left * half, right * half)).collect();
            let near = |a: &(f64, f64, f64), b: &(f64, f64, f64)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-9 && (a.2 - b.2).abs() < 1e-9;
            assert!(
                got.width >= 2.0 && sides.len() == want.len() && sides.iter().zip(want).all(|(a, b)| near(a, b)),
                "{width}, {profile:?}: {got:?}"
            );
        }
    }

    fn profiled(width: f64, points: &[(f64, f64, f64)]) -> StrokeLayer {
        let profile = Some(WidthProfile { points: points.to_vec() });
        StrokeLayer { profile, ..StrokeLayer::new(Paint::None, width) }
    }

    /// Alignment cuts one side of a stroke along a closed path away, so each side with a width gets the least width.
    /// Along an open path both sides are drawn.
    #[test]
    fn each_side_of_an_aligned_stroke_is_wide_enough() {
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            let st = StrokeLayer { align, ..profiled(2.0, &[(0.0, 3.0, 0.1), (1.0, 0.0, 3.0)]) };
            let got = at_least(&st, 2.0, true).and_then(|st| st.profile).expect("a wider profile");
            assert_eq!(got.points, [(0.0, 3.0, 1.0), (1.0, 0.0, 3.0)], "{align:?}");
            assert_eq!(at_least(&st, 2.0, false), None, "{align:?}");
        }
    }

    /// One side narrows before the other one widens, so the stroke is thinner between two points than at both.
    #[test]
    fn a_stroke_is_wide_enough_between_the_points_of_its_profile() {
        let profiles: [&[(f64, f64, f64)]; 4] = [
            &[(0.0, 5.0, 0.1), (0.33, 1.9, 0.1), (0.67, 0.1, 1.9), (1.0, 0.1, 5.0)],
            // New points in the second span make the third one too thin.
            &[(0.0, 4.0, 5.0), (1.0 / 3.0, 0.25, 0.5), (2.0 / 3.0, 0.75, 0.125), (1.0, 0.25, 1.0)],
            // Too thin in a short part of the first span.
            &[(0.0, 10.0, 1.0), (0.5, 0.25, 1.5), (1.0, 10.0, 6.0)],
            &[(0.0, 4.625, 4.25), (0.5, -3.125, 3.25), (1.0, 4.75, -0.75)],
        ];
        // The part of the path that the points are on.
        for (points, part) in profiles.into_iter().flat_map(|points| [(points, 1.0), (points, 1e-4)]) {
            let at = |t: f64| 0.5 + (t - 0.5) * part;
            let st = profiled(2.0, &points.iter().map(|&(t, left, right)| (at(t), left, right)).collect::<Vec<_>>());
            let thinnest = |st: &StrokeLayer| {
                let profile = st.profile.as_ref().unwrap();
                let widths =
                    (0..=2000).map(|i| profile.at(at(f64::from(i) / 2000.0))).map(|(left, right)| (left.max(0.0) + right.max(0.0)) / 2.0 * st.width);
                widths.fold(f64::INFINITY, f64::min)
            };
            assert!(thinnest(&st) < 1.8, "{part}, {points:?}: {}", thinnest(&st));
            let got = at_least(&st, 2.0, false).expect("a wider stroke");
            assert!((1.9999..2.2).contains(&thinnest(&got)), "{part}, {points:?}: {}", thinnest(&got));
        }
    }

    #[test]
    fn subdividing_a_width_profile_does_not_deepen_its_thinnest_pinch() {
        let profile = WidthProfile {
            points: vec![
                (0.500002, 0.85, 0.44),
                (0.500020, 0.02, 1.33),
                (0.500044, 0.89, 1.12),
                (0.500071, 0.74, 1.06),
                (0.500122, 0.44, 1.44),
                (0.500134, 0.07, 0.31),
            ],
        };
        let need = 1.0;
        let before = WidthProfile { points: profile.points.iter().map(|&point| widened(point, need)).collect() };
        let after = profile_at_least(&profile, 1.0, need, false).expect("a wider profile");
        let thinnest = |p: &WidthProfile| {
            profile
                .points
                .windows(2)
                .flat_map(|span| {
                    let (lo, hi) = (span[0].0, span[1].0);
                    (0..=2000).map(move |i| p.at(lo + (hi - lo) * f64::from(i) / 2000.0))
                })
                .map(|(left, right)| full_width(left, right))
                .fold(f64::INFINITY, f64::min)
        };
        let (before, after) = (thinnest(&before), thinnest(&after));
        assert!(after >= before - 1e-6, "{before} before subdivision, {after} after");
    }

    /// A thin place in a span that is too short to divide stays. The thin place in a long span beside it is widened.
    #[test]
    fn a_pinch_too_short_to_widen_leaves_the_others_widened() {
        let points = vec![(0.0, 2.0, 0.0), (0.00001, 0.0, 2.0), (0.00002, 2.0, 8.0), (0.00002, 2.0, 0.0), (0.5, 0.0, 2.0), (1.0, 2.0, 3.0)];
        let given = WidthProfile { points };
        let thinnest = |p: &WidthProfile| {
            let widths = (0..=2000).map(|i| p.at(0.00002 + (0.5 - 0.00002) * f64::from(i) / 2000.0)).map(|(left, right)| full_width(left, right));
            widths.fold(f64::INFINITY, f64::min)
        };
        assert!(thinnest(&given) < 0.95, "{}", thinnest(&given));
        let got = profile_at_least(&given, 1.0, 1.0, false).expect("a wider profile");
        assert!(thinnest(&got) > 0.9999, "{}", thinnest(&got));
    }

    /// A round that widens one span and makes the one beside it thinner than that was is not taken.
    #[test]
    fn a_span_is_not_widened_when_that_makes_the_next_one_thinner() {
        let points = [
            (0.0, 2.0, 0.0),
            (1.0, 0.0, 2.0),
            (2.0, 2.0, 8.0),
            (2.0, 0.0, 2.0),
            (3.0, 0.0, 2.0),
            (4.0, 1.75, 0.25),
            (7.0, 2.0, 0.0),
            (11.0, 3.0, 0.0),
        ];
        let given = WidthProfile { points: points.iter().map(|&(t, left, right)| (t * 1e-5, left, right)).collect() };
        let thin = |p: &WidthProfile| divided(p, 1.0).1;
        let got = profile_at_least(&given, 1.0, 1.0, false).unwrap_or_else(|| given.clone());
        assert!(thin(&got) >= thin(&given), "{:?} before, {:?} after", thin(&given), thin(&got));
    }

    /// A closed profile that runs on across its seam still does once one of its points is widened.
    #[test]
    fn a_widened_profile_keeps_its_smooth_seam() {
        let mut points = vec![(0.0, 1.0, 1.0), (0.25, 3.0, 3.0), (0.75, 0.2, 0.2), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        let st = profiled(2.0, &points);
        assert!(st.profile.as_ref().unwrap().smooth_seam());
        let got = at_least(&st, 2.0, true).and_then(|st| st.profile).expect("a wider profile");
        assert!(got.smooth_seam() && got.points[2] == (0.75, 1.0, 1.0), "{got:?}");
    }

    /// The arrowheads of a stroke that is widened keep their size, also one at the least weight of a head.
    #[test]
    fn a_widened_stroke_keeps_its_arrowheads() {
        let st = StrokeLayer { arrow_scale: (1000.0, 100.0), ..StrokeLayer::new(Paint::None, 0.03) };
        let got = at_least(&st, 0.5, false).expect("a wider stroke");
        for (end, weight) in [(false, 0.3), (true, StrokeLayer::LEAST_ARROW_WEIGHT)] {
            assert!((got.arrow_weight(end) - weight).abs() < 1e-9, "{end}: {}", got.arrow_weight(end));
        }
    }
}
