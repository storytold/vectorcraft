//! Use Preview Bounds: objects measured as they are drawn, with geometry, projected 3D and raster
//! effects and with inner stroke lobes trimmed when the preference is on.
//!
//! [`drawn_art`] gives an object whose geometry effects change what it draws as plain art. A path
//! or compound path is given as its effected geometry, and a fill or stroke with geometry effects
//! of its own paints its own geometry. Type, images, live objects and symbol instances are given as
//! their reshaped art ([`reshape`]), and a symbol instance is also given as its reshaped art when
//! its symbol's art has geometry effects. Groups and layers with geometry or Pathfinder effects of
//! their own, or with a fill or stroke of their own that has geometry effects or paints members
//! with geometry effects, are given as their evaluated art ([`evaluate_container`]). Blends,
//! envelopes and repeats whose objects have geometry effects are given as their evaluated art
//! ([`expanded_live_group`]), with each of those objects given as its own art. A clip group or
//! layer whose clipping path has strokes with geometry effects is given as that path's geometry
//! before its effects, which the renderer clips by, and those strokes as drawn. Fills and
//! strokes that paint nothing (hidden, or painted None) are left out. Extrude & Bevel, Revolve,
//! Inflate and Rotate are measured by the same projected vector art the renderer draws, with
//! any geometry effects after projection applied to that art. Strokes without brushes that lose
//! lobes are measured by their filled outlines after geometry effects, including in groups, live
//! objects and symbol instances. [`drawn_art`], which clicks and marquees use, leaves 3D effects unprojected
//! and keeps strokes as strokes. [`bounds_of`],
//! [`oriented_bounds`] and [`anchor_bounds`] measure the visual bounds of that art, strokes
//! included, where [`Document::bounds_of`], [`Document::oriented_bounds`] and
//! [`Selection::anchor_bounds`] measure the objects themselves. [`bounds_of`],
//! [`oriented_bounds`], [`anchor_bounds`] and the `_with` forms below also take in what raster
//! effects paint past the art. The measured reach includes Drop Shadow, Outer Glow, Gaussian
//! Blur, pixel filters, and Rasterize images. These effects are measured for each painted fill
//! and stroke, the members of unclipped groups, the strokes of clipping paths, and the art that
//! symbol instances place. The measurement
//! evaluates container appearance rows and Transform copies before measuring their effects. Rasterize with Create
//! Clipping Mask clips the effects before it to the outline, which moves with any later Transform
//! placement, or to the image of an earlier Rasterize on white; an outline that fills nothing
//! leaves no paint for later effects. A Rasterize on white paints the whole image, which has the room
//! the effects before it need on every side. An object's own effects spread what it paints, without
//! unpainted members, fills and strokes at 0% opacity, and art outside a clip; its editing box is
//! added afterwards. Objects at zero opacity keep their editing bounds ([`Drawn::paint`],
//! [`spread_stack`]). [`visual_bounds`] and [`bounds_in`] measure the art without raster effects.
//! In one object, the art of at most 4,096 symbol instances is measured with its geometry, 3D and
//! raster effects and trimmed strokes, and the other instances in it are measured without them.
//! Instances that place the same art alike count once for its raster effects ([`Drawn::shares_symbol_paint`]).
//! [`bounds_of_with`], [`oriented_bounds_with`] and [`anchor_bounds_with`] measure as these do and,
//! for selection controls. They omit hidden group members and, with [`Measure::glyphs`], take
//! point type by the ink of its glyphs (Measure Type by Glyph Bounds).

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Line, PathData, PathEl, Point, Rect, Shape, Vec2, union_opt};
use vectorcraft_doc::appearance::FillLayer;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::hit::placed_within;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId, NodeKind, OrientedBox, Selection, StrokeLayer, SymbolBoxes};

use crate::group::has_own_paint;
use crate::raster::drawn_rasterize;
use crate::reshape::{geometry_effects, leaf_geometry};
use crate::stroke;
use crate::{
    GeomContext, PixelFx, RasterFx, addons::halftone::has_halftone, apply_geometry_carrying, apply_geometry_with, crop_marks_art, evaluate_container,
    expanded_live_group, has_adjustment, has_copied_row_raster, has_crop_marks, has_geometry, has_instance_row_raster, has_item_geometry,
    has_pathfinder, has_revolve, has_solid, has_transform_art, item_effects_in, needs_bake, needs_outline, outer_effects, outline_art, paints,
    placed_image_group, raster_effects_of, rasterize_stage, reshape, revolve_art_in, solid_art_in, stage_maps, staged_effects,
};

/// Most symbol instances in one object whose art [`Drawn`] measures with geometry or 3D effects
/// or trimmed strokes: past it, the other instances in the object are measured without those.
const MAX_INSTANCES: usize = 4096;

/// The bounds of `ids`: with `preview`, their visual bounds as drawn ([`visual_bounds`]), else
/// their geometric bounds ([`Document::bounds_of`]).
pub fn bounds_of(doc: &Document, ids: &[NodeId], preview: bool) -> Option<Rect> {
    if !preview {
        return doc.bounds_of(ids, false);
    }
    let symbols = doc.symbol_boxes();
    let drawn = Drawn::new(&symbols);
    ids.iter().filter_map(|id| doc.node(*id)).fold(None, |acc, n| {
        let b = drawn.next().visual_bounds(n);
        union_opt(acc, drawn.with_raster_reach(n, Affine::IDENTITY, b, &|c| drawn.visual_bounds(c)))
    })
}

/// The bounding box of `ids` square to their shared angle ([`Document::bbox_angle`]), measured as
/// [`bounds_of`] measures them: [`Document::oriented_bounds`] with `preview` false.
pub fn oriented_bounds(doc: &Document, ids: &[NodeId], preview: bool) -> Option<OrientedBox> {
    oriented_bounds_with(doc, ids, Measure { preview, glyphs: false })
}

/// With anchors selected with Direct Selection, the box around those anchors and the objects
/// selected whole, measured by [`bounds_of`]. `None` without any ([`Selection::anchor_bounds`]).
pub fn anchor_bounds(selection: &Selection, doc: &Document, preview: bool) -> Option<Rect> {
    if selection.anchors.is_empty() {
        return None;
    }
    union_opt(bounds_of(doc, &selection.whole(), preview), selection.anchors_box(doc))
}

/// How [`bounds_of_with`], [`oriented_bounds_with`] and [`anchor_bounds_with`] measure objects:
/// `preview` as in [`bounds_of`], and with `glyphs` (Preferences › Type › Measure Type by Glyph
/// Bounds), point type, horizontal or vertical, by the ink of its glyphs instead of its em box
/// ([`text_ink_in`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    pub preview: bool,
    pub glyphs: bool,
}

impl Measure {
    /// See [`by_glyphs`].
    fn by_glyphs(self, drawn: &Drawn, n: &Node) -> bool {
        self.glyphs
            && matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::Point))
            && n.projection().is_none()
            && !(self.preview && drawn.needs_drawn_art(n, false, drawn.trim))
    }
}

/// Whether `m` measures `n` by the ink of its glyphs: point type, not in perspective, and with
/// `preview` only when no geometry effect changes what it draws.
pub fn by_glyphs(symbols: &SymbolBoxes, n: &Node, m: Measure) -> bool {
    m.by_glyphs(&Drawn::new(symbols), n)
}

/// [`bounds_of`] measured by `m` for selection controls, leaving out hidden members of groups.
pub fn bounds_of_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<Rect> {
    measure_selection(&doc.symbol_boxes(), ids, m, Affine::IDENTITY, false).ok().flatten()
}

/// Transformed geometry or preview effects exceeded the bounds measurement work limit.
#[derive(Clone, Copy, Debug)]
pub struct BoundsWorkLimit;

/// Measure page-aligned bounds for an exact size request. A fallback geometry box would give
/// the wrong scale, so report a work limit separately from an empty selection.
pub fn checked_bounds_of_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<Rect>, BoundsWorkLimit> {
    measure_selection(&doc.symbol_boxes().with_exact_geometry(), ids, m, Affine::IDENTITY, true)
}

fn exact_page_bounds(doc: &Document, ids: &[NodeId], m: Measure) -> (Option<Rect>, bool) {
    let symbols = doc.symbol_boxes().with_exact_geometry();
    let bounds = measure_selection(&symbols, ids, m, Affine::IDENTITY, false).ok().flatten();
    (bounds, symbols.bounds_work_limit_hit())
}

/// A page-aligned readout and whether its bounds include a work-limit fallback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageBoundsReadout {
    pub rect: Rect,
    pub approximate: bool,
}

/// Measure the page readout using the sizing policy. At the work limit, return a marked
/// estimate that can miss edges of rebuilt geometry or effects.
pub fn page_bounds_readout_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<PageBoundsReadout> {
    let (bounds, approximate) = exact_page_bounds(doc, ids, m);
    bounds.map(|rect| PageBoundsReadout { rect, approximate })
}

fn measure_selection(symbols: &SymbolBoxes, ids: &[NodeId], m: Measure, frame: Affine, exact: bool) -> Result<Option<Rect>, BoundsWorkLimit> {
    let doc = symbols.document();
    let drawn = Drawn::new(symbols);
    ids.iter().filter_map(|id| doc.node(*id)).try_fold(None, |acc, n| {
        let bounds = measured_in(&drawn, n, frame, m);
        if exact && symbols.bounds_work_limit_hit() { Err(BoundsWorkLimit) } else { Ok(union_opt(acc, bounds)) }
    })
}

/// [`oriented_bounds`] measured by `m` for selection controls, leaving out hidden members of
/// groups, with cached art boxes as a fallback at the symbol work limit.
pub fn oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<OrientedBox> {
    measure_oriented_bounds(doc, ids, m, false).ok().flatten()
}

/// Measure the oriented bounds for an exact size request, reporting when transformed symbol art
/// or effect expansion had to fall back to an estimate.
pub fn checked_oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    measure_oriented_bounds(doc, ids, m, true)
}

fn measure_oriented_bounds(doc: &Document, ids: &[NodeId], m: Measure, exact: bool) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    let angle = doc.bbox_angle(ids);
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    measure_selection(&doc.symbol_boxes().with_exact_geometry(), ids, m, to_local, exact).map(|bounds| bounds.map(|rect| OrientedBox { angle, rect }))
}

/// [`anchor_bounds`] with the objects selected whole measured by `m`.
pub fn anchor_bounds_with(selection: &Selection, doc: &Document, m: Measure) -> Option<Rect> {
    anchor_page_readout_with(selection, doc, m).map(|readout| readout.rect)
}

/// Measure selected anchors and whole objects for a size edit with Direct Selection.
pub fn checked_anchor_bounds_with(selection: &Selection, doc: &Document, m: Measure) -> Result<Option<Rect>, BoundsWorkLimit> {
    if selection.anchors.is_empty() {
        return Ok(None);
    }
    let objects = checked_bounds_of_with(doc, &selection.whole(), m)?;
    Ok(union_opt(objects, selection.anchors_box(doc)))
}

/// The Page readout for mixed Direct Selection, including exact or approximate whole-object
/// bounds and the selected anchors in page coordinates.
pub fn anchor_page_readout_with(selection: &Selection, doc: &Document, m: Measure) -> Option<PageBoundsReadout> {
    if selection.anchors.is_empty() {
        return None;
    }
    let (objects, approximate) = exact_page_bounds(doc, &selection.whole(), m);
    let rect = union_opt(objects, selection.anchors_box(doc))?;
    Some(PageBoundsReadout { rect, approximate })
}

/// The selection box of `n` in the frame `a` maps document coordinates to, with live layouts placed
/// in document space. Use Preview Bounds and point-type glyph bounds as [`Measure`] says. Hidden
/// members of groups do not contribute to this box.
pub fn bounds_in_with(symbols: &SymbolBoxes, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    measured_in(&Drawn::new(symbols), n, a, m)
}

/// See [`bounds_in_with`]. With `m.preview`, the box takes in what the raster effects in `n` paint
/// past it ([`Drawn::with_raster_reach`]), except for type measured by the ink of its glyphs, which
/// keeps that ink as Align to Glyph Bounds does.
fn measured_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    if let Some(ink) = glyph_box_in(drawn, n, a, m) {
        return Some(ink);
    }
    let b = art_box_in(drawn.next(), n, a, m);
    if !m.preview {
        return b;
    }
    drawn.with_raster_reach(n, a, b, &|c| drawn_box_in(drawn, c, a, m))
}

/// [`measured_in`] without the reach of raster effects.
fn drawn_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    glyph_box_in(drawn, n, a, m).or_else(|| art_box_in(drawn, n, a, m))
}

/// The ink of `n`'s glyphs when `m` measures it by them and it has ink.
fn glyph_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    if m.by_glyphs(drawn, n)
        && let NodeKind::Text(t) = &n.kind
        && let Some(r) = text_ink_in(t, a)
    {
        // The fills' and characters' strokes and those in inline graphics paint around the glyphs, as
        // in `Node::visual_bounds_with`.
        let o = if m.preview { n.appearance.outset().max(t.char_paint_outset()).max(drawn.symbols.inline_outset_in(t, a)) } else { 0.0 };
        return Some(r.inflate(o, o));
    }
    None
}

/// The box of `n`'s art, or of the art its geometry effects draw with `m.preview`. Symbol instances
/// take from the allowance `drawn` has left, which the members of one object share. The keys of a
/// blend in it count where the blend draws them.
fn art_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    let art = if m.preview { drawn.drawn_art(n) } else { None };
    let shown = art.as_ref().unwrap_or(n);
    placed_within(shown).as_ref().unwrap_or(shown).transform_bounds_in(drawn.symbols, a, m.preview)
}

/// The box of the ink of type `t`'s glyphs with its text space mapped by `a * t.xf`: the cached
/// ink ([`vectorcraft_doc::TextObject::ink`]) when that map keeps a rectangle square, else the
/// glyph outlines and the underline and strikethrough bars mapped point by point
/// ([`vectorcraft_text::envelope_ink`]). `None` when nothing draws (no text, only spaces without
/// underline or strikethrough, or glyphs without outlines).
pub fn text_ink_in(t: &vectorcraft_doc::TextObject, a: Affine) -> Option<Rect> {
    let m = a * t.xf;
    let [p, q, r, s, _, _] = m.as_coeffs();
    let square = (q.abs() <= 1e-12 && r.abs() <= 1e-12) || (p.abs() <= 1e-12 && s.abs() <= 1e-12);
    if square {
        let ink = match t.ink() {
            Some(ink) => ink,
            None => vectorcraft_text::envelope_ink(t, Affine::IDENTITY, None),
        };
        return ink.map(|i| m.transform_rect_bbox(i));
    }
    vectorcraft_text::envelope_ink(t, m, None)
}

/// The ink of type `t` laid out as `layout`, in text space: its glyphs
/// ([`vectorcraft_text::TextLayout::ink_bounds`]) and its underline and strikethrough bars
/// ([`vectorcraft_text::decorations`]), what [`text_ink_in`] measures. `None` when nothing draws.
pub fn laid_out_ink(layout: &vectorcraft_text::TextLayout, t: &vectorcraft_doc::TextObject) -> Option<Rect> {
    vectorcraft_text::decorations(layout, vectorcraft_text::FontDb::global(), t)
        .into_iter()
        .fold(layout.ink_bounds(), |acc, (_, bar)| union_opt(acc, Some(bar.bounding_box())))
}

/// What [`laid_out_ink`] measures for type `t` as smaller boxes with blank canvas between them
/// ([`vectorcraft_text::TextLayout::ink_boxes`], and one for each bar), each letter and bar grown by
/// the stroke or the outward contour fill of its characters, for clicks and marquees on the letters
/// outside its frame or off its path. The boxes of the last type asked for on this thread are kept:
/// the pointer asks for the same type at each move over its letters.
pub fn letter_boxes(t: &vectorcraft_doc::TextObject) -> Vec<Rect> {
    thread_local! {
        static LAST: RefCell<Option<(u64, vectorcraft_doc::TextObject, Vec<Rect>)>> = const { RefCell::new(None) };
    }
    let inputs = vectorcraft_text::layout_inputs();
    let kept = LAST.with_borrow(|last| last.as_ref().filter(|(i, text, _)| *i == inputs && text == t).map(|(_, _, boxes)| boxes.clone()));
    if let Some(boxes) = kept {
        return boxes;
    }
    let db = vectorcraft_text::FontDb::global();
    let layout = vectorcraft_text::shared_layout(t).unwrap_or_else(|| Arc::new(vectorcraft_text::layout(db, t)));
    let paint = |run: usize| t.runs.get(run).map_or(0.0, |r| r.style.stroke_outset().max(r.style.fill.contour_outset()));
    let mut boxes = layout.ink_boxes(paint);
    let bars = vectorcraft_text::decorations(&layout, db, t);
    boxes.extend(bars.into_iter().map(|(run, bar)| bar.bounding_box().inflate(paint(run), paint(run))));
    // Boxes measured while the fonts changed, as when the layout loads one, are not kept.
    if vectorcraft_text::layout_inputs() == inputs {
        LAST.set(Some((inputs, t.clone(), boxes.clone())));
    }
    boxes
}

/// The visual bounds of `n` as drawn after geometry effects, 3D projection and stroke trimming.
/// When the art needs no evaluation, use [`Node::visual_bounds_with`].
pub fn visual_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    Drawn::new(symbols).visual_bounds(n)
}

/// [`visual_bounds`] of `n` in the frame `a` maps document coordinates to.
pub fn bounds_in(symbols: &SymbolBoxes, n: &Node, a: Affine) -> Option<Rect> {
    Drawn::new(symbols).bounds_in(n, a)
}

/// `n` as plain art with the geometry effects in it applied, at every depth, symbol instances
/// measured by `symbols`, for clicks and marquees. Raster effects stay on the art. A group, layer or
/// intertwine without a clip is rebuilt with the drawn art of each member that has one. A clip group
/// or layer becomes a group of its clipping path without strokes and the drawn art of the path's
/// strokes, when they have one. 3D effects stay on the art unprojected, so each object in it keeps
/// its own id. Strokes stay as strokes for hit testing. `None` when no geometry effect in `n`
/// changes what it draws.
pub fn drawn_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    Drawn::without_3d(symbols).drawn_art(n)
}

/// Like [`drawn_art`], evaluating members when needed for a container's own effects, live objects
/// or symbols. Other member evaluation and clipping regions are left to the caller.
pub fn drawn_own_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    Drawn::without_3d(symbols).own_art(n).map(|(art, _)| art)
}

/// Whether `n` is measured by art of its own with Use Preview Bounds, or an object in it is: a
/// geometry or 3D effect or stroke trimming can change what it draws. A symbol instance in `n`
/// counts when its placed art can have any of those changes.
pub fn draws_geometry(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, false, drawn.trim)
}

/// Whether a resize with Use Preview Bounds must measure the art at each trial scale.
pub fn draws_geometry_for_resize(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, true, drawn.trim) || drawn.has_raster_reach(n)
}

/// Whether `n` is visible and, when it is a group, layer or other container, holds a visible member
/// that does. The raster effects of a container whose members are all hidden are not measured.
fn shows_member(n: &Node) -> bool {
    n.visible && n.children().is_none_or(|ch| ch.iter().any(|c| shows_member(c)))
}

/// Whether `fx` can paint past what it paints around: not Inner Glow or Feather, which paint
/// inside it, nor a Drop Shadow or Outer Glow at 0% opacity, which paints nothing.
fn reaches(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::InnerGlow { .. } | RasterFx::Feather { .. } => false,
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } => *opacity > 0.0,
        _ => true,
    }
}

/// Whether `fx` paints only where its input has pixels: a shadow, glow, blur or Feather, a
/// Rasterize without a white background, or a pixel filter other than an SVG filter.
fn needs_paint(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::DropShadow { .. }
        | RasterFx::OuterGlow { .. }
        | RasterFx::GaussianBlur { .. }
        | RasterFx::InnerGlow { .. }
        | RasterFx::Feather { .. } => true,
        RasterFx::Rasterize(z) => !z.white,
        RasterFx::Pixel(px) => px.needs_paint(),
    }
}

/// The visible raster effects `n` paints with: for each fill and stroke that paints and has any,
/// its index and its own effects, following `n`'s Transform effects ([`item_effects_in`]); and
/// `n`'s own.
struct OwnRaster {
    items: Vec<(usize, Vec<RasterFx>)>,
    object: Vec<RasterFx>,
}

impl OwnRaster {
    fn iter(&self) -> impl Iterator<Item = &RasterFx> {
        self.items.iter().flat_map(|(_, fx)| fx).chain(&self.object)
    }
}

/// The visible raster effects of `item`, a fill or stroke of `n`, as they are drawn: following its
/// own Transform effects and `n`'s.
fn item_raster(n: &Node, item: &AppearanceItem) -> Vec<RasterFx> {
    raster_effects_of(&item_effects_in(&n.appearance.effects, item.effects(), n.id.0), n.id.0)
}

/// See [`OwnRaster`].
fn own_raster(n: &Node) -> OwnRaster {
    let items = n
        .appearance
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| paints(i))
        .map(|(j, i)| (j, i, item_raster(n, i)))
        // A fill or stroke at 0% opacity gives shadows, glows, blurs and pixel filters nothing to
        // work on; a white Rasterize and an SVG filter can still paint.
        .filter(|(_, i, fx)| i.opacity() > 0.0 || !fx.iter().all(needs_paint))
        .filter(|(_, _, fx)| fx.iter().any(reaches))
        .map(|(j, _, fx)| (j, fx))
        .collect();
    OwnRaster { items, object: raster_effects_of(&n.appearance.effects, n.id.0) }
}

/// The non-container `n` with only the fill or stroke whose raster effects are being measured.
fn with_item_alone(n: &Node, item: &AppearanceItem) -> Node {
    let mut alone = n.clone();
    alone.appearance.items = vec![item.clone()];
    alone.appearance.contents_index = None;
    alone
}

/// Whether one of the Rasterize effects the renderer draws in `fx` has Create Clipping Mask on.
fn has_raster_clip(fx: &[RasterFx]) -> bool {
    drawn_rasterize(fx).iter().any(|fx| matches!(fx, RasterFx::Rasterize(z) if z.clipping_mask))
}

/// Whether measuring `fx` needs [`RasterBounds::extent`]: one of the effects the renderer draws can
/// paint where its input has no pixels, as a Rasterize on white paints its whole image, or is a
/// Radial Blur, whose center and reach follow the size of that area.
fn needs_extent(fx: &[RasterFx]) -> bool {
    drawn_rasterize(fx).iter().any(|fx| !needs_paint(fx) || matches!(fx, RasterFx::Pixel(PixelFx::RadialBlur { .. })))
}

/// Whether measuring `fx` in the frame `a` needs the paint's box on the document's grid: `a` is not
/// the identity, and a drawn Rasterize makes an image that is not clipped to an outline (`clipped`
/// says whether an outline is known) or an SVG filter paints in an area of the page.
fn needs_raster_page(fx: &[RasterFx], a: Affine, clipped: bool) -> bool {
    a != Affine::IDENTITY
        && drawn_rasterize(fx).iter().any(|fx| match fx {
            RasterFx::Rasterize(z) => !z.clipping_mask || !clipped,
            RasterFx::Pixel(px) => !px.needs_paint(),
            _ => false,
        })
}

/// The box of outline `g` in the frame `a` and, with `with_page`, on the document's grid.
fn outline_bounds(g: &BezPath, a: Affine, with_page: bool) -> RasterBounds {
    let mut outline = g.clone();
    outline.apply_affine(a);
    RasterBounds { frame: outline.bounding_box(), page: with_page.then(|| g.bounding_box()), extent: None, empty: !encloses_area(g) }
}

/// The part of `r` inside `clip`, `None` when they do not overlap.
fn overlap(r: Rect, clip: Rect) -> Option<Rect> {
    (r.x0 <= clip.x1 && clip.x0 <= r.x1 && r.y0 <= clip.y1 && clip.y0 <= r.y1).then(|| r.intersect(clip))
}

/// Whether filling `g` covers any area: some subpath has a point off the line through the others.
/// A straight open path fills nothing.
fn encloses_area(g: &BezPath) -> bool {
    let mut subpath: Vec<Point> = Vec::new();
    for el in g.elements().iter().chain([&PathEl::MoveTo(Point::ZERO)]) {
        match *el {
            PathEl::MoveTo(p) => {
                if !collinear(&subpath) {
                    return true;
                }
                subpath.clear();
                subpath.push(p);
            }
            PathEl::LineTo(p) => subpath.push(p),
            PathEl::QuadTo(p, q) => subpath.extend([p, q]),
            PathEl::CurveTo(p, q, r) => subpath.extend([p, q, r]),
            PathEl::ClosePath => {}
        }
    }
    false
}

/// Whether `points` lie on one line.
fn collinear(points: &[Point]) -> bool {
    let Some(&o) = points.first() else { return true };
    let far = points.iter().map(|p| *p - o).fold(Vec2::ZERO, |f, d| if d.hypot2() > f.hypot2() { d } else { f });
    let len = far.hypot();
    !len.is_normal() || points.iter().all(|p| far.cross(*p - o).abs() <= 1e-9 * len * len)
}

/// The filled area of a clip group's clipping path in the measurement frame.
struct ClipRegion {
    bounds: Rect,
    rule: FillRule,
    /// The edges of the outline, each subpath closed, with curves as lines at most
    /// [`Self::FLATNESS`] from them. `None` for more than [`Self::MAX_EDGES`].
    edges: Option<Vec<Line>>,
    /// How many more edges can be compared with the boxes of members ([`Self::MAX_EDGES`]).
    left: Cell<usize>,
}

impl ClipRegion {
    const FLATNESS: f64 = 1e-3;

    /// Most edges an outline can have, and most that one group compares with the boxes of its
    /// members. Past it, a member is cut by the box of the region.
    const MAX_EDGES: usize = 1 << 20;

    /// The area `outline` fills by `rule` in the frame `a`, `None` when it fills nothing.
    fn new(outline: &BezPath, rule: FillRule, a: Affine) -> Option<Self> {
        if !encloses_area(outline) {
            return None;
        }
        let mut outline = outline.clone();
        outline.apply_affine(a);
        Some(Self { bounds: outline.bounding_box(), rule, edges: Self::edges(&outline), left: Cell::new(Self::MAX_EDGES) })
    }

    /// The edges of `outline`, `None` as soon as there are more than [`Self::MAX_EDGES`].
    fn edges(outline: &BezPath) -> Option<Vec<Line>> {
        let mut edges = Vec::new();
        let (mut start, mut at) = (Point::ZERO, Point::ZERO);
        // A subpath that ends where it starts needs no closing edge, and before the first subpath
        // there is nothing to close.
        let close = |at: Point, start: Point| (at != start).then(|| Line::new(at, start));
        // The last one closes the last subpath.
        for el in outline.iter().chain([PathEl::ClosePath]) {
            match el {
                PathEl::MoveTo(p) => {
                    edges.extend(close(at, start));
                    (start, at) = (p, p);
                }
                PathEl::ClosePath => {
                    edges.extend(close(at, start));
                    at = start;
                }
                _ => craft_geom::flatten([PathEl::MoveTo(at), el], Self::FLATNESS, |cut| {
                    if let PathEl::LineTo(p) = cut {
                        edges.push(Line::new(at, p));
                        at = p;
                    }
                }),
            }
            if edges.len() > Self::MAX_EDGES {
                return None;
            }
        }
        Some(edges)
    }

    /// The box of the part of the region inside `r`, `None` when the region shows nothing of `r`.
    /// Past [`Self::MAX_EDGES`] it calls `limited` and gives the part of `r` in the region's box.
    fn shown(&self, r: Rect, limited: impl Fn()) -> Option<Rect> {
        let part = overlap(r, self.bounds)?;
        if part == self.bounds {
            return Some(part);
        }
        let Some((edges, left)) = self.edges.as_deref().and_then(|e| Some((e, self.left.get().checked_sub(e.len())?))) else {
            limited();
            return Some(part);
        };
        self.left.set(left);
        // The part's box is spanned by the edges inside `r` and the corners of `r` inside the region.
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from);
        let corners = corners.into_iter().filter(|p| self.contains(edges, *p)).map(|p| Rect::from_points(p, p));
        let cut = edges.iter().filter_map(|l| line_box_in(*l, r)).chain(corners).reduce(|x, y| x.union(y))?;
        // A region that only touches `r` shows nothing of it.
        if cut.width() <= craft_geom::EPS && r.width() > craft_geom::EPS || cut.height() <= craft_geom::EPS && r.height() > craft_geom::EPS {
            return None;
        }
        // Sides moved by no more than the flattening stay where the region's own box has them.
        let side = |cut: f64, part: f64| if (cut - part).abs() <= 2.0 * Self::FLATNESS { part } else { cut };
        Some(Rect::new(side(cut.x0, part.x0), side(cut.y0, part.y0), side(cut.x1, part.x1), side(cut.y1, part.y1)))
    }

    fn contains(&self, edges: &[Line], p: Point) -> bool {
        let winding: i32 = edges
            .iter()
            .filter(|l| (l.p0.y <= p.y) != (l.p1.y <= p.y))
            .map(|l| {
                let down = l.p1.y > l.p0.y;
                let right = (l.p1 - l.p0).cross(p - l.p0) < 0.0;
                if right == down { if down { 1 } else { -1 } } else { 0 }
            })
            .sum();
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }
}

/// The box of the part of `l` inside `r`.
fn line_box_in(l: Line, r: Rect) -> Option<Rect> {
    let d = l.p1 - l.p0;
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (at, d, low, high) in [(l.p0.x, d.x, r.x0, r.x1), (l.p0.y, d.y, r.y0, r.y1)] {
        if d == 0.0 {
            if at < low || at > high {
                return None;
            }
        } else {
            let (s, t) = ((low - at) / d, (high - at) / d);
            (from, to) = (from.max(s.min(t)), to.min(s.max(t)));
        }
    }
    (from <= to).then(|| Rect::from_points(l.p0 + d * from, l.p0 + d * to))
}

/// The paint in the measurement frame and, when Rasterize needs it, on the document's pixel grid.
/// `empty` when nothing is painted: a Rasterize with Create Clipping Mask cut the paint to an
/// outline that fills nothing. The boxes of empty paint still give the area a later Rasterize
/// makes its image over.
///
/// `extent` is the area, on the document's grid, that the renderer makes a Rasterize image over: the
/// box the stack started from, grown evenly on every side by each effect so far, whatever a Create
/// Clipping Mask cut off. It can be larger than the paint (a shadow to one side gives room on all
/// four) and is known when one of the effects needs it ([`needs_extent`]).
#[derive(Clone, Copy)]
struct RasterBounds {
    frame: Rect,
    page: Option<Rect>,
    extent: Option<Rect>,
    empty: bool,
}

impl RasterBounds {
    /// The paint a raster stack starts from: its box in the frame `a` and on the document's grid, and
    /// the area the renderer gives it. `None` for no paint and no area.
    fn painted(frame: Option<Rect>, page: Option<Rect>, extent: Option<Rect>, a: Affine) -> Option<Self> {
        match (frame, extent) {
            (Some(frame), _) => Some(Self { frame, page, extent, empty: false }),
            (None, Some(e)) => Some(Self { frame: a.transform_rect_bbox(e), page: Some(e), extent, empty: true }),
            (None, None) => None,
        }
    }

    /// The part of these boxes inside `clip`.
    fn cut(self, clip: Self) -> Self {
        Self {
            frame: self.frame.intersect(clip.frame),
            page: self.page.zip(clip.page).map(|(r, g)| r.intersect(g)),
            extent: self.extent,
            empty: self.empty || clip.empty,
        }
    }

    /// The box of the paint in the measurement frame, `None` when nothing is painted.
    fn reach(self) -> Option<Rect> {
        (!self.empty).then_some(self.frame)
    }

    /// Both boxes together, or the painted one when only one paints. The grid box is kept only
    /// when both have one.
    fn union(self, other: Self) -> Self {
        match (self.empty, other.empty) {
            (false, true) => self,
            (true, false) => other,
            _ => Self {
                frame: self.frame.union(other.frame),
                page: self.page.zip(other.page).map(|(a, b)| a.union(b)),
                extent: self.extent.zip(other.extent).map(|(a, b)| a.union(b)),
                empty: self.empty,
            },
        }
    }

    /// These boxes grown by what `fx` paints past them. A Rasterize makes its image on the document's
    /// grid at `ppi`: on white over the whole [`Self::extent`], else over the paint. With Create
    /// Clipping Mask it paints only inside `clip`. Empty paint stays empty through an effect that
    /// paints only where its input has pixels.
    fn spread(self, fx: &RasterFx, clip: Option<Self>, a: Affine, ppi: f64) -> Self {
        let empty = self.empty && needs_paint(fx);
        let extent = self.grown_extent(fx, ppi);
        if let RasterFx::Rasterize(z) = fx {
            let clip = clip.filter(|_| z.clipping_mask);
            if let Some(clip) = clip
                && !z.white
            {
                return Self { extent, ..self.cut(clip) };
            }
            let image = |r| z.at_document_ppi(ppi).image(r, 72.0 / ppi);
            let page = extent.filter(|_| z.white).or_else(|| self.page.map(image));
            let whole = Self { frame: page.map_or_else(|| image(self.frame), |p| a.transform_rect_bbox(p)), page, extent, empty };
            return clip.map_or(whole, |clip| whole.cut(clip));
        }
        if let (RasterFx::Pixel(px), Some(input), Some(area)) = (fx, self.extent, extent) {
            let page = self.page.unwrap_or(self.frame);
            if px.needs_paint() {
                // A reach that follows the size of the input takes the renderer's area for it.
                let grow = |r, a| grown_in(r, px.outset(input), a);
                return Self { frame: grow(self.frame, a), page: self.page.map(|p| grow(p, Affine::IDENTITY)), extent, empty };
            }
            // An SVG filter can paint anywhere in its area.
            let whole = page.union(area);
            let frame = if a == Affine::IDENTITY {
                whole
            } else {
                // The frame's box grows by what the turned room on the page's four sides spans in it.
                let room = Rect::new(whole.x0 - page.x0, whole.y0 - page.y0, whole.x1 - page.x1, whole.y1 - page.y1);
                let room = a.with_translation(Vec2::ZERO).transform_rect_bbox(room);
                let f = self.frame;
                Rect::new(f.x0 + room.x0, f.y0 + room.y0, f.x1 + room.x1, f.y1 + room.y1).intersect(a.transform_rect_bbox(whole))
            };
            return Self { frame, page: self.page.map(|_| whole), extent, empty };
        }
        Self { frame: spread_in(fx, self.frame, a), page: self.page.map(|p| spread_in(fx, p, Affine::IDENTITY)), extent, empty }
    }

    /// [`Self::extent`] after `fx`.
    fn grown_extent(self, fx: &RasterFx, ppi: f64) -> Option<Rect> {
        self.extent.map(|e| fx.at_document_ppi(ppi).spread(e, 72.0 / ppi))
    }
}

/// The paint of one raster stack. Rasterize can clip the incoming paint to the original outline.
fn spread_stack(fx: &[RasterFx], r: RasterBounds, clip: Option<RasterBounds>, a: Affine, ppi: f64) -> RasterBounds {
    spread_stack_and_clip(fx, r, clip, a, ppi).0
}

/// [`spread_stack`], and the outline a later Create Clipping Mask clips to: after a Rasterize on
/// white without one, its image.
fn spread_stack_and_clip(fx: &[RasterFx], r: RasterBounds, clip: Option<RasterBounds>, a: Affine, ppi: f64) -> (RasterBounds, Option<RasterBounds>) {
    let fx = &*drawn_rasterize(fx);
    let changes_content =
        |fx: &RasterFx| matches!(fx, RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } | RasterFx::Pixel(_) | RasterFx::Rasterize(_));
    if let Some(at) = fx.iter().rposition(|fx| matches!(fx, RasterFx::Rasterize(_))) {
        let paints_around = fx.get(at + 1..).is_some_and(|rest| rest.iter().any(|fx| !changes_content(fx)));
        let split = if paints_around { Some(at + 1) } else { (at > 0).then_some(at) };
        if let Some((before, after)) = split.and_then(|split| Some((fx.get(..split)?, fx.get(split..)?))) {
            let (inner, clip) = spread_stack_and_clip(before, r, clip, a, ppi);
            return spread_stack_and_clip(after, inner, clip, a, ppi);
        }
    }
    let below = fx.iter().filter(|fx| fx.is_below() && reaches(fx));
    let (content, later_clip) = fx.iter().filter(|fx| changes_content(fx)).fold((r, clip), |(s, clip), fx| {
        let next = s.spread(fx, clip, a, ppi);
        let image_clips = matches!(fx, RasterFx::Rasterize(z) if z.white && !z.clipping_mask);
        (next, if image_clips { Some(next) } else { clip })
    });
    let drawn = below.fold(None, |s, fx| Some(s.unwrap_or(r).spread(fx, clip, a, ppi))).map_or(content, |b| b.union(content));
    // Each effect in turn gives the next ones more room, whichever of them it paints around.
    let extent = fx.iter().fold(r, |s, fx| RasterBounds { extent: s.grown_extent(fx, ppi), ..s }).extent;
    (RasterBounds { extent, ..drawn }, later_clip)
}

/// `r`, a box in the frame `a` maps document coordinates to, grown by the document distance `d`.
fn grown_in(r: Rect, d: f64, a: Affine) -> Rect {
    let [p, q, s, t, _, _] = a.as_coeffs();
    // A distance `d` in the document spans these widths along the frame's axes.
    r.inflate(d * p.hypot(s), d * q.hypot(t))
}

/// The reach of a raster effect in the measurement frame. Rasterize is handled by
/// [`RasterBounds::spread`].
fn spread_in(fx: &RasterFx, r: Rect, a: Affine) -> Rect {
    let [p, q, s, t, _, _] = a.as_coeffs();
    let linear = [p, q, s, t] == [1.0, 0.0, 0.0, 1.0];
    let grow = |r: Rect, d: f64| grown_in(r, d, a);
    match fx {
        RasterFx::DropShadow { dx, dy, blur, .. } => r.union(grow(r + Vec2::new(p * dx + s * dy, q * dx + t * dy), *blur)),
        RasterFx::OuterGlow { blur, .. } => grow(r, *blur),
        RasterFx::GaussianBlur { radius, .. } => grow(r, *radius),
        RasterFx::InnerGlow { .. } | RasterFx::Feather { .. } | RasterFx::Rasterize(_) => r,
        RasterFx::Pixel(px) => {
            let in_doc = if linear { r } else { a.inverse().transform_rect_bbox(r) };
            grow(r, px.outset(in_doc))
        }
    }
}

/// How far `outer` goes past `b` on its farthest side, at least 0.
fn farthest_side(outer: Rect, b: Rect) -> f64 {
    [b.x0 - outer.x0, b.y0 - outer.y0, outer.x1 - b.x1, outer.y1 - b.y1].into_iter().fold(0.0, f64::max)
}

/// What an object paints in the measurement frame ([`Drawn::paint`]).
#[derive(Clone, Copy, Default)]
struct Painted {
    bounds: Option<Rect>,
    /// Whether a raster effect in the object had a part in it.
    raster: bool,
}

impl Painted {
    fn add(&mut self, other: Self) {
        self.bounds = union_opt(self.bounds, other.bounds);
        self.raster |= other.raster;
    }
}

/// The checks cached for each symbol during a measurement.
enum SymbolCheck {
    /// Whether the placed art needs evaluation with trimming on.
    Draws,
    /// Whether the placed art needs evaluation even with trimming off.
    Effects,
    /// Whether live content has a stroked curve.
    LiveCurves,
    /// Whether an envelope can bend any stroked segment in its content.
    LiveLines,
    /// Whether a raster effect can paint past the art.
    RasterReach,
    /// Whether a raster effect paints on the page's pixel grid or in an area of the page.
    PagePaint,
}

/// What is measured of the art that a symbol instance places ([`Drawn::measure_symbol_art`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum SymbolPass {
    /// [`Drawn::paint`] without the objects that have no raster effects in them.
    Paint,
    /// All of [`Drawn::paint`].
    WholePaint,
    /// [`Drawn::raster_extent`].
    Extent,
}

/// A symbol's name, and the scale and turn of an instance and of the measurement frame.
type SymbolPaintKey = (String, [u64; 8]);

/// The measurements of art that a symbol instance places alike for a [`SymbolPaintKey`].
#[derive(Clone, Copy, Default)]
struct SymbolPaint {
    /// Results indexed by [`SymbolPass`].
    passes: [Option<Painted>; 3],
    /// The most instances that one of the passes counted ([`InstanceCount::counted`]).
    counted: usize,
}

/// The count of the instances measured by their art.
#[derive(Clone, Copy)]
struct InstanceCount {
    /// How many more instances can be measured in the current object ([`MAX_INSTANCES`]).
    left: usize,
    /// How many of the next instances an earlier pass over the same art counted.
    paid: usize,
    /// The instances measured in the current pass over the art of a [`SymbolPaintKey`], without those
    /// measured under another key.
    counted: usize,
}

impl InstanceCount {
    const FULL: Self = Self { left: MAX_INSTANCES, paid: 0, counted: 0 };
}

/// A path whose Rasterize image Transform effects place ([`Drawn::raster_stage`]).
struct RasterStage {
    /// The path without those Transform effects: what the image is made of.
    node: Arc<Node>,
    /// The places of the image.
    maps: Vec<Affine>,
}

/// What the places of a Rasterize image share of one node drawn in each of them ([`Drawn::placing`]).
/// None of it depends on the place. It holds the node, so no other node takes its address.
struct PlacedNode {
    node: Arc<Node>,
    /// Its [`placed_image_group`].
    group: OnceCell<Option<Arc<Node>>>,
    /// Its [`Drawn::raster_stage`].
    stage: OnceCell<Option<Rc<RasterStage>>>,
    /// Its [`Drawn::drawn_art`].
    art: OnceCell<Option<Arc<Node>>>,
    /// Its art with the copies that carry raster effects of their own ([`outer_effects`]). In several
    /// places, that is the member of the group of a path with a linked opacity mask: the member is
    /// without the mask that keeps the path's copies from carrying them.
    copied: OnceCell<Option<Arc<Node>>>,
    /// [`RasterBounds::page`] of what its own raster stack paints around.
    page: OnceCell<Option<Rect>>,
    /// Its [`Drawn::raster_extent`].
    extent: OnceCell<Option<Rect>>,
    /// The outline its own raster stack clips to ([`Drawn::raster_clip`]).
    clip: OnceCell<Option<BezPath>>,
    /// Its [`Drawn::ran`].
    ran: OnceCell<Option<Arc<Node>>>,
    /// Its copies with some of its fills and strokes ([`Drawn::with_items`]).
    items: RefCell<HashMap<Items, Arc<Node>>>,
    /// Whether it is itself such a copy, whose art and outline are kept up to [`MAX_KEPT_BYTES`].
    limited: bool,
}

/// Which fills and strokes a copy of an object has ([`Drawn::with_items`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Items {
    /// The one at this index ([`with_item_alone`]).
    One(usize),
    /// Those that paint and are not at 0% opacity.
    Shown,
}

/// The most heap, estimated ([`Node::held_bytes`]), that the copies of objects with some of their
/// fills and strokes, their art and their outlines take at a time while the places of an image share
/// them. Past it, each place makes its own again.
const MAX_KEPT_BYTES: usize = 128 << 20;

impl PlacedNode {
    fn of(node: Arc<Node>) -> Self {
        Self {
            node,
            group: OnceCell::new(),
            stage: OnceCell::new(),
            art: OnceCell::new(),
            copied: OnceCell::new(),
            page: OnceCell::new(),
            extent: OnceCell::new(),
            clip: OnceCell::new(),
            ran: OnceCell::new(),
            items: RefCell::default(),
            limited: false,
        }
    }
}

/// One measurement: cached checks for symbol art, and how many more instances can be measured
/// by their art in the current object.
/// For [`drawn_art`], both 3D projection and stroke conversion are off.
struct Drawn<'s, 'd> {
    symbols: &'s SymbolBoxes<'d>,
    /// Results indexed by `SymbolCheck` for each symbol name.
    symbol_checks: RefCell<HashMap<String, [Option<bool>; 6]>>,
    /// What the art of a symbol paints, with the instance and the frame at the origin
    /// ([`Self::measure_symbol_art`]).
    symbol_paint: RefCell<HashMap<SymbolPaintKey, SymbolPaint>>,
    /// The [`Self::member_extent`] of each instance in the symbol art being measured, by all of its
    /// values: art with hidden members is measured twice ([`Self::symbol_art_extent`]).
    nested_extents: RefCell<HashMap<String, Option<Rect>>>,
    instances: Cell<InstanceCount>,
    /// Whether an instance was refused because none were left.
    ran_out: Cell<bool>,
    /// Whether [`Self::raster_extent`] is measuring the art that a symbol instance places.
    in_symbol_art: Cell<bool>,
    /// What the places of the image being measured share, by the address of the node it is about
    /// ([`Self::placing`]). Empty outside a placed image.
    placed: RefCell<HashMap<*const Node, Rc<PlacedNode>>>,
    /// The bytes held of [`MAX_KEPT_BYTES`].
    kept: Cell<usize>,
    three_d: bool,
    /// Whether to measure strokes that lose lobes by their outlines.
    trim: bool,
}

impl<'s, 'd> Drawn<'s, 'd> {
    fn new(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn {
            symbols,
            symbol_checks: RefCell::default(),
            symbol_paint: RefCell::default(),
            nested_extents: RefCell::default(),
            instances: Cell::new(InstanceCount::FULL),
            ran_out: Cell::new(false),
            in_symbol_art: Cell::new(false),
            placed: RefCell::default(),
            kept: Cell::new(0),
            three_d: true,
            trim: stroke::trims_inner_lobes(),
        }
    }

    /// Plain art for clicks and marquees ([`drawn_art`]), with 3D and strokes left in place.
    fn without_3d(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn { three_d: false, trim: false, ..Self::new(symbols) }
    }

    /// Whether `n` has a 3D effect of its own that this measurement projects.
    fn projects(&self, n: &Node) -> bool {
        self.three_d && (has_revolve(n) || has_solid(n))
    }

    /// Sets the count of instances left back to [`MAX_INSTANCES`], for the next object.
    fn next(&self) -> &Self {
        self.instances.set(InstanceCount::FULL);
        self
    }

    /// `pass`, which measures an object once more, with an allowance of [`MAX_INSTANCES`] of its own.
    fn apart<T>(&self, pass: impl FnOnce() -> T) -> T {
        let (instances, ran_out) = (self.instances.replace(InstanceCount::FULL), self.ran_out.get());
        let out = pass();
        self.instances.set(instances);
        // The pass runs out at the same instance wherever the object is measured.
        self.ran_out.set(ran_out);
        out
    }

    /// `pass`, which measures `node` in one or more places, with what is made of `node` the same way
    /// in each place kept until `pass` ends. A `node` made for the places around it is kept as long as
    /// they are.
    fn placing<T>(&self, node: &Arc<Node>, pass: impl FnOnce() -> T) -> T {
        if self.shared(node).is_some() {
            return pass();
        }
        // What the places around these keep counts on.
        let (around, kept) = (self.placed.take(), self.kept.get());
        self.share(node);
        let out = pass();
        self.placed.replace(around);
        self.kept.set(kept);
        out
    }

    /// Keep what is made of `node`, and of the first member of a group (the path whose image a
    /// [`placed_image_group`] places), until the measurement of the places ends.
    fn share(&self, node: &Arc<Node>) {
        let first = node.children().and_then(|c| c.first());
        let mut placed = self.placed.borrow_mut();
        for n in std::iter::once(node).chain(first) {
            placed.entry(Arc::as_ptr(n)).or_insert_with(|| Rc::new(PlacedNode::of(n.clone())));
        }
    }

    /// What the places being measured share of `n`, matched by identity. `None` for a node that is not
    /// kept.
    fn shared(&self, n: &Node) -> Option<Rc<PlacedNode>> {
        #[cfg(test)]
        if PLACES_ALONE.get() {
            return None;
        }
        self.placed.borrow().get(&std::ptr::from_ref(n)).filter(|p| std::ptr::eq(&*p.node, n)).cloned()
    }

    /// What `make` makes of `n`, made once for the places that share `n` and kept in `part`. `make`
    /// gives the same in each place.
    fn once<T: Clone>(&self, n: &Node, part: fn(&PlacedNode) -> &OnceCell<T>, make: impl FnOnce() -> T) -> T {
        match self.shared(n) {
            Some(shared) => part(&shared).get_or_init(make).clone(),
            None => make(),
        }
    }

    /// As [`Self::once`] for art, which is shared as well when `n` is.
    fn art_once(&self, n: &Node, part: fn(&PlacedNode) -> &OnceCell<Option<Arc<Node>>>, make: impl FnOnce() -> Option<Node>) -> Option<Arc<Node>> {
        let shared = self.shared(n).is_some();
        self.once(n, part, || {
            let art = Arc::new(make()?);
            if shared {
                self.share(&art);
            }
            Some(art)
        })
    }

    /// The [`placed_image_group`] of `n`.
    fn placed_group(&self, n: &Node) -> Option<Arc<Node>> {
        self.art_once(
            n,
            |p| &p.group,
            || {
                let group = placed_image_group(n)?;
                #[cfg(test)]
                GROUPS_MADE.set(GROUPS_MADE.get() + 1);
                Some(group)
            },
        )
    }

    /// Whether `bytes` more stay within [`MAX_KEPT_BYTES`], and counts them if so.
    fn keeps(&self, bytes: usize) -> bool {
        let kept = self.kept.get().saturating_add(bytes);
        let fits = kept <= MAX_KEPT_BYTES;
        if fits {
            self.kept.set(kept);
        }
        fits
    }

    /// As [`Self::once`] for something that takes `size` bytes, as many as the art of `n`: made of a
    /// copy with some of an object's fills and strokes, it is kept only within [`MAX_KEPT_BYTES`].
    fn once_within_limit<T: Clone>(
        &self,
        n: &Node,
        part: fn(&PlacedNode) -> &OnceCell<T>,
        size: impl FnOnce(&T) -> usize,
        make: impl FnOnce() -> T,
    ) -> T {
        let Some(shared) = self.shared(n).filter(|p| p.limited) else { return self.once(n, part, make) };
        if let Some(kept) = part(&shared).get() {
            return kept.clone();
        }
        let made = make();
        if self.keeps(size(&made)) {
            part(&shared).get_or_init(|| made.clone());
        }
        made
    }

    /// The copy of `n` with only `items` of its fills and strokes, which `make` makes: once for the
    /// places that share `n`, within [`MAX_KEPT_BYTES`]. They then share what is made of the copy.
    fn with_items(&self, n: &Node, items: Items, make: impl FnOnce() -> Node) -> Arc<Node> {
        let shared = self.shared(n);
        if let Some(kept) = shared.as_ref().and_then(|p| p.items.borrow().get(&items).cloned()) {
            return kept;
        }
        let copy = Arc::new(make());
        if let Some(shared) = shared
            && self.keeps(copy.held_bytes())
        {
            let placed = PlacedNode { limited: true, ..PlacedNode::of(copy.clone()) };
            self.placed.borrow_mut().insert(Arc::as_ptr(&copy), Rc::new(placed));
            shared.items.borrow_mut().insert(items, copy.clone());
        }
        copy
    }

    /// The [`Self::drawn_art`] of `n`, for its boxes.
    fn art_of(&self, n: &Node) -> Option<Arc<Node>> {
        let size = |art: &Option<Arc<Node>>| art.as_ref().map_or(0, |art| art.held_bytes());
        self.once_within_limit(n, |p| &p.art, size, || self.drawn_art(n).map(Arc::new))
    }

    /// The box on the page of `alone`, a copy of an object with one of its fills and strokes.
    fn item_box(&self, alone: &Node) -> Option<Rect> {
        self.once(alone, |p| &p.page, || self.visual_bounds(alone))
    }

    /// `n` with the Transform effects that its geometry passes left out (past the budget) hidden, in
    /// its own list and in its fills' and strokes' ([`crate::Carry::hide_skipped`]): its raster effects
    /// are drawn from these lists. `None` when they are those of `n`: no Transform effect was left out,
    /// or `n` has no raster effect, is not a path or compound path, or is drawn through other art.
    fn ran(&self, n: &Node) -> Option<Arc<Node>> {
        let transforms = |fx: &[Effect]| fx.iter().any(|e| e.visible && e.id == "distort.transform");
        let rasters = |fx: &[Effect]| fx.iter().any(|e| e.visible && crate::is_raster(&e.id));
        let any = |has: &dyn Fn(&[Effect]) -> bool| has(&n.appearance.effects) || n.appearance.items.iter().any(|i| has(i.effects()));
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            || !any(&transforms)
            || !any(&rasters)
            || crate::has_painted_effects(n)
            || has_revolve(n)
            || has_solid(n)
        {
            return None;
        }
        self.once(
            n,
            |p| &p.ran,
            || {
                let (path, _) = leaf_geometry(n)?;
                let ctx = GeomContext { doc: Some(self.symbols.document()), ..GeomContext::of(n) };
                let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
                let ctx = ctx.after(&carry);
                let mut out = Cow::Borrowed(n);
                if carry.skipped() {
                    carry.hide_skipped(&mut out.to_mut().appearance.effects);
                }
                for (j, item) in n.appearance.items.iter().enumerate() {
                    let Some(b) = g.bounds().filter(|_| transforms(item.effects())) else { continue };
                    let (_, carry) = apply_geometry_carrying(item.effects(), &g, b, &ctx.item(item));
                    if carry.skipped()
                        && let Some(item) = out.to_mut().appearance.items.get_mut(j)
                    {
                        carry.hide_skipped(item.effects_mut());
                    }
                }
                match out {
                    Cow::Owned(ran) => Some(Arc::new(ran)),
                    Cow::Borrowed(_) => None,
                }
            },
        )
    }

    fn charge_instance(&self) -> Option<()> {
        let InstanceCount { left, paid, counted } = self.instances.get();
        let (left, paid) = match paid.checked_sub(1) {
            Some(paid) => (Some(left), paid),
            None => (left.checked_sub(1), 0),
        };
        let Some(left) = left else {
            self.symbols.mark_preview_work_limit();
            self.ran_out.set(true);
            return None;
        };
        self.instances.set(InstanceCount { left, paid, counted: counted + 1 });
        Some(())
    }

    /// See [`visual_bounds`].
    fn visual_bounds(&self, n: &Node) -> Option<Rect> {
        match self.art_of(n) {
            Some(art) => art.visual_bounds_with(self.symbols),
            None => n.visual_bounds_with(self.symbols),
        }
    }

    /// `r`, the box of `n` in the frame `a` maps document coordinates to, grown by what the raster
    /// effects in `n` paint past it ([`Self::paint`]). `measure` gives the box of a member of `n`
    /// without that reach.
    fn with_raster_reach(&self, n: &Node, a: Affine, r: Option<Rect>, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        let paint = self.apart(|| self.paint(n, a, &mut || r, measure, false));
        union_opt(r, paint.bounds.filter(|_| paint.raster))
    }

    /// What `n` (its box without raster effects is `own_box`) and the raster effects in it paint
    /// ([`spread_stack`]). Container evaluation places the appearance rows and copies before their
    /// effects are measured. Without `whole`, objects that have no raster effects in them are left
    /// out: the caller adds their editing boxes. An object's own raster effects paint around the
    /// whole paint, without members and appearance rows that paint nothing.
    fn paint(&self, n: &Node, a: Affine, own_box: &mut dyn FnMut() -> Option<Rect>, measure: &dyn Fn(&Node) -> Option<Rect>, whole: bool) -> Painted {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || !shows_member(n) {
            return Painted::default();
        }
        let doc = self.symbols.document();
        let as_they_are = |c: &Node| c.transform_bounds_in(self.symbols, a, true);
        let leaf = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if whole && let Some(art) = crop_marks_art(n) {
            let measure = |c: &Node| self.bounds_in(c, a);
            return self.paint(&art, a, &mut || measure(&art), &measure, whole);
        }
        // Raster effects after the Transform effects that place a Rasterize image paint around it.
        if leaf && let Some(group) = self.placed_group(n) {
            let measure = |c: &Node| self.bounds_in(c, a);
            return self.placing(&group, || self.paint(&group, a, &mut || measure(&group), &measure, true));
        }
        // A path without paint of its own has only what an effect such as a Rasterize on white paints.
        if leaf && !n.appearance.items.iter().any(paints) && !needs_extent(&raster_effects_of(&n.appearance.effects, n.id.0)) {
            return Painted::default();
        }
        let copies = outer_effects(n).len() < n.appearance.effects.len() || has_copied_row_raster(n);
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if container {
            if (copies || (reshapes(n) || has_own_paint(n)) && (whole || self.has_raster_reach(n)))
                && let Some(art) = evaluate_container(Some(doc), n)
            {
                let evaluated_box = |c: &Node| self.bounds_in(c, a);
                return self.paint(&art, a, &mut || evaluated_box(&art), &evaluated_box, whole);
            }
        } else if copies
            && (!matches!(n.kind, NodeKind::SymbolInstance { .. }) || self.charge_instance().is_some())
            && let Some(art) = self.art_once(n, |p| &p.copied, || reshape(Some(doc), n, self.shown_symbol_art(n).as_deref()))
        {
            return self.paint(&art, a, &mut || as_they_are(&art), &as_they_are, whole);
        }
        if leaf && let Some(placed) = self.staged_paint(n, a) {
            return Painted { bounds: placed, raster: true };
        }
        let own = own_raster(self.ran(n).as_deref().unwrap_or(n));
        let content = self.paint_before_stack(n, a, own_box, measure, &own, whole || !own.object.is_empty());
        if own.object.is_empty() {
            return content;
        }
        // The clip, the box on the page and the extent are on the document's grid, the same in every frame.
        let clip = self.once(n, |p| &p.clip, || self.raster_clip(n, None, &own.object));
        let on_page = || self.paint_before_stack(n, Affine::IDENTITY, &mut || self.visual_bounds(n), &|c| self.visual_bounds(c), &own, true).bounds;
        let page = needs_raster_page(&own.object, a, clip.is_some()).then(|| self.once(n, |p| &p.page, || self.apart(on_page))).flatten();
        let extent = needs_extent(&own.object).then(|| self.once(n, |p| &p.extent, || self.apart(|| self.raster_extent(n)))).flatten();
        let Some(base) = RasterBounds::painted(content.bounds, page, extent, a) else { return Painted { bounds: None, raster: true } };
        let clip = clip.map(|g| outline_bounds(&g, a, base.page.is_some()));
        Painted { bounds: spread_stack(&own.object, base, clip, a, doc.raster_ppi()).reach(), raster: true }
    }

    /// [`Self::paint`] before the object's own raster stack: its members, and its fills and strokes
    /// with their raster effects.
    fn paint_before_stack(
        &self,
        n: &Node,
        a: Affine,
        own_box: &mut dyn FnMut() -> Option<Rect>,
        measure: &dyn Fn(&Node) -> Option<Rect>,
        own: &OwnRaster,
        whole: bool,
    ) -> Painted {
        if let Some(painted) = self.paint_symbol_art(n, a, whole) {
            return painted;
        }
        let mut out = Painted::default();
        let paint = |c: &Node| self.paint(c, a, &mut || measure(c), measure, whole);
        match &n.kind {
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } | NodeKind::Intertwine { children } => {
                // A Shaper group's source art draws nothing.
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    out.add(paint(c));
                }
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                if let Some((clip, members)) = children.split_first() {
                    let parts = clip.clip_paint();
                    if whole {
                        // The clipping path's fill and the members paint inside the clip.
                        let region = crate::clip_outline(clip).and_then(|(g, rule)| ClipRegion::new(&g, rule, a));
                        let inside = parts.fill.iter().chain(members.iter().map(|c| &**c));
                        let limited = || self.symbols.mark_preview_work_limit();
                        let shown = region.and_then(|r| inside.filter_map(|c| r.shown(paint(c).bounds?, limited)).reduce(|x, y| x.union(y)));
                        out.add(Painted { bounds: shown, raster: false });
                        if let Some(b) = &parts.background {
                            out.add(paint(b));
                        }
                    }
                    // The path's separate stroke can extend past the clip.
                    if let Some(s) = parts.stroke.filter(|_| clip.visible) {
                        out.add(paint(&s));
                    }
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } if whole => {
                let shown = |i: &AppearanceItem| paints(i) && i.opacity() > 0.0;
                out.bounds = if !n.appearance.items.iter().any(shown) {
                    None
                } else if n.appearance.items.iter().filter(|i| paints(i)).all(shown) {
                    own_box()
                } else {
                    measure(&self.with_items(n, Items::Shown, || {
                        let mut painted = n.clone();
                        painted.appearance.items.retain(shown);
                        painted.appearance.contents_index = None;
                        painted
                    }))
                };
            }
            _ if whole => out.bounds = own_box(),
            _ => {}
        }
        let ppi = self.symbols.document().raster_ppi();
        for (j, fx) in &own.items {
            let Some(item) = n.appearance.items.get(*j) else { continue };
            // The copy, its art, its box on the page and its clip are the same in every frame.
            let alone = self.with_items(n, Items::One(*j), || with_item_alone(n, item));
            let clip_size = |clip: &Option<BezPath>| clip.as_ref().map_or(0, |g| std::mem::size_of_val(g.elements()));
            let clip = self.once_within_limit(&alone, |p| &p.clip, clip_size, || self.raster_clip(n, Some(item), fx));
            let clipped_stroke = !item.is_fill() && has_raster_clip(fx);
            let page = needs_raster_page(fx, a, clip.is_some() || clipped_stroke).then(|| self.item_box(&alone)).flatten();
            let extent = needs_extent(fx).then(|| page.or_else(|| self.item_box(&alone))).flatten();
            let frame = measure(&alone).filter(|_| item.opacity() > 0.0);
            let Some(base) = RasterBounds::painted(frame, page, extent, a) else { continue };
            let clip =
                clip.map(|g| outline_bounds(&g, a, base.page.is_some())).or_else(|| clipped_stroke.then_some(RasterBounds { empty: false, ..base }));
            out.add(Painted { bounds: spread_stack(fx, base, clip, a, ppi).reach(), raster: true });
        }
        out
    }

    /// What symbol instance `n` paints before its own raster stack, with the raster effects in its
    /// symbol's art and those that its fill and stroke pass on to that art. `None` for any other
    /// object, for an instance without any of these effects, and past [`MAX_INSTANCES`].
    fn paint_symbol_art(&self, n: &Node, a: Affine, whole: bool) -> Option<Painted> {
        self.measure_symbol_art(n, a, if whole { SymbolPass::WholePaint } else { SymbolPass::Paint })
    }

    /// The art of symbol instance `n` measured as `pass` says in frame `a`, with the raster effects
    /// in it; the document's grid is the frame of an extent. `None` as in [`Self::paint_symbol_art`].
    /// Instances that place the same art alike are measured once for each pass and counted as one.
    fn measure_symbol_art(&self, n: &Node, a: Affine, pass: SymbolPass) -> Option<Painted> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        // The renderer gives an image the room of every effect in the art, also of those that paint
        // nothing past it.
        let reach = if pass == SymbolPass::Extent { self.symbols.has_effects(symbol) } else { self.art_has_raster_reach(n, symbol) };
        if !reach && !has_instance_row_raster(n) {
            return None;
        }
        let paint = |n: &Node, a: Affine| {
            let art = self.raster_art(n)?;
            if pass == SymbolPass::Extent {
                let outer = self.in_symbol_art.replace(true);
                let bounds = self.symbol_art_extent(n, &art);
                self.in_symbol_art.set(outer);
                if !outer {
                    self.nested_extents.borrow_mut().clear();
                }
                return Some(Painted { bounds, raster: true });
            }
            let measure = |c: &Node| self.bounds_in(c, a);
            Some(self.paint(&art, a, &mut || measure(&art), &measure, pass == SymbolPass::WholePaint))
        };
        if !self.shares_symbol_paint(n, symbol) {
            return paint(n, a);
        }
        let [p, q, r, s, e, f] = xf.as_coeffs();
        let [i, j, k, l, ..] = a.as_coeffs();
        let key = (symbol.clone(), [p, q, r, s, i, j, k, l].map(f64::to_bits));
        let cached = self.symbol_paint.borrow().get(&key).copied().unwrap_or_default();
        let painted = match cached.passes[pass as usize] {
            Some(painted) => painted,
            None => {
                let at_origin = Node::new(n.id, NodeKind::SymbolInstance { symbol: symbol.clone(), xf: xf.with_translation(Vec2::ZERO) });
                let outer = self.ran_out.replace(false);
                // The instances that another pass over this art counted are not counted again.
                let around = self.instances.get();
                self.instances.set(InstanceCount { paid: cached.counted, counted: 0, ..around });
                let painted = paint(&at_origin, a.with_translation(Vec2::ZERO));
                let InstanceCount { left, counted, .. } = self.instances.get();
                self.instances.set(InstanceCount { left, ..around });
                // Past the limit, some instances in the art were measured without their effects.
                let complete = !self.ran_out.get();
                self.ran_out.set(outer || !complete);
                let painted = painted?;
                if complete {
                    let mut results = self.symbol_paint.borrow_mut();
                    let result = results.entry(key).or_default();
                    result.passes[pass as usize] = Some(painted);
                    result.counted = result.counted.max(counted);
                }
                painted
            }
        };
        // The renderer also gives an image the room of the instance's own strokes
        // ([`Self::symbol_art_extent`]).
        let outset = if pass == SymbolPass::Extent { n.appearance.outset() } else { 0.0 };
        Some(Painted { bounds: painted.bounds.map(|b| b.inflate(outset, outset) + (a * Point::new(e, f)).to_vec2()), ..painted })
    }

    /// Whether what symbol instance `n` paints before its own raster stack is the same for every
    /// instance of `symbol` with the same scale and turn, moved with the instance: `n` changes
    /// nothing in the art, and nothing in it is rebuilt by geometry effects or made on the page's
    /// pixel grid.
    fn shares_symbol_paint(&self, n: &Node, symbol: &str) -> bool {
        geometry_effects(n).is_empty()
            && !self.projects(n)
            && n.projection().is_none()
            && !has_item_geometry(n)
            && !has_instance_row_raster(n)
            && n.extras().symbol_overrides.is_empty()
            && !vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
            && !self.symbol_draws(symbol, false)
            && !self.art_paints_on_page(symbol)
    }

    /// The art of symbol instance `n` as it is drawn before the instance's own raster stack, with
    /// the raster effects in it, in a group with `n`'s id.
    fn raster_art(&self, n: &Node) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let doc = self.symbols.document();
        let mut art = if self.projects(n) {
            self.own_art(n)?.0
        } else {
            self.charge_instance()?;
            let art = self.shown_symbol_art(n)?;
            match reshape(Some(doc), n, Some(&*art)) {
                Some(art) => art,
                None => Node::group(n.id, vec![Arc::new(doc.place_symbol_art(symbol, &art, *xf)?)]),
            }
        };
        art.appearance.effects.clear();
        art.visible = true;
        art.opacity = 1.0;
        Some(art)
    }

    /// [`Self::raster_extent`] of symbol instance `n`, which places `art` ([`Self::raster_art`]).
    /// The renderer grows the box of the art on every side by the farthest reach of the effects in
    /// it. The box of art stretched through 9-slice guides can be larger than the art. Without
    /// geometry effects on the instance it finds that reach in the symbol's art with the instance's
    /// paint overrides, scaled and turned whole without 9-slice guides, past the box of the art as the
    /// symbol has it and of the art with the overrides, with and without the hidden members of the art
    /// ([`vectorcraft_doc::symbol_overrides::reach_past_art`]), and it multiplies the reach by the
    /// instance's art stroke scale when that is above 1. Art that takes the effects of the instance's
    /// fill or stroke is grown from the box with those effects, and then by the raster effects of that
    /// fill or stroke again.
    fn symbol_art_extent(&self, n: &Node, art: &Node) -> Option<Rect> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if self.projects(n) {
            return self.raster_extent(art);
        }
        let rows = has_item_geometry(n) || has_instance_row_raster(n);
        if !rows && geometry_effects(n).is_empty() && n.projection().is_none() {
            let source = self.symbols.measure_art(symbol, Arc::clone)?;
            let past = |shown: &Node, boxes: &[&Node]| {
                let Some(extent) = self.member_extent(shown) else { return 0.0 };
                boxes.iter().filter_map(|n| n.visual_bounds_with(self.symbols)).map(|b| farthest_side(extent, b)).fold(0.0, f64::max)
            };
            let reach = vectorcraft_doc::symbol_overrides::reach_past_art(&source, &n.extras().symbol_overrides, *xf, past);
            let reach = reach * n.art_stroke_scale().max(1.0);
            return n.visual_bounds_with(self.symbols).map(|b| b.inflate(reach, reach));
        }
        let b = art.visual_bounds_with(self.symbols)?;
        let extent = self.raster_extent(art)?;
        if rows {
            let reach = if self.symbols.has_effects(symbol) { farthest_side(extent, b) } else { 0.0 };
            let grown = extent.inflate(reach, reach);
            let rows = n.appearance.items.iter().filter(|i| paints(i)).map(|i| item_raster(n, i));
            return Some(rows.map(|fx| self.grown_extent(grown, &fx)).fold(grown, |acc, r| acc.union(r)));
        }
        let reach = farthest_side(extent, b);
        Some(b.inflate(reach, reach))
    }

    /// The area on the document's grid that the renderer gives `n`'s own raster stack
    /// ([`RasterBounds::extent`]): the box of `n` or of its visible members, those that paint nothing
    /// too, with the raster effects of its fills and strokes and of its members.
    fn raster_extent(&self, n: &Node) -> Option<Rect> {
        #[cfg(test)]
        EXTENTS_MEASURED.set(EXTENTS_MEASURED.get() + 1);
        if let Some(art) = self.measure_symbol_art(n, Affine::IDENTITY, SymbolPass::Extent) {
            return art.bounds;
        }
        let evaluated = (reshapes(n) || has_own_paint(n)).then(|| evaluate_container(Some(self.symbols.document()), n)).flatten();
        let art = evaluated.as_ref().unwrap_or(n);
        let b = match &art.kind {
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => children
                .iter()
                .skip(usize::from(art.extras().shaper.is_some()))
                // The renderer gives an image the room of hidden objects' effects in symbol art too.
                .filter(|c| c.visible || self.in_symbol_art.get())
                .fold(None, |acc, c| union_opt(acc, self.member_extent(c))),
            // In symbol art, the renderer's image also has the room of a clipping path that geometry
            // effects reshape, with the path's own raster effects.
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. }
                if self.in_symbol_art.get() && children.first().is_some_and(|c| needs_bake(c)) =>
            {
                let clip = children.first()?;
                let outset = clip.appearance.outset();
                let region = crate::clip_outline(clip).map(|(g, _)| g.bounding_box().inflate(outset, outset));
                let painted = matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }).then(|| self.member_extent(clip)).flatten();
                union_opt(union_opt(self.visual_bounds(n), region), painted)
            }
            _ => self.visual_bounds(n),
        }?;
        let ran = self.ran(n);
        let drawn = ran.as_deref().unwrap_or(n);
        let rows = n.appearance.items.iter().zip(&drawn.appearance.items).enumerate();
        let rows = rows.filter(|(_, (i, _))| evaluated.is_none() && paints(i) && i.effects().iter().any(|e| e.visible));
        let grown = |(j, (i, shown)): (usize, (&AppearanceItem, &AppearanceItem))| {
            let fx = item_raster(drawn, shown);
            // Without raster effects, the copy is measured only here ([`own_raster`]).
            let alone = if fx.is_empty() { Arc::new(with_item_alone(n, i)) } else { self.with_items(n, Items::One(j), || with_item_alone(n, i)) };
            Some(self.grown_extent(self.item_box(&alone)?, &fx))
        };
        Some(rows.filter_map(grown).fold(b, |acc, r| acc.union(r)))
    }

    /// The area `n` takes in the [`Self::raster_extent`] of a group around it: its own, with its own
    /// raster effects. An instance in symbol art is measured once while that art is measured, unless
    /// no instances were left to measure in it.
    fn member_extent(&self, n: &Node) -> Option<Rect> {
        if !self.in_symbol_art.get() || !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            return self.fresh_member_extent(n);
        }
        let key = format!("{n:?}");
        if let Some(extent) = self.nested_extents.borrow().get(&key) {
            return *extent;
        }
        let outer = self.ran_out.replace(false);
        let extent = self.fresh_member_extent(n);
        let complete = !self.ran_out.get();
        self.ran_out.set(outer || !complete);
        if complete {
            self.nested_extents.borrow_mut().insert(key, extent);
        }
        extent
    }

    /// [`Self::member_extent`], measured whether or not it is kept.
    fn fresh_member_extent(&self, n: &Node) -> Option<Rect> {
        if let Some(art) = crop_marks_art(n) {
            return self.raster_extent(&art);
        }
        if let Some(group) = self.placed_group(n) {
            return self.member_extent(&group);
        }
        if let Some(stage) = self.raster_stage(n) {
            let b = self.member_extent(&stage.node)?;
            return stage.maps.iter().map(|m| m.transform_rect_bbox(b)).reduce(|x, y| x.union(y));
        }
        if self.in_symbol_art.get()
            && let Some(b) = self.leaf_reach(n)
        {
            return Some(b);
        }
        let ran = self.ran(n);
        // The copies of a group or layer that carry its raster effects are measured with them.
        let own = match n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => outer_effects(n),
            _ => &ran.as_deref().unwrap_or(n).appearance.effects,
        };
        Some(self.grown_extent(self.raster_extent(n)?, &raster_effects_of(own, n.id.0)))
    }

    /// The area the renderer takes for path or compound path `n` with effects in symbol art: the box
    /// of its geometry with the farthest reach of its strokes, miters included, on every side, then
    /// with its raster effects. The copies that a Transform effect makes of it, or of a symbol
    /// instance, with the raster effects before it are measured one by one. `None` for any other object.
    fn leaf_reach(&self, n: &Node) -> Option<Rect> {
        let effects = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
        let drawn = effects(&n.appearance.effects) || n.appearance.items.iter().any(|i| effects(i.effects()));
        if !drawn || n.is_guide() || self.projects(n) {
            return None;
        }
        let doc = Some(self.symbols.document());
        // Transform copies each carry the raster effects before their Transform effect.
        let copies = outer_effects(n).len() < n.appearance.effects.len();
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            copies.then(|| self.charge_instance()).flatten()?;
            return self.member_extent(&reshape(doc, n, self.shown_symbol_art(n).as_deref())?);
        }
        let (path, _) = leaf_geometry(n)?;
        if (copies || has_copied_row_raster(n))
            && let Some(art) = reshape(doc, n, None)
        {
            return self.member_extent(&art);
        }
        let ctx = GeomContext { doc, ..GeomContext::of(n) };
        let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
        let ctx = ctx.after(&carry);
        let rows = n.appearance.items.iter().filter(|i| has_geometry(i.effects()));
        let b =
            rows.fold(g.bounds(), |b, i| union_opt(b, apply_geometry_with(i.effects(), &g, g.bounds().unwrap_or_default(), &ctx.item(i)).bounds()))?;
        let outset = n.appearance.outset();
        let b = b.inflate(outset, outset);
        // The raster effects follow only the Transform effects that ran.
        let mut owner = n.appearance.effects.clone();
        carry.hide_skipped(&mut owner);
        let row_raster = |i: &AppearanceItem| raster_effects_of(&item_effects_in(&owner, i.effects(), n.id.0), n.id.0);
        let ran = self.ran(n);
        let rows = ran.as_deref().unwrap_or(n).appearance.items.iter().filter(|i| paints(i));
        let b = rows.fold(b, |acc, i| acc.union(self.grown_extent(b, &row_raster(i))));
        let reach = farthest_side(self.grown_extent(b, &raster_effects_of(&owner, n.id.0)), b);
        Some(b.inflate(reach, reach))
    }

    /// `b`, an area on the document's grid, with the room the renderer gives each of `fx` in turn.
    fn grown_extent(&self, b: Rect, fx: &[RasterFx]) -> Rect {
        let ppi = self.symbols.document().raster_ppi();
        fx.iter().fold(b, |r, e| e.at_document_ppi(ppi).spread(r, 72.0 / ppi))
    }

    /// The effected outline used to clip a Rasterize stack.
    fn raster_clip(&self, n: &Node, item: Option<&AppearanceItem>, fx: &[RasterFx]) -> Option<BezPath> {
        if !has_raster_clip(fx) || item.is_some_and(|item| !item.is_fill()) {
            return None;
        }
        // A 3D effect clips to the outline of the projected art.
        if !self.projects(n)
            && let Some((path, _)) = leaf_geometry(n)
        {
            let ctx = GeomContext { doc: Some(self.symbols.document()), ..GeomContext::of(n) };
            let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
            let ctx = ctx.after(&carry);
            let g = if let Some(item) = item { apply_geometry_with(item.effects(), &g, g.bounds().unwrap_or_default(), &ctx.item(item)) } else { g };
            return Some(g.to_bezpath());
        }
        // The images that a [`placed_image_group`] places are the outline of the group: it has one
        // member, with its id. The copies of art that each carry raster effects have that id as well.
        if let Some([member]) = n.children().map(|c| &c[..])
            && member.id == n.id
            && let Some(images) = self.image_outline(member)
        {
            return Some(images);
        }
        let art = self.art_of(n);
        crate::clip_outline(art.as_deref().unwrap_or(n)).map(|(g, _)| g)
    }

    /// The contours, for measuring, of what raster effects on `n`, a path or compound path, clip to
    /// when a Rasterize effect drew it as an image ([`Self::image_places`]). Places that overlap can
    /// cancel each other out in it, which leaves its bounds as they are.
    fn image_outline(&self, n: &Node) -> Option<BezPath> {
        let ((outline, _), maps) = self.image_places(n)?;
        Some(crate::outline_in_places(&outline, &maps))
    }

    /// The outline, with its fill rule, of the image that a Rasterize effect made of `n`, a path or
    /// compound path, and the places it is drawn in: the box of an image on white, else the outline
    /// of the art in the image, in every place the Transform effects after it put the image. `None`
    /// when no Rasterize effect on white is listed and no Transform effect moves the image.
    fn image_places(&self, n: &Node) -> Option<((BezPath, FillRule), Vec<Affine>)> {
        let ppi = self.symbols.document().raster_ppi();
        let white = |n: &Node| {
            // The raster effects in the image follow only the Transform effects that ran.
            let ran = self.ran(n);
            let effects = &ran.as_deref().unwrap_or(n).appearance.effects;
            crate::white_image_outline(effects, self.raster_extent(n), ppi, n.id.0).map(|outline| (outline, vec![Affine::IDENTITY]))
        };
        if let Some(group) = self.placed_group(n) {
            return white(&group).or_else(|| self.image_places(group.children()?.first()?));
        }
        if let Some(RasterStage { node, maps }) = self.raster_stage(n).as_deref() {
            let (outline, inner) = self.image_places(node).or_else(|| Some((crate::clip_outline(node)?, vec![Affine::IDENTITY])))?;
            return Some((outline, crate::nested_places(maps, &inner)));
        }
        white(n)
    }

    /// The paint of a staged Rasterize in each later Transform placement. Each place is measured in its
    /// own frame, and they share the stage, what is made of it and what it measures on the document's
    /// grid ([`Self::placing`]).
    fn staged_paint(&self, n: &Node, a: Affine) -> Option<Option<Rect>> {
        let stage = self.raster_stage(n)?;
        let RasterStage { node, maps } = &*stage;
        let place = |m: &Affine| {
            #[cfg(test)]
            STAGED_PAINTS.set(STAGED_PAINTS.get() + 1);
            let frame = a * *m;
            let measure = |c: &Node| self.bounds_in(c, frame);
            self.paint(node, frame, &mut || measure(node), &measure, true).bounds
        };
        Some(self.placing(node, || maps.iter().filter_map(place).reduce(|x, y| x.union(y))))
    }

    /// A path whose own Rasterize effect is followed by Transform effects that move or copy its
    /// image ([`rasterize_stage`]), with those Transform effects hidden, and the maps that place the
    /// image. `None` for any other object, and for one the renderer draws through other art (with a
    /// 3D effect, Crop Marks, Vector Halftone or a color adjustment), which makes one image of that
    /// art after its Transform effects.
    fn raster_stage(&self, n: &Node) -> Option<Rc<RasterStage>> {
        self.once(n, |p| &p.stage, || self.make_raster_stage(n).map(Rc::new))
    }

    /// See [`Self::raster_stage`]. The stage of a node that places share is shared as well.
    fn make_raster_stage(&self, n: &Node) -> Option<RasterStage> {
        let at = rasterize_stage(&n.appearance.effects, n.id.0)?;
        #[cfg(test)]
        STAGES_MADE.set(STAGES_MADE.get() + 1);
        let mut stage = n.clone();
        stage.appearance.effects = staged_effects(&n.appearance.effects, &at, n.id.0);
        if self.projects(&stage) || has_crop_marks(&stage) || has_halftone(&stage) || has_adjustment(&stage) {
            return None;
        }
        let stage = Arc::new(stage);
        if self.shared(n).is_some() {
            self.share(&stage);
        }
        if has_transform_art(&stage) && self.placed_group(&stage).is_none() {
            return None;
        }
        let (path, _) = leaf_geometry(&stage)?;
        let ctx = GeomContext { doc: Some(self.symbols.document()), ..GeomContext::of(&stage) };
        let geometry = |fx: &[vectorcraft_doc::Effect]| apply_geometry_carrying(fx, &path, path.bounds().unwrap_or_default(), &ctx);
        let mut maps = stage_maps(&n.appearance.effects, &at, &geometry, n.id.0)?;
        maps.retain(|m| m.determinant().is_finite() && m.determinant().abs() > 1e-12);
        Some(RasterStage { node: stage, maps })
    }

    /// See [`bounds_in`].
    fn bounds_in(&self, n: &Node, a: Affine) -> Option<Rect> {
        if a == Affine::IDENTITY {
            return self.visual_bounds(n);
        }
        match self.art_of(n) {
            Some(art) => art.bounds_in_frame(self.symbols, a, true),
            None => n.bounds_in_frame(self.symbols, a, true),
        }
    }

    /// See [`drawn_art`]. For measurements, also project 3D and outline strokes that lose lobes.
    fn drawn_art(&self, n: &Node) -> Option<Node> {
        let own = if self.trim { stroke::with_trimmed_outline(|| self.drawn_own_art(n)) } else { self.drawn_own_art(n).map(|(art, _)| art) };
        own.or_else(|| self.clip_art(n).or_else(|| self.with_drawn_members(n)))
    }

    /// Evaluates the object's art and its members, with a flag when only trimming needed the evaluation.
    fn drawn_own_art(&self, n: &Node) -> Option<(Node, bool)> {
        let (mut art, trim_only) = self.own_art(n)?;
        // The art's members can still need evaluation: type's fills and strokes, the members of
        // an evaluated group, and the objects in a symbol's art, including their trimmed strokes.
        if let Some(m) = self.clip_art(&art).or_else(|| self.with_drawn_members(&art)) {
            art = m;
        }
        Some((art, trim_only))
    }

    /// See [`draws_geometry`]. Before a resize or symbol placement, any curved stroke can lose lobes.
    fn needs_drawn_art(&self, n: &Node, before_scaling: bool, trim: bool) -> bool {
        let mut found = false;
        n.walk(&mut |c| {
            found = found
                || self.projects(c)
                || match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => reshapes(c) || self.instance_draws(c, symbol, trim),
                    _ => {
                        let trims_leaf = || {
                            let trimmable = |n: &Node| {
                                if before_scaling {
                                    n.appearance.items.iter().any(trimmable_stroke) && has_curve(n)
                                } else {
                                    lobe_strokes(n).next().is_some()
                                }
                            };
                            trimmable(c) || c.type_path_shape().as_ref().is_some_and(|frame| reshapes(frame) || trimmable(frame))
                        };
                        reshapes(c) || (trim && (self.live_strokes_can_trim(c) || container_stroke_can_trim(c) || trims_leaf()))
                    }
                };
        });
        found
    }

    /// Whether the symbol named `name` needs plain art, worked out once for each name.
    fn symbol_draws(&self, name: &str, trim: bool) -> bool {
        let check = if trim { SymbolCheck::Draws } else { SymbolCheck::Effects };
        self.symbol_check(name, check, || {
            (trim || self.symbols.has_effects(name)) && self.symbols.measure_art(name, |art| self.needs_drawn_art(art, true, trim)).unwrap_or(false)
        })
    }

    /// Cache each check once per symbol. Symbol art is read through `measure_art`, which rejects
    /// cyclic and overly deep symbol references before the check can recurse into them.
    fn symbol_check(&self, name: &str, check: SymbolCheck, measure: impl FnOnce() -> bool) -> bool {
        let index = check as usize;
        if let Some(result) = self.symbol_checks.borrow().get(name).and_then(|checks| checks[index]) {
            return result;
        }
        let result = measure();
        self.symbol_checks.borrow_mut().entry(name.to_string()).or_default()[index] = Some(result);
        result
    }

    /// Whether evaluating a live object could tighten a stroked curve or bend a stroked line.
    fn live_strokes_can_trim(&self, n: &Node) -> bool {
        let (children, bends_lines) = match &n.kind {
            NodeKind::Envelope { content, .. } => (content.as_slice(), true),
            NodeKind::Blend { children, .. } => (children.as_slice(), false),
            NodeKind::Repeat(r) => (r.repeated(), false),
            _ => return false,
        };
        children.iter().any(|child| self.live_content_has_stroke(child, bends_lines))
    }

    /// Whether live content has a trimmable stroke, including on type paths and in nested symbol art.
    fn live_content_has_stroke(&self, n: &Node, bends_lines: bool) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        n.try_walk(&mut |c| {
            let stroked = |n: &Node| n.appearance.items.iter().any(trimmable_stroke) && (bends_lines || has_curve(n));
            let symbol_stroked = || {
                let NodeKind::SymbolInstance { symbol, .. } = &c.kind else { return false };
                let check = if bends_lines { SymbolCheck::LiveLines } else { SymbolCheck::LiveCurves };
                has_stroke_override(c)
                    || self.symbol_check(symbol, check, || {
                        self.symbols.measure_art(symbol, |art| self.live_content_has_stroke(art, bends_lines)).unwrap_or(false)
                    })
            };
            if stroked(c) || container_stroke_can_trim(c) || c.type_path_shape().as_ref().is_some_and(stroked) || symbol_stroked() {
                Break(())
            } else {
                Continue(())
            }
        })
        .is_break()
    }

    /// The art of symbol instance `n` as the instance shows it: its paint overrides can remove a
    /// projected surface, change a stroke's outline or make a shape cast a shadow, and so can scaled
    /// art strokes. `None` for any other object and where [`SymbolBoxes::measure_art`] gives no art.
    fn shown_symbol_art(&self, n: &Node) -> Option<Arc<Node>> {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
        let art = self.symbols.measure_art(symbol, Arc::clone)?;
        if n.extras().symbol_overrides.is_empty() && !vectorcraft_doc::symbol_overrides::scales_art_strokes(n) {
            return Some(vectorcraft_doc::symbol_overrides::root_shown(&art));
        }
        Some(Arc::new(vectorcraft_doc::symbol_overrides::dynamic_art(&art, n)))
    }

    /// Whether a raster effect in `n`, or in the symbol art that its instances show, can paint past
    /// it: a visible Drop Shadow, Outer Glow, Gaussian Blur, Rasterize or pixel filter of a visible
    /// object or of a fill or stroke that paints.
    fn has_raster_reach(&self, n: &Node) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        n.visible
            && n.opacity > 0.0
            && n.try_walk(&mut |c| {
                let in_art = || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if self.art_has_raster_reach(c, symbol));
                // An instance's fill or stroke without paint passes its effects on too.
                let reach = c.visible && c.opacity > 0.0 && (own_raster(c).iter().any(reaches) || has_instance_row_raster(c) || in_art());
                if reach { Break(()) } else { Continue(()) }
            })
            .is_break()
    }

    /// [`Self::has_raster_reach`] of the art of `symbol`, as instance `n` shows it. An instance with
    /// paint overrides counts when the art has any effect.
    fn art_has_raster_reach(&self, n: &Node, symbol: &str) -> bool {
        if !n.extras().symbol_overrides.is_empty() {
            return self.symbols.has_effects(symbol);
        }
        self.symbol_check(symbol, SymbolCheck::RasterReach, || {
            let reach = |art: &Arc<Node>| self.has_raster_reach(&vectorcraft_doc::symbol_overrides::root_shown(art));
            self.symbols.has_effects(symbol) && self.symbols.measure_art(symbol, reach).unwrap_or(false)
        })
    }

    /// Whether a raster effect in the art of `symbol` paints on the page's pixel grid or in an area
    /// of the page, so that where an instance is placed changes the size of what it paints. The effects
    /// that an instance in the art passes on to its own art count as such.
    fn art_paints_on_page(&self, symbol: &str) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        self.symbol_check(symbol, SymbolCheck::PagePaint, || {
            let on_page = |c: &Node| {
                own_raster(c).iter().any(|fx| match fx {
                    RasterFx::Rasterize(_) => true,
                    RasterFx::Pixel(px) => !px.needs_paint(),
                    _ => false,
                }) || has_instance_row_raster(c)
                    || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if self.art_paints_on_page(symbol))
            };
            let walk = |art: &Arc<Node>| art.try_walk(&mut |c| if on_page(c) { Break(()) } else { Continue(()) }).is_break();
            self.symbols.measure_art(symbol, walk).unwrap_or(false)
        })
    }

    /// Whether the placed art needs checking, including stroke paint supplied by the instance.
    fn instance_draws(&self, n: &Node, symbol: &str, trim: bool) -> bool {
        self.symbol_draws(symbol, trim) || (trim && has_stroke_override(n))
    }

    /// The plain art of `n` after geometry or 3D effects or stroke trimming, with a symbol instance's
    /// appearance overrides applied.
    /// A group or layer with fills or strokes of its own is evaluated around members with geometry
    /// effects or when its own strokes can lose lobes. Its fills and strokes paint the members'
    /// geometry before their effects. A blend, envelope or repeat whose objects have
    /// geometry effects or potentially trimmed strokes is evaluated as the renderer evaluates it
    /// ([`expanded_live_group`]). Its evaluated art keeps those objects' geometry effects.
    /// The flag is set when trimming is the only reason to use the evaluated art.
    /// `None` when no evaluation is needed, and for a symbol instance past [`MAX_INSTANCES`].
    fn own_art(&self, n: &Node) -> Option<(Node, bool)> {
        let doc = Some(self.symbols.document());
        // A symbol instance with a 3D effect of its own counts toward MAX_INSTANCES before its art is built.
        let counted = matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.projects(n);
        if counted {
            self.charge_instance()?;
        }
        if self.three_d
            && let Some(art) = revolve_art_in(doc, n).or_else(|| solid_art_in(doc, n))
        {
            // The builders retain later geometry on the projected group. Measure it after that
            // geometry too; item-level effects are handled by the ordinary member traversal.
            return Some((self.own_art(&art).map_or(art, |(art, _)| art), false));
        }
        let inner = |trim| n.children().is_some_and(|ch| ch.iter().any(|c| self.needs_drawn_art(c, false, trim)));
        let required = |art: Option<Node>| art.map(|art| (art, false));
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                let needed = reshapes(n) || (has_own_paint(n) && inner(false));
                if needed || (self.trim && (container_stroke_can_trim(n) || (has_own_paint(n) && inner(true)))) {
                    evaluate_container(doc, n).map(|art| (art, !needed))
                } else {
                    None
                }
            }
            // A Transform effect that copies with a gradient, scales strokes or moves patterns makes
            // objects of their own, as the renderer draws them.
            NodeKind::Path { .. } | NodeKind::Compound { .. } if has_transform_art(n) => required(reshape(doc, n, None)),
            NodeKind::Path { .. } | NodeKind::Compound { .. } if reshapes(n) => required(path_art(n)),
            NodeKind::Path { .. } | NodeKind::Compound { .. } if self.trim => trimmed_path_art(n).map(|art| (art, true)),
            NodeKind::SymbolInstance { symbol, xf } => {
                let needed = reshapes(n) || self.instance_draws(n, symbol, false);
                if !(needed || self.trim && self.instance_draws(n, symbol, true)) {
                    return None;
                }
                if !counted {
                    self.charge_instance()?;
                }
                let art = self.shown_symbol_art(n)?;
                if needed {
                    return required(reshape(doc, n, Some(&*art)).or_else(|| outline_art(doc, n, Some(&*art))));
                }
                // Perspective still reshapes the placed art before trimming.
                if let Some(art) = n.projection().and_then(|_| reshape(doc, n, Some(&*art))) {
                    return Some((art, true));
                }
                let placed = self.symbols.document().place_symbol_art(symbol, &art, *xf)?;
                let mut placed = Node::group(n.id, vec![Arc::new(placed)]);
                placed.visible = n.visible;
                Some((placed, true))
            }
            _ if reshapes(n) => required(reshape(doc, n, None)),
            NodeKind::Text(_) if self.trim => self.trimmed_type_path_art(n).map(|art| (art, true)),
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
                let needed = inner(false);
                (needed || (self.trim && (self.live_strokes_can_trim(n) || inner(true)))).then(|| (expanded_live_group(doc, n), !needed))
            }
            _ => None,
        }
    }

    /// Text with its painted type path measured separately, applying the frame's geometry effects.
    fn trimmed_type_path_art(&self, n: &Node) -> Option<Node> {
        let frame = self.drawn_art(&n.type_path_shape()?)?;
        let mut text = n.clone();
        let NodeKind::Text(t) = &mut text.kind else { return None };
        t.type_path_paint = None;
        Some(Node::group(n.id, vec![Arc::new(frame), Arc::new(text)]))
    }

    /// `n`, a group, layer or intertwine without a clip, with each member that has a
    /// [`Self::drawn_art`] replaced by it. `None` for any other object and when no member has one.
    fn with_drawn_members(&self, n: &Node) -> Option<Node> {
        if n.clips() || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. }) {
            return None;
        }
        let drawn: Vec<(usize, Node)> = n.children()?.iter().enumerate().filter_map(|(i, c)| Some((i, self.drawn_art(c)?))).collect();
        if drawn.is_empty() {
            return None;
        }
        let mut m = n.clone();
        let children = m.children_mut()?;
        for (i, mut c) in drawn {
            if let Some(slot) = children.get_mut(i) {
                // Generating preview art cannot reveal a hidden member.
                c.visible &= slot.visible;
                *slot = Arc::new(c);
            }
        }
        Some(m)
    }

    /// Clip group or layer `n` as its clipping path's strokes draw it: a group of the clipping path
    /// without its strokes, measured as the region it clips to, and its strokes ([`Node::clip_paint`])
    /// as their [`Self::drawn_art`]. The renderer clips by the clipping path's geometry before its
    /// geometry effects ([`crate::clip_outline`]) and paints the path's fills inside that region and
    /// its strokes over the clipped art, unclipped. Frame paint stays behind the clip. Unchanged
    /// paint parts remain alongside reshaped parts. `None` for any other object, when the clipping
    /// path is hidden or when neither its frame nor its strokes needs plain art.
    fn clip_art(&self, n: &Node) -> Option<Node> {
        if !n.clips() {
            return None;
        }
        let clip = n.children()?.first().filter(|c| c.visible)?;
        let paint = clip.clip_paint();
        let background = paint.background.as_ref().and_then(|part| self.drawn_art(part));
        let strokes = paint.stroke.as_ref().and_then(|part| self.drawn_art(part));
        if background.is_none() && strokes.is_none() {
            return None;
        }
        let background = background.or(paint.background).map(Arc::new);
        let strokes = strokes.or(paint.stroke).map(Arc::new);
        Some(Node::group(n.id, background.into_iter().chain(std::iter::once(Arc::new(unstroked(clip)))).chain(strokes).collect()))
    }
}

/// Whether an appearance item is a painted stroke that can be trimmed.
fn trimmable_stroke(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Stroke(st) if st.brush.is_none() && st.width.is_finite() && paints(item))
}

/// Whether a path or compound path has a curved segment.
fn has_curve(n: &Node) -> bool {
    let curved = |p: &PathData| p.subpaths.iter().any(|sp| (0..sp.segment_count()).any(|i| !sp.segment_is_line(i)));
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => curved(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(curved),
        _ => false,
    }
}

/// Whether an instance supplies visible stroke paint to its symbol art.
fn has_stroke_override(n: &Node) -> bool {
    n.extras().symbol_overrides.iter().any(|o| o.stroke.as_ref().is_some_and(|paint| !paint.is_none()))
}

/// Whether a group's or layer's own stroke can trim a curve in its members. Text supplies glyph
/// outlines, and live objects can produce curves from straight sources. Check the stroke paths
/// built by [`evaluate_container`] for actual trimming in [`Drawn::drawn_own_art`], sharing that
/// evaluation with measurement.
fn container_stroke_can_trim(n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};

    has_own_paint(n)
        && n.appearance.items.iter().any(trimmable_stroke)
        && n.try_walk(&mut |c| {
            if has_curve(c) || (c.visible && (matches!(c.kind, NodeKind::Text(_)) || vectorcraft_doc::live::is_live(c))) {
                Break(())
            } else {
                Continue(())
            }
        })
        .is_break()
}

/// Indices and layers of the painted, brushless strokes that lose an inner lobe.
fn lobe_strokes(n: &Node) -> impl Iterator<Item = (usize, &StrokeLayer)> {
    let mut path = None;
    n.appearance.items.iter().enumerate().filter_map(move |(i, item)| {
        let AppearanceItem::Stroke(st) = item else { return None };
        if !trimmable_stroke(item) || n.is_guide() {
            return None;
        }
        let bp = path.get_or_insert_with(|| has_curve(n).then(|| n.stroke_path()).flatten()).as_ref()?;
        stroke::loses_inner_lobe(bp, st).then_some((i, st))
    })
}

/// A path or compound path with the strokes that lose lobes replaced by filled outlines.
/// Geometry effects are handled by [`path_art`] before its pieces reach this function.
/// Strokes that cannot be trimmed keep their conservative bounds.
fn trimmed_path_art(n: &Node) -> Option<Node> {
    let mut strokes = lobe_strokes(n).peekable();
    strokes.peek()?;
    let (path, rule) = leaf_geometry(n)?;
    let mut plain = n.clone();
    let mut pieces = Vec::new();
    plain.appearance.items.clear();
    for (i, item) in n.appearance.items.iter().enumerate() {
        if let Some((_, st)) = strokes.next_if(|(index, _)| *index == i)
            && let Some(region) = stroke::with_trimmed_outline(|| Some((stroke::outline_region(&path, rule, st), true)))
        {
            let fill =
                FillLayer { opacity: st.opacity, blend: st.blend, visible: st.visible, overprint: st.overprint, ..FillLayer::new(st.paint.clone()) };
            let ap = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() };
            pieces.push(Arc::new(Node::path(n.id, region, ap)));
        } else {
            plain.appearance.items.push(item.clone());
        }
    }
    if pieces.is_empty() {
        return None;
    }
    if plain.appearance.items.iter().any(paints) {
        pieces.push(Arc::new(plain));
    }
    Some(Node::group(n.id, pieces))
}

/// Clipping path `clip` without its strokes or its characters' strokes.
fn unstroked(clip: &Node) -> Node {
    let mut n = clip.clone();
    n.appearance.items.retain(AppearanceItem::is_fill);
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            r.style.stroke = Paint::None;
        }
    }
    n
}

/// Whether `n` itself has a geometry effect that [`Drawn::own_art`] applies, its own or one of its
/// fill's or stroke's (a group or layer: also a Pathfinder effect).
fn reshapes(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            has_pathfinder(n) || !geometry_effects(n).is_empty() || n.appearance.items.iter().any(|i| paints(i) && has_geometry(i.effects()))
        }
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| paints(i) && has_geometry(i.effects()))
        }
        _ => needs_outline(n) && (!geometry_effects(n).is_empty() || has_item_geometry(n)),
    }
}

/// Path or compound path `n` as a group of paths: its geometry after its own geometry effects
/// painted by its fills and strokes without geometry effects, and that geometry after the
/// geometry effects of each other fill or stroke that paints, painted by that fill or stroke, as
/// the renderer draws them. The first path is left out when only fills or strokes with geometry
/// effects paint. The paths keep `n`'s id and fill rule and carry no effects.
fn path_art(n: &Node) -> Option<Node> {
    let (path, rule) = leaf_geometry(n)?;
    let ctx = GeomContext::of(n);
    let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
    let ctx = ctx.after(&carry);
    let piece = |geometry: PathData, items: Vec<AppearanceItem>| {
        let mut ap: Appearance = (*n.appearance).clone();
        ap.items = items;
        ap.effects.clear();
        for i in &mut ap.items {
            i.effects_mut().clear();
        }
        let mut p = Node::path(n.id, geometry, ap);
        if let NodeKind::Path { rule: r, .. } = &mut p.kind {
            *r = rule;
        }
        Arc::new(p)
    };
    let (own, plain): (Vec<&AppearanceItem>, Vec<&AppearanceItem>) = n.appearance.items.iter().partition(|i| paints(i) && has_geometry(i.effects()));
    let mut pieces = vec![];
    if own.is_empty() || plain.iter().any(|i| paints(i)) {
        pieces.push(piece(g.clone(), plain.into_iter().cloned().collect()));
    }
    let bounds = g.bounds().unwrap_or_default();
    for item in own {
        let geometry = apply_geometry_with(item.effects(), &g, bounds, &ctx.item(item));
        pieces.push(piece(geometry, vec![item.clone()]));
    }
    Some(Node::group(n.id, pieces))
}

#[cfg(test)]
thread_local! {
    /// How many placements of a Rasterize image this thread measured ([`Drawn::staged_paint`]).
    static STAGED_PAINTS: Cell<usize> = const { Cell::new(0) };
    /// How many groups of placed images this thread made ([`Drawn::placed_group`]).
    static GROUPS_MADE: Cell<usize> = const { Cell::new(0) };
    /// How many stages of a Rasterize image this thread made ([`Drawn::raster_stage`]).
    static STAGES_MADE: Cell<usize> = const { Cell::new(0) };
    /// How many extents of raster stacks this thread measured ([`Drawn::raster_extent`]).
    static EXTENTS_MEASURED: Cell<usize> = const { Cell::new(0) };
    /// Whether each place is measured by itself, with nothing shared ([`Drawn::shared`]).
    static PLACES_ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Tests for measuring trimmed strokes and nested placed images.
#[cfg(test)]
mod tests {
    use super::*;

    /// The bounds of a 50 pt square with `effects`, given as ids with their params, with Use Preview
    /// Bounds: the box, the placements measured for it, and the subpaths of the outline of its images.
    fn measured_stages(effects: &[(&str, serde_json::Value)]) -> (Rect, usize, usize) {
        use craft_geom::shapes;
        use vectorcraft_doc::Effect;
        use vectorcraft_doc::color::Color;

        let mut doc = Document::new(400.0, 300.0);
        let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
        let mut n = Node::path(id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        doc.insert(Some(layer), 0, n.clone()).unwrap();
        let before = STAGED_PAINTS.get();
        let bounds = bounds_of(&doc, &[id], true).unwrap();
        let measured = STAGED_PAINTS.get() - before;
        let symbols = doc.symbol_boxes();
        let outline = Drawn::new(&symbols).image_outline(&n);
        let subpaths = outline.map_or(0, |g| g.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count());
        (bounds, measured, subpaths)
    }

    /// Placed images inside the places of a later one are measured in every one of those places. The
    /// limit on their draws counts them all, and past it the later image is made of the copied art:
    /// only its own places are measured and outlined.
    #[test]
    fn nested_placed_images_are_measured_within_the_limit_on_their_draws() {
        use serde_json::json;

        let raster = |background: &str| ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
        let copies = |key: &str, n: u32| ("distort.transform", json!({key: 1, "copies": n}));
        let grid = |n: u32| [raster("white"), copies("moveH", n), raster("transparent"), copies("moveV", n)];
        let near = |b: Rect, side: f64| (b.width() - side).abs() < 3.0 && (b.height() - side).abs() < 3.0;
        // 11 places of an image that holds 11.
        let (bounds, measured, subpaths) = measured_stages(&grid(10));
        assert!((22..=crate::MAX_IMAGE_DRAWS).contains(&measured), "{measured}");
        assert_eq!(subpaths, 11 * 11);
        assert!(near(bounds, 60.0), "{bounds:?}");
        // 61 places of an image that holds 61 are 3721, drawn twice.
        let (bounds, measured, subpaths) = measured_stages(&grid(60));
        assert!((61..=4 * 61).contains(&measured), "{measured}");
        assert_eq!(subpaths, 61);
        assert!(near(bounds, 110.0), "{bounds:?}");
        // Eight images nested in the last one, and a longer list.
        for n in [9, 39] {
            let pair = || [raster("white"), ("distort.transform", json!({"moveH": 1}))];
            let mut long: Vec<_> = std::iter::repeat_with(pair).take(n).flatten().collect();
            long.push(("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0})));
            let (bounds, measured, subpaths) = measured_stages(&long);
            assert!((1..=crate::MAX_IMAGE_DRAWS).contains(&measured), "{n}: {measured}");
            assert_eq!(subpaths, 1, "{n}");
            // Moved by `n` pt, with its shadow.
            let moved = n as f64;
            assert!(bounds.inflate(1.0, 1.0).contains_rect(Rect::new(moved, 0.0, moved + 55.0, 55.0)), "{n}: {bounds:?}");
        }
    }

    /// The image of a path without paint, on white and placed 100 pt to the right, is drawn with
    /// sixteen Rasterize effects around it: the last sixteen are counted in the image and around it
    /// apart.
    #[test]
    fn a_placed_image_on_white_of_a_path_without_paint_counts_under_sixteen_rasterize_effects() {
        use craft_geom::shapes;
        use serde_json::json;
        use vectorcraft_doc::Effect;

        let raster = |background: &str| ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
        let mut effects = vec![raster("white"), ("distort.transform", json!({"moveH": 100}))];
        effects.extend(std::iter::repeat_with(|| raster("transparent")).take(16));
        let mut doc = Document::new(400.0, 300.0);
        let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
        let mut n = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        n.appearance.effects = effects.into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        doc.insert(Some(layer), 0, n).unwrap();
        let right = bounds_of(&doc, &[id], true).unwrap().x1;
        assert!((149.0..=151.0).contains(&right), "{right}");
    }

    /// A closed wave of 30,001 anchors, 60,000 pt long: a thousand times larger, it draws more lines
    /// than the budget of a geometry pass.
    fn long_wave() -> PathData {
        use craft_geom::{Anchor, SubPath};

        let anchors = (0..=30_000).map(|i| {
            let x = 2.0 * f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        });
        PathData::single(SubPath::new(anchors.collect(), true))
    }

    /// The shadow of a path or of its fill does not follow a Transform effect that the geometry pass
    /// left out, the path's own or the fill's, so it is measured 10 pt from the art, where it is drawn.
    /// So it is in the area of an image on white.
    #[test]
    fn raster_effects_before_a_skipped_transform_are_measured_where_they_are_drawn() {
        use serde_json::json;
        use vectorcraft_doc::color::Color;

        let art = long_wave();
        let b = art.bounds().unwrap();
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let shadow = || effect("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0}));
        let scale = || effect("distort.transform", json!({"scaleH": 100000, "scaleV": 100000}));
        let image = || effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"}));
        for (case, on_path, on_fill) in [
            ("the path's shadow", vec![shadow(), scale()], vec![]),
            ("the fill's shadow, the path's Transform", vec![scale()], vec![shadow()]),
            ("the fill's shadow and Transform", vec![], vec![shadow(), scale()]),
            ("the fill's shadow in an image on white", vec![scale(), image()], vec![shadow()]),
        ] {
            let mut doc = Document::new(400.0, 300.0);
            let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
            let mut n = Node::path(id, art.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.appearance.effects = on_path;
            n.appearance.fill_mut().unwrap().effects = on_fill;
            doc.insert(Some(layer), 0, n).unwrap();
            let right = bounds_of(&doc, &[id], true).unwrap().x1 - b.x1;
            assert!((9.0..=13.0).contains(&right), "{case}: {right}");
        }
    }

    /// A shadow in an image on white does not follow a Transform effect that the geometry pass left
    /// out, so the box of the image has room for the shadow where it is drawn.
    #[test]
    fn the_box_of_an_image_on_white_leaves_out_a_skipped_transform() {
        use serde_json::json;
        use vectorcraft_doc::color::Color;

        let art = long_wave();
        let b = art.bounds().unwrap();
        let mut doc = Document::new(400.0, 300.0);
        let mut n = Node::path(doc.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects = [
            ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0})),
            ("distort.transform", json!({"scaleH": 100000, "scaleV": 100000})),
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"})),
            ("distort.transform", json!({"moveH": 5})),
        ]
        .into_iter()
        .map(|(id, params)| Effect { id: id.into(), params, visible: true })
        .collect();
        let symbols = doc.symbol_boxes();
        let outline = Drawn::new(&symbols).image_outline(&n).unwrap();
        // The art, 5 pt to the right, and its shadow 10 pt past it, in whole pixels.
        let right = outline.bounding_box().x1 - b.x1;
        assert!((14.0..=20.0).contains(&right), "{right}");
    }

    /// What measuring took.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Work {
        /// The groups of placed images made.
        groups: usize,
        /// The stages of Rasterize images made.
        stages: usize,
        /// The places measured.
        places: usize,
        /// The extents of raster stacks measured.
        extents: usize,
        /// The subpaths that Offset Path was applied to.
        offsets: usize,
    }

    /// A document with a square of side 50 pt for each list of `lists`, effect ids with their params,
    /// the squares 100 pt apart. With `symbol`, each square is the art of a symbol, and an instance at
    /// the origin is in its place. With `masked`, each square has a linked opacity mask. The ids of the
    /// objects.
    fn squares(lists: &[&[(&str, serde_json::Value)]], symbol: bool, masked: bool) -> (Document, Vec<NodeId>) {
        use craft_geom::shapes;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, OpacityMask, Symbol};

        let mut doc = Document::new(400.0, 300.0);
        let layer = doc.layers[0].id;
        let mut ids = vec![];
        for (i, effects) in lists.iter().enumerate() {
            let x = 100.0 * i as f64;
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0));
            let id = doc.alloc_id();
            let mut n = Node::path(id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.appearance.effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            if masked {
                let mut art = n.clone();
                art.id = doc.alloc_id();
                art.appearance.effects.clear();
                n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
            }
            if symbol {
                let name = format!("Square {i}");
                doc.symbols.push(Symbol { name: name.clone(), art: Arc::new(n), dynamic: false });
                n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
            }
            ids.push(n.id);
            doc.insert(Some(layer), 0, n).unwrap();
        }
        (doc, ids)
    }

    /// The box of `ids` with Use Preview Bounds and what measuring it took; with `alone`, with each
    /// place measured by itself. `Err` when an effect was left incomplete.
    fn preview_work(doc: &Document, ids: &[NodeId], alone: bool) -> (Result<Option<Rect>, crate::IncompleteEffect>, Work) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                PLACES_ALONE.set(self.0);
            }
        }

        let _restore = Restore(PLACES_ALONE.replace(alone));
        let counts = || Work {
            groups: GROUPS_MADE.get(),
            stages: STAGES_MADE.get(),
            places: STAGED_PAINTS.get(),
            extents: EXTENTS_MEASURED.get(),
            offsets: crate::geometry::OFFSET_SUBPATHS.with(Cell::get),
        };
        let before = counts();
        let bounds = crate::try_whole_effects(|| bounds_of(doc, ids, true));
        let after = counts();
        let work = Work {
            groups: after.groups - before.groups,
            stages: after.stages - before.stages,
            places: after.places - before.places,
            extents: after.extents - before.extents,
            offsets: after.offsets - before.offsets,
        };
        (bounds, work)
    }

    /// An Offset Path effect, an image of the art on white in 11 places, clipped to the art with
    /// `clipped`, then `last` around them, all of it in `copies` more places.
    fn places_in_places(clipped: bool, last: (&'static str, serde_json::Value), copies: u32) -> [(&'static str, serde_json::Value); 5] {
        use serde_json::json;

        [
            ("path.offsetPath", json!({"offset": 2})),
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "clippingMask": clipped})),
            ("distort.transform", json!({"moveH": 2, "copies": 10})),
            last,
            ("distort.transform", json!({"moveV": 3, "rotate": 10, "copies": copies})),
        ]
    }

    /// An Offset Path effect, a shadow that each of three copies carries, an image of them on white
    /// that is moved, then a shadow around it, all of it in `copies` more places. The copies carry the
    /// shadow on a path with a linked opacity mask only as the member of its [`placed_image_group`].
    fn moved_image_of_copies(copies: u32) -> [(&'static str, serde_json::Value); 7] {
        use serde_json::json;

        let shadow = ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}));
        [
            ("path.offsetPath", json!({"offset": 2})),
            shadow.clone(),
            ("distort.transform", json!({"moveH": 60, "copies": 2})),
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"})),
            ("distort.transform", json!({"moveH": 4})),
            shadow,
            ("distort.transform", json!({"moveV": 3, "rotate": 10, "copies": copies})),
        ]
    }

    /// Checks that `effects`, given how many copies its last Transform effect makes, need as much work
    /// for 11 outer places as for 2, apart from measuring each place. The squares are as in [`squares`].
    fn assert_places_share(case: &str, (symbol, masked): (bool, bool), effects: impl Fn(u32) -> Vec<(&'static str, serde_json::Value)>) {
        let case = format!("{case}, in a symbol: {symbol}");
        let work = |copies| {
            let (doc, ids) = squares(&[&effects(copies)], symbol, masked);
            let (bounds, work) = preview_work(&doc, &ids, false);
            assert!(matches!(bounds, Ok(Some(_))), "{case}: {bounds:?}");
            work
        };
        let (few, many) = (work(1), work(10));
        assert!(few.groups > 0 && few.stages > 0 && few.extents > 0 && few.offsets > 0, "{case}: {few:?}");
        assert_eq!(Work { places: few.places, ..many }, few, "{case}");
        assert!(many.places > few.places, "{case}: each place is still measured");
    }

    /// The group of placed images, the stages with their places, the geometry of the art, the extents
    /// and the outlines that images clip to are made as often for 11 outer places as for 2, for a path
    /// in a layer and for one that is the art of a symbol.
    #[test]
    fn the_places_of_an_image_share_its_group_its_stage_and_its_geometry() {
        use serde_json::json;

        let shadow = ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}));
        let clip = ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "clippingMask": true}));
        for (last, around) in [("a shadow", shadow), ("a clipped image", clip)] {
            for (clipped, symbol) in [(false, false), (false, true), (true, false), (true, true)] {
                let case = format!("{last} around, inner images clipped: {clipped}");
                assert_places_share(&case, (symbol, false), |copies| places_in_places(clipped, around.clone(), copies).to_vec());
            }
        }
    }

    /// The copies that carry a shadow inside the image of a path with a linked opacity mask are made
    /// once for all the outer places.
    #[test]
    fn the_places_of_an_image_share_the_copies_in_a_masked_path() {
        for symbol in [false, true] {
            assert_places_share("a masked path", (symbol, true), |copies| moved_image_of_copies(copies).to_vec());
        }
    }

    /// Sharing what the places of an image are measured with leaves their box, and whether an effect
    /// was left incomplete, exactly as measuring each place by itself does.
    #[test]
    fn places_that_share_their_measurements_keep_the_bounds() {
        use serde_json::json;

        let raster = |more: serde_json::Value| {
            let mut params = json!({"useDocumentResolution": false, "resolution": 72});
            params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            ("rasterize", params)
        };
        let last = [
            ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 3})),
            ("stylize.feather", json!({"radius": 4})),
            raster(json!({"background": "white"})),
            raster(json!({"background": "transparent"})),
            raster(json!({"clippingMask": true})),
        ];
        let mut lists: Vec<Vec<(&str, serde_json::Value)>> = last.iter().map(|last| places_in_places(false, last.clone(), 4).to_vec()).collect();
        // The inner images clip to the art, with a shadow around them and with an image that clips to them.
        lists.extend([&last[0], &last[4]].map(|last| places_in_places(true, last.clone(), 4).to_vec()));
        // Three levels, the middle one turned.
        let mut deep = places_in_places(false, last[2].clone(), 2).to_vec();
        deep.extend([last[0].clone(), ("distort.transform", json!({"moveH": 7, "scaleH": 120, "copies": 2}))]);
        lists.push(deep);
        // The inner copies stop at the reach of 1e9 pt, which leaves the effect incomplete.
        lists.push(vec![
            last[2].clone(),
            ("distort.transform", json!({"moveH": 1.0e7, "copies": 150})),
            last[0].clone(),
            ("distort.transform", json!({"moveV": 5, "copies": 2})),
        ]);
        // On a path with a linked opacity mask, copies that carry a shadow inside a placed image.
        let masked = lists.len();
        lists.push(moved_image_of_copies(4).to_vec());
        for (i, list) in lists.iter().enumerate() {
            for symbol in [false, true] {
                let (doc, ids) = squares(&[list], symbol, i == masked);
                let (alone, _) = preview_work(&doc, &ids, true);
                let (together, _) = preview_work(&doc, &ids, false);
                assert_eq!(together, alone, "list {i}, in a symbol: {symbol}");
                assert_ne!(together, Ok(None), "list {i}, in a symbol: {symbol}");
            }
        }
    }

    /// The box on the page that an image inside a placed image is made over is measured once for all
    /// the outer places, so its places are added to the others instead of multiplied by them.
    #[test]
    fn the_box_on_the_page_is_measured_once_for_all_the_places() {
        use serde_json::json;

        let raster = |background: &str| ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
        let copies = |key: &str| ("distort.transform", json!({key: 1, "copies": 10}));
        let (doc, ids) = squares(&[&[raster("white"), copies("moveH"), raster("transparent"), copies("moveV")]], false, false);
        let (bounds, work) = preview_work(&doc, &ids, false);
        // 11 outer places, 11 inner ones in each, and 11 more for the box on the page.
        assert_eq!(work.places, 11 + 11 * 11 + 11);
        let (alone, apart) = preview_work(&doc, &ids, true);
        // The original is not moved, so only the 10 copies need a box on the page.
        assert_eq!(apart.places, 11 + 11 * 11 + 10 * 11);
        assert_eq!(bounds, alone);
    }

    /// Two paths with the same effects each have a group and stages of their own, and each keeps its
    /// own box.
    #[test]
    fn placed_images_of_two_paths_are_not_shared() {
        use serde_json::json;

        let effects = places_in_places(false, ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0})), 10);
        for symbol in [false, true] {
            let (doc, ids) = squares(&[&effects, &effects], symbol, false);
            let [a, b] = [0, 1].map(|i| preview_work(&doc, &ids[i..=i], false));
            let (both, work) = preview_work(&doc, &ids, false);
            assert_ne!(a.0, b.0, "in a symbol: {symbol}");
            assert_eq!(both, a.0.and_then(|x| Ok(union_opt(x, b.0?))), "in a symbol: {symbol}");
            assert_eq!(work.groups, a.1.groups + b.1.groups, "in a symbol: {symbol}");
            assert_eq!(work.stages, a.1.stages + b.1.stages, "in a symbol: {symbol}");
        }
    }

    /// A black fill with `effects` of its own, ids with their params.
    fn filled(effects: &[(&str, serde_json::Value)]) -> FillLayer {
        use vectorcraft_doc::Effect;
        use vectorcraft_doc::color::Color;

        let effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        FillLayer { effects, ..FillLayer::new(Paint::solid(Color::BLACK)) }
    }

    /// Three fills with an Offset Path effect and an image of their own, on white or, with `clipped`,
    /// clipped to the fill.
    fn three_fills(clipped: bool) -> Vec<AppearanceItem> {
        use serde_json::json;

        let background = if clipped { "transparent" } else { "white" };
        let image = json!({"useDocumentResolution": false, "resolution": 72, "background": background, "clippingMask": clipped});
        [2, 5, 8].map(|offset| AppearanceItem::Fill(filled(&[("path.offsetPath", json!({"offset": offset})), ("rasterize", image.clone())]))).to_vec()
    }

    /// [`squares`] with one square that `items` paint, and its id or that of the instance in its place.
    fn painted_square(items: Vec<AppearanceItem>, effects: &[(&str, serde_json::Value)], symbol: bool) -> (Document, Vec<NodeId>) {
        let (mut doc, ids) = squares(&[effects], symbol, false);
        let square = if symbol { Arc::make_mut(&mut doc.symbols[0].art) } else { doc.node_mut(ids[0]).unwrap() };
        square.appearance.items = items;
        (doc, ids)
    }

    /// An image on white of the square, in `copies` more places, each turned further.
    fn turned_image(copies: u32) -> [(&'static str, serde_json::Value); 2] {
        use serde_json::json;

        [
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"})),
            ("distort.transform", json!({"moveV": 3, "rotate": 10, "copies": copies})),
        ]
    }

    /// The paint of `fills` in the places of a [`turned_image`], and how many subpaths Offset Path was
    /// applied to for it, when `kept` bytes are held before it.
    fn fills_in_places(fills: Vec<AppearanceItem>, copies: u32, kept: usize) -> (Rect, usize) {
        let (doc, ids) = painted_square(fills, &turned_image(copies), false);
        let symbols = doc.symbol_boxes();
        let drawn = Drawn::new(&symbols);
        drawn.kept.set(kept);
        let offsets = || crate::geometry::OFFSET_SUBPATHS.with(Cell::get);
        let before = offsets();
        let bounds = drawn.staged_paint(doc.node(ids[0]).unwrap(), Affine::IDENTITY).flatten().unwrap();
        assert_eq!(drawn.kept.get(), kept, "what the places kept is let go");
        assert!(drawn.placed.borrow().is_empty(), "what the places kept is let go");
        (bounds, offsets() - before)
    }

    /// The geometry of each fill with raster effects of its own is made once for all the places of an
    /// image, and so is the outline its own image clips to.
    #[test]
    fn the_places_of_an_image_share_the_art_of_each_fill() {
        for (clipped, each) in [(false, 1), (true, 2)] {
            for copies in [1, 10] {
                let (_, offsets) = fills_in_places(three_fills(clipped), copies, 0);
                // The three fills together, then each by itself.
                assert_eq!(offsets, 3 + 3 * each, "clipped: {clipped}, {copies} copies");
            }
        }
    }

    /// The paint without a fill at 0% opacity is made once for all the places of an image.
    #[test]
    fn the_places_of_an_image_share_the_paint_without_a_fill_at_0_percent() {
        use serde_json::json;

        let fill = |offset: i32, opacity: f32| FillLayer { opacity, ..filled(&[("path.offsetPath", json!({"offset": offset}))]) };
        for copies in [1, 10] {
            let fills = vec![AppearanceItem::Fill(fill(9, 0.0)), AppearanceItem::Fill(fill(2, 1.0))];
            let (_, offsets) = fills_in_places(fills, copies, 0);
            // The two fills together, the shown one for the paint, then each by itself for the area of
            // the image.
            assert_eq!(offsets, 2 + 1 + 2, "{copies} copies");
        }
    }

    /// Past the limit on the bytes kept, each place makes the art of the fills again, and the box is
    /// the same.
    #[test]
    fn fills_past_the_limit_on_kept_bytes_keep_the_bounds() {
        for clipped in [false, true] {
            let (doc, ids) = painted_square(three_fills(clipped), &turned_image(10), false);
            let symbols = doc.symbol_boxes();
            let stage = Drawn::new(&symbols).raster_stage(doc.node(ids[0]).unwrap()).unwrap();
            let copy = with_item_alone(&stage.node, &stage.node.appearance.items[0]).held_bytes();
            let (bounds, all) = fills_in_places(three_fills(clipped), 10, 0);
            // Room for the copy of one fill without its art, and for nothing.
            let (one_bounds, one) = fills_in_places(three_fills(clipped), 10, MAX_KEPT_BYTES - copy);
            let (none_bounds, none) = fills_in_places(three_fills(clipped), 10, MAX_KEPT_BYTES);
            assert_eq!([one_bounds, none_bounds], [bounds; 2], "clipped: {clipped}");
            // The kept copy keeps its box on the page, which each of the 11 places takes for a fill on
            // white, so there only the box in the place makes the art again.
            let shared = if clipped { 0 } else { 11 };
            assert!(all < one && one + shared <= none, "clipped: {clipped}: {all}, {one}, {none}");
            // Each of the places makes the art of each fill at least once.
            assert!(none >= 3 + 3 * 11, "clipped: {clipped}: {none}");
        }
    }

    /// Sharing the art of the fills and strokes with raster effects of their own, and of the paint
    /// without a fill at 0% opacity, leaves the box exactly as measuring each place by itself does.
    #[test]
    fn places_that_share_their_fills_and_strokes_keep_the_bounds() {
        use serde_json::json;
        use vectorcraft_doc::color::Color;

        let image = |background: &str| ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
        let clip = ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "clippingMask": true}));
        let offset = |by: i32| ("path.offsetPath", json!({"offset": by}));
        let flood = (crate::SVG_FILTER, json!({"xml": r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##}));
        let stroke = |effects: &[(&str, serde_json::Value)]| {
            AppearanceItem::Stroke(StrokeLayer { effects: filled(effects).effects, ..StrokeLayer::new(Paint::solid(Color::BLACK), 6.0) })
        };
        let faint = |effects: &[(&str, serde_json::Value)]| AppearanceItem::Fill(FillLayer { opacity: 0.0, ..filled(effects) });
        let paints = [
            ("fills on white", three_fills(false)),
            ("clipped fills", three_fills(true)),
            ("transparent image", vec![AppearanceItem::Fill(filled(&[offset(4), image("transparent")]))]),
            ("filter", vec![AppearanceItem::Fill(filled(&[offset(4), flood]))]),
            ("strokes", vec![stroke(&[offset(3), clip]), stroke(&[image("white")])]),
            ("fills at 0%", vec![faint(&[offset(9), image("white")]), faint(&[offset(20)]), AppearanceItem::Fill(filled(&[offset(2)]))]),
        ];
        let shadow = ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 3}));
        let lists = [turned_image(4).to_vec(), places_in_places(false, shadow.clone(), 4).to_vec(), places_in_places(true, shadow, 4).to_vec()];
        for (case, items) in &paints {
            for (i, list) in lists.iter().enumerate() {
                for symbol in [false, true] {
                    let (doc, ids) = painted_square(items.clone(), list, symbol);
                    let (alone, _) = preview_work(&doc, &ids, true);
                    let (together, _) = preview_work(&doc, &ids, false);
                    assert_eq!(together, alone, "{case}, list {i}, in a symbol: {symbol}");
                    assert_ne!(together, Ok(None), "{case}, list {i}, in a symbol: {symbol}");
                }
            }
        }
    }

    #[test]
    fn symbol_instance_fill_effect_changes_preview_bounds() {
        use craft_geom::shapes;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, Symbol};

        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        let art = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut doc = Document::new(400.0, 300.0);
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(art), dynamic: false });
        let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        instance.appearance.set_fill(Paint::None);
        instance.appearance.fill_mut().unwrap().effects.push(Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 30}),
            visible: true,
        });
        let symbols = doc.symbol_boxes();
        assert_eq!(instance.geometric_bounds_with(&symbols), Some(frame));
        assert_eq!(visual_bounds(&symbols, &instance), Some(Rect::new(30.0, 0.0, 130.0, 100.0)));
    }

    /// The drop shadow of a symbol's art counts in an instance's preview bounds whatever the
    /// visibility of the art's root, as the canvas draws it.
    #[test]
    fn preview_bounds_reach_the_shadow_of_symbol_art_whose_root_is_hidden() {
        use craft_geom::shapes;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, Symbol};

        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        let measured = |visible: bool| {
            let mut art = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let shadow = serde_json::json!({"x": 30, "y": 0, "blur": 0});
            art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
            art.visible = visible;
            let mut doc = Document::new(400.0, 300.0);
            doc.symbols.push(Symbol { name: "Shadowed".into(), art: Arc::new(art), dynamic: false });
            let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
            let instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Shadowed".into(), xf: Affine::IDENTITY });
            doc.insert(Some(layer), 0, instance).unwrap();
            bounds_of(&doc, &[id], true).unwrap()
        };
        let hidden = measured(false);
        assert!(hidden.x1 > frame.x1, "{hidden:?}");
        assert_eq!(hidden, measured(true));
    }

    /// Thin curves keep their usual bounds, and wide curves in symbols still leave area text measured by its frame.
    #[test]
    fn untrimmed_curves_keep_the_preview_bounds() {
        use craft_geom::{Point, shapes};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{CharStyle, EnvelopeKind, RepeatKind, RepeatSpec, Symbol, TextKind, TextObject};

        let frame = Rect::new(0.0, 0.0, 300.0, 200.0);
        let mut text = TextObject::point(Point::ZERO, "Area text", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(frame) };
        let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        let curve = shapes::ellipse(Rect::new(70.0, 50.0, 100.0, 80.0));
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.5);
        let path = Arc::new(Node::path(NodeId(2), curve.clone(), ap.clone()));
        let wide = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 80.0);
        let wide_path = Arc::new(Node::path(NodeId(9), curve, wide));
        let art = Node::group(NodeId(3), vec![text.clone(), path.clone()]);
        let wide_group = Node::group(NodeId(10), vec![text, wide_path]);
        let mut doc = Document::new(400.0, 300.0);
        doc.symbols.push(Symbol { name: "Area text and curve".into(), art: Arc::new(art), dynamic: false });
        doc.symbols.push(Symbol { name: "Area text and wide curve".into(), art: Arc::new(wide_group), dynamic: false });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Area text and curve".into(), xf: Affine::IDENTITY });
        let wide_instance = Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "Area text and wide curve".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(NodeId(12), vec![Arc::new(instance.clone()), path.clone()]);
        group.appearance = ap.into();
        let envelope = Node::new(
            NodeId(5),
            NodeKind::Envelope {
                content: vec![path.clone()],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        );
        let mut other = (*path).clone();
        other.id = NodeId(6);
        other.transform(Affine::translate((70.0, 10.0)), false);
        let blend = Node::new(NodeId(7), NodeKind::Blend { children: vec![path.clone(), Arc::new(other)], spec: Default::default() });
        let repeat =
            Node::new(NodeId(8), NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Mirror { angle: 35.0, center: Point::ZERO }, source: vec![path] }));
        let symbols = doc.symbol_boxes();
        assert_eq!(stroke::with_trim_inner_lobes(false, || visual_bounds(&symbols, &instance)), Some(frame));
        stroke::with_trim_inner_lobes(true, || {
            assert!(Drawn::new(&symbols).drawn_art(&wide_instance).is_some());
            assert_eq!(visual_bounds(&symbols, &wide_instance), Some(frame));
        });
        for n in [instance, group, envelope, blend, repeat] {
            for a in [Affine::IDENTITY, Affine::rotate(0.5)] {
                let original = stroke::with_trim_inner_lobes(false, || bounds_in(&symbols, &n, a));
                let trimmed = stroke::with_trim_inner_lobes(true, || bounds_in(&symbols, &n, a));
                assert_eq!(trimmed, original, "{}", n.id.0);
            }
        }
    }

    /// An envelope whose top mesh edge approximates a quarter circle of radius 30.
    fn tight_envelope(id: NodeId, content: Arc<Node>) -> Node {
        use craft_geom::{Point, Vec2};
        use vectorcraft_doc::live::EnvelopeKind;

        let r = 30.0 * std::f64::consts::FRAC_1_SQRT_2;
        let h = r * (4.0 / 3.0) * (std::f64::consts::PI / 8.0).tan();
        let (start, end) = (Point::new(r, -r), Point::new(r, r));
        let (across, down) = (Vec2::new(h, h), Vec2::new(10.0, 0.0));
        let z = Vec2::ZERO;
        Node::new(
            id,
            NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(EnvelopeKind::Mesh {
                    rows: 1,
                    cols: 1,
                    points: vec![start, end, start + down, end + down],
                    handles: vec![
                        [across, z, down / 3.0, z],
                        [z, Vec2::new(h, -h), down / 3.0, z],
                        [across, z, z, -down / 3.0],
                        [z, Vec2::new(h, -h), z, -down / 3.0],
                    ],
                }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        )
    }

    /// An envelope can bend a straight stroke inside nested symbol art enough to trim it.
    #[test]
    fn preview_bounds_trim_an_enveloped_symbol_stroke() {
        use craft_geom::BezPath;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{LineCap, Symbol};

        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY });
        let source = instance.geometric_bounds().unwrap();
        let mut line = BezPath::new();
        line.move_to((source.x0, source.y0));
        line.line_to((source.x1, source.y0));
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        appearance.stroke_mut().unwrap().cap = LineCap::Butt;
        let line = Node::path(NodeId(2), PathData::from_bezpath(&line), appearance);
        let nested = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY });
        let mut doc = Document::new(400.0, 300.0);
        doc.symbols.push(Symbol { name: "Nested".into(), art: Arc::new(nested), dynamic: false });
        doc.symbols.push(Symbol { name: "Line".into(), art: Arc::new(line), dynamic: false });
        let envelope = tight_envelope(NodeId(4), Arc::new(instance));
        let symbols = doc.symbol_boxes();
        let (expanded, untrimmed, estimate) = stroke::with_trim_inner_lobes(false, || {
            let expanded = expanded_live_group(Some(&doc), &envelope);
            let untrimmed = visual_bounds(&symbols, &expanded).unwrap();
            (expanded, untrimmed, visual_bounds(&symbols, &envelope))
        });
        stroke::with_trim_inner_lobes(true, || {
            let trimmed = visual_bounds(&symbols, &expanded).unwrap();
            assert!(trimmed.x0 > untrimmed.x0);
            assert_ne!(Some(trimmed), estimate);
            assert_eq!(visual_bounds(&symbols, &envelope), Some(trimmed));
        });
    }

    /// A container's own stroke trims where its envelope bends a straight source path.
    #[test]
    fn preview_bounds_trim_a_group_stroke_around_an_envelope() {
        use craft_geom::BezPath;
        use vectorcraft_doc::{LineCap, color::Color};

        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        let source = Node::path(NodeId(1), PathData::from_bezpath(&line), Appearance::default());
        let envelope = tight_envelope(NodeId(2), Arc::new(source));
        let mut group = Node::group(NodeId(3), vec![Arc::new(envelope)]);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        appearance.stroke_mut().unwrap().cap = LineCap::Butt;
        group.appearance = appearance.into();

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let (evaluated, untrimmed, evaluated_untrimmed) = stroke::with_trim_inner_lobes(false, || {
            let evaluated = evaluate_container(Some(&doc), &group).unwrap();
            let evaluated_untrimmed = visual_bounds(&symbols, &evaluated).unwrap();
            (evaluated, visual_bounds(&symbols, &group).unwrap(), evaluated_untrimmed)
        });
        stroke::with_trim_inner_lobes(true, || {
            assert!(draws_geometry(&symbols, &group));
            let trimmed = visual_bounds(&symbols, &group).unwrap();
            assert!(trimmed.x0 > untrimmed.x0);
            assert!(trimmed.x0 > evaluated_untrimmed.x0);
            assert_eq!(Some(trimmed), visual_bounds(&symbols, &evaluated));
        });
    }

    /// A container's own stroke can trim around the curves of a glyph outline.
    #[test]
    fn preview_bounds_trim_a_group_stroke_around_text() {
        use craft_geom::Point;
        use vectorcraft_doc::{CharStyle, TextObject, color::Color};

        // Load the default face even when the text crate is built without bundled fonts.
        vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
        let style = CharStyle { size: 40.0, ..Default::default() };
        let text = TextObject::point(Point::new(100.0, 100.0), "O", style);
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let mut group = Node::group(NodeId(2), vec![Arc::new(text)]);
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0).into();

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let untrimmed = stroke::with_trim_inner_lobes(false, || visual_bounds(&symbols, &group).unwrap());
        stroke::with_trim_inner_lobes(true, || {
            let evaluated = evaluate_container(Some(&doc), &group).unwrap();
            let trimmed = visual_bounds(&symbols, &group).unwrap();
            assert_eq!(Some(trimmed), visual_bounds(&symbols, &evaluated));
            assert_eq!(trimmed.union(untrimmed), untrimmed);
            assert_ne!(trimmed, untrimmed);
        });
    }

    /// A painted type path supplies curves to live art and straight segments to an envelope.
    #[test]
    fn live_content_checks_painted_type_path_strokes() {
        use craft_geom::{BezPath, Point};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let doc = Document::new(400.0, 300.0);
        let symbols = doc.symbol_boxes();
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((30.0, 0.0));
        stroke::with_trim_inner_lobes(true, || {
            let drawn = Drawn::new(&symbols);
            for curved in [false, true] {
                if curved {
                    path.quad_to((40.0, 10.0), (30.0, 20.0));
                }
                let mut text = TextObject::point(Point::ZERO, "Type on a path", CharStyle::default());
                text.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
                text.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 30.0)));
                let n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
                assert!(drawn.live_content_has_stroke(&n, true));
                assert_eq!(drawn.live_content_has_stroke(&n, false), curved);
            }
        });
    }

    /// A trimmed type path contributes its outline alongside the text's own bounds.
    #[test]
    fn a_trimmed_type_path_keeps_the_text_bounds() {
        use craft_geom::{BezPath, Point, kurbo};
        use vectorcraft_doc::{CharStyle, LineCap, TextKind, TextObject};

        let center = Point::new(200.0, 150.0);
        let mut path = BezPath::new();
        let angle = std::f64::consts::FRAC_PI_4;
        path.move_to(center + (30.0 * angle.cos(), -30.0 * angle.sin()));
        kurbo::Arc::new(center, (30.0, 30.0), -angle, 2.0 * angle, 0.0).to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let mut st = StrokeLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK), 150.0);
        st.cap = LineCap::Butt;
        let mut t = TextObject::point(Point::ZERO, "Type on a path", CharStyle::default());
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone())));
        let mut painted = text.clone();
        t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Stroke(st.clone())], ..Default::default() }));
        painted.kind = NodeKind::Text(Box::new(t));

        let d = Document::new(400.0, 300.0);
        let symbols = d.symbol_boxes();
        let frame = painted.type_path_shape().unwrap();
        stroke::with_trim_inner_lobes(true, || {
            assert!(draws_geometry(&symbols, &painted));
            let measure = |n: &Node, text: &Node, a| {
                let frame_bounds = bounds_in(&symbols, &frame, a);
                let text_bounds = text.bounds_in(&symbols, a, true);
                assert_eq!(bounds_in(&symbols, n, a), union_opt(frame_bounds, text_bounds));
            };
            measure(&painted, &text, Affine::IDENTITY);
            assert!(visual_bounds(&symbols, &painted).unwrap().x0 > painted.visual_bounds_with(&symbols).unwrap().x0);

            let mut text = text;
            let item = AppearanceItem::Stroke(StrokeLayer::new(st.paint, 200.0));
            text.appearance.items.push(item.clone());
            painted.appearance.items.push(item);
            measure(&painted, &text, Affine::rotate(0.5));

            let NodeKind::Text(t) = &mut painted.kind else { panic!("not text") };
            let frame_paint = t.type_path_paint.as_deref_mut().unwrap();
            frame_paint.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 180.0}),
                visible: true,
            });
            let moved_frame = painted.type_path_shape().unwrap();
            assert!(visual_bounds(&symbols, &moved_frame).unwrap().x1 > visual_bounds(&symbols, &frame).unwrap().x1);
            assert_eq!(visual_bounds(&symbols, &painted), union_opt(visual_bounds(&symbols, &moved_frame), visual_bounds(&symbols, &text)));
        });
    }

    /// An inside stroke on coincident even-odd contours has an empty region and keeps its conservative bounds.
    #[test]
    fn an_empty_trimmed_outline_keeps_the_original_bounds() {
        use craft_geom::{FillRule, shapes::ellipse};
        use vectorcraft_doc::{StrokeAlign, color::Color};

        let mut path = ellipse(Rect::new(10.0, 10.0, 70.0, 70.0));
        path.subpaths.extend(path.subpaths.clone());
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
        st.align = StrokeAlign::Inside;
        let mut n = Node::new(NodeId(1), NodeKind::Path { path: path.clone(), rule: FillRule::EvenOdd, live: None, clipping: false, guide: false });
        n.appearance.items.push(AppearanceItem::Stroke(st.clone()));

        let d = Document::new(100.0, 100.0);
        let symbols = d.symbol_boxes();
        stroke::with_trim_inner_lobes(true, || {
            assert!(stroke::loses_inner_lobe(&path.to_bezpath(), &st));
            assert!(stroke::outline_region(&path, FillRule::EvenOdd, &st).is_empty());
            assert!(trimmed_path_art(&n).is_none());
            let original = n.visual_bounds_with(&symbols);
            assert!(original.is_some());
            assert_eq!(visual_bounds(&symbols, &n), original);
            let a = Affine::rotate(0.5);
            assert_eq!(bounds_in(&symbols, &n, a), n.bounds_in(&symbols, a, true));
        });
    }

    /// The fill that replaces a trimmed stroke keeps the stroke's opacity, blend mode, visibility and overprint.
    #[test]
    fn a_trimmed_stroke_outline_keeps_the_stroke_opacity_and_blend() {
        use craft_geom::{FillRule, shapes::ellipse};
        use vectorcraft_doc::color::{BlendMode, Color};

        let path = ellipse(Rect::new(10.0, 10.0, 70.0, 70.0));
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
        (st.opacity, st.blend, st.overprint) = (0.25, BlendMode::Multiply, true);
        let mut n = Node::new(NodeId(1), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
        n.appearance.items.push(AppearanceItem::Stroke(st.clone()));

        stroke::with_trim_inner_lobes(true, || {
            let art = trimmed_path_art(&n).expect("the stroke is trimmed");
            let mut fills = vec![];
            art.walk(&mut |c| {
                for item in &c.appearance.items {
                    if let AppearanceItem::Fill(f) = item {
                        fills.push(f.clone());
                    }
                }
            });
            assert_eq!(fills.len(), 1, "{fills:?}");
            let f = &fills[0];
            assert_eq!(f.paint, st.paint);
            assert_eq!((f.opacity, f.blend, f.visible, f.overprint), (st.opacity, st.blend, st.visible, st.overprint));
        });
    }
}
