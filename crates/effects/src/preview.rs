//! Use Preview Bounds: objects measured as they are drawn, with geometry, projected 3D and raster
//! effects and with inner stroke lobes trimmed when the preference is on.
//!
//! [`drawn_art`] gives an object whose geometry effects change what it draws as plain art. A path
//! or compound path is given as its effected geometry, and a fill or stroke with geometry effects
//! of its own paints its own geometry. Type, images, live objects and symbol instances are given as
//! their reshaped art ([`reshape`]), and a symbol instance is also given as its reshaped art when
//! its symbol's art has geometry effects. For clicks, the raised parts of an Intertwine group keep
//! the ids of the objects they are drawn from ([`intertwine_group`]). Groups and layers with geometry
//! or Pathfinder effects of their own, or with a fill or stroke of their own that has geometry
//! effects or paints members with geometry effects, are given as their evaluated art
//! ([`drawn_container`]). Blends, envelopes and repeats whose objects have geometry effects are
//! given as their evaluated art ([`expanded_live_group`]), with each of those objects given as its
//! own art. A clip group or layer whose clipping path has geometry effects is measured by the region
//! those effects move the path to, which the renderer clips by, and by its strokes as drawn; for clicks
//! and marquees the region is that path's geometry before its effects.
//! Fills and strokes that paint nothing (hidden, or painted None) are left out. Extrude & Bevel, Revolve,
//! Inflate and Rotate are measured by the same projected vector art the renderer draws, with
//! any geometry effects after projection applied to that art. Strokes without brushes that lose
//! lobes are measured by their filled outlines after geometry effects, including in groups, live
//! objects and symbol instances. [`drawn_art`], which clicks and marquees use, leaves 3D effects unprojected
//! and keeps strokes as strokes. [`bounds_of`],
//! [`oriented_bounds`] and [`anchor_bounds`] measure the visual bounds of that art, strokes
//! and the brush art of brushed strokes ([`Drawn::shown_brush_box`]) included, where
//! [`Document::bounds_of`], [`Document::oriented_bounds`] and
//! [`Selection::anchor_bounds`] measure the objects themselves. [`bounds_of`],
//! [`oriented_bounds`], [`anchor_bounds`] and the `_with` forms below also take in what raster
//! effects paint past the art. The measured reach includes Drop Shadow, Outer Glow, Gaussian
//! Blur, pixel filters, and Rasterize images. These effects are measured for each painted fill
//! and stroke, the members of unclipped groups, the strokes of clipping paths, the frames of area
//! type and the paths of type on a path, the art that symbol instances place, and the pieces that
//! blends, envelopes and repeats draw ([`Drawn::live_art`]). The measurement
//! evaluates container appearance rows and Transform copies before measuring their effects. The
//! effects of a group, layer or Intertwine group that a 3D effect draws as solids are measured around
//! the solids ([`Drawn::paint_solids`]). Rasterize with Create
//! Clipping Mask clips the effects before it to the outline, which moves with any later Transform
//! placement, or to the image of an earlier Rasterize on white; an outline that fills nothing
//! leaves no paint for later effects. A Rasterize on white paints the whole image, which has the room
//! the effects before it need on every side. An object's own effects spread what it paints, without
//! unpainted members, fills and strokes at 0% opacity, and art outside a clip; its editing box is
//! added afterwards. Objects at zero opacity keep their editing bounds ([`Drawn::paint`],
//! [`spread_stack`]). [`BlurReach::Room`] also measures the raster effects of visible objects, fills
//! and strokes at 0% opacity. [`visual_bounds`] and [`bounds_in`] measure the art without raster effects.
//! In one object, the art of at most 4,096 symbol instances is measured with its geometry, 3D and
//! raster effects and trimmed strokes, and the other instances in it are measured without them.
//! Instances that place the same art alike count once for its raster effects ([`Drawn::shares_symbol_paint`]),
//! and the art of a Rasterize image counts once for all the places of the image ([`Drawn::staged_paint`]).
//! Evaluating the blends, envelopes and repeats in one object for the raster effects in them makes at
//! most 131,072 objects, and past that the others are measured without those effects. Those with a
//! geometry or 3D effect or a perspective of their own do not count. The passes that measure an
//! object once more, for the images in it, have allowances of their own and share [`MAX_WORK`].
//! [`bounds_of_with`], [`oriented_bounds_with`] and [`anchor_bounds_with`] measure as these do and,
//! for selection controls. They omit hidden group members and, with [`Measure::glyphs`], take
//! point type by the ink of its glyphs (Measure Type by Glyph Bounds).

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Line, ParamCurve, PathData, PathEl, PathSeg, Point, Rect, Shape, Vec2, union_opt};
use vectorcraft_doc::appearance::FillLayer;
use vectorcraft_doc::contour_corners::painted_box;
use vectorcraft_doc::hit::{drawn_document, outermost, placed_within};
use vectorcraft_doc::node::ClipShapes;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendOrientation, Document, Effect, Node, NodeId, NodeKind, OrientedBox, RepeatKind, Scaling, Selection, StrokeLayer,
    SymbolBoxes,
};

use crate::addons::halftone::{Halftone, drawn_reach, has_halftone, with_dot_reach};
use crate::brush_box::{brush_art_box_grown, shown_brush_art_box};
use crate::geometry::Budget;
use crate::group::has_own_paint;
use crate::raster::drawn_rasterize;
use crate::reshape::{art_cost, geometry_effects, leaf_geometry};
use crate::stroke;
use crate::{
    GeomContext, PixelFx, RasterFx, apply_geometry_carrying, apply_geometry_with, art_stage_maps, container_outer_effects, copies_carry_raster,
    crop_marks_art, cuts_to_stroke, drawn_container, draws, evaluate_container, expanded_live_group, expanded_live_group_charged, finish_solids,
    has_adjustment, has_container_appearance, has_copied_row_raster, has_crop_marks, has_geometry, has_instance_row_raster, has_item_geometry,
    has_outer_crop_marks, has_pathfinder, has_revolve, has_solid, has_transform_art, has_type_row_raster, images_copies, images_transform_art,
    is_pathfinder, item_effects_in, needs_bake, needs_outline, outer_effects, outline_art, paints, placed_image_group, places_art_images,
    raster_effects, raster_effects_of, rasterize_stage, reshape, revolve_art_in, solid_art_in, solids_may_carry_raster, stage_maps, staged,
    without_carried_marks, without_clipped_raster, without_outer_crop_marks,
};

/// Most symbol instances in one object whose art [`Drawn`] measures with geometry or 3D effects
/// or trimmed strokes: past it, the other instances in the object are measured without those.
const MAX_INSTANCES: usize = 4096;

/// Most objects that evaluating the blends, envelopes and repeats in one object can make to measure
/// the raster effects in them: past it, the others are measured without those effects. Those with a
/// geometry or 3D effect or a perspective of their own do not count.
const MAX_LIVE_OBJECTS: usize = 1 << 17;

/// Most work in measuring one object, over all the passes that have allowances of their own
/// ([`Drawn::apart`]): each pass counts as 1, each object that a live object makes as 1, and each
/// symbol instance as [`INSTANCE_WORK`]. Past it, the rest is measured without the effects in it.
const MAX_WORK: usize = 16 * MAX_LIVE_OBJECTS;

/// What one symbol instance takes from [`MAX_WORK`].
const INSTANCE_WORK: usize = MAX_LIVE_OBJECTS / MAX_INSTANCES;

/// Most objects and anchors of brush art made to measure the Rasterize images of one object
/// ([`Drawn::brush_extent`]). Past it, the rest is measured by the strokes that the brushes draw along.
const MAX_BRUSH_ART: usize = 4 * crate::MAX_LOOKED_AT;

/// Most objects and anchors of brush art made for the box of all the objects measured together
/// ([`BrushBoxes`]).
const MAX_SHOWN_BRUSH_ART: usize = crate::MAX_LOOKED_AT;

/// Most objects looked at to find that brush art.
const MAX_BRUSH_HOLDERS: usize = 4 * crate::MAX_LOOKED_AT;

/// The brushes of one document, read once for all the measurements that share this, and how much brush
/// art the current measurement can still make to take it into its boxes. Past
/// [`MAX_SHOWN_BRUSH_ART`] objects and anchors, and past [`MAX_BRUSH_HOLDERS`] objects, the rest is
/// measured by the strokes that the brushes draw along.
pub struct BrushBoxes {
    lookup: vectorcraft_brush::BrushLookup,
    left: Cell<usize>,
    /// How much of [`MAX_BRUSH_HOLDERS`] is left.
    objects: Cell<usize>,
    /// The brush art made in the current measurement, by the points of its path. The boxes of a stroke
    /// and of its raster effects are of the same brush art.
    made: RefCell<HashMap<u64, Vec<Rc<MadeBrushArt>>>>,
}

/// The pieces that the brush of `stroke` draws along `path`.
struct MadeBrushArt {
    path: BezPath,
    stroke: StrokeLayer,
    pieces: Vec<Node>,
    /// For a brush with random values, the farthest it paints past the path wherever the path lies,
    /// instead of the pieces. Those change with the place of the path, and an object keeps the size of
    /// its box when it moves.
    reach: Option<f64>,
    /// The objects and anchors of the path and the pieces.
    size: usize,
    /// The boxes of the pieces together, by the frame they are measured in.
    boxes: RefCell<Vec<(Affine, Option<Rect>)>>,
}

impl Default for BrushBoxes {
    fn default() -> Self {
        Self { lookup: Default::default(), left: Cell::new(MAX_SHOWN_BRUSH_ART), objects: Cell::new(MAX_BRUSH_HOLDERS), made: Default::default() }
    }
}

impl BrushBoxes {
    /// Starts another measurement of the same document, with the whole limits.
    pub fn renew(&self) -> &Self {
        self.left.set(MAX_SHOWN_BRUSH_ART);
        self.objects.set(MAX_BRUSH_HOLDERS);
        self.made.borrow_mut().clear();
        self
    }

    /// Whether the current measurement reached a limit, so that its boxes can leave out brush art.
    pub fn spent(&self) -> bool {
        self.left.get() == 0 || self.objects.get() == 0
    }

    /// The box in the frame `a` of the pieces of `made`, where `measure` gives that of one. Another frame
    /// than the first counts the pieces again, unless it only moves a known one.
    fn box_of(&self, made: &MadeBrushArt, a: Affine, measure: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
        let turned_alike = |frame: &Affine| frame.as_coeffs()[..4] == a.as_coeffs()[..4];
        if let Some((frame, known)) = made.boxes.borrow().iter().find(|(frame, _)| turned_alike(frame)) {
            return known.map(|b| b + (a.translation() - frame.translation()));
        }
        if !made.boxes.borrow().is_empty() {
            self.left.set(self.left.get().saturating_sub(made.size));
            if self.left.get() == 0 {
                return None;
            }
        }
        let b = match made.reach {
            Some(reach) => {
                // A circle of that radius in the frame.
                let [xx, yx, xy, yy, ..] = a.as_coeffs();
                Some((a * &made.path).bounding_box().inflate(reach * xx.hypot(xy), reach * yx.hypot(yy)))
            }
            None => made.pieces.iter().filter_map(measure).reduce(|a, b| a.union(b)),
        };
        made.boxes.borrow_mut().push((a, b));
        b
    }

    /// What the brush of `st` draws along `path` in `doc`. The objects and anchors count when they are
    /// made, once in a measurement. `None` for a stroke that paints nothing, without a brush and when
    /// what is left does not cover the path. `art_box` measures the art of a brush on the page.
    fn drawn(&self, doc: &Document, path: &BezPath, st: &StrokeLayer, art_box: impl FnOnce(&Node) -> Option<Rect>) -> Option<Rc<MadeBrushArt>> {
        use std::hash::{DefaultHasher, Hash, Hasher};

        if st.opacity <= 0.0 || st.width <= 0.0 {
            return None;
        }
        let mut key = DefaultHasher::new();
        for p in path.elements().iter().filter_map(|el| el.end_point()) {
            [p.x, p.y].map(f64::to_bits).hash(&mut key);
        }
        let key = key.finish();
        if let Some(made) = self.made.borrow().get(&key).and_then(|made| made.iter().find(|m| m.stroke == *st && m.path == *path)) {
            return Some(made.clone());
        }
        self.lookup.stroke(doc, st)?;
        let before = self.left.get();
        let mut left = before.saturating_sub(path.elements().len());
        self.left.set(left);
        if left == 0 {
            return None;
        }
        let reach = self.lookup.random_reach_along(doc, path, st, &mut left, art_box);
        let pieces = if reach.is_some() { vec![] } else { self.lookup.drawn_along(doc, path, st, &mut left)? };
        self.left.set(left);
        let made = Rc::new(MadeBrushArt { path: path.clone(), stroke: st.clone(), pieces, reach, size: before - left, boxes: RefCell::default() });
        self.made.borrow_mut().entry(key).or_default().push(made.clone());
        Some(made)
    }

    /// How much of the limits the current measurement took.
    pub fn used(&self) -> usize {
        self.made_art() + MAX_BRUSH_HOLDERS.saturating_sub(self.objects.get())
    }

    /// The objects and anchors of brush art made and measured in the current measurement.
    pub fn made_art(&self) -> usize {
        MAX_SHOWN_BRUSH_ART.saturating_sub(self.left.get())
    }
}

/// The bounds of `ids`: with `preview`, their visual bounds as drawn ([`visual_bounds`]), else
/// their geometric bounds ([`Document::bounds_of`]).
pub fn bounds_of(doc: &Document, ids: &[NodeId], preview: bool) -> Option<Rect> {
    shown_bounds_of(doc, &BrushBoxes::default(), ids, preview)
}

/// [`bounds_of`] with the brushes of `doc` that `brushes` has read, for a command that measures many
/// objects one at a time.
pub fn shown_bounds_of(doc: &Document, brushes: &BrushBoxes, ids: &[NodeId], preview: bool) -> Option<Rect> {
    if !preview {
        return doc.bounds_of(ids, false);
    }
    union_as_drawn(&Drawn::with_brushes(&doc.symbol_boxes(), brushes.renew()), doc, ids)
}

/// [`bounds_of`] with `preview`, where a brushed stroke is measured by its width: a hit test finds it
/// there ([`vectorcraft_doc::hit::painted_stroke_hit`]), and not on the art that its brush draws.
pub fn hit_bounds_of(doc: &Document, ids: &[NodeId]) -> Option<Rect> {
    union_as_drawn(&Drawn::new(&doc.symbol_boxes()), doc, ids)
}

/// The visual bounds of `ids` as `drawn` measures them, with what their raster effects paint.
fn union_as_drawn(drawn: &Drawn, doc: &Document, ids: &[NodeId]) -> Option<Rect> {
    ids.iter().filter_map(|id| doc.node(*id)).fold(None, |acc, n| {
        let b = drawn.next().bounds_in(n, Affine::IDENTITY);
        union_opt(acc, drawn.with_raster_reach(n, Affine::IDENTITY, b, &|c| drawn.bounds_in(c, Affine::IDENTITY)))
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
    measure_selection(&doc.symbol_boxes(), &BrushBoxes::default(), ids, m, Affine::IDENTITY, false).ok().flatten()
}

/// Transformed geometry, preview effects or brush art exceeded the bounds measurement work limit.
#[derive(Clone, Copy, Debug)]
pub struct BoundsWorkLimit;

/// Measure page-aligned bounds for an exact size request. A fallback geometry box would give
/// the wrong scale, so report a work limit separately from an empty selection.
pub fn checked_bounds_of_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<Rect>, BoundsWorkLimit> {
    measure_selection(&doc.symbol_boxes().with_exact_geometry(), &BrushBoxes::default(), ids, m, Affine::IDENTITY, true)
}

fn exact_page_bounds(doc: &Document, ids: &[NodeId], m: Measure) -> (Option<Rect>, bool) {
    let symbols = doc.symbol_boxes().with_exact_geometry();
    let brushes = BrushBoxes::default();
    let bounds = measure_selection(&symbols, &brushes, ids, m, Affine::IDENTITY, false).ok().flatten();
    (bounds, symbols.bounds_work_limit_hit() || brushes.spent())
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

/// The box of `ids` in the frame `frame`, measured by `m`. With `exact`, an error where it would be an
/// estimate: past the work limits of `symbols` and of `brushes`.
fn measure_selection(
    symbols: &SymbolBoxes,
    brushes: &BrushBoxes,
    ids: &[NodeId],
    m: Measure,
    frame: Affine,
    exact: bool,
) -> Result<Option<Rect>, BoundsWorkLimit> {
    let doc = symbols.document();
    let drawn = Drawn::with_brushes(symbols, brushes);
    ids.iter().filter_map(|id| doc.node(*id)).try_fold(None, |acc, n| {
        let bounds = measured_in(&drawn, n, frame, m);
        let estimated = symbols.bounds_work_limit_hit() || brushes.spent();
        if exact && estimated { Err(BoundsWorkLimit) } else { Ok(union_opt(acc, bounds)) }
    })
}

/// [`oriented_bounds`] measured by `m` for selection controls, leaving out hidden members of
/// groups, with cached art boxes as a fallback at the symbol work limit.
pub fn oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Option<OrientedBox> {
    box_bounds_with(doc, ids, m, false)
}

/// The bounding box of `ids` that the canvas shows: [`oriented_bounds_with`], or with `square`
/// (General › Keep Bounding Box Square to the Page) the box square to the page whatever angle the
/// objects keep, measured in the same way.
pub fn box_bounds_with(doc: &Document, ids: &[NodeId], m: Measure, square: bool) -> Option<OrientedBox> {
    let angle = if square { 0.0 } else { doc.bbox_angle(ids) };
    measure_bounds_at(doc, ids, m, angle, false).ok().flatten()
}

/// The box [`box_bounds_with`] gives each of `ids` alone, whatever was measured before it. Yield boxes
/// in input order, skipping IDs without bounds.
///
/// The objects share the brushes and what was measured of symbols. Each has the whole limits of
/// [`BrushBoxes`]. The work of measuring symbols is taken from one allowance until an object finds too
/// little left. That object is then measured again with new boxes, so each object is measured at most
/// twice, each time within the limits of a single measurement.
pub fn individual_box_bounds_with<'a>(
    doc: &'a Document,
    ids: &'a [NodeId],
    m: Measure,
    square: bool,
) -> impl Iterator<Item = (NodeId, OrientedBox)> + 'a {
    let mut symbols = doc.symbol_boxes().with_exact_geometry();
    // Whether `symbols` measured an object before.
    let mut used = false;
    let brushes = BrushBoxes::default();
    ids.iter().copied().filter_map(move |id| {
        let ids = std::slice::from_ref(&id);
        let angle = if square { 0.0 } else { doc.bbox_angle(ids) };
        let measure = |symbols: &SymbolBoxes| measure_box_at(symbols, brushes.renew(), ids, m, angle, false).ok().flatten();
        let mut bounds = measure(&symbols);
        if used && symbols.shared_work_ran_out() {
            symbols = symbols.unmeasured().with_exact_geometry();
            bounds = measure(&symbols);
        }
        used = true;
        if symbols.shared_work_ran_out() {
            // This object takes more than the whole allowance, so the next one starts with new boxes.
            symbols = symbols.unmeasured().with_exact_geometry();
            used = false;
        }
        Some((id, bounds?))
    })
}

/// Measure the oriented bounds for an exact size request, reporting when transformed symbol art
/// or effect expansion had to fall back to an estimate.
pub fn checked_oriented_bounds_with(doc: &Document, ids: &[NodeId], m: Measure) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    measure_bounds_at(doc, ids, m, doc.bbox_angle(ids), true)
}

/// The box of `ids` in the frame turned by `angle`, measured by `m`.
fn measure_bounds_at(doc: &Document, ids: &[NodeId], m: Measure, angle: f64, exact: bool) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    measure_box_at(&doc.symbol_boxes().with_exact_geometry(), &BrushBoxes::default(), ids, m, angle, exact)
}

/// Measure the box of `ids` in the frame turned by `angle` with the supplied caches.
fn measure_box_at(
    symbols: &SymbolBoxes,
    brushes: &BrushBoxes,
    ids: &[NodeId],
    m: Measure,
    angle: f64,
    exact: bool,
) -> Result<Option<OrientedBox>, BoundsWorkLimit> {
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    measure_selection(symbols, brushes, ids, m, to_local, exact).map(|bounds| bounds.map(|rect| OrientedBox { angle, rect }))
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

/// [`anchor_bounds_with`] where the canvas shows the selection of `doc`
/// ([`drawn_anchor_page_readout_with`]).
pub fn drawn_anchor_bounds_with(selection: &Selection, doc: &Document, m: Measure) -> Option<Rect> {
    drawn_anchor_page_readout_with(selection, doc, m).map(|readout| readout.rect)
}

/// [`anchor_page_readout_with`] where the canvas shows the selection of `doc`: a key that a blend
/// turns or moves, and the selected anchors in it, are measured where the blend draws them, also
/// with the blend selected.
pub fn drawn_anchor_page_readout_with(selection: &Selection, doc: &Document, m: Measure) -> Option<PageBoundsReadout> {
    if selection.anchors.is_empty() {
        return None;
    }
    let whole = outermost(doc, &selection.whole());
    let (objects, approximate) = exact_page_bounds(&drawn_document(doc, whole.iter().copied()), &whole, m);
    let rect = union_opt(objects, selection.drawn_anchors_box(doc))?;
    Some(PageBoundsReadout { rect, approximate })
}

/// The selection box of `n` in the frame `a` maps document coordinates to, with live layouts placed
/// in document space. Use Preview Bounds and point-type glyph bounds as [`Measure`] says. Hidden
/// members of groups do not contribute to this box. A brushed stroke is measured by its width:
/// [`shown_bounds_in_with`] takes in its brush art.
pub fn bounds_in_with(symbols: &SymbolBoxes, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    measured_in(&Drawn::new(symbols), n, a, m)
}

/// [`bounds_in_with`] with the brush art that `n` draws, as [`bounds_of_with`] measures it: `brushes`
/// has the brushes of the document of `symbols`, and what is left of the brush art to make.
pub fn shown_bounds_in_with(symbols: &SymbolBoxes, brushes: &BrushBoxes, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    measured_in(&Drawn::with_brushes(symbols, brushes), n, a, m)
}

/// [`visual_bounds`] with the brush art that `n` draws ([`shown_bounds_in_with`]).
pub fn shown_visual_bounds(symbols: &SymbolBoxes, brushes: &BrushBoxes, n: &Node) -> Option<Rect> {
    Drawn::with_brushes(symbols, brushes).bounds_in(n, Affine::IDENTITY)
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
    drawn.with_raster_reach(n, a, drawn.with_shown_brushes(n, a, b), &|c| drawn_box_in(drawn, c, a, m))
}

/// [`measured_in`] without the reach of raster effects, for Use Preview Bounds.
fn drawn_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    glyph_box_in(drawn, n, a, m).or_else(|| drawn.with_shown_brushes(n, a, art_box_in(drawn, n, a, m)))
}

/// The ink of `n`'s glyphs when `m` measures it by them and it has ink.
fn glyph_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    if m.by_glyphs(drawn, n)
        && let NodeKind::Text(t) = &n.kind
        && let Some(r) = text_ink_in(t, a)
    {
        // The fills' and characters' strokes and those in inline graphics paint around the glyphs, as
        // in `Node::visual_bounds_with`.
        if !m.preview {
            return Some(r);
        }
        let o = n.appearance.outset().max(t.char_fill_paint_outset()).max(drawn.symbols.inline_outset_in(t, a));
        let chars = t.char_stroke_outsets_in(a);
        return Some(r.inflate(o.max(chars.x), o.max(chars.y)));
    }
    None
}

/// The box of `n`'s art, or of the art its geometry effects draw with `m.preview`. Symbol instances
/// take from the allowance `drawn` has left, which the members of one object share. The keys of a
/// blend in it count where the blend draws them.
fn art_box_in(drawn: &Drawn, n: &Node, a: Affine, m: Measure) -> Option<Rect> {
    let art = if m.preview { drawn.drawn_art(n) } else { None };
    shown_box_in(drawn, art.as_ref().unwrap_or(n), a, m)
}

/// [`art_box_in`] of the art `shown` that is drawn for an object.
fn shown_box_in(drawn: &Drawn, shown: &Node, a: Affine, m: Measure) -> Option<Rect> {
    placed_within(shown).as_ref().unwrap_or(shown).transform_bounds_in(drawn.symbols, a, m.preview)
}

/// Two boxes of an object in the document, from one evaluation of its geometry effects
/// ([`art_and_painted_bounds`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArtAndPainted {
    /// The box of its art without what raster effects paint past it, as [`visual_bounds`] gives.
    pub art: Option<Rect>,
    /// The box with its brush art, crop marks and room for raster effects and unclipped halftone
    /// dots ([`BlurReach::Room`]). It decides which tiles of a pattern the canvas draws. `None` for a
    /// group or layer that shows no member and paints nothing else.
    pub painted: Option<Rect>,
}

/// The [`ArtAndPainted`] boxes of `n`, with the brush art that `brushes` makes
/// ([`shown_bounds_in_with`]).
pub fn art_and_painted_bounds(symbols: &SymbolBoxes, brushes: &BrushBoxes, n: &Node) -> ArtAndPainted {
    let (drawn, a) = (Drawn { blurs: BlurReach::Room, ..Drawn::with_brushes(symbols, brushes) }, Affine::IDENTITY);
    let m = Measure { preview: true, glyphs: false };
    let art = drawn.next().drawn_art(n);
    let shown = art.as_ref().unwrap_or(n);
    let own = drawn.with_shown_brushes(n, a, shown_box_in(&drawn, shown, a, m));
    // All of the paint is measured, with the crop marks around the art.
    let paint = drawn.apart(|| drawn.paint(n, a, &mut || own, &|c| drawn_box_in(&drawn, c, a, m), true));
    // A group that shows no member is measured by the box it is edited by, and paints nothing there.
    let painted = union_opt(own.filter(|_| shown.shows_art()), paint.and_then(|p| p.bounds));
    ArtAndPainted { art: shown.visual_bounds_with(symbols), painted }
}

/// The box of what each visible object of a pattern tile's `art` paints ([`ArtAndPainted::painted`]),
/// for [`vectorcraft_doc::PatternDef::offsets_as_drawn`]. A box that is not finite is left out.
pub(crate) fn painted_tile_boxes(doc: &Document, art: &[Arc<Node>]) -> Vec<Rect> {
    crate::geometry::measuring_effects(|| {
        let (symbols, brushes) = (doc.symbol_boxes(), BrushBoxes::default());
        let painted = |n: &Arc<Node>| art_and_painted_bounds(&symbols, &brushes, n).painted;
        art.iter().filter(|n| n.visible).filter_map(painted).filter(Rect::is_finite).collect()
    })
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
    let layout = vectorcraft_text::shared_layout(t).unwrap_or_else(|| vectorcraft_text::laid_out(t));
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

/// The box, in the frame `a` maps document coordinates to, of what the raster effects in `n` (its own,
/// those of its fills and strokes and those of the objects in it) paint, with the paint they are made
/// from. A shadow counts on the side where it falls, and a blur as far as the renderer draws it. Strokes
/// count by their weights in the document, without brushes. For a frame along the document axes,
/// the document box is mapped to the frame. An object-level effect that paints nothing past the
/// paint gives the paint alone. Fills and strokes whose effects cannot paint past them are left out
/// of the raster reach. Returns `None` when there is no raster effect to measure or the frame is
/// nonfinite or has a zero or nonfinite determinant.
pub fn raster_paint_in(symbols: &SymbolBoxes, n: &Node, a: Affine) -> Option<Rect> {
    let det = a.determinant();
    if !a.is_finite() || !det.is_finite() || det == 0.0 {
        return None;
    }
    let drawn = Drawn { blurs: BlurReach::Drawn, ..Drawn::new(symbols) };
    let measured = |frame: Affine| {
        let measure = |c: &Node| drawn.bounds_in(c, frame);
        drawn.apart(|| drawn.paint(n, frame, &mut || measure(n), &measure, false)).filter(|p| p.raster)?.bounds
    };
    let [p, q, s, t, ..] = a.as_coeffs();
    let along_axes = (q == 0.0 && s == 0.0) || (p == 0.0 && t == 0.0);
    if along_axes {
        return measured(Affine::IDENTITY).map(|b| a.transform_rect_bbox(b));
    }
    // Strokes keep their weights in any frame. Along each axis of this one, a distance in the document
    // to every side spans as much as in the document ([`grown_in`]).
    let (across, down) = (p.hypot(s), q.hypot(t));
    let frame = Affine::scale_non_uniform(1.0 / across, 1.0 / down) * a;
    let mut bounds = measured(frame)?;
    if !crate::reshape::is_similarity(frame) {
        // Restroking a skewed centerline can miss the original stroke's corners.
        let margin = drawn.stroke_margin(n).max(drawn.member_stroke_margin(n, &mut HashMap::new()));
        bounds = grown_square_in(bounds, margin, frame);
        if let Some(page) = measured(Affine::IDENTITY) {
            bounds = bounds.intersect(frame.transform_rect_bbox(page));
        }
    }
    Some(Affine::scale_non_uniform(across, down).transform_rect_bbox(bounds))
}

/// `n` as plain art with the geometry effects in it applied, at every depth, symbol instances
/// measured by `symbols`, for clicks and marquees. Raster effects stay on the art. A group, layer or
/// intertwine without a clip is rebuilt with the drawn art of each member that has one. A clip group
/// or layer becomes a group of its clipping path without strokes and the drawn art of the path's
/// strokes, when they have one. 3D effects stay on the art unprojected, so each object in it keeps
/// its own id, and the effects of the groups around it reshape it in the reference box of its 3D art,
/// as on the canvas. Strokes stay as strokes for hit testing. `None` when no geometry effect in `n`
/// changes what it draws.
pub fn drawn_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    crate::group::measuring_beside_members(|| Drawn::without_3d(symbols).drawn_art(n))
}

/// Like [`drawn_art`], with the art that each 3D effect in `n`, or in the art of its symbol instances,
/// draws in place of the object that has it, for bounds: a rendered image has its size and no pixels.
pub(crate) fn drawn_solids_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    crate::group::measuring_three_d_members(|| Drawn { rendered: true, trim: false, ..Drawn::new(symbols) }.drawn_art(n))
}

/// Whether `n` holds type with a reshaped painted path, including in nested symbol art.
pub(crate) fn holds_reshaped_type_path(symbols: &SymbolBoxes, n: &Node) -> bool {
    Drawn::new(symbols).holds_reshaped_type_path(n)
}

/// Whether `n` or an object in it is shown and has a visible 3D effect, including in nested symbol art.
/// The objects in a hidden group or layer are not shown.
pub(crate) fn holds_three_d(symbols: &SymbolBoxes, n: &Node) -> bool {
    Drawn::new(symbols).holds_three_d(n)
}

/// Does an instance in `n` show a symbol whose art a geometry or 3D effect in it changes, one on the
/// painted type path of its type included?
pub(crate) fn shows_reshaped_symbol(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    let mut found = false;
    n.walk(&mut |c| {
        found = found
            || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. }
                if drawn.symbol_draws(symbol, false) || drawn.holds_reshaped_type_path(c));
    });
    found
}

/// Like [`drawn_art`], evaluating members when needed for a container's own effects, live objects
/// or symbols. Other member evaluation and clipping regions are left to the caller.
pub fn drawn_own_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let (mut art, _) = crate::group::measuring_beside_members(|| Drawn::without_3d(symbols).own_art(n))?;
    crate::group::take_measured_art(&mut art);
    Some(without_carried_marks(&art).into_owned())
}

/// Like [`drawn_own_art`], with the art of the 3D effects that the canvas draws before the effects of `n`,
/// for bounds ([`drawn_solids_art`]).
pub(crate) fn drawn_own_solids_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let drawn = Drawn { rendered: true, trim: false, ..Drawn::new(symbols) };
    let (art, _) = crate::group::measuring_three_d_members(|| drawn.own_art(n))?;
    Some(without_carried_marks(&art).into_owned())
}

/// The map by which the own geometry effects of `n`, an object of `doc`, move the objects in it from where
/// they draw without those effects to where the canvas draws them: the identity without such effects, and
/// the map of the Transform effects together when `n` is a group, layer or Intertwine group with no other
/// ones. `None` when a Transform effect makes copies, for any other geometry effect, a 3D effect, a
/// perspective or another object with geometry effects, and when an effect is left out because its result
/// would be too large.
pub fn container_map(doc: &Document, n: &Node) -> Option<Affine> {
    let solid = n.appearance.effects.iter().any(|e| e.visible && crate::is_three_d(&e.id));
    if n.projection().is_some() || (solid && holds_members(n)) {
        return None;
    }
    let effects = geometry_effects(n);
    if effects.is_empty() {
        return Some(Affine::IDENTITY);
    }
    let moves = effects.iter().all(|e| e.id == "distort.transform") && !crate::geometry_makes_copies(&n.appearance.effects);
    if !moves || !holds_members(n) {
        return None;
    }
    let doc = Some(doc);
    let carry = crate::group::measuring_beside_members(|| match &n.kind {
        NodeKind::Intertwine { children } => crate::group::container_carry(doc, &intertwine_group(n, children), true),
        _ => crate::group::container_carry(doc, n, false),
    });
    carry?.map()
}

/// `n`, a path, compound path, type or an image whose Rasterize image Transform effects place
/// ([`rasterize_stage`]), as the areas that its images paint, for the pointer: a group of a path over
/// each image, turned and scaled with it, that has a hard shadow without an offset, which covers what
/// the paths do. An image of a path alone follows its painted art. A placed image of copies follows
/// their art and carried shadows when its outer raster effects are all transparent Rasterize effects.
/// Create Clipping Mask limits that area to the union of the copies' outlines unless the image is cut
/// to the stroke. A white image clipped to the path follows its filled outline. Other images use
/// rectangles, as do paths whose anchors or estimated lines in all their places exceed
/// [`Budget::EFFECTS`]. For images of fills and strokes, or when raster
/// effects paint around the images, the drawing group ([`placed_image_group`]) keeps its other members
/// and uses these areas for each placed image. `None` when no Transform effect places an image of `n`.
pub fn placed_image_areas(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    Drawn::new(symbols).image_areas(n)
}

/// Whether `n` is measured by art of its own with Use Preview Bounds, or an object in it is: a
/// geometry or 3D effect or stroke trimming can change what it draws. A symbol instance in `n`
/// counts when its placed art can have any of those changes.
pub fn draws_geometry(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, false, drawn.trim)
}

/// Whether a resize with Use Preview Bounds must measure the art at each trial scale: also for an object
/// that draws brush art, whose reach past the path does not follow the width of the stroke alone.
pub fn draws_geometry_for_resize(symbols: &SymbolBoxes, n: &Node) -> bool {
    let drawn = Drawn::new(symbols);
    drawn.needs_drawn_art(n, true, drawn.trim) || drawn.has_raster_reach(n) || shows_brush_art(symbols, n)
}

/// Whether the box of `n` with Use Preview Bounds takes in brush art, or `n` holds a brushed stroke whose
/// art it can take in at another size: a short path can have none of the copies that a scatter brush
/// draws along a longer one. Brush art past the limits of [`BrushBoxes`], as in the art of a symbol,
/// counts although the box leaves it out.
pub fn shows_brush_art(symbols: &SymbolBoxes, n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};

    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some() && paints(i));
    let holds = n.try_walk(&mut |c| if c.appearance.items.iter().any(brushed) { Break(()) } else { Continue(()) }).is_break();
    let brushes = BrushBoxes::default();
    holds || Drawn::with_brushes(symbols, &brushes).shown_brush_box(n, Affine::IDENTITY).is_some() || brushes.spent()
}

/// Whether `n` is visible and, when it is a group, layer or other container, holds a visible member
/// that does. The raster effects of a container whose members are all hidden are not measured.
fn shows_member(n: &Node) -> bool {
    n.visible && n.children().is_none_or(|ch| ch.iter().any(|c| shows_member(c)))
}

/// Whether `fx` extends the bounds. Inner Glow and Feather stay inside the paint. Room includes
/// the space for a Drop Shadow or Outer Glow at 0% opacity.
fn reaches(fx: &RasterFx, blurs: BlurReach) -> bool {
    match fx {
        RasterFx::InnerGlow { .. } | RasterFx::Feather { .. } => false,
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } => matches!(blurs, BlurReach::Room) || *opacity > 0.0,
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

/// The visible raster effects `n` paints with: for each fill and stroke that draws ([`draws`]) and has
/// any, its index and its own effects, following `n`'s Transform effects ([`item_effects_in`]); and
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
/// own Transform effects and `n`'s. Type that is outlined only for them does not draw the item's own
/// Transform effects, so they do not follow those ([`crate::painted_row_effects`]).
fn item_raster(n: &Node, item: &AppearanceItem) -> Vec<RasterFx> {
    let own = item.effects();
    let for_rows = || has_type_row_raster(n) && !has_geometry(&n.appearance.effects) && n.projection().is_none() && !has_item_geometry(n);
    let own = if has_geometry(own) && for_rows() && !crate::has_solid(n) { crate::painted_row_effects(own) } else { own.into() };
    raster_effects_of(&item_effects_in(&n.appearance.effects, &own, n.id.0), n.id.0)
}

/// See [`OwnRaster`].
fn own_raster(n: &Node, blurs: BlurReach) -> OwnRaster {
    let items = n
        .appearance
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| draws(i))
        .map(|(j, i)| (j, i, item_raster(n, i)))
        // Room includes paint at 0% opacity. A stroke of no weight can still have effects
        // that create pixels, such as Rasterize on white or an SVG filter with a flood.
        .filter(|(_, i, fx)| (paints(i) && (i.opacity() > 0.0 || matches!(blurs, BlurReach::Room))) || !fx.iter().all(needs_paint))
        .filter(|(_, _, fx)| fx.iter().any(|fx| reaches(fx, blurs)))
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

/// Whether a Rasterize effect in `fx` makes an image on white that later effects cut to
/// ([`crate::white_image_outline`]).
fn makes_white_image(fx: &[RasterFx]) -> bool {
    fx.iter().any(|fx| matches!(fx, RasterFx::Rasterize(r) if r.white && !r.clipping_mask))
}

/// Whether a member of `n`, at any depth, or a fill or stroke of `n` or of a member has an effect that makes
/// an image on white ([`makes_white_image`]).
fn holds_white_image(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| {
        let white = |fx: &[Effect]| fx.iter().any(|e| e.id == crate::RASTERIZE) && makes_white_image(&raster_effects_of(fx, c.id.0));
        holds = holds || (!std::ptr::eq(c, n) && white(&c.appearance.effects)) || c.appearance.items.iter().any(|i| white(i.effects()));
    });
    holds
}

/// Whether `n` holds what a clipping path leaves out of its region and a drawing paints: a symbol
/// instance, or type with more than its letters ([`crate::paints_beside_letters`]).
fn holds_painted_parts(n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    let part = |c: &Node| matches!(c.kind, NodeKind::SymbolInstance { .. }) || crate::paints_beside_letters(c);
    n.try_walk(&mut |c| if part(c) { Break(()) } else { Continue(()) }).is_break()
}

fn transparent_rasterize(fx: &RasterFx) -> bool {
    matches!(fx, RasterFx::Rasterize(z) if !z.white)
}

/// Whether measuring `fx` needs [`RasterBounds::extent`]: one of the effects the renderer draws can
/// paint where its input has no pixels, as a Rasterize on white paints its whole image, or is a
/// Radial Blur, whose center and reach follow the size of that area.
pub(crate) fn needs_extent(fx: &[RasterFx]) -> bool {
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

/// Whether path or compound path `n`, or a fill or stroke of it, has a visible effect.
fn has_leaf_effects(n: &Node) -> bool {
    let visible = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
        && (visible(&n.appearance.effects) || n.appearance.items.iter().any(|i| visible(i.effects())))
}

/// Whether `n` has a visible effect of its own, or draws art that only its own fills, strokes or
/// perspective make.
fn has_object_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible)
        || needs_outline(n) && n.projection().is_some()
        || has_item_geometry(n)
        || has_instance_row_raster(n)
        || has_type_row_raster(n)
        || has_container_appearance(n)
}

/// The type path of type `n` as the path it draws ([`Node::type_path_shape`]) when it, or a fill or
/// stroke of it, has a visible effect.
fn type_path_with_effects(n: &Node) -> Option<Node> {
    n.type_path_shape().filter(has_leaf_effects)
}

/// Whether `n` is a blend, envelope or repeat, or an intertwine group.
fn is_live_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. })
}

/// Whether `n` is a Repeater that clips its copies to its boundary.
fn is_clipped_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if matches!(&r.kind, RepeatKind::Repeater(grid) if grid.clipped))
}

/// The members of `n` that its art is made from: a Repeater's without its boundary, and none of a
/// clipped Repeater, whose boundary holds what its copies paint.
fn art_members(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        _ if is_clipped_repeater(n) => &[],
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    }
}

/// Visits `n` and the source art in it whose paint can show: only the clipping path of a clip group
/// or clipping layer, which hides what its other members paint past it, and not the sources of a
/// clipped Repeater, whose boundary holds what they paint. The clip hides the raster effects of the
/// clipping path's fills too ([`without_clipped_raster`]).
fn walk_shown_art(n: &Node, f: &mut impl FnMut(&Node)) {
    f(n);
    for c in shown_members(n) {
        if n.clips() {
            walk_shown_art(&without_clipped_raster(c), f);
        } else {
            walk_shown_art(c, f);
        }
    }
}

/// The [`art_members`] of `n` that can paint past it: the clipping path when `n` clips, else all.
fn shown_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    n.clipping_path().map_or_else(|| art_members(n), std::slice::from_ref).iter()
}

/// Whether `n` has a visible effect, its own, on a fill or stroke of its own or on its type path
/// ([`type_path_with_effects`]), whose reach can depend on the size of the art it runs on: a geometry
/// effect, a Radial Blur or an SVG filter.
fn has_proportional_effect(n: &Node) -> bool {
    let proportional = |fx: &[vectorcraft_doc::Effect]| {
        let by_size = |e: &RasterFx| matches!(e, RasterFx::Pixel(PixelFx::RadialBlur { .. } | PixelFx::Svg(_)));
        has_geometry(fx) || raster_effects(fx).iter().any(by_size)
    };
    proportional(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| proportional(i.effects()))
        || type_path_with_effects(n).is_some_and(|path| has_proportional_effect(&path))
}

/// Most copies of one container whose solids [`Drawn`] keeps while it measures an object.
const MAX_KEPT_SOLIDS: usize = 1024;

/// Object `of` with its [`Drawn::projected_art`]: `None` when its 3D effect builds nothing.
struct KeptSolids {
    of: Node,
    art: Option<Projected>,
}

/// What [`Drawn::projected_art`] gives.
#[derive(Clone)]
struct Projected {
    art: Node,
    /// The effects drawn around `art` when its copies carry the object's raster effects
    /// ([`crate::finish_solids`]); `None` when the object's own are.
    around: Option<Vec<Effect>>,
}

/// Whether `n` is a group, layer or Intertwine group, whose own 3D effect draws its members as solids.
fn holds_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. })
}

/// Whether `n` is an Intertwine group with a visible geometry effect of its own.
fn is_reshaped_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. }) && !geometry_effects(n).is_empty()
}

/// Whether `n` is an Intertwine group with a visible effect of its own.
fn is_effected_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. }) && n.appearance.effects.iter().any(|e| e.visible)
}

/// The box of the region that clipping path `clip` clips to ([`crate::clip_outline`]), `None` when it
/// clips to nothing, as when Offset Path shrinks it away or when it is a lone anchor.
pub fn clip_region_box(clip: &Node) -> Option<Rect> {
    let (region, _) = crate::clip_outline(clip)?;
    craft_geom::path::drawn_curve_bounds(&region, false)
}

/// Whether `n` is a blend with a stored spine or Align to Path, which can turn or move its keys and
/// steps.
fn is_blend_on_spine(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Blend { spec, .. }
        if (spec.spine.is_some() && !spec.no_spine) || spec.orientation == BlendOrientation::AlignToPath)
}

/// Whether `n` is a blend that holds both a stroke and an effect: a step can draw a longer miter
/// spike than either of its keys, with the effect around it.
fn steps_pass_keys(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        return false;
    }
    let (mut stroked, mut effected) = (is_blend_on_spine(n), false);
    n.walk_art(&mut |c| {
        stroked |=
            c.appearance.painted_strokes().next().is_some() || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.has_stroke()));
        effected |= !std::ptr::eq(c, n) && (has_leaf_effects(c) || has_object_effects(c) || has_row_raster(c));
    });
    stroked && effected
}

/// Whether blend, envelope, repeat, Intertwine group or symbol instance `n` draws the type in it as
/// outlines: an envelope, and an object with a perspective or an effect other than Crop Marks and
/// Vector Halftone, which draw the object itself. An instance's fill or stroke with effects outlines
/// the type too.
fn outlines_type(n: &Node) -> bool {
    let object_itself = |id: &str| id == crate::CROP_MARKS || id == crate::addons::halftone::HALFTONE;
    let own = || n.projection().is_some() || n.appearance.effects.iter().any(|e| e.visible && !object_itself(&e.id));
    match &n.kind {
        NodeKind::Envelope { .. } => true,
        NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => own(),
        NodeKind::SymbolInstance { .. } => own() || has_item_geometry(n) || has_instance_row_raster(n),
        _ => false,
    }
}

/// Clears the effects on the own fills and strokes of the type in the compound shapes in `n`, whose
/// area takes none of them. Type and groups that a geometry, 3D or cutting Pathfinder effect outlines
/// keep them, and so do type with a perspective, Intertwine groups whose effects outline it
/// ([`outlines_type`]), and the blends, envelopes and repeats in `n`, which are evaluated on their own.
fn clear_type_rows(n: &mut Node) {
    clear_type_rows_in(n, false);
}

/// [`clear_type_rows`] of `n`, with `area` a member of a compound shape.
fn clear_type_rows_in(n: &mut Node, area: bool) {
    let holds = |c: &Node| matches!(c.kind, NodeKind::Text(_)) && has_row_raster(c);
    let own = &n.appearance.effects;
    let outlined = match &n.kind {
        // Revolve builds no art from type.
        NodeKind::Text(_) => !area || has_geometry(own) || n.projection().is_some() || has_item_geometry(n) || has_solid(n) || n.combines_letters(),
        NodeKind::Intertwine { .. } => outlines_type(n),
        // A 3D effect on a group's own fill or stroke leaves its members as they are, and so does Trap.
        _ => {
            !n.is_compound_shape()
                && (has_geometry(own) || crate::group::cuts_members(n) || own.iter().any(|e| e.visible && crate::is_three_d(&e.id)))
        }
    };
    if outlined || n.try_walk(&mut |c| if holds(c) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }).is_continue() {
        return;
    }
    if matches!(n.kind, NodeKind::Text(_)) {
        for item in &mut n.appearance.items {
            item.effects_mut().clear();
        }
    } else if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. }) {
        let area = area || n.is_compound_shape();
        for c in n.children_mut().into_iter().flatten() {
            clear_type_rows_in(Arc::make_mut(c), area);
        }
    }
}

/// Whether `n` has a raster effect on a fill or stroke of its own that draws.
fn has_row_raster(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| draws(i) && !raster_effects(i.effects()).is_empty())
}

/// Whether `n` is type with a raster effect on a fill or stroke of its own. One that does not paint
/// counts too, because an instance's overrides can give it a paint.
fn is_row_raster_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.iter().any(|i| !raster_effects(i.effects()).is_empty())
}

/// The box of outline `g` in the frame `a` and, with `with_page`, on the document's grid.
fn outline_bounds(g: &BezPath, a: Affine, with_page: bool) -> RasterBounds {
    let mut outline = g.clone();
    outline.apply_affine(a);
    RasterBounds { frame: outline.bounding_box(), page: with_page.then(|| g.bounding_box()), extent: None, empty: !bends(g) }
}

/// The part of `r` inside `clip`, `None` when they do not overlap.
fn overlap(r: Rect, clip: Rect) -> Option<Rect> {
    (r.x0 <= clip.x1 && clip.x0 <= r.x1 && r.y0 <= clip.y1 && clip.y0 <= r.y1).then(|| r.intersect(clip))
}

/// Whether filling `g` by `rule` covers any area, with its open subpaths closed. A straight path
/// covers none, and neither do contours that cancel one another, such as two alike by the even-odd
/// rule. Bent contours that the path operations refuse count as covering an area. A strip less than
/// 0.001 pt wide covers none: a straight line with a point rounded to three decimals has that shape.
pub fn encloses_area(g: &BezPath, rule: FillRule) -> bool {
    if !bends(g) {
        return false;
    }
    if fills_beside_an_edge(g, rule) {
        return true;
    }
    // Leaves out the slivers between curves that lie on one another.
    craft_pathops::try_normalize(&PathData::from_bezpath(g), rule).map_or(true, |area| !area.is_empty())
}

/// Whether filling `g` by `rule` covers a point beside one of its edges near the middle, the longest
/// first and then the others, up to a limit on the work. Few outlines that cover an area fail the
/// first test, and none of the tests takes path operations.
fn fills_beside_an_edge(g: &BezPath, rule: FillRule) -> bool {
    /// Most edges walked to test points of one outline, each of which walks all of its edges.
    const EDGE_TESTS: usize = 1 << 20;
    let mut closed = BezPath::new();
    for el in g.elements() {
        if matches!(el, PathEl::MoveTo(_)) && !closed.elements().is_empty() {
            closed.close_path();
        }
        closed.push(*el);
    }
    closed.close_path();
    let along = |edge: &PathSeg| edge.end() - edge.start();
    let filled_beside = |edge: PathSeg| {
        // Off the exact middle, which can be level with a point of the outline, where rounding can
        // miscount the winding.
        let (along, middle) = (along(&edge), edge.eval(0.4871));
        let len = along.hypot();
        if !len.is_normal() {
            return false;
        }
        let aside = Vec2::new(-along.y, along.x) * ((1e-3 * len).min(1e-3) / len);
        [middle + aside, middle - aside].into_iter().any(|p| match rule {
            FillRule::NonZero => closed.winding(p) != 0,
            FillRule::EvenOdd => closed.winding(p) % 2 != 0,
        })
    };
    let longest = closed.segments().max_by(|a, b| along(a).hypot2().total_cmp(&along(b).hypot2()));
    longest.is_some_and(filled_beside) || closed.segments().take(EDGE_TESTS / closed.elements().len()).any(filled_beside)
}

/// Whether some subpath of `g` has a point off the line through the others.
fn bends(g: &BezPath) -> bool {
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

/// Whether `points` lie on one line, within a billionth of its length and at most 0.002 pt, which
/// holds the points of a line rounded to three decimals.
fn collinear(points: &[Point]) -> bool {
    let Some(&o) = points.first() else { return true };
    let far = points.iter().map(|p| *p - o).fold(Vec2::ZERO, |f, d| if d.hypot2() > f.hypot2() { d } else { f });
    let len = far.hypot();
    let off_line = (1e-9 * len).min(2e-3);
    !len.is_normal() || points.iter().all(|p| far.cross(*p - o).abs() <= off_line * len)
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
        if !encloses_area(outline, rule) {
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

    /// These boxes grown by what `fx` paints past them. A Rasterize makes its image on the document's
    /// grid at `ppi`: on white over the whole [`Self::extent`], else over the paint. With Create
    /// Clipping Mask it paints only inside `clip`; [`BlurReach::Room`] takes the whole image all the
    /// same. An image that is not on white is clear around the paint, so in a turned frame it paints no
    /// farther than the paint there and the pixels at its edge.
    /// Empty paint stays empty through an effect that paints only where its input has pixels.
    fn spread(self, fx: &RasterFx, clip: Option<Self>, a: Affine, ppi: f64, blurs: BlurReach) -> Self {
        let empty = self.empty && needs_paint(fx);
        let extent = self.grown_extent(fx, ppi);
        if let RasterFx::Rasterize(z) = fx {
            let clip = clip.filter(|_| z.clipping_mask && !matches!(blurs, BlurReach::Room));
            if let Some(clip) = clip
                && !z.white
            {
                return Self { extent, ..self.cut(clip) };
            }
            let image = |r| z.at_document_ppi(ppi).image(r, 72.0 / ppi);
            let page = extent.filter(|_| z.white).or_else(|| self.page.map(image));
            let mut frame = page.map_or_else(|| image(self.frame), |p| a.transform_rect_bbox(p));
            if let (false, Some(paint), Some(made)) = (z.white || matches!(blurs, BlurReach::Room), self.page, page) {
                frame = frame.intersect(grown_in(self.frame, farthest_side(made, paint), a));
            }
            let whole = Self { frame, page, extent, empty };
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
        let line = 72.0 / ppi;
        Self {
            frame: spread_in(fx, self.frame, a, blurs, line),
            page: self.page.map(|p| spread_in(fx, p, Affine::IDENTITY, blurs, line)),
            extent,
            empty,
        }
    }

    /// [`Self::extent`] after `fx`.
    fn grown_extent(self, fx: &RasterFx, ppi: f64) -> Option<Rect> {
        self.extent.map(|e| fx.at_document_ppi(ppi).spread(e, 72.0 / ppi))
    }
}

/// The paint of one raster stack: each effect spreads what the effects before it paint. Rasterize can
/// clip that to the original outline, or to the image of an earlier Rasterize on white without a
/// clipping mask. `blurs` says how far the blurs in it reach.
fn spread_stack(fx: &[RasterFx], r: RasterBounds, clip: Option<RasterBounds>, a: Affine, ppi: f64, blurs: BlurReach) -> RasterBounds {
    let spread = |(s, clip): (RasterBounds, Option<RasterBounds>), fx: &RasterFx| {
        if fx.is_below() && !reaches(fx, blurs) {
            // It paints nothing, and still gives the next ones more room.
            return (RasterBounds { extent: s.grown_extent(fx, ppi), ..s }, clip);
        }
        let next = s.spread(fx, clip, a, ppi, blurs);
        let image_clips = matches!(fx, RasterFx::Rasterize(z) if z.white && !z.clipping_mask);
        (next, if image_clips { Some(next) } else { clip })
    };
    drawn_rasterize(fx).iter().fold((r, clip), spread).0
}

/// `r`, a box in the frame `a` maps document coordinates to, grown by the document distance `d`.
fn grown_in(r: Rect, d: f64, a: Affine) -> Rect {
    let [p, q, s, t, _, _] = a.as_coeffs();
    // A distance `d` in the document spans these widths along the frame's axes.
    r.inflate(d * p.hypot(s), d * q.hypot(t))
}

/// Grow `r` by a square of half side `d` aligned to the document axes, measured in frame `a`.
fn grown_square_in(r: Rect, d: f64, a: Affine) -> Rect {
    let [p, q, s, t, ..] = a.as_coeffs();
    r.inflate(d * (p.abs() + s.abs()), d * (q.abs() + t.abs()))
}

/// How far the blur of a shadow, glow or Gaussian Blur counts past what it blurs.
#[derive(Clone, Copy)]
enum BlurReach {
    /// As far as its size, where little of it is left: Use Preview Bounds.
    Preview,
    /// As far as the renderer draws it ([`RasterFx::outset`]), with the growth of an Outer Glow's
    /// silhouette ([`RasterFx::silhouette_growth`]).
    Drawn,
    /// As [`Self::Drawn`], with the same room on all sides of the paint for each effect
    /// ([`RasterFx::spread`]), also for a shadow that falls on one side and for one at zero opacity: the
    /// box by which the renderer decides what it draws.
    Room,
}

impl BlurReach {
    /// The reach in points of a blur of size `blur`.
    fn of(self, blur: f64) -> f64 {
        match self {
            BlurReach::Preview => blur,
            BlurReach::Drawn | BlurReach::Room => 1.5 * blur,
        }
    }
}

/// The reach of a raster effect in the measurement frame, with raster grid lines `line` points apart.
/// Rasterize is handled by [`RasterBounds::spread`].
fn spread_in(fx: &RasterFx, r: Rect, a: Affine, blurs: BlurReach, line: f64) -> Rect {
    let [p, q, s, t, _, _] = a.as_coeffs();
    let linear = [p, q, s, t] == [1.0, 0.0, 0.0, 1.0];
    let grow = |r: Rect, d: f64| grown_in(r, d, a);
    match fx {
        fx if matches!(blurs, BlurReach::Room) => {
            // The room is made around the box in the document, which the frame then maps.
            let in_doc = if linear { r } else { a.inverse().transform_rect_bbox(r) };
            grown_square_in(r, fx.outset(in_doc) + fx.silhouette_growth(line), a)
        }
        RasterFx::DropShadow { dx, dy, blur, .. } => r.union(grow(r + Vec2::new(p * dx + s * dy, q * dx + t * dy), blurs.of(*blur))),
        RasterFx::OuterGlow { blur, .. } => {
            let silhouette = match blurs {
                BlurReach::Preview => r,
                BlurReach::Drawn | BlurReach::Room => grown_square_in(r, fx.silhouette_growth(line), a),
            };
            grow(silhouette, blurs.of(*blur))
        }
        RasterFx::GaussianBlur { radius, .. } => grow(r, blurs.of(*radius)),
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
#[derive(Clone, Copy)]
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
    /// Whether type in the art has a raster effect on a fill or stroke of its own.
    TypeRows,
    /// [`Self::TypeRows`], in the art of the symbols that the instances in the art show too.
    NestedTypeRows,
    /// Whether the art holds an Intertwine group with geometry effects.
    ReshapedIntertwine,
    /// Whether the art holds an Intertwine group with effects.
    EffectedIntertwine,
    /// Whether an object in the art, or a fill or stroke of one, has an effect whose reach can
    /// follow the size of the art ([`has_proportional_effect`]).
    ProportionalEffects,
    /// Whether type in the art has a painted type path that its own effects reshape.
    ReshapedTypePath,
    /// Whether an object that the art shows has a visible 3D effect.
    ThreeD,
    /// Whether the art can draw brush art ([`Drawn::holds_brush`]).
    Brushes,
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

/// A symbol's name, the scale and turn of an instance and of the measurement frame, whether the
/// type in the art is drawn as outlines ([`Drawn::outlines_symbol_type`]), and whether an envelope
/// draws the art another way than the instance on its own ([`Drawn::bends_symbol_art`]).
type SymbolPaintKey = (String, [u64; 8], bool, bool);

/// The measurements of art that a symbol instance places alike for a [`SymbolPaintKey`].
#[derive(Clone, Copy, Default)]
struct SymbolPaint {
    /// Results indexed by [`SymbolPass`].
    passes: [Option<Painted>; 3],
    /// The object ([`Drawn::object`]) whose passes took `counted` and `live`. The passes of any other
    /// object take them again.
    object: usize,
    /// The most instances that one of the passes counted ([`InstanceCount::counted`]).
    counted: usize,
    /// The most objects that one of the passes took from [`Drawn::live_objects`].
    live: usize,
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

    /// The count after two measurements of the same instances that began with the same count: the
    /// instances count once, as many as in the measurement that counted more.
    fn once_with(self, other: Self) -> Self {
        Self { left: self.left.min(other.left), paid: self.paid.min(other.paid), counted: self.counted.max(other.counted) }
    }
}

/// An object whose Rasterize image Transform effects place ([`Drawn::raster_stage`]).
struct RasterStage {
    /// The object without those Transform effects: what the image is made of.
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
    /// Its art with the copies that carry raster effects of their own ([`outer_effects`]).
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
    /// Those that count as paint in the current measurement.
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
    symbol_checks: RefCell<HashMap<String, [Option<bool>; 14]>>,
    /// The brushes of the document, read for [`Self::brush_extent`].
    brushes: vectorcraft_brush::BrushLookup,
    /// The brushes for boxes that take in brush art ([`Self::shown_brush_box`]).
    shown_brushes: Option<&'s BrushBoxes>,
    /// How much of [`MAX_BRUSH_ART`] is left for the current object.
    brush_art: Cell<usize>,
    /// Whether [`Self::brush_piece_extent`] is measuring a piece of brush art.
    in_brush_piece: Cell<bool>,
    /// What the art of a symbol paints, with the instance and the frame at the origin
    /// ([`Self::measure_symbol_art`]).
    symbol_paint: RefCell<HashMap<SymbolPaintKey, SymbolPaint>>,
    /// How many objects were measured before the current one ([`Self::next`]).
    object: Cell<usize>,
    /// The [`Self::member_extent`] of each instance in the symbol art being measured, by all of its
    /// values and by how the art around it draws it: art with hidden members is measured twice
    /// ([`Self::symbol_art_extent`]).
    nested_extents: RefCell<HashMap<String, Option<Rect>>>,
    instances: Cell<InstanceCount>,
    /// How many more objects evaluating live objects can make in the current object
    /// ([`MAX_LIVE_OBJECTS`]).
    live_objects: Cell<usize>,
    /// How much of [`MAX_WORK`] is left for the current object. 0 once too little was left.
    work: Cell<usize>,
    /// Whether an instance or a live object was refused because none were left.
    ran_out: Cell<bool>,
    /// Whether [`Self::raster_extent`] is measuring the art that a symbol instance places.
    in_symbol_art: Cell<bool>,
    /// What the places of the image being measured share, by the address of the node it is about
    /// ([`Self::placing`]). Empty outside a placed image.
    placed: RefCell<HashMap<*const Node, Rc<PlacedNode>>>,
    /// The bytes held of [`MAX_KEPT_BYTES`].
    kept: Cell<usize>,
    /// The containers with a 3D effect in the current object and their copies, by the id they share.
    solids: RefCell<HashMap<NodeId, Vec<KeptSolids>>>,
    /// Whether [`Self::raster_extent`] is measuring the objects of a live object ([`Self::live_extent`]).
    in_live_object: Cell<bool>,
    /// Whether a live object around the art being measured draws the type in it as outlines
    /// ([`outlines_type`]).
    outlined_type: Cell<bool>,
    /// Whether an envelope around the art being measured bends it: it draws an Intertwine group with
    /// effects as the plain group it makes of it.
    bent: Cell<bool>,
    three_d: bool,
    /// Whether a 3D effect whose art is a rendered image is measured by that image, not by its shaded faces.
    rendered: bool,
    /// Whether to measure strokes that lose lobes by their outlines.
    trim: bool,
    blurs: BlurReach,
}

impl<'s, 'd> Drawn<'s, 'd> {
    fn new(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn {
            symbols,
            symbol_checks: RefCell::default(),
            brushes: Default::default(),
            shown_brushes: None,
            brush_art: Cell::new(MAX_BRUSH_ART),
            in_brush_piece: Cell::new(false),
            symbol_paint: RefCell::default(),
            object: Cell::new(0),
            nested_extents: RefCell::default(),
            instances: Cell::new(InstanceCount::FULL),
            live_objects: Cell::new(MAX_LIVE_OBJECTS),
            work: Cell::new(MAX_WORK),
            ran_out: Cell::new(false),
            in_symbol_art: Cell::new(false),
            placed: RefCell::default(),
            kept: Cell::new(0),
            solids: RefCell::default(),
            in_live_object: Cell::new(false),
            outlined_type: Cell::new(false),
            bent: Cell::new(false),
            three_d: true,
            rendered: false,
            trim: stroke::trims_inner_lobes(),
            blurs: BlurReach::Preview,
        }
    }

    /// Boxes that take in the brush art of brushed strokes, made with `brushes`.
    fn with_brushes(symbols: &'s SymbolBoxes<'d>, brushes: &'s BrushBoxes) -> Self {
        Drawn { shown_brushes: Some(brushes), ..Self::new(symbols) }
    }

    /// Plain art for clicks and marquees ([`drawn_art`]), with 3D and strokes left in place.
    fn without_3d(symbols: &'s SymbolBoxes<'d>) -> Self {
        Drawn { three_d: false, trim: false, ..Self::new(symbols) }
    }

    /// Whether `n` has a 3D effect of its own that this measurement projects.
    fn projects(&self, n: &Node) -> bool {
        self.three_d && (has_revolve(n) || has_solid(n))
    }

    /// The art that a 3D effect of `n` builds ([`Self::projects`]), after the geometry effects listed
    /// after it. While an object is measured, the art of each container ([`holds_members`]) in it and
    /// of each object whose solids may carry its raster effects ([`solids_may_carry_raster`]) is
    /// built once, and that of each of its copies, up to [`MAX_KEPT_SOLIDS`] of them.
    fn projected_art(&self, n: &Node) -> Option<Projected> {
        if !self.projects(n) {
            return None;
        }
        if !holds_members(n) && !solids_may_carry_raster(n) {
            return self.build_projected_art(n);
        }
        if let Some(art) = self.kept_projected_art(n) {
            return art;
        }
        let art = self.build_projected_art(n);
        let mut solids = self.solids.borrow_mut();
        let kept = solids.entry(n.id).or_default();
        if kept.len() < MAX_KEPT_SOLIDS {
            kept.push(KeptSolids { of: n.clone(), art: art.clone() });
        }
        art
    }

    /// The [`Self::projected_art`] kept for `n`, `Some(None)` when its 3D effect builds nothing.
    fn kept_projected_art(&self, n: &Node) -> Option<Option<Projected>> {
        self.solids.borrow().get(&n.id)?.iter().find(|kept| kept.of == *n).map(|kept| kept.art.clone())
    }

    /// See [`Self::projected_art`].
    fn build_projected_art(&self, n: &Node) -> Option<Projected> {
        #[cfg(test)]
        SOLIDS_BUILT.set(SOLIDS_BUILT.get() + 1);
        // The resources of placed files are added once for all the objects measured.
        let shown = crate::shows_placed_document(self.symbols, n);
        let placed = shown.then(|| self.symbols.placed_resources()).flatten();
        let doc = placed.as_deref().or(Some(self.symbols.document()));
        let built = if self.rendered { crate::three_d_bounds_art_in(doc, n) } else { revolve_art_in(doc, n).or_else(|| solid_art_in(doc, n)) };
        let art = crate::marks::solids_without_marks(built?);
        if copies_carry_raster(&art) {
            let (art, around) = finish_solids(doc, art);
            return Some(Projected { art, around });
        }
        // The builders retain later geometry on the projected group. Measure it after that
        // geometry too; item-level effects are handled by the ordinary member traversal.
        Some(Projected { art: self.own_art(&art).map_or(art, |(art, _)| art), around: None })
    }

    /// The [`Self::projected_art`] of a group, layer or Intertwine group, and of any object whose
    /// copies carry its raster effects, as it is drawn before the raster effects around it, and those
    /// raster effects: the object's own, on whichever side of the 3D effect they are listed, or those
    /// that the copies leave. `None` for any other object and when the effect builds nothing.
    fn solids_of(&self, n: &Node) -> Option<(Node, Vec<RasterFx>)> {
        if !holds_members(n) {
            if !self.projects(n) || !solids_may_carry_raster(n) {
                return None;
            }
            // An instance counts toward [`MAX_INSTANCES`] when its art is built.
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.kept_projected_art(n).is_none() {
                self.charge_instance()?;
            }
        }
        let Projected { mut art, around } = self.projected_art(n)?;
        if around.is_none() && !holds_members(n) {
            return None;
        }
        art.appearance.effects.clear();
        art.visible = true;
        art.opacity = 1.0;
        Some((art, raster_effects_of(around.as_ref().unwrap_or(&n.appearance.effects), n.id.0)))
    }

    /// Sets the counts of instances, objects, work and brush art left back to [`MAX_INSTANCES`],
    /// [`MAX_LIVE_OBJECTS`], [`MAX_WORK`] and [`MAX_BRUSH_ART`], for the next object, and lets go of the
    /// art kept for the last one ([`Self::projected_art`]).
    fn next(&self) -> &Self {
        self.object.set(self.object.get() + 1);
        self.instances.set(InstanceCount::FULL);
        self.live_objects.set(MAX_LIVE_OBJECTS);
        self.work.set(MAX_WORK);
        self.brush_art.set(MAX_BRUSH_ART);
        self.solids.borrow_mut().clear();
        self
    }

    /// Takes `amount` from the work left for the current object. `None` when less is left.
    fn charge_work(&self, amount: usize) -> Option<()> {
        let left = self.work.get().checked_sub(amount).filter(|_| self.work.get() > 0);
        self.work.set(left.unwrap_or(0));
        if left.is_none() {
            self.refuse();
        }
        left.map(|_| ())
    }

    /// Notes that something in the current object is measured without its effects.
    fn refuse(&self) {
        self.symbols.mark_preview_work_limit();
        self.ran_out.set(true);
    }

    /// `pass`, which measures an object once more, with allowances of [`MAX_INSTANCES`] and
    /// [`MAX_LIVE_OBJECTS`] of its own. `None` when no work is left for the current object
    /// ([`MAX_WORK`]), which the passes share.
    fn apart<T>(&self, pass: impl FnOnce() -> T) -> Option<T> {
        self.charge_work(1)?;
        let (instances, ran_out) = (self.instances.replace(InstanceCount::FULL), self.ran_out.get());
        let live_objects = self.live_objects.replace(MAX_LIVE_OBJECTS);
        let out = pass();
        self.instances.set(instances);
        self.live_objects.set(live_objects);
        // The pass runs out of its own allowances at the same object wherever the object is measured.
        self.ran_out.set(ran_out || self.work.get() == 0);
        Some(out)
    }

    /// `measure`, for art whose type is drawn as outlines when `outlined` ([`Self::outlined_type`]).
    fn drawing_type<T>(&self, outlined: bool, measure: impl FnOnce() -> T) -> T {
        let outer = self.outlined_type.replace(outlined);
        let out = measure();
        self.outlined_type.set(outer);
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

    /// Keep what is made of `node`, and of the first member of a group and the others that are pieces of
    /// the group's object ([`crate::is_piece_of`], the paths whose images a [`placed_image_group`]
    /// places), until the measurement of the places ends.
    fn share(&self, node: &Arc<Node>) {
        let members = node.children().into_iter().flatten().enumerate().filter(|(i, c)| *i == 0 || crate::is_piece_of(node, c)).map(|(_, c)| c);
        let mut placed = self.placed.borrow_mut();
        for n in std::iter::once(node).chain(members) {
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

    /// `measure`, for art that an envelope bends when `bent` ([`Self::bent`]).
    fn bending<T>(&self, bent: bool, measure: impl FnOnce() -> T) -> T {
        let outer = self.bent.replace(bent);
        let out = measure();
        self.bent.set(outer);
        out
    }

    /// Whether live object `n`, or one around it, draws the type in it as outlines. The boundary of a
    /// distorted Repeater reshapes them.
    fn outlines_type_in(&self, n: &Node) -> bool {
        self.outlined_type.get() || outlines_type(n) || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
    }

    /// Whether symbol instance `n` of `symbol` outlines type in the art that has raster effects on its
    /// own fills and strokes.
    fn outlines_symbol_type(&self, n: &Node, symbol: &str) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        let walk = |art: &Arc<Node>| art.try_walk(&mut |c| if is_row_raster_type(c) { Break(()) } else { Continue(()) }).is_break();
        outlines_type(n) && self.symbol_check(symbol, SymbolCheck::TypeRows, || self.symbols.measure_art(symbol, walk).unwrap_or(false))
    }

    /// Whether an envelope around symbol instance `n` ([`Self::bent`]) draws the symbol's art another
    /// way than the instance on its own does: an Intertwine group with effects as a plain group, and
    /// type with the raster effects of its own fills and strokes, as outlines in nested symbol art too.
    fn bends_symbol_art(&self, n: &Node) -> bool {
        self.bent.get() && (self.holds_effected_intertwine(n) || self.art_holds(n, SymbolCheck::NestedTypeRows, is_row_raster_type))
    }

    fn charge_instance(&self) -> Option<()> {
        let InstanceCount { left, paid, counted } = self.instances.get();
        let (left, paid) = match paid.checked_sub(1) {
            Some(paid) => (Some(left), paid),
            None => (left.checked_sub(1), 0),
        };
        let Some(left) = left else {
            self.refuse();
            return None;
        };
        // An instance that is refused is not built, so it takes no work.
        self.charge_work(INSTANCE_WORK)?;
        self.instances.set(InstanceCount { left, paid, counted: counted + 1 });
        Some(())
    }

    /// How far the box that `n` paints in goes past the box of its geometry.
    fn stroke_margin(&self, n: &Node) -> f64 {
        self.visual_bounds(n).zip(n.geometric_bounds_with(self.symbols)).map_or(0.0, |(v, g)| farthest_side(v, g))
    }

    /// The largest [`Self::stroke_margin`] of an object in `n`, or of `n` when it holds none: a larger object
    /// beside a stroked one hides that margin in the boxes of both. `known` has the margins in the art of the
    /// symbols that were looked into.
    fn member_stroke_margin(&self, n: &Node, known: &mut HashMap<String, f64>) -> f64 {
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                children.iter().filter(|c| c.visible).map(|c| self.member_stroke_margin(c, known)).fold(0.0, f64::max)
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let inside = known.get(symbol).copied().unwrap_or_else(|| {
                    // A symbol that shows itself adds nothing more.
                    known.insert(symbol.clone(), 0.0);
                    let margin = self.symbols.symbol(symbol).map_or(0.0, |s| self.member_stroke_margin(&s.art, known));
                    known.insert(symbol.clone(), margin);
                    margin
                });
                self.stroke_margin(n).max(inside * vectorcraft_doc::image_quad::max_stretch(*xf))
            }
            _ => self.stroke_margin(n),
        }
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
        let Some(paint) = self.apart(|| self.paint(n, a, &mut || r, measure, false)) else { return r };
        union_opt(r, paint.bounds.filter(|_| paint.raster))
    }

    /// Whether paint at `opacity` counts toward the measured bounds.
    fn counts_paint_at(&self, opacity: f32) -> bool {
        opacity > 0.0 || matches!(self.blurs, BlurReach::Room)
    }

    /// Whether `n` is omitted from paint measurement. Template layers still count for Preview Bounds.
    fn skips_paint(&self, n: &Node) -> bool {
        !n.visible
            || !self.counts_paint_at(n.opacity)
            || n.is_guide()
            || (matches!(self.blurs, BlurReach::Drawn) && n.is_template())
            || !shows_member(n)
    }

    /// What `n` (its box without raster effects is `own_box`) and the raster effects in it paint
    /// ([`spread_stack`]). Container evaluation places the appearance rows and copies before their
    /// effects are measured, and an Intertwine group with geometry effects is measured by its
    /// reshaped art. Without `whole`, objects that have no raster effects in them are left
    /// out: the caller adds their editing boxes. An object's own raster effects paint around the
    /// whole paint, without members and appearance rows that paint nothing.
    fn paint(&self, n: &Node, a: Affine, own_box: &mut dyn FnMut() -> Option<Rect>, measure: &dyn Fn(&Node) -> Option<Rect>, whole: bool) -> Painted {
        if self.skips_paint(n) {
            return Painted::default();
        }
        if whole && let Some(art) = crop_marks_art(Some(self.symbols.document()), n) {
            let measure = |c: &Node| self.bounds_in(c, a);
            return self.paint(&art, a, &mut || measure(&art), &measure, whole);
        }
        match crate::reshape::carrying_without_marks(n) {
            Some(object) => self.paint_unmarked(&object, a, own_box, measure, whole),
            None => self.paint_unmarked(n, a, own_box, measure, whole),
        }
    }

    /// [`Self::paint`] of `n` without the crop marks around its whole art.
    fn paint_unmarked(
        &self,
        n: &Node,
        a: Affine,
        own_box: &mut dyn FnMut() -> Option<Rect>,
        measure: &dyn Fn(&Node) -> Option<Rect>,
        whole: bool,
    ) -> Painted {
        let doc = self.symbols.document();
        // A path in the art can still have a fill or stroke with geometry effects, such as the
        // Convert to Shape effect of an image's fill, which its raster effects spread from.
        let as_they_are = |c: &Node| match c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if reshapes(c) => self.bounds_in(c, a),
            _ => self.with_shown_brushes(c, a, c.transform_bounds_in(self.symbols, a, true)),
        };
        let leaf = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if (whole || self.has_raster_reach(n))
            && let Some((solids, around)) = self.solids_of(n)
        {
            return self.paint_solids(n, &solids, &around, a, whole);
        }
        // Raster effects after the Transform effects that place a Rasterize image paint around it.
        let art = places_art_images(n);
        if (leaf || art)
            && let Some(group) = self.placed_group(n)
        {
            let measure = |c: &Node| self.bounds_in(c, a);
            return self.placing(&group, || self.paint(&group, a, &mut || measure(&group), &measure, true));
        }
        // The image is of the art before those Transform effects, which make no copies of the fills and
        // strokes of an image, nor of the art of a symbol instance, nor of copies in the image.
        let copies = copies_carry_raster(n) || has_copied_row_raster(n);
        if (art || leaf && copies)
            && let Some(placed) = self.staged_paint(n, a)
        {
            return Painted { bounds: placed, raster: true };
        }
        // A path without paint of its own has only what an effect such as a Rasterize on white
        // paints, and the crop marks that its copies carry.
        if leaf
            && !n.appearance.items.iter().any(draws)
            && !needs_extent(&raster_effects_of(&n.appearance.effects, n.id.0))
            && !(copies && has_crop_marks(n))
        {
            return Painted::default();
        }
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if container {
            if (copies || (reshapes(n) || has_own_paint(n)) && (whole || self.has_raster_reach(n)))
                && let Some(art) = drawn_container(Some(doc), n)
            {
                let evaluated_box = |c: &Node| self.bounds_in(c, a);
                return self.paint(&art, a, &mut || evaluated_box(&art), &evaluated_box, whole);
            }
        } else if copies
            && (!matches!(n.kind, NodeKind::SymbolInstance { .. }) || self.charge_instance().is_some())
            && let Some(art) = self.art_once(n, |p| &p.copied, || reshape(Some(doc), n, self.shown_symbol_art(n).as_deref()))
        {
            return self.paint(&art, a, &mut || as_they_are(&art), &as_they_are, whole);
        } else if matches!(n.kind, NodeKind::Intertwine { .. })
            && reshapes(n)
            && (whole || self.has_raster_reach(n))
            && let Some(mut art) = reshape(Some(doc), n, None)
        {
            // A Pathfinder effect draws nothing on an Intertwine group.
            art.appearance.effects.retain(|e| !is_pathfinder(&e.id));
            let evaluated_box = |c: &Node| self.bounds_in(c, a);
            return self.paint(&art, a, &mut || evaluated_box(&art), &evaluated_box, whole);
        }
        if leaf && let Some(placed) = self.staged_paint(n, a) {
            return Painted { bounds: placed, raster: true };
        }
        let own = own_raster(self.ran(n).as_deref().unwrap_or(n), self.blurs);
        let content = self.paint_before_stack(n, a, own_box, measure, &own, whole || !own.object.is_empty());
        let page_box = |c: &Node| self.bounds_in(c, Affine::IDENTITY);
        let on_page = || self.paint_before_stack(n, Affine::IDENTITY, &mut || page_box(n), &page_box, &own, true).bounds;
        self.paint_around(n, a, &own.object, content, on_page)
    }

    /// What `n` paints with its raster stack and, in Room mode, its halftone dots.
    fn paint_around(&self, n: &Node, a: Affine, fx: &[RasterFx], content: Painted, on_page: impl FnOnce() -> Option<Rect>) -> Painted {
        let mut paint = self.paint_raster_stack(n, a, fx, content, on_page);
        let Some(b) = paint.bounds.filter(|_| self.measures_dot_room(n)) else { return paint };
        let in_doc = if a == Affine::IDENTITY { b } else { a.inverse().transform_rect_bbox(b) };
        if Halftone::of(n).is_some_and(|h| h.plan(in_doc).is_some()) {
            let reach = drawn_reach(self.symbols.document(), n);
            if reach > 0.0 {
                paint.bounds = Some(grown_square_in(b, reach, a));
                paint.raster = true;
            }
        }
        paint
    }

    /// `content` in frame `a` with what `fx` paints around it. `on_page` gives the box of the
    /// content on the document's grid.
    fn paint_raster_stack(&self, n: &Node, a: Affine, fx: &[RasterFx], content: Painted, on_page: impl FnOnce() -> Option<Rect>) -> Painted {
        if fx.is_empty() {
            return content;
        }
        // The clip, the box on the page and the extent are on the document's grid, the same in every frame.
        let clip = self.once(n, |p| &p.clip, || self.raster_clip(n, None, fx));
        let clipped_stroke = cuts_to_stroke(n) && has_raster_clip(fx);
        let clipped = (clip.is_some() || clipped_stroke) && !matches!(self.blurs, BlurReach::Room);
        let on_page = || Some(self.with_letters_room(n, on_page()?));
        let page = needs_raster_page(fx, a, clipped).then(|| self.once(n, |p| &p.page, || self.apart(on_page).flatten())).flatten();
        let extent = needs_extent(fx).then(|| self.once(n, |p| &p.extent, || self.apart(|| self.image_extent(n)).flatten())).flatten();
        let frame = content.bounds.map(|b| if a == Affine::IDENTITY { self.with_letters_room(n, b) } else { b });
        let Some(base) = RasterBounds::painted(frame, page, extent, a) else { return Painted { bounds: None, raster: true } };
        let clip =
            clip.map(|g| outline_bounds(&g, a, base.page.is_some())).or_else(|| clipped_stroke.then_some(RasterBounds { empty: false, ..base }));
        Painted { bounds: spread_stack(fx, base, clip, a, self.symbols.document().raster_ppi(), self.blurs).reach(), raster: true }
    }

    /// [`Self::paint`] of `n`, which a 3D effect draws as `solids`, with the raster effects `around`
    /// painting around them ([`Self::solids_of`]). The raster effects of its members and those of its
    /// own fills and strokes are not drawn.
    fn paint_solids(&self, n: &Node, solids: &Node, around: &[RasterFx], a: Affine, whole: bool) -> Painted {
        let paint = |a: Affine, whole: bool| {
            let measure = |c: &Node| self.bounds_in(c, a);
            self.paint(solids, a, &mut || measure(solids), &measure, whole)
        };
        let content = paint(a, whole || !around.is_empty());
        self.paint_around(n, a, around, content, || paint(Affine::IDENTITY, true).bounds)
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
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
        let frame = n.type_path_shape().filter(|frame| self.has_raster_reach(frame));
        let outlined = self.outlined_type.get() || live && self.outlines_type_in(n);
        let holds_effects = frame.is_some() || has_type_row_raster(n) || live && self.live_reaches_past(n, outlined);
        let placed = |art: &Node| {
            let measure = |c: &Node| self.bounds_in(c, a);
            self.drawing_type(outlined, || self.paint(art, a, &mut || measure(art), &measure, whole))
        };
        match &n.kind {
            _ if holds_effects => {
                if let Some(art) = self.live_art(n) {
                    out.add(placed(&art));
                    // The outlines of type carry the effects of its fills and strokes.
                    if !live {
                        return out;
                    }
                } else {
                    if whole {
                        out.bounds = own_box();
                    }
                    if let Some(frame) = &frame {
                        out.add(placed(frame));
                    }
                }
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } | NodeKind::Intertwine { children } => {
                // A Shaper group's source art draws nothing.
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    out.add(paint(c));
                }
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                if let Some((clip, members)) = vectorcraft_doc::split_clipping_path(children) {
                    let parts = clip.clip_paint();
                    if whole {
                        // The clipping path's fill and the members paint inside the clip.
                        let region = crate::clip_outline(clip).and_then(|(g, rule)| ClipRegion::new(&g, rule, a));
                        let inside = parts.fill.iter().chain(members.map(|c| &**c));
                        let limited = || self.symbols.mark_preview_work_limit();
                        let shown = region.and_then(|r| inside.filter_map(|c| r.shown(paint(c).bounds?, limited)).reduce(|x, y| x.union(y)));
                        out.add(Painted { bounds: shown, raster: false });
                    }
                    // The frame or path of clipping type paints outside the clip.
                    if let Some(b) = &parts.background {
                        out.add(paint(b));
                    }
                    // The path's separate stroke can extend past the clip.
                    if let Some(s) = parts.stroke.filter(|_| clip.visible) {
                        out.add(paint(&s));
                    }
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } if whole => {
                let shown = |i: &AppearanceItem| paints(i) && self.counts_paint_at(i.opacity());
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
            let on_page = || self.with_shown_brushes(&alone, Affine::IDENTITY, self.item_box(&alone));
            let clipped = (clip.is_some() || clipped_stroke) && !matches!(self.blurs, BlurReach::Room);
            let page = needs_raster_page(fx, a, clipped).then(on_page).flatten();
            let extent = needs_extent(fx).then(|| page.or_else(on_page)).flatten();
            let frame = measure(&alone).filter(|_| paints(item) && self.counts_paint_at(item.opacity()));
            let Some(base) = RasterBounds::painted(frame, page, extent, a) else { continue };
            // The outline of a stroke of no weight is empty, and a clip to it leaves nothing.
            let clip = clip
                .map(|g| outline_bounds(&g, a, base.page.is_some()))
                .or_else(|| clipped_stroke.then_some(RasterBounds { empty: !paints(item), ..base }));
            out.add(Painted { bounds: spread_stack(fx, base, clip, a, ppi, self.blurs).reach(), raster: true });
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
        let bent = self.bends_symbol_art(n);
        let outlined = bent || self.outlines_symbol_type(n, symbol);
        let paint = |n: &Node, a: Affine| {
            let mut art = self.raster_art(n)?;
            if !outlined {
                clear_type_rows(&mut art);
            }
            if pass == SymbolPass::Extent {
                let outer = self.in_symbol_art.replace(true);
                let bounds = self.drawing_type(outlined, || self.symbol_art_extent(n, &art));
                self.in_symbol_art.set(outer);
                if !outer {
                    self.nested_extents.borrow_mut().clear();
                }
                return Some(Painted { bounds, raster: true });
            }
            let measure = |c: &Node| self.bounds_in(c, a);
            Some(self.drawing_type(outlined, || self.paint(&art, a, &mut || measure(&art), &measure, pass == SymbolPass::WholePaint)))
        };
        if !self.shares_symbol_paint(n, symbol) {
            return paint(n, a);
        }
        let [p, q, r, s, e, f] = xf.as_coeffs();
        let [i, j, k, l, ..] = a.as_coeffs();
        let key = (symbol.clone(), [p, q, r, s, i, j, k, l].map(f64::to_bits), outlined, bent);
        let mut cached = self.symbol_paint.borrow().get(&key).copied().unwrap_or_default();
        // Only the passes over the current object share its allowances.
        if cached.object != self.object.get() {
            cached = SymbolPaint { passes: cached.passes, object: self.object.get(), counted: 0, live: 0 };
        }
        let painted = match cached.passes[pass as usize] {
            Some(painted) => painted,
            None => {
                let at_origin = Node::new(n.id, NodeKind::SymbolInstance { symbol: symbol.clone(), xf: xf.with_translation(Vec2::ZERO) });
                let outer = self.ran_out.replace(false);
                // The passes over this art drawn another way measured the same instances and live objects.
                for (outlined, bent) in [(false, false), (true, false), (true, true)] {
                    let other = self.symbol_paint.borrow().get(&(key.0.clone(), key.1, outlined, bent)).copied();
                    if let Some(other) = other.filter(|p| p.object == cached.object) {
                        cached.counted = cached.counted.max(other.counted);
                        cached.live = cached.live.max(other.live);
                    }
                }
                // The instances that another pass over this art counted are not counted again.
                let around = self.instances.get();
                self.instances.set(InstanceCount { paid: cached.counted, counted: 0, ..around });
                let live_left = self.live_objects.get();
                let live_credit = live_left + cached.live;
                self.live_objects.set(live_credit);
                let painted = paint(&at_origin, a.with_translation(Vec2::ZERO));
                let live = live_credit - self.live_objects.get();
                self.live_objects.set(self.live_objects.get().min(live_left));
                let InstanceCount { left, counted, .. } = self.instances.get();
                self.instances.set(InstanceCount { left, ..around });
                // Past the limit, some instances in the art were measured without their effects.
                let complete = !self.ran_out.get();
                self.ran_out.set(outer || !complete);
                let painted = painted?;
                if complete {
                    cached.passes[pass as usize] = Some(painted);
                    cached.counted = cached.counted.max(counted);
                    cached.live = cached.live.max(live);
                    self.symbol_paint.borrow_mut().insert(key, cached);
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
            && !self.symbols.measure_art(symbol, |art| vectorcraft_doc::symbol_overrides::counts_images(art, n)).unwrap_or(false)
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

    /// The art that blend, envelope or repeat `n`, or type that geometry or Pathfinder effects reshape
    /// or whose own fills and strokes have raster effects, is drawn as before its own raster stack,
    /// with the raster effects in it. `None` for other type and past [`MAX_LIVE_OBJECTS`].
    fn live_art(&self, n: &Node) -> Option<Node> {
        let mut art = if self.projects(n) {
            self.own_art(n)?.0
        } else if !geometry_effects(n).is_empty()
            || has_item_geometry(n)
            || has_type_row_raster(n)
            || n.projection().is_some()
            || n.combines_letters()
        {
            reshape(Some(self.symbols.document()), n, None)?
        } else {
            // A distorted Repeater's group carries the geometry effects of its boundary.
            return if matches!(n.kind, NodeKind::Text(_)) { None } else { self.live_group(n) };
        };
        art.appearance.effects.clear();
        art.visible = true;
        art.opacity = 1.0;
        Some(art)
    }

    /// Live object `n` evaluated without its own effects ([`expanded_live_group`]), and without the
    /// raster effects that the type in its compound shapes leaves out ([`clear_type_rows`]). `None`
    /// past [`MAX_LIVE_OBJECTS`].
    fn live_group(&self, n: &Node) -> Option<Node> {
        self.charge_work(1)?;
        let (live_objects, work) = (self.live_objects.get(), self.work.get());
        let allowed = live_objects.min(work);
        let mut left = allowed;
        let group = expanded_live_group_charged(Some(self.symbols.document()), n, &mut left);
        let used = allowed - left;
        self.live_objects.set(live_objects - used);
        // The group is refused for the work left when the pass still had objects.
        self.work.set(if group.is_none() && work < live_objects { 0 } else { work - used });
        if group.is_none() {
            self.refuse();
        }
        let mut group = group?.0;
        if !self.outlines_type_in(n) {
            clear_type_rows(&mut group);
        }
        Some(group)
    }

    /// [`Self::raster_extent`] of blend, envelope, repeat or intertwine `n`: its box, grown on every
    /// side by the farthest reach of the effects in it, with the keys, steps and copies that it turns
    /// or moves where it places them.
    fn live_extent(&self, n: &Node) -> Option<Rect> {
        if self.projects(n) {
            return self.live_art(n).and_then(|art| self.raster_extent(&art)).or_else(|| self.visual_bounds(n));
        }
        let reshaped =
            (!geometry_effects(n).is_empty() || n.projection().is_some()).then(|| reshape(Some(self.symbols.document()), n, None)).flatten();
        let b = reshaped.as_ref().unwrap_or(n).visual_bounds_with(self.symbols)?;
        let outer = self.in_live_object.replace(true);
        let reach = self.live_reach(n);
        let placed = if reshaped.is_none() { self.placed_extent(n) } else { None };
        self.in_live_object.set(outer);
        union_opt(Some(b.inflate(reach, reach)), placed)
    }

    /// How far the effects in live object `n` reach past its box on the farthest side: each object is
    /// measured in the source art, the steps of blends as they are drawn, the regions that
    /// geometry effects move where they clip ([`Self::region_reach`]), and the art that the envelopes
    /// in `n` bend ([`Self::bent_reach`]). 0 for a clipped Repeater, whose boundary holds what its
    /// copies paint. A clip hides what the members under its clipping path paint past it.
    fn live_reach(&self, n: &Node) -> f64 {
        if is_clipped_repeater(n) {
            return 0.0;
        }
        let mut reach = if self.bent.get() { 0.0 } else { self.region_reach(n).max(self.bent_reach(n)) };
        // [`Self::members_reach`] measures the Intertwine groups as an envelope bends them, and the
        // effects on the own fills and strokes of type in symbol art.
        let measure = |c: &Node| self.bending(false, || self.source_extent(c));
        // Both measure the instances and the live objects in `n`, which count once: as many as the one
        // that counts more.
        let before = (self.instances.get(), self.live_objects.get());
        walk_shown_art(n, &mut |c| reach = reach.max(self.reach_past(measure(c), c)));
        let (sources, live_objects) = (self.instances.replace(before.0), self.live_objects.replace(before.1));
        reach = reach.max(self.members_reach(n, self.outlined_type.get()));
        self.live_objects.set(self.live_objects.get().min(live_objects));
        self.instances.set(sources.once_with(self.instances.get()));
        reach.max(self.steps_reach(n))
    }

    /// The area of a symbol instance, or of a path or compound path with effects, in the source art of
    /// a live object. `None` for any other object.
    fn source_extent(&self, c: &Node) -> Option<Rect> {
        match &c.kind {
            NodeKind::SymbolInstance { .. } => self.measure_symbol_art(c, Affine::IDENTITY, SymbolPass::Extent).and_then(|p| p.bounds),
            _ if has_leaf_effects(c) => {
                let outer = self.in_symbol_art.replace(true);
                let extent = self.member_extent(c);
                self.in_symbol_art.set(outer);
                extent
            }
            _ => None,
        }
    }

    /// How far `extent` goes past the visual bounds of `n` on the farthest side.
    fn reach_past(&self, extent: Option<Rect>, n: &Node) -> f64 {
        extent.zip(n.visual_bounds_with(self.symbols)).map_or(0.0, |(e, b)| farthest_side(e, b))
    }

    /// How far the visible groups, type, images, instances and live objects in `n` with effects of
    /// their own reach past their boxes, on the farthest side. An object with effects is measured with
    /// everything in it. `outlined` says that the art around `n` draws its type as outlines. A clip
    /// hides what the members under its clipping path paint past it, and what the raster effects of the
    /// clipping path's fills paint ([`without_clipped_raster`]). The area of a compound shape takes none
    /// of the effects on the own fills and strokes of the type in it.
    fn members_reach(&self, n: &Node, outlined: bool) -> f64 {
        let area = n.is_compound_shape();
        let outlined = !area && (outlined || outlines_type(n));
        let bent = !area && (self.bent.get() || matches!(n.kind, NodeKind::Envelope { .. }));
        let reach = |c: &Node| match &c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => 0.0,
            _ if has_object_effects(c) && outlined => self.reach_past(self.drawing_type(true, || self.member_extent(c)), c),
            _ if has_object_effects(c) => {
                let mut drawn = c.clone();
                clear_type_rows_in(&mut drawn, area);
                self.reach_past(self.drawing_type(false, || self.member_extent(&drawn)), c)
            }
            NodeKind::SymbolInstance { .. } if self.bends_symbol_art(c) => {
                let art = self.measure_symbol_art(c, Affine::IDENTITY, SymbolPass::Extent);
                self.reach_past(art.and_then(|p| p.bounds), c)
            }
            NodeKind::SymbolInstance { .. } => 0.0,
            NodeKind::Text(_) => self.reach_past(type_path_with_effects(c).and_then(|frame| self.member_extent(&frame)), c),
            _ if area => {
                let mut drawn = c.clone();
                clear_type_rows_in(&mut drawn, true);
                self.members_reach(&drawn, outlined)
            }
            _ => self.members_reach(c, outlined),
        };
        let shown = |c: &Node| if n.clips() { reach(&without_clipped_raster(c)) } else { reach(c) };
        // A clipping path that is or holds an Intertwine group paints nothing ([`Node::clip_paint`]).
        // Its geometry effects only move the region it clips to ([`Self::region_reach`]).
        let paints = |c: &Node| !(n.clips() && self.holds_effected_intertwine(c));
        shown_members(n).filter(|c| c.visible && paints(c)).map(|c| self.bending(bent, || shown(c))).fold(0.0, f64::max)
    }

    /// How far the art that the envelopes in live object `n` bend reaches past the box of each, on the
    /// farthest side, when it holds an effect whose reach follows the size of the bent art
    /// ([`Self::placed_extent`]). 0 in an envelope, which measures all the art it bends itself, and in
    /// a clip, which hides what its members paint past it. Objects with effects of their own are
    /// measured with everything in them ([`Self::members_reach`]).
    fn bent_reach(&self, n: &Node) -> f64 {
        if matches!(n.kind, NodeKind::Envelope { .. }) || n.clips() || n.is_compound_shape() {
            return 0.0;
        }
        let reach = |c: &Arc<Node>| match &c.kind {
            NodeKind::Envelope { .. } => self.reach_past(self.placed_extent(c), c),
            _ => self.bent_reach(c),
        };
        art_members(n).iter().filter(|c| c.visible && !has_object_effects(c)).map(reach).fold(0.0, f64::max)
    }

    /// `n` with each Intertwine group in it that has effects as the plain group with those effects
    /// that an envelope makes of it. The groups and layers in `n` without a clip are searched. `None`
    /// when they hold no such group.
    fn with_bent_intertwines(&self, n: &Node) -> Option<Node> {
        if is_effected_intertwine(n) {
            let mut group = self.live_group(n)?;
            group.appearance.effects.extend(n.appearance.effects.iter().cloned());
            return Some(self.with_bent_intertwines(&group).unwrap_or(group));
        }
        if n.is_compound_shape() || !matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) {
            return None;
        }
        let members = n.children()?.iter().enumerate();
        let bent: Vec<(usize, Node)> = members.filter_map(|(i, c)| Some((i, self.with_bent_intertwines(c)?))).collect();
        if bent.is_empty() {
            return None;
        }
        let mut out = n.clone();
        let children = out.children_mut()?;
        for (i, c) in bent {
            if let Some(slot) = children.get_mut(i) {
                *slot = Arc::new(c);
            }
        }
        Some(out)
    }

    /// How far the regions that the clip groups and clipping layers in live object `n` clip to reach
    /// past their boxes, on the farthest side, where the clipping path is or holds an Intertwine group
    /// whose geometry effect moves the region. A clip hides what the clips in it show past it. 0 in an
    /// envelope, which leaves the effect out of the region, and for objects with effects of their own,
    /// which are measured with everything in them ([`Self::members_reach`]).
    fn region_reach(&self, n: &Node) -> f64 {
        if matches!(n.kind, NodeKind::Envelope { .. }) || n.is_compound_shape() {
            return 0.0;
        }
        if n.clips() {
            let clip = n.clipping_path().filter(|c| self.holds_reshaped_intertwine(c));
            return self.reach_past(clip.and_then(|c| clip_region_box(c)), n);
        }
        let members = art_members(n).iter().filter(|c| c.visible && !has_object_effects(c));
        members.map(|c| self.region_reach(c)).fold(0.0, f64::max)
    }

    /// The area of the keys and steps of a blend on a spine, of the copies of a radial, mirror or
    /// Repeater repeat that holds effects, and of the art that an envelope with an effect in it whose
    /// reach follows the size of the art bends ([`has_proportional_effect`]), each with its own effects
    /// where `n` places it. `None` for any other live object.
    fn placed_extent(&self, n: &Node) -> Option<Rect> {
        let placed = match &n.kind {
            NodeKind::Repeat(r) if is_clipped_repeater(n) => {
                if !r.distorted() {
                    return None;
                }
                // The boundary, filled and with the effects that distort it, holds the clipped copies.
                let RepeatKind::Repeater(grid) = &r.kind else { return None };
                let mut filled = r.boundary_area()?;
                filled.appearance = Appearance::default_art().into();
                let mut group = Node::group(n.id, vec![Arc::new(filled)]);
                group.appearance.effects.clone_from(&grid.boundary_distortion.as_ref()?.effects);
                return self.member_extent(&group);
            }
            NodeKind::Repeat(r) => !matches!(r.kind, RepeatKind::Grid { .. }) && (r.distorted() || self.holds_effects(n)),
            NodeKind::Envelope { content, .. } => {
                content.iter().any(|c| self.art_holds(c, SymbolCheck::ProportionalEffects, has_proportional_effect))
            }
            _ => is_blend_on_spine(n),
        };
        let art = placed.then(|| self.live_group(n)).flatten()?;
        self.drawing_type(self.outlines_type_in(n), || self.member_extent(&art))
    }

    /// Whether an object in live object `n`, or the art of a symbol instance in it, has effects.
    fn holds_effects(&self, n: &Node) -> bool {
        let mut holds = false;
        n.walk_art(&mut |c| {
            holds = holds
                || !std::ptr::eq(c, n)
                    && (has_leaf_effects(c)
                        || has_object_effects(c)
                        || type_path_with_effects(c).is_some()
                        || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.has_effects(symbol)));
        });
        holds
    }

    /// How far the keys, steps and copies of live object `n` reach past its box, on the farthest side,
    /// when `n` is or holds a blend whose steps can draw past its keys ([`steps_pass_keys`]). A Grid
    /// Repeat is measured by one copy. 0 when [`Self::placed_extent`] measures them.
    fn steps_reach(&self, n: &Node) -> f64 {
        let mut passes = false;
        n.walk_art(&mut |c| passes = passes || steps_pass_keys(c));
        if !passes || is_blend_on_spine(n) {
            return 0.0;
        }
        let mut one = n.clone();
        if let NodeKind::Repeat(r) = &mut one.kind {
            if let RepeatKind::Grid { rows, cols, .. } = &mut r.kind {
                (*rows, *cols) = (1, 1);
            } else if self.holds_effects(n) {
                return 0.0;
            }
        }
        self.reach_past(self.evaluated_live_extent(&one), &one)
    }

    /// The [`Self::evaluated_extent`] of the art that live object `n` draws, or its
    /// [`Self::member_extent`] when a Repeater's boundary clips or distorts that art.
    fn evaluated_live_extent(&self, n: &Node) -> Option<Rect> {
        let art = self.live_group(n)?;
        self.drawing_type(self.outlines_type_in(n), || {
            if art.clips() || has_object_effects(&art) { self.member_extent(&art) } else { self.evaluated_members_extent(&art) }
        })
    }

    /// The [`Self::evaluated_extent`] of the visible members of `art` together.
    fn evaluated_members_extent(&self, art: &Node) -> Option<Rect> {
        art.children()?.iter().filter(|c| c.visible).fold(None, |acc, c| union_opt(acc, self.evaluated_extent(c)))
    }

    /// [`Self::member_extent`] of `n`, with the blends, envelopes and repeats without effects of their
    /// own in it measured by the art they draw, not by their own boxes, which leave room for the
    /// longest miter spikes that their strokes could have.
    fn evaluated_extent(&self, n: &Node) -> Option<Rect> {
        match &n.kind {
            _ if has_object_effects(n) || n.is_compound_shape() || n.extras().shaper.is_some() => self.member_extent(n),
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => self.evaluated_members_extent(n),
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => self.evaluated_live_extent(n),
            _ => self.member_extent(n),
        }
    }

    /// [`Self::raster_extent`] of symbol instance `n`, which places `art` ([`Self::raster_art`]).
    /// The renderer grows the box of the art on every side by the farthest reach of the effects in
    /// it. The box of art stretched through 9-slice guides can be larger than the art. Without
    /// geometry effects on the instance it finds that reach in the symbol's art with the instance's
    /// paint overrides and the strokes it scales, scaled and turned whole without 9-slice guides, past
    /// the box of the art as the symbol has it with the paint that the overrides draw farther, or past
    /// the box of the art with the overrides when the instance scales its strokes, with and without the
    /// hidden members of the art ([`vectorcraft_doc::symbol_overrides::reach_past_scaled_art`]). Art that takes the
    /// effects of the instance's fill or stroke is grown from the box with those effects, and then by
    /// the raster effects of that fill or stroke again.
    fn symbol_art_extent(&self, n: &Node, art: &Node) -> Option<Rect> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if self.projects(n) {
            return self.raster_extent(art);
        }
        let rows = has_item_geometry(n) || has_instance_row_raster(n);
        if !rows && geometry_effects(n).is_empty() && n.projection().is_none() {
            let source = self.symbols.measure_art(symbol, Arc::clone)?;
            let past = |shown: &Node, boxes: &[&Node]| {
                let mut shown = shown.clone();
                if !self.outlined_type.get() {
                    clear_type_rows(&mut shown);
                }
                let Some(extent) = self.member_extent(&shown) else { return 0.0 };
                boxes.iter().filter_map(|n| n.visual_bounds_with(self.symbols)).map(|b| farthest_side(extent, b)).fold(0.0, f64::max)
            };
            let (overrides, strokes) = (&n.extras().symbol_overrides, n.art_stroke_scale());
            let reach = vectorcraft_doc::symbol_overrides::reach_past_scaled_art(&source, overrides, strokes, *xf, past);
            return n.visual_bounds_with(self.symbols).map(|b| b.inflate(reach, reach));
        }
        let b = art.visual_bounds_with(self.symbols)?;
        let extent = self.raster_extent(art)?;
        if rows {
            let reach = if self.symbols.has_effects(symbol) { farthest_side(extent, b) } else { 0.0 };
            let grown = extent.inflate(reach, reach);
            // The renderer counts each row with a paint, whatever the weight of a stroke.
            let rows = n.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()).map(|i| item_raster(n, i));
            return Some(rows.map(|fx| self.grown_extent(grown, &fx)).fold(grown, |acc, r| acc.union(r)));
        }
        let reach = farthest_side(extent, b);
        Some(b.inflate(reach, reach))
    }

    /// `b`, a box of `n`, with the room that the image of its Rasterize effect has for the letters it
    /// draws on whole pixels ([`crate::with_letters_room`]).
    fn with_letters_room(&self, n: &Node, b: Rect) -> Rect {
        crate::with_letters_room(self.symbols, n, b, &|_| false)
    }

    /// [`Self::raster_extent`] of `n` with the room for its letters ([`Self::with_letters_room`]).
    fn image_extent(&self, n: &Node) -> Option<Rect> {
        self.raster_extent(n).map(|b| self.with_letters_room(n, b))
    }

    /// Whether a plain group or layer in a brush piece omits members at zero opacity.
    /// Symbol art uses the same opacity rule inside and outside brush pieces. Container
    /// paint, crop marks, Rasterize, and SVG filters use the bounds of their source members.
    fn omits_zero_opacity_members(&self, n: &Node) -> bool {
        self.in_brush_piece.get()
            && !self.in_symbol_art.get()
            && !has_own_paint(n)
            && !has_crop_marks(n)
            && !raster_effects(&n.appearance.effects).iter().any(|fx| matches!(fx, RasterFx::Rasterize(_) | RasterFx::Pixel(PixelFx::Svg(_))))
    }

    /// The area on the document's grid that the renderer gives `n`'s own raster stack
    /// ([`RasterBounds::extent`]): the box of `n` or of its visible members, with the raster effects
    /// of its fills, strokes, and members and the art of its brushed strokes ([`Self::brush_extent`]).
    /// Visible members that paint nothing usually keep their room ([`Self::omits_zero_opacity_members`]).
    fn raster_extent(&self, n: &Node) -> Option<Rect> {
        #[cfg(test)]
        EXTENTS_MEASURED.set(EXTENTS_MEASURED.get() + 1);
        if let Some(art) = self.measure_symbol_art(n, Affine::IDENTITY, SymbolPass::Extent) {
            return art.bounds.map(|b| self.with_brush_extent(n, b));
        }
        if let Some((solids, _)) = self.solids_of(n) {
            return self.raster_extent(&solids);
        }
        let evaluated = (reshapes(n) || has_own_paint(n)).then(|| drawn_container(Some(self.symbols.document()), n)).flatten();
        let art = evaluated.as_ref().unwrap_or(n);
        let b = match &art.kind {
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
                let omit_zero_opacity = self.omits_zero_opacity_members(n);
                children
                    .iter()
                    .skip(usize::from(art.extras().shaper.is_some()))
                    // The renderer gives an image the room of hidden objects' effects in symbol art too.
                    .filter(|c| c.visible || self.in_symbol_art.get())
                    .filter(|c| !(omit_zero_opacity && c.opacity <= 0.0))
                    .fold(None, |acc, c| union_opt(acc, self.member_extent(c)))
            }
            // The frame or path of clipping type and the clipping path's strokes paint outside the
            // clip with their own effects, and the image holds the region that a clipping path reshaped by
            // geometry effects clips to. In symbol art and in a live object, the renderer's image also has
            // the room of that path's strokes and own raster effects.
            NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => self.bending(false, || {
                let mut b = self.visual_bounds(n);
                let whole = self.in_symbol_art.get() || self.in_live_object.get();
                if let Some(clip) = art.clipping_path().filter(|c| needs_bake(c)) {
                    let outset = if whole { clip.appearance.outset() } else { 0.0 };
                    if whole {
                        b = union_opt(b, n.visual_bounds_with(self.symbols));
                    }
                    let region = clip_region_box(clip).map(|r| r.inflate(outset, outset));
                    let leaf = matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
                    let painted = (whole && leaf).then(|| self.member_extent(clip)).flatten();
                    b = union_opt(union_opt(b, region), painted);
                }
                let paint = art.clipping_path().filter(|c| c.visible).map(|c| c.clip_paint()).unwrap_or_default();
                for mut part in [paint.background, paint.stroke].into_iter().flatten() {
                    crate::reshape::mark_clip_paint(&mut part);
                    b = union_opt(b, self.brush_extent(&part));
                }
                crate::clip_paint_effects(art).iter().fold(b, |b, part| union_opt(b, self.member_extent(part)))
            }),
            NodeKind::Text(_) => {
                let frame = type_path_with_effects(n);
                // The outlines of reshaped type carry the effects of its frame, fills and strokes.
                if frame.is_some()
                    && let Some(art) = self.live_art(n)
                {
                    return self.raster_extent(&art);
                }
                union_opt(self.visual_bounds(n), frame.and_then(|frame| self.member_extent(&frame)))
            }
            _ if is_live_art(n) => self.live_extent(n),
            _ => self.visual_bounds(n),
        }?;
        let ran = self.ran(n);
        let drawn = ran.as_deref().unwrap_or(n);
        let rows = n.appearance.items.iter().zip(&drawn.appearance.items).enumerate();
        let rows = rows.filter(|(_, (i, _))| evaluated.is_none() && draws(i) && i.effects().iter().any(|e| e.visible));
        let type_rows = std::cell::LazyCell::new(|| crate::TypeRows::of(self.symbols, n));
        let grown = |(j, (i, shown)): (usize, (&AppearanceItem, &AppearanceItem))| {
            let fx = item_raster(drawn, shown);
            // The renderer starts these effects of type from its letters, and `b` holds the art itself.
            if let Some(rows) = &*type_rows {
                return if fx.is_empty() { None } else { Some(self.grown_extent(rows.painted(i, b)?, &fx)) };
            }
            // Without raster effects, the copy is measured only here ([`own_raster`]).
            let alone = if fx.is_empty() { Arc::new(with_item_alone(n, i)) } else { self.with_items(n, Items::One(j), || with_item_alone(n, i)) };
            Some(self.grown_extent(self.item_box(&alone)?, &fx))
        };
        let b = rows.filter_map(grown).fold(b, |acc, r| acc.union(r));
        // The members of a group and the strokes of a clipping path are measured with theirs above.
        let grouped = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        Some(if grouped { b } else { self.with_brush_extent(n, b) })
    }

    /// `b`, a box of `n`, with the art of the brushed strokes in it ([`Self::brush_extent`]).
    fn with_brush_extent(&self, n: &Node, b: Rect) -> Rect {
        self.brush_extent(n).map_or(b, |brushed| b.union(brushed))
    }

    /// The box of the brush art that `n` draws ([`crate::brush_art_box`]), with the raster effects of its
    /// strokes and of the objects in `n`, and without those of `n` itself. The renderer gives an image the
    /// room of that art, which can reach past the strokes it is drawn along. `None` when `n` draws none,
    /// past [`MAX_BRUSH_ART`], and inside a brush piece, symbol art, or live object. A symbol instance
    /// or live object includes its brush art when measured as a whole.
    fn brush_extent(&self, n: &Node) -> Option<Rect> {
        if n.opacity <= 0.0 || self.in_brush_piece.get() || self.in_symbol_art.get() || self.in_live_object.get() || !self.holds_brush(n) {
            return None;
        }
        let mut left = self.brush_art.get();
        let mut brush = |path: &BezPath, st: &StrokeLayer, left: &mut usize| {
            if st.opacity <= 0.0 || st.width <= 0.0 {
                return None;
            }
            // A brush without art of its own makes its shape from the path and counts none of it.
            *left = left.saturating_sub(path.elements().len());
            if *left == 0 {
                return None;
            }
            let Some(pieces) = self.brushes.pieces_along(self.symbols.document(), path, st, left) else {
                // Calligraphic and bristle brushes draw along the path without art of their own.
                return self.brushes.box_along(self.symbols, path, st, left);
            };
            pieces.iter().filter_map(|piece| self.brush_piece_extent(piece)).reduce(|a, b| a.union(b))
        };
        let grow = |b: Rect, fx: &[Effect], seed: u64| self.grown_extent(b, &raster_effects_of(fx, seed));
        let art = brush_art_box_grown(self.symbols.document(), n, &mut left, &mut brush, &grow);
        self.brush_art.set(left);
        let Ok(art) = art else {
            self.refuse();
            return None;
        };
        art.flatten()
    }

    /// The box of a brush piece, including its effects and symbol art. A piece at zero opacity has
    /// no extent. Measurement skips brush art within the piece to avoid recursion.
    fn brush_piece_extent(&self, piece: &Node) -> Option<Rect> {
        if piece.opacity <= 0.0 {
            return None;
        }
        if !piece_has_effects(piece) {
            return piece.visual_bounds_with(self.symbols);
        }
        let outer = self.in_brush_piece.replace(true);
        let extent = self.member_extent(piece);
        self.in_brush_piece.set(outer);
        extent
    }

    /// Whether `n` or an object in it can draw brush art, in nested symbol art too. This includes
    /// painted brushed strokes, painted live effects, type with a brushed frame or path or with
    /// inline graphics, instances with overrides, and placed files.
    fn holds_brush(&self, n: &Node) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        let brushed = |a: &Appearance| a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some() && paints(i)));
        let in_symbol = |symbol: &str| {
            self.symbol_check(symbol, SymbolCheck::Brushes, || self.symbols.measure_art(symbol, |art| self.holds_brush(art)).unwrap_or(false))
        };
        n.try_walk(&mut |c| {
            let found = brushed(&c.appearance)
                || crate::has_painted_effects(c)
                || match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => !c.extras().symbol_overrides.is_empty() || in_symbol(symbol),
                    NodeKind::Text(t) => t.type_path_appearance().is_some_and(brushed) || t.runs.iter().any(|r| r.inline.is_some()),
                    NodeKind::PlacedDocument(_) => true,
                    _ => false,
                };
            if found { Break(()) } else { Continue(()) }
        })
        .is_break()
    }

    /// The area `n` takes in the [`Self::raster_extent`] of a group around it: its own, with its own
    /// raster effects. An instance in symbol art is measured once while that art is measured, unless
    /// no instances were left to measure in it.
    fn member_extent(&self, n: &Node) -> Option<Rect> {
        if self.bent.get()
            && let Some(bent) = self.with_bent_intertwines(n)
        {
            return self.member_extent(&bent);
        }
        if !self.in_symbol_art.get() || !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            return self.fresh_member_extent(n);
        }
        let around = [self.bent.get(), self.outlined_type.get(), self.in_live_object.get()];
        let key = format!("{around:?}{n:?}");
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
        if let Some(art) = crop_marks_art(Some(self.symbols.document()), n) {
            return self.raster_extent(&art);
        }
        // The copies of any other object than a group or layer, with the crop marks they carry.
        if has_crop_marks(n)
            && !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
            && (!matches!(n.kind, NodeKind::SymbolInstance { .. }) || self.charge_instance().is_some())
            && let Some(art) = reshape(Some(self.symbols.document()), n, self.shown_symbol_art(n).as_deref())
        {
            return self.member_extent(&art);
        }
        if let Some(group) = self.placed_group(n) {
            if !self.in_symbol_art.get() {
                return self.member_extent(&group);
            }
            // As in [`Self::leaf_reach`], the raster effects count with their farthest reach on every
            // side of the placed images.
            let b = self.raster_extent(&group)?;
            let reach = farthest_side(self.grown_extent(b, &raster_effects_of(outer_effects(&group), n.id.0)), b);
            return Some(b.inflate(reach, reach));
        }
        if let Some(stage) = self.raster_stage(n) {
            let b = self.member_extent(&stage.node)?;
            return stage.maps.iter().map(|m| m.transform_rect_bbox(b)).reduce(|x, y| x.union(y));
        }
        if self.in_symbol_art.get()
            && let Some(b) = self.leaf_reach(n)
        {
            return Some(with_dot_reach(self.symbols.document(), n, b));
        }
        if let Some((solids, around)) = self.solids_of(n) {
            return Some(with_dot_reach(self.symbols.document(), n, self.grown_extent(self.raster_extent(&solids)?, &around)));
        }
        // The copies of a live object or a symbol instance that carry its raster effects are measured with
        // them in its art.
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
        if (instance || vectorcraft_doc::live::is_live(n))
            && copies_carry_raster(n)
            && (!instance || self.charge_instance().is_some())
            && let Some(art) = self.art_once(n, |p| &p.copied, || reshape(Some(self.symbols.document()), n, self.shown_symbol_art(n).as_deref()))
        {
            return self.member_extent(&art);
        }
        // The copies of a group or layer that carry its raster effects are measured with them.
        let ran = self.ran(n);
        let own = match n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => container_outer_effects(Some(self.symbols.document()), n),
            _ => Cow::Borrowed(ran.as_deref().unwrap_or(n).appearance.effects.as_slice()),
        };
        let b = self.grown_extent(self.image_extent(n)?, &raster_effects_of(&own, n.id.0));
        Some(with_dot_reach(self.symbols.document(), n, b))
    }

    /// The area the renderer takes for path or compound path `n` with effects in symbol art: the box
    /// of its geometry with its strokes as they are drawn, a stroke with a geometry effect of its
    /// own with the farthest it can reach on every side, then with its raster effects. The copies
    /// that a Transform effect makes of it, or of a symbol instance, with the raster effects before
    /// it are measured one by one. `None` for any other object.
    fn leaf_reach(&self, n: &Node) -> Option<Rect> {
        let effects = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
        let drawn = effects(&n.appearance.effects) || n.appearance.items.iter().any(|i| effects(i.effects()));
        if !drawn || n.is_guide() || self.projects(n) {
            return None;
        }
        let doc = Some(self.symbols.document());
        // Transform copies each carry the raster effects before their Transform effect.
        let copies = copies_carry_raster(n);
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
        let reshaped = |i: &AppearanceItem| draws(i) && has_geometry(i.effects());
        let mut plain = n.appearance.clone();
        plain.items.retain(|i| !reshaped(i));
        // The path counts too when each of its fills and strokes has a geometry effect of its own.
        let own = g.bounds().map(|b| plain.stroked_bounds(b, || g.to_bezpath()));
        let b = n.appearance.items.iter().filter(|i| reshaped(i)).fold(own, |b, i| {
            let row = apply_geometry_with(i.effects(), &g, g.bounds().unwrap_or_default(), &ctx.item(i));
            let painted = row.bounds().map(|r| match i {
                AppearanceItem::Stroke(s) => r.inflate(s.reach(), s.reach()),
                AppearanceItem::Fill(f) => f.paint.contour().map_or(r, |contour| painted_box(contour, r, || row.to_bezpath())),
            });
            union_opt(b, painted)
        })?;
        // The raster effects follow only the Transform effects that ran.
        let mut owner = n.appearance.effects.clone();
        carry.hide_skipped(&mut owner);
        let row_raster = |i: &AppearanceItem| raster_effects_of(&item_effects_in(&owner, i.effects(), n.id.0), n.id.0);
        let ran = self.ran(n);
        let rows = ran.as_deref().unwrap_or(n).appearance.items.iter().filter(|i| draws(i));
        let b = rows.fold(b, |acc, i| acc.union(self.grown_extent(b, &row_raster(i))));
        let reach = farthest_side(self.grown_extent(b, &raster_effects_of(&owner, n.id.0)), b);
        Some(b.inflate(reach, reach))
    }

    /// `b`, an area on the document's grid, with the room the renderer gives each of `fx` in turn.
    fn grown_extent(&self, b: Rect, fx: &[RasterFx]) -> Rect {
        let ppi = self.symbols.document().raster_ppi();
        fx.iter().fold(b, |r, e| e.at_document_ppi(ppi).spread(r, 72.0 / ppi))
    }

    /// The effected outline used to clip a Rasterize stack. `None` for the effects of a stroke, which
    /// cut to the outline of what the stroke paints ([`cuts_to_stroke`]).
    fn raster_clip(&self, n: &Node, item: Option<&AppearanceItem>, fx: &[RasterFx]) -> Option<BezPath> {
        if !has_raster_clip(fx) || cuts_to_stroke(n) || item.is_some_and(|item| !item.is_fill()) {
            return None;
        }
        if let Some(mut g) = self.leaf_clip(n, item) {
            if item.is_none() {
                self.add_images(n, &mut |(image, _)| g.extend(image.iter()));
            }
            return Some(g);
        }
        // The images that a [`placed_image_group`] places, whose members are pieces of one object, are
        // the outline of the group. The copies of art that each carry raster effects can be such pieces
        // as well.
        let places = |c: &Arc<Node>| self.raster_stage(c).is_some() || self.placed_group(c).is_some();
        let images = match n.children().map(|c| &c[..]) {
            Some([member]) if crate::is_piece_of(n, member) => self.image_outline(member),
            Some(members) if members.iter().all(|c| crate::is_piece_of(n, c)) && members.iter().any(places) => {
                self.images_together(n).map(|(outline, _)| outline)
            }
            _ => None,
        };
        if images.is_some() {
            return images;
        }
        let art = self.art_of(n);
        let art = art.as_deref().unwrap_or(n);
        let (region, parts) = self.region_and_parts(art)?;
        let mut g = region.map_or_else(BezPath::new, |(region, _)| region);
        for (part, _) in parts {
            g.extend(part.iter());
        }
        self.add_images(n, &mut |(image, _)| g.extend(image.iter()));
        Some(g)
    }

    /// The clipping region of `art` and the painted parts it leaves out, each with its fill rule.
    /// Returns `None` when there are no outlines or the work budget is exhausted.
    fn region_and_parts(&self, art: &Node) -> Option<(Option<(BezPath, FillRule)>, ClipShapes)> {
        let region = crate::clip_outline(art);
        let mut parts = Vec::new();
        if holds_painted_parts(art) {
            self.apart(|| self.add_painted_parts(art, &mut parts))?;
            parts.retain(|(part, _)| !part.elements().is_empty());
        }
        (region.is_some() || !parts.is_empty()).then_some((region, parts))
    }

    /// Unites the region and painted parts under their individual fill rules. If the union fails,
    /// appends the contours, closed as a fill closes them, under the region's rule, or non-zero when there
    /// is no region, and notes that the measure is not exact ([`Self::refuse`]).
    fn painted_outline(&self, art: &Node) -> Option<(BezPath, FillRule)> {
        let (region, parts) = self.region_and_parts(art)?;
        let has_region = region.is_some();
        let mut parts = parts.into_iter();
        let (region, rule) = region.or_else(|| parts.next())?;
        if parts.as_slice().is_empty() {
            return Some((region, rule));
        }
        let paths: Vec<_> = std::iter::once((&region, rule))
            .chain(parts.as_slice().iter().map(|(part, rule)| (part, *rule)))
            .map(|(outline, rule)| {
                let mut path = PathData::from_bezpath(outline);
                for subpath in &mut path.subpaths {
                    *subpath = subpath.closed_for_fill();
                }
                (path, rule)
            })
            .collect();
        let areas: Vec<_> = paths.iter().map(|(path, _)| path).collect();
        if vectorcraft_three_d::spend_union_work(&areas) {
            let shapes: Vec<_> = paths.iter().map(|(path, rule)| (path, *rule)).collect();
            if let Ok(united) = craft_pathops::try_unite_all(&shapes) {
                return Some((united.to_bezpath(), FillRule::NonZero));
            }
        }
        self.refuse();
        let mut contours = BezPath::new();
        for (path, _) in &paths {
            contours.extend(path.to_bezpath().iter());
        }
        Some((contours, if has_region { rule } else { FillRule::NonZero }))
    }

    /// Adds the outlines and fill rules of symbol art and of type with its bars, frame, and inline
    /// graphics. A clip group shows nothing past its region. An instance without expanded art adds its box.
    fn add_painted_parts(&self, n: &Node, parts: &mut ClipShapes) {
        let add = |art: &Node, parts: &mut ClipShapes| {
            let drawn = self.drawn_art(art);
            let art = drawn.as_ref().unwrap_or(art);
            parts.extend(crate::clip_outline(art));
            self.add_images(art, &mut |image| parts.push(image));
            self.add_painted_parts(art, parts);
        };
        match &n.kind {
            NodeKind::SymbolInstance { .. } => {
                if let Some(art) = self.raster_art(n) {
                    add(&art, parts);
                } else if let Some(b) = n.geometric_bounds_with(self.symbols) {
                    parts.push((b.path_elements(0.1).collect(), FillRule::NonZero));
                }
            }
            NodeKind::Text(_) if crate::paints_beside_letters(n) => {
                let rows = crate::TypeRowLayout::default();
                let made = crate::reshape_type_rows_as(self.symbols.document(), n, rows);
                if let Some(art) = made.filter(|art| !matches!(art.kind, NodeKind::Text(_))) {
                    add(&art, parts);
                }
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) if holds_painted_parts(n) => {
                // An envelope's bent art has the paths of the symbol instances and the type in it.
                if let Some(art) = self.live_art(n) {
                    add(&art, parts);
                }
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } | NodeKind::Intertwine { children } => {
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible && !c.is_guide()) {
                    self.add_painted_parts(c, parts);
                }
            }
            _ => {}
        }
    }

    /// The path of path or compound path `n`, or of its fill or stroke `item`, with the geometry effects.
    /// `None` for any other object and for one that a 3D effect draws, which clips to the outline of the
    /// projected art.
    fn leaf_clip(&self, n: &Node, item: Option<&AppearanceItem>) -> Option<BezPath> {
        if self.projects(n) {
            return None;
        }
        let (path, _) = leaf_geometry(n)?;
        let ctx = GeomContext { doc: Some(self.symbols.document()), ..GeomContext::of(n) };
        let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, path.bounds().unwrap_or_default(), &ctx);
        let ctx = ctx.after(&carry);
        let g = if let Some(item) = item { apply_geometry_with(item.effects(), &g, g.bounds().unwrap_or_default(), &ctx.item(item)) } else { g };
        Some(g.to_bezpath())
    }

    /// The boxes of the images on white that Rasterize effects make of the fills and strokes of path or
    /// compound path `n`.
    fn row_images(&self, n: &Node) -> Vec<BezPath> {
        let mut images = vec![];
        let ppi = self.symbols.document().raster_ppi();
        let ran = self.ran(n);
        let shown = ran.as_deref().unwrap_or(n);
        for (j, (item, shown_item)) in n.appearance.items.iter().zip(&shown.appearance.items).enumerate() {
            let list = item_effects_in(&shown.appearance.effects, shown_item.effects(), n.id.0);
            if !draws(item) || !makes_white_image(&raster_effects_of(&list, n.id.0)) {
                continue;
            }
            let alone = self.with_items(n, Items::One(j), || with_item_alone(n, item));
            images.extend(crate::white_image_outline(&list, self.item_box(&alone), ppi, n.id.0).map(|(image, _)| image));
        }
        images
    }

    /// Gives `add` the outlines of the images on white that Rasterize effects make in `n` and of the images
    /// that Transform effects place in it: those of the fills and strokes of a path, compound path or type,
    /// and those of the members of a group or layer, at any depth, where they are placed. Nothing for an
    /// object that holds no image on white ([`holds_white_image`]).
    fn add_images(&self, n: &Node, add: &mut dyn FnMut((BezPath, FillRule))) {
        if holds_white_image(n) {
            self.add_held_images(n, add);
        }
    }

    /// [`Self::add_images`] of `n` or a member, in an object that holds an image on white.
    fn add_held_images(&self, n: &Node, add: &mut dyn FnMut((BezPath, FillRule))) {
        if matches!(n.kind, NodeKind::Text(_)) {
            let white = |i: &AppearanceItem| makes_white_image(&raster_effects_of(i.effects(), n.id.0));
            let rows = n.appearance.items.iter().any(white);
            // The outlines of the type have its fills and strokes, with their effects.
            if let Some(art) = rows.then(|| self.live_art(n)).flatten().filter(|art| !matches!(art.kind, NodeKind::Text(_))) {
                self.add_held_images(&art, add);
            }
            return;
        }
        if leaf_geometry(n).is_some() && !self.projects(n) {
            self.row_images(n).into_iter().for_each(|image| add((image, FillRule::NonZero)));
            return;
        }
        // Member image stages keep their own geometry until placement.
        let drawn = self.own_art(n).map(|(art, _)| art).or_else(|| match n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => self.live_art(n),
            _ => None,
        });
        let n = drawn.as_ref().unwrap_or(n);
        let (NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. }) = &n.kind else { return };
        for c in children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible && !c.is_guide()) {
            if self.placed_group(c).is_some()
                || makes_white_image(&raster_effects_of(&c.appearance.effects, c.id.0))
                || self.raster_stage(c).is_some()
            {
                if let Some((outline, maps)) = self.apart(|| self.image_places(c)).flatten() {
                    add(crate::placed_outline(&outline, &maps));
                }
                continue;
            }
            self.add_held_images(c, add);
        }
    }

    /// The stage's art and raster image outlines as one area.
    fn stage_outline(&self, stage: &Node) -> Option<(BezPath, FillRule)> {
        let own_shape = leaf_geometry(stage).is_some() && !images_transform_art(stage);
        let art = if own_shape { None } else { self.art_of(stage) };
        let outline = self.painted_outline(art.as_deref().unwrap_or(stage))?;
        Some(self.with_white_images(stage, outline))
    }

    /// The union of an art outline and its images on white.
    fn with_white_images(&self, n: &Node, outline: (BezPath, FillRule)) -> (BezPath, FillRule) {
        let area = |(path, rule): (BezPath, FillRule)| Arc::new(Self::filled_image_area(n.id, PathData::from_bezpath(&path), rule));
        let mut images = vec![];
        self.add_images(n, &mut |image| images.push(area(image)));
        if images.is_empty() {
            return outline;
        }
        images.push(area(outline.clone()));
        crate::geometric_clip_outline(&Node::group(n.id, images)).unwrap_or(outline)
    }

    /// The contours, for measuring, of what raster effects on `n`, an object as in [`Self::raster_stage`], clip to
    /// when a Rasterize effect drew it as an image ([`Self::image_places`]). Places that overlap can
    /// cancel each other out in it, which leaves its bounds as they are.
    fn image_outline(&self, n: &Node) -> Option<BezPath> {
        let ((outline, _), maps) = self.image_places(n)?;
        Some(crate::outline_in_places(&outline, &maps))
    }

    /// The outline, with its fill rule, of the images and paths of several fills and strokes in `group`
    /// ([`placed_image_group`]) as one area: each image in the places its effects put it
    /// ([`Self::image_places`]), and the art of the others.
    fn images_together(&self, group: &Node) -> Option<(BezPath, FillRule)> {
        crate::members_outline(group, &|c| match self.image_places(c) {
            Some((outline, maps)) => Some(crate::placed_outline(&outline, &maps)),
            None => self.painted_outline(self.art_of(c).as_deref().unwrap_or(c)).map(|outline| self.with_white_images(c, outline)),
        })
    }

    /// The outline, with its fill rule, of the image that a Rasterize effect made of `n`, an object as in
    /// [`Self::raster_stage`], and the places it is drawn in: the box of an image on white, else the outline
    /// of the art in the image, in every place the Transform effects after it put the image. `None`
    /// when no Rasterize effect on white is listed and no Transform effect moves the image.
    fn image_places(&self, n: &Node) -> Option<((BezPath, FillRule), Vec<Affine>)> {
        let ppi = self.symbols.document().raster_ppi();
        let white = |n: &Node| {
            // The copies in an image are measured with the raster effects they carry, and the effects of
            // their art paint around all of them.
            let copied = || match n.kind {
                NodeKind::Group { .. } | NodeKind::Layer { .. } => drawn_container(Some(self.symbols.document()), n),
                _ => reshape(Some(self.symbols.document()), n, self.shown_symbol_art(n).as_deref()),
            };
            if images_copies(n)
                && let Some(art) = self.art_once(n, |p| &p.copied, copied)
            {
                let outline = crate::white_image_outline(&art.appearance.effects, self.image_extent(&art), ppi, n.id.0);
                return outline.map(|outline| (outline, vec![Affine::IDENTITY]));
            }
            // The raster effects in the image follow only the Transform effects that ran.
            let ran = self.ran(n);
            let own = &ran.as_deref().unwrap_or(n).appearance.effects;
            // The copies of a 3D effect's solids that carry raster effects are in the image with them.
            let around = if solids_may_carry_raster(n) { self.projected_art(n).and_then(|p| p.around) } else { None };
            let effects = around.as_ref().unwrap_or(own);
            crate::white_image_outline(effects, self.image_extent(n), ppi, n.id.0).map(|outline| (outline, vec![Affine::IDENTITY]))
        };
        if let Some(group) = self.placed_group(n) {
            let image = || match group.children().map(|c| &c[..])? {
                [image] => self.image_places(image),
                _ => None,
            };
            let together = || Some((self.images_together(&group)?, vec![Affine::IDENTITY]));
            return white(&group).or_else(image).or_else(together);
        }
        if let Some(RasterStage { node, maps }) = self.raster_stage(n).as_deref() {
            let (outline, inner) = self.image_places(node).or_else(|| Some((self.stage_outline(node)?, vec![Affine::IDENTITY])))?;
            return Some((outline, crate::nested_places(maps, &inner)));
        }
        white(n)
    }

    /// The paint of a staged Rasterize in each later Transform placement. Each place is measured in its
    /// own frame, and they share the stage, what is made of it and what it measures on the document's
    /// grid ([`Self::placing`]). The instances and the live objects in the stage count once, as many as
    /// in the place that counts most: the renderer draws them in one image.
    fn staged_paint(&self, n: &Node, a: Affine) -> Option<Option<Rect>> {
        let stage = self.raster_stage(n)?;
        let RasterStage { node, maps } = &*stage;
        let before = (self.instances.get(), self.live_objects.get());
        let mut left = before;
        let place = |m: &Affine| {
            #[cfg(test)]
            STAGED_PAINTS.set(STAGED_PAINTS.get() + 1);
            self.instances.set(before.0);
            self.live_objects.set(before.1);
            let frame = a * *m;
            let measure = |c: &Node| self.bounds_in(c, frame);
            let bounds = self.paint(node, frame, &mut || measure(node), &measure, true).bounds;
            left = (left.0.once_with(self.instances.get()), left.1.min(self.live_objects.get()));
            bounds
        };
        let bounds = self.placing(node, || maps.iter().filter_map(place).reduce(|x, y| x.union(y)));
        self.instances.set(left.0);
        self.live_objects.set(left.1);
        Some(bounds)
    }

    /// A path, compound path, type, image, symbol instance, group, layer or live object whose own Rasterize
    /// effect is followed by Transform effects that move or copy its image ([`rasterize_stage`]), with those Transform effects hidden, and the maps that
    /// place the image. `None` for any other object, and for one the renderer draws through other art
    /// (with a 3D effect, Crop Marks, Vector Halftone or a color adjustment), which makes one image of
    /// that art after its Transform effects.
    fn raster_stage(&self, n: &Node) -> Option<Rc<RasterStage>> {
        self.once(n, |p| &p.stage, || self.make_raster_stage(n).map(Rc::new))
    }

    /// See [`Self::raster_stage`]. The stage of a node that places share is shared as well.
    fn make_raster_stage(&self, n: &Node) -> Option<RasterStage> {
        let at = rasterize_stage(n)?;
        #[cfg(test)]
        STAGES_MADE.set(STAGES_MADE.get() + 1);
        let stage = staged(n, &at);
        if self.projects(&stage) || has_crop_marks(&stage) || crate::has_vector_bevel(&stage) || has_halftone(&stage) || has_adjustment(&stage) {
            return None;
        }
        let stage = Arc::new(stage);
        if self.shared(n).is_some() {
            self.share(&stage);
        }
        if has_transform_art(&stage) && !images_transform_art(&stage) && self.placed_group(&stage).is_none() {
            return None;
        }
        let doc = Some(self.symbols.document());
        let mut maps = match leaf_geometry(&stage) {
            Some((path, _)) => {
                let ctx = GeomContext { doc, ..GeomContext::of(&stage) };
                let geometry = |fx: &[vectorcraft_doc::Effect]| apply_geometry_carrying(fx, &path, path.bounds().unwrap_or_default(), &ctx);
                stage_maps(n, &at, &geometry)?
            }
            None => art_stage_maps(doc, &stage, n, &at)?,
        };
        maps.retain(|m| m.determinant().is_finite() && m.determinant().abs() > 1e-12);
        Some(RasterStage { node: stage, maps })
    }

    /// See [`placed_image_areas`].
    fn image_areas(&self, n: &Node) -> Option<Node> {
        let node = Arc::new(n.clone());
        self.placing(&node, || {
            let mut left = Some(Budget::EFFECTS);
            let areas = self.image_areas_within(&node, &mut left);
            if left.is_some() {
                return areas;
            }
            // Past the budget, every placement is a rectangle.
            self.image_areas_within(&node, &mut None)
        })
    }

    /// [`Self::image_areas`] with silhouettes taken from `left`, which the images of all the fills and
    /// strokes share. When one does not fit, `left` becomes `None` and nothing is made. With `None` to
    /// begin with, the images are rectangles.
    fn image_areas_within(&self, n: &Node, left: &mut Option<Budget>) -> Option<Node> {
        let silhouettes = left.is_some();
        if let Some(group) = self.placed_group(n) {
            let mut group = Arc::unwrap_or_clone(group);
            for c in group.children_mut()?.iter_mut() {
                if let Some(areas) = self.image_areas_within(c, left) {
                    *c = Arc::new(areas);
                }
                if silhouettes && left.is_none() {
                    return None;
                }
            }
            return Some(group);
        }
        let stage = self.raster_stage(n)?;
        let place = |area: &Node, m: Affine| {
            let mut placed = area.clone();
            let widest = vectorcraft_doc::image_quad::max_stretch(m);
            placed.transform(m, Scaling { strokes: true, stroke_scale: Some(widest), ..Default::default() });
            placed
        };
        // An image without a place takes nothing from the budget.
        let silhouette = if silhouettes && !stage.maps.is_empty() { self.image_area(&stage.node) } else { None };
        let children = silhouette.and_then(|area| {
            // Stays `None` unless all the placements fit.
            let mut room = left.take()?;
            if art_cost(&area).anchors > room.shared_by(stage.maps.len()).anchors {
                return None;
            }
            let mut placed_areas = Vec::new();
            for &m in &stage.maps {
                let placed = place(&area, m);
                let cost = art_cost(&placed);
                if !room.fits(cost) {
                    return None;
                }
                room = room.minus(cost);
                placed_areas.push(Arc::new(placed));
            }
            *left = Some(room);
            Some(placed_areas)
        });
        if silhouettes && left.is_none() {
            return None;
        }
        let children = children.unwrap_or_else(|| {
            self.image_rectangle(&stage.node).map_or_else(Vec::new, |area| stage.maps.iter().map(|&m| Arc::new(place(&area, m))).collect())
        });
        let mut areas = Node::group(n.id, children);
        let shadow = serde_json::json!({"x": 0, "y": 0, "blur": 0, "opacity": 100});
        areas.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true }];
        areas.extras_mut().mask = n.extras().mask.clone();
        Some(areas)
    }

    /// The silhouette of the image made of `n`, before Transform effects place it.
    fn image_area(&self, n: &Node) -> Option<Node> {
        let rule = match &n.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
            _ => return None,
        };
        let raster = own_raster(n, self.blurs);
        let object = drawn_rasterize(&raster.object);
        // An image of separate objects, such as copies, is cut to the outline of all of them, where one
        // that overlaps another does not cancel it out.
        let cut = || {
            if images_transform_art(n) && has_raster_clip(&object) && !cuts_to_stroke(n) {
                return crate::clip_outline(self.art_of(n).as_deref().unwrap_or(n));
            }
            Some((self.raster_clip(n, None, &object)?, rule))
        };
        if let Some((RasterFx::Rasterize(z), before)) = object.split_last()
            && z.white
            && z.clipping_mask
            && before.iter().all(|fx| !matches!(fx, RasterFx::Rasterize(z) if z.white && !z.clipping_mask))
            && self.placed_group(n).is_none()
        {
            // The object stack clips to the filled path, including when only a stroke paints.
            let (outline, rule) = cut()?;
            let bounds = self.image_bounds(n)?;
            let filled = |outline: &BezPath, rule| Self::filled_image_area(n.id, PathData::from_bezpath(outline), rule);
            // The images on white of fills and strokes cover the path's own holes.
            let own = self.leaf_clip(n, None);
            let images = if own.is_some() { self.row_images(n) } else { vec![] };
            let area = match own.filter(|_| !images.is_empty()) {
                Some(own) => {
                    let images = images.iter().map(|image| filled(image, FillRule::NonZero));
                    Node::group(n.id, std::iter::once(filled(&own, rule)).chain(images).map(Arc::new).collect())
                }
                None => filled(&outline, rule),
            };
            if bounds.contains_rect(outline.bounding_box()) {
                return Some(area);
            }
            // An unpainted clipping path limits the outline to the image without adding coverage.
            let clip = Node::path(n.id, craft_geom::shapes::rectangle(bounds), Appearance::default());
            return Some(Node::new(n.id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(area)], clip: true }));
        }
        if images_copies(n) {
            return self.copied_image_area(n);
        }
        if raster.iter().all(transparent_rasterize) {
            let mut art = self.own_art(n).map(|(art, _)| art).or_else(|| path_art(n))?;
            art.extras_mut().mask = None;
            // Each image with Create Clipping Mask on clips the art to the filled path, and no later one
            // brings back what it cuts off.
            if self.placed_group(n).is_none()
                && let Some(outline) = cut()
            {
                return Some(Self::clipped_image_art(n.id, art, outline));
            }
            return Some(art);
        }
        None
    }

    /// The copies keep their painted art and carried shadows. Create Clipping Mask clips that art to
    /// the union of the copies' outlines unless the image is cut to the stroke.
    fn copied_image_area(&self, n: &Node) -> Option<Node> {
        let outer = raster_effects_of(outer_effects(n), n.id.0);
        if !outer.iter().all(transparent_rasterize) || !images_transform_art(n) {
            return None;
        }
        let mut art = Arc::unwrap_or_clone(self.art_of(n)?);
        let outline = if has_raster_clip(&outer) && !cuts_to_stroke(n) { Some(crate::clip_outline(&art)?) } else { None };
        art.appearance.effects.retain(|e| e.id != crate::RASTERIZE);
        art.extras_mut().mask = None;
        Some(match outline {
            Some(outline) => Self::clipped_image_art(n.id, art, outline),
            None => art,
        })
    }

    fn clipped_image_art(id: NodeId, art: Node, (outline, rule): (BezPath, FillRule)) -> Node {
        let mut clip = Self::filled_image_area(id, PathData::from_bezpath(&outline), rule);
        clip.appearance = Appearance::default().into();
        Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
    }

    /// A filled path for the image's painted bounds before Transform effects place it.
    fn image_rectangle(&self, n: &Node) -> Option<Node> {
        Some(Self::filled_image_area(n.id, craft_geom::shapes::rectangle(self.image_bounds(n)?), FillRule::NonZero))
    }

    fn image_bounds(&self, n: &Node) -> Option<Rect> {
        let measure = |c: &Node| self.visual_bounds(c);
        self.apart(|| self.paint(n, Affine::IDENTITY, &mut || measure(n), &measure, true))?.bounds
    }

    fn filled_image_area(id: NodeId, mut path: PathData, rule: FillRule) -> Node {
        use vectorcraft_doc::color::{Color, Paint};

        // Close the outline for winding tests.
        for subpath in &mut path.subpaths {
            *subpath = subpath.closed_for_fill();
        }
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let look = Appearance { items: vec![fill], ..Appearance::default() };
        let mut area = Node::new(id, NodeKind::Path { path, rule, live: None, clipping: false, guide: false });
        area.appearance = look.into();
        area
    }

    /// See [`bounds_in`]. With [`Self::shown_brushes`], the box takes in the brush art too.
    fn bounds_in(&self, n: &Node, a: Affine) -> Option<Rect> {
        let b = match self.art_of(n) {
            Some(art) => art.bounds_in_frame(self.symbols, a, true),
            None => n.bounds_in_frame(self.symbols, a, true),
        };
        self.with_shown_brushes(n, a, b)
    }

    /// `b`, the box of `n` in the frame `a`, with the brush art of `n` ([`Self::shown_brush_box`]).
    fn with_shown_brushes(&self, n: &Node, a: Affine, b: Option<Rect>) -> Option<Rect> {
        let b = b?;
        Some(self.shown_brush_box(n, a).map_or(b, |art| b.union(art)))
    }

    /// The box in the frame `a` of the brush art that `n` draws ([`shown_brush_art_box`]), without the
    /// raster effects of its strokes and of the objects in `n`: [`Self::paint`] spreads them from this
    /// box, and also measures the brush art in images that Transform effects place. It leaves out the
    /// brush art past the limits of [`BrushBoxes`]. `None` without [`Self::shown_brushes`], when `n`
    /// draws none and inside a brush piece.
    fn shown_brush_box(&self, n: &Node, a: Affine) -> Option<Rect> {
        let shown = self.shown_brushes?;
        let mut objects = shown.objects.get();
        let leaf = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if objects == 0 && !leaf || self.in_brush_piece.get() || !self.holds_brush(n) {
            return None;
        }
        let doc = self.symbols.document();
        let mut brush = |path: &BezPath, st: &StrokeLayer, _: &mut usize| {
            let made = shown.drawn(doc, path, st, |art| self.shown_piece_box(art, Affine::IDENTITY))?;
            shown.box_of(&made, a, |piece| self.shown_piece_box(piece, a))
        };
        let places_image = |n: &Node| {
            (matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || places_art_images(n))
                && (self.placed_group(n).is_some() || self.raster_stage(n).is_some())
        };
        let art = self.apart(|| shown_brush_art_box(doc, n, &mut objects, &mut brush, &places_image));
        shown.objects.set(objects);
        art?
    }

    /// The box in the frame `a` of a brush piece as it is drawn, with its raster effects. A piece at zero
    /// opacity has none. Brush art within the piece is measured by its strokes.
    fn shown_piece_box(&self, piece: &Node, a: Affine) -> Option<Rect> {
        if piece.opacity <= 0.0 {
            return None;
        }
        if !piece_has_effects(piece) {
            return piece.bounds_in_frame(self.symbols, a, true);
        }
        let outer = self.in_brush_piece.replace(true);
        let b = self.with_raster_reach(piece, a, self.bounds_in(piece, a), &|c| self.bounds_in(c, a));
        self.in_brush_piece.set(outer);
        b
    }

    /// See [`drawn_art`]. For measurements, also project 3D and outline strokes that lose lobes.
    fn drawn_art(&self, n: &Node) -> Option<Node> {
        let own = if self.trim { stroke::with_trimmed_outline(|| self.drawn_own_art(n)) } else { self.drawn_own_art(n).map(|(art, _)| art) };
        own.or_else(|| self.clip_art(n, !has_pathfinder(n)).or_else(|| self.with_drawn_members(n)))
    }

    /// Evaluates the object's art and its members, with a flag when only trimming needed the evaluation.
    fn drawn_own_art(&self, n: &Node) -> Option<(Node, bool)> {
        let (mut art, trim_only) = self.own_art(n)?;
        if !self.three_d {
            crate::group::take_measured_art(&mut art);
        }
        // The marks that copies of the object's members carry are left out, as its own are.
        let mut art = without_carried_marks(&art).into_owned();
        // The art's members can still need evaluation: type's fills and strokes, the members of
        // an evaluated group, and the objects in a symbol's art, including their trimmed strokes.
        if let Some(m) = self.clip_art(&art, !has_pathfinder(n)).or_else(|| self.with_drawn_members(&art)) {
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

    /// Whether `n` is or holds an Intertwine group with geometry effects, in nested symbol art too.
    fn holds_reshaped_intertwine(&self, n: &Node) -> bool {
        self.art_holds(n, SymbolCheck::ReshapedIntertwine, is_reshaped_intertwine)
    }

    /// Whether `n` is or holds an Intertwine group with effects, in nested symbol art too.
    fn holds_effected_intertwine(&self, n: &Node) -> bool {
        self.art_holds(n, SymbolCheck::EffectedIntertwine, is_effected_intertwine)
    }

    fn holds_reshaped_type_path(&self, n: &Node) -> bool {
        self.art_holds(n, SymbolCheck::ReshapedTypePath, crate::marks::reshapes_type_path)
    }

    /// See [`holds_three_d`].
    fn holds_three_d(&self, n: &Node) -> bool {
        n.visible && self.holds_three_d_shown(n)
    }

    /// [`Self::holds_three_d`] for `n` as if it were visible. An instance shows the root of its symbol's art
    /// also when that is hidden.
    fn holds_three_d_shown(&self, n: &Node) -> bool {
        let in_symbol = |symbol: &str| {
            self.symbol_check(symbol, SymbolCheck::ThreeD, || {
                self.symbols.has_effects(symbol) && self.symbols.measure_art(symbol, |art| self.holds_three_d_shown(art)).unwrap_or(false)
            })
        };
        crate::has_solid(n)
            || crate::has_revolve(n)
            || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if in_symbol(symbol))
            || n.children().into_iter().flatten().any(|c| self.holds_three_d(c))
    }

    /// Whether `test`, which only an object with effects passes, accepts `n` or an object in it, in
    /// nested symbol art too. `check` keeps the result for each symbol.
    fn art_holds(&self, n: &Node, check: SymbolCheck, test: fn(&Node) -> bool) -> bool {
        use std::ops::ControlFlow::{Break, Continue};

        n.try_walk(&mut |c| {
            let in_symbol = |symbol: &str| {
                self.symbol_check(symbol, check, || {
                    self.symbols.has_effects(symbol) && self.symbols.measure_art(symbol, |art| self.art_holds(art, check, test)).unwrap_or(false)
                })
            };
            let found = test(c) || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if in_symbol(symbol));
            if found { Break(()) } else { Continue(()) }
        })
        .is_break()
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
        if n.extras().symbol_overrides.is_empty()
            && !vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
            && !vectorcraft_doc::symbol_overrides::counts_images(&art, n)
        {
            return Some(vectorcraft_doc::symbol_overrides::root_shown(&art));
        }
        Some(Arc::new(vectorcraft_doc::symbol_overrides::dynamic_art(&art, n)))
    }

    /// Whether a raster effect in `n`, or in the symbol art that its instances show, can paint past
    /// it: a visible Drop Shadow, Outer Glow, Gaussian Blur, Rasterize or pixel filter of a visible
    /// object or of a fill or stroke that paints.
    fn has_raster_reach(&self, n: &Node) -> bool {
        n.visible && self.counts_paint_at(n.opacity) && self.reaches_within(n, true)
    }

    /// Whether the measurement includes the room for `n`'s halftone dots.
    fn measures_dot_room(&self, n: &Node) -> bool {
        matches!(self.blurs, BlurReach::Room) && has_halftone(n)
    }

    /// Raster reach of the objects in `n` that count as paint. When `shown` is false, measure hidden
    /// objects and objects at 0% opacity in every mode, since their effects can appear in the steps
    /// of a blend. A clipped Repeater's boundary holds what the effects in it paint.
    fn reaches_within(&self, n: &Node, shown: bool) -> bool {
        if shown && !(n.visible && self.counts_paint_at(n.opacity)) {
            return false;
        }
        // An instance's fill or stroke without paint passes its effects on too.
        let own_reaches = |n: &Node| self.measures_dot_room(n) || own_raster(n, self.blurs).iter().any(|fx| reaches(fx, self.blurs));
        let own = || own_reaches(n) || has_instance_row_raster(n);
        let in_frame = || n.type_path_shape().is_some_and(|frame| own_reaches(&frame));
        let in_art = || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.art_has_raster_reach(n, symbol));
        own() || in_frame() || in_art() || self.members_reach_past(n, shown)
    }

    /// Whether a raster effect in live object `n` can paint past it, without those that the type in a
    /// compound shape leaves out unless `outlined` ([`clear_type_rows`]). The steps of a blend from
    /// type to a path take the effects on the type's fills and strokes.
    fn live_reaches_past(&self, n: &Node, outlined: bool) -> bool {
        let drawn = |c: &Node| {
            let mut c = c.clone();
            clear_type_rows(&mut c);
            self.reaches_within(&c, true)
        };
        self.members_reach_past(n, true) && (outlined || matches!(n.kind, NodeKind::Blend { .. }) || art_members(n).iter().any(|c| drawn(c)))
    }

    /// Whether a member that the art of `n` is made from has [`Self::reaches_within`].
    fn members_reach_past(&self, n: &Node, shown: bool) -> bool {
        let shown = shown && !matches!(n.kind, NodeKind::Blend { .. });
        art_members(n).iter().any(|c| self.reaches_within(c, shown))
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
            let paints_on_page = |c: &Node| {
                own_raster(c, self.blurs).iter().any(|fx| match fx {
                    RasterFx::Rasterize(_) => true,
                    RasterFx::Pixel(px) => !px.needs_paint(),
                    _ => false,
                })
            };
            let on_page = |c: &Node| {
                paints_on_page(c)
                    || c.type_path_shape().as_ref().is_some_and(paints_on_page)
                    || has_instance_row_raster(c)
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
    /// The art is without the crop marks around the whole object. Those that its copies carry are in
    /// it, as they count against the limits on copied art: callers take them out
    /// ([`without_carried_marks`]).
    /// `None` when no evaluation is needed, and for a symbol instance past [`MAX_INSTANCES`].
    fn own_art(&self, n: &Node) -> Option<(Node, bool)> {
        if has_outer_crop_marks(n) {
            return self.own_art(&without_outer_crop_marks(n));
        }
        let doc = Some(self.symbols.document());
        // A symbol instance with a 3D effect of its own counts toward MAX_INSTANCES before its art is built.
        let counted = matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.projects(n);
        if counted {
            self.charge_instance()?;
        }
        if let Some(Projected { art, .. }) = self.projected_art(n) {
            return Some((art, false));
        }
        if let Some(art) = self.item_image_art(n).or_else(|| self.shrunk_image_art(n)) {
            return Some((art, false));
        }
        let inner = |trim| n.children().is_some_and(|ch| ch.iter().any(|c| self.needs_drawn_art(c, false, trim)));
        let required = |art: Option<Node>| art.map(|art| (art, false));
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                let needed = reshapes(n) || (has_own_paint(n) && inner(false));
                if needed || (self.trim && (container_stroke_can_trim(n) || (has_own_paint(n) && inner(true)))) {
                    self.container_art(n).map(|art| (art, !needed))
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
            // A click finds the member it hits by the id of the art, so the raised parts keep theirs.
            NodeKind::Intertwine { children } if !self.three_d && reshapes(n) => {
                required(crate::group::evaluate_live_container(doc, &intertwine_group(n, children)))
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

    /// Group or layer `n` evaluated as the canvas draws it ([`drawn_container`]): a member whose
    /// Rasterize image Transform effects place is measured in that place, as it is outside the group
    /// ([`Self::shrunk_image_art`]). Where its own geometry effects reshape it for clicks, the raised
    /// parts of the Intertwine groups in it keep the ids of the members they are drawn from
    /// ([`with_raised_ids`]).
    fn container_art(&self, n: &Node) -> Option<Node> {
        let doc = Some(self.symbols.document());
        let raises = !self.three_d && !has_pathfinder(n) && !geometry_effects(n).is_empty();
        let raised = raises.then(|| with_raised_ids(n, &mut { MAX_LIVE_OBJECTS })).flatten();
        let n = raised.as_ref().unwrap_or(n);
        // Clicks test the members of a clip in this art as they are ([`Self::with_drawn_members`]).
        let placed = || -> Result<Option<Node>, ()> {
            let art = drawn_container(doc, n);
            let drawn = match &art {
                Some(art) if !self.three_d => self.with_drawn_clip_members(art, false)?,
                _ => None,
            };
            Ok(drawn.or(art))
        };
        vectorcraft_doc::live::undoing_failed_work(placed).unwrap_or_else(|()| evaluate_container(doc, n))
    }

    /// `n`, evaluated art, with each object in a clip group or layer that has geometry effects still to
    /// apply replaced by its [`Self::drawn_art`], as an object outside a clip is. `clipped` when `n` is in
    /// such a clip. `None` when there is no such object, and an error for one without drawn art and for one
    /// that is a clipping path or in one, whose effects shape the region it clips to.
    fn with_drawn_clip_members(&self, n: &Node, clipped: bool) -> Result<Option<Node>, ()> {
        let clip = n.clipping_path_index();
        let clipped = clipped || n.clips();
        let mut drawn: Option<Node> = None;
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            if clip == Some(i) {
                let mut reshapes = false;
                c.walk(&mut |part| reshapes |= has_geometry(&part.appearance.effects));
                if reshapes {
                    return Err(());
                }
                continue;
            }
            let art = if clipped && has_geometry(&c.appearance.effects) {
                let mut art = self.drawn_art(c).ok_or(())?;
                art.visible &= c.visible;
                Some(art)
            } else {
                self.with_drawn_clip_members(c, clipped)?
            };
            if let Some(art) = art
                && let Some(slot) = drawn.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i))
            {
                *slot = Arc::new(art);
            }
        }
        Ok(drawn)
    }

    /// The shape of path or compound path `n` where Transform effects move the image of a fill's or
    /// stroke's own Rasterize effect: each fill and stroke after its own effects and then `n`'s Transform
    /// effects ([`crate::item_image_group`]). `None` for any other object.
    fn item_image_art(&self, n: &Node) -> Option<Node> {
        let group = crate::item_image_group(n)?;
        let shape = |c: &Arc<Node>| Some(Arc::new(self.own_art(c).map(|(art, _)| art).or_else(|| path_art(c))?));
        Some(Node::group(n.id, group.children()?.iter().filter_map(shape).collect()))
    }

    /// The shape of `n`, a path, compound path, type, image or symbol instance, where Transform effects
    /// make the image of its Rasterize effect smaller ([`Self::raster_stage`]), with or without raster
    /// effects after them: the art in the image in each place, its strokes as wide as in the image. Where
    /// a place scales the image unevenly, a stroke is as wide as its widest part there. In an enlarged
    /// image a stroke grows at most as much as the Transform effects with Scale Strokes & Effects on that
    /// made its place enlarge it, and else keeps its width ([`strokes_enlarged_by`]).
    /// `None` when `n` paints no stroke ([`can_paint_stroke`]), when no place is smaller in every direction
    /// or one is flattened, for art drawn in 3D, and past [`Budget::EFFECTS`]. For type, images and
    /// symbol instances, also `None` when the art shows symbols with 9-slice guides, and when a place
    /// changes the layout of a Repeat in it or the live corners in a symbol that it shows.
    fn shrunk_image_art(&self, n: &Node) -> Option<Node> {
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if !n.appearance.effects.iter().any(|e| e.visible && e.id == crate::RASTERIZE)
            || !(path || places_art_images(n))
            || !can_paint_stroke(n)
            || has_solid(n)
            || has_revolve(n)
        {
            return None;
        }
        let group;
        let (placing, stage) = match self.raster_stage(n) {
            Some(stage) => (n, stage),
            None => {
                group = self.placed_group(n)?;
                let [image] = &group.children()?[..] else { return None };
                (&**image, self.raster_stage(image)?)
            }
        };
        let scales: Vec<f64> = stage.maps.iter().map(|m| vectorcraft_doc::image_quad::max_stretch(*m)).collect();
        let flat = |m: &Affine| !m.determinant().is_finite() || m.determinant().abs() < 1e-12;
        if stage.maps.iter().any(flat) || !scales.iter().any(|k| *k < 1.0 - 1e-9) {
            return None;
        }
        let at = rasterize_stage(placing)?;
        let by_effects = strokes_enlarged_by(at.iter().filter_map(|&i| placing.appearance.effects.get(i)), stage.maps.len());
        let mut art = self.art_in_image(&stage.node)?;
        if !path {
            // The image scales as pixels, so live corners scale with their paths.
            keep_stored_paths(&mut art);
            // Art stretched through 9-slice guides takes another shape when it is scaled, and so do Repeats
            // and the live corners in symbols, except those that an even scale leaves alike.
            let alike = |m: &Affine| {
                let [a, b, c, d, ..] = m.as_coeffs();
                a > 0.0 && (a - d).abs() < 1e-9 && b.abs() < 1e-9 && c.abs() < 1e-9 && !self.symbols.rebuilds_at_uniform_scale(&art, a)
            };
            if self.symbols.draws_sliced_symbols(&art) || (self.symbols.rebuilds_when_scaled(&art) && !stage.maps.iter().all(alike)) {
                return None;
            }
        }
        // An object without a path, such as an instance in the art, counts as one anchor.
        let cost_of = |c: &Node| c.path_data().map_or(Budget { anchors: 1, lines: 0 }, Budget::of);
        let mut cost = Budget { anchors: 0, lines: 0 };
        art.walk(&mut |c| cost = cost.plus(cost_of(c)));
        if !Budget::EFFECTS.shared_by(stage.maps.len()).fits(cost) {
            return None;
        }
        let place = |((m, k), most): ((&Affine, &f64), &f64)| {
            let mut placed = art.clone();
            placed.transform(*m, Scaling { strokes: true, stroke_scale: Some(k.min(*most)), symbol_art_strokes: true, ..Default::default() });
            Arc::new(placed)
        };
        Some(Node::group(n.id, stage.maps.iter().zip(&scales).zip(&by_effects).map(place).collect()))
    }

    /// The art that the image of `n` is made from, `n` being an object whose Transform effects that place
    /// the image are hidden ([`RasterStage::node`]). Type is its outlines and an instance its symbol's art,
    /// with the geometry effects in them applied, so that a placement scales what those effects draw.
    fn art_in_image(&self, n: &Node) -> Option<Node> {
        let doc = Some(self.symbols.document());
        let own = || self.own_art(n).map(|(art, _)| art);
        let art = match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => return own().or_else(|| path_art(n)),
            NodeKind::Text(_) if !reshapes(n) => crate::reshape::marked_frame_art(doc, n, true).or_else(|| outline_art(doc, n, None))?,
            // The objects in the art stay as they are, so that those with an image of their own are
            // measured by it.
            NodeKind::SymbolInstance { symbol, xf } if !reshapes(n) => {
                self.charge_instance()?;
                let art = self.shown_symbol_art(n)?;
                Node::group(n.id, vec![Arc::new(self.symbols.document().place_symbol_art(symbol, &art, *xf)?)])
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => own().or_else(|| self.container_art(n)).unwrap_or_else(|| n.clone()),
            _ if vectorcraft_doc::live::is_live(n) => own().unwrap_or_else(|| expanded_live_group(doc, n)),
            _ => own()?,
        };
        Some(self.drawn_art(&art).unwrap_or(art))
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
        let raises = matches!(n.kind, NodeKind::Intertwine { .. });
        let children = m.children_mut()?;
        for (i, mut c) in drawn {
            if let Some(slot) = children.get_mut(i) {
                // Generating preview art cannot reveal a hidden member.
                c.visible &= slot.visible;
                // A click in an overlap area takes the member that is drawn on top there.
                if raises && vectorcraft_doc::intertwine::tier_areas(slot).next().is_some() {
                    let of = slot.extras();
                    let mut extras = c.extras_mut();
                    extras.intertwine = of.intertwine.clone();
                    extras.intertwine_tiers = of.intertwine_tiers.clone();
                }
                *slot = Arc::new(c);
            }
        }
        Some(m)
    }

    /// Clip group or layer `n` as its clipping path's strokes draw it: a group of the clipping path
    /// without its strokes, measured as the region it clips to, and its strokes ([`Node::clip_paint`])
    /// as their [`Self::drawn_art`]. The renderer clips by the region that the clipping path covers
    /// ([`crate::clip_outline`]), paints the path's fills inside that region and its strokes over the
    /// clipped art, unclipped. Frame paint stays behind the clip. Unchanged paint parts remain
    /// alongside reshaped parts. With `moves`, measurements take a region that geometry effects move
    /// ([`crate::moved_clip_region`]) where it is; clicks and marquees take the path's own geometry.
    /// `None` for any other object, and when neither the region, the frame nor the strokes of the
    /// clipping path need plain art. A hidden clipping path has only its region.
    fn clip_art(&self, n: &Node, moves: bool) -> Option<Node> {
        let clip = n.clipping_path()?;
        let moved = if self.three_d && moves { crate::moved_clip_region(clip) } else { None };
        let paint = if clip.visible { clip.clip_paint() } else { Default::default() };
        let background = paint.background.as_ref().and_then(|part| self.drawn_art(part));
        let strokes = paint.stroke.as_ref().and_then(|part| self.drawn_art(part));
        if background.is_none() && strokes.is_none() && moved.is_none() {
            return None;
        }
        let background = background.or(paint.background).map(Arc::new);
        let strokes = strokes.or(paint.stroke).map(Arc::new);
        let region = match moved {
            Some((path, rule)) => {
                let path = PathData::from_bezpath(&path);
                Node::new(clip.id, NodeKind::Path { path, rule, live: None, clipping: false, guide: false })
            }
            None => clip.only_fills(),
        };
        Some(Node::group(n.id, background.into_iter().chain(std::iter::once(Arc::new(region))).chain(strokes).collect()))
    }
}

/// Whether the object or its art can paint a stroke.
fn can_paint_stroke(n: &Node) -> bool {
    let strokes = |ap: &Appearance| ap.items.iter().any(|i| !i.is_fill() && paints(i));
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => strokes(&n.appearance),
        NodeKind::Text(t) => {
            strokes(&n.appearance)
                || t.runs.iter().any(|r| r.inline.is_some() || r.style.has_stroke())
                || t.type_path_appearance().is_some_and(strokes)
        }
        NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
        NodeKind::Group { .. }
        | NodeKind::Layer { .. }
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Repeat(_)
        | NodeKind::Intertwine { .. } => strokes(&n.appearance) || n.drawn_children().any(|c| can_paint_stroke(c)),
        _ => false,
    }
}

/// Make the paths in `n`, those in its members included, plain paths of the shape they have.
fn keep_stored_paths(n: &mut Node) {
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    } else if let Some(children) = n.children_mut() {
        for c in children {
            keep_stored_paths(Arc::make_mut(c));
        }
    }
}

/// Whether brush piece `piece` holds an effect, a symbol instance or an object at zero opacity, so that
/// its strokes and fills alone do not give the box of what it draws.
fn piece_has_effects(piece: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};

    let special = |c: &Node| {
        c.opacity <= 0.0
            || matches!(c.kind, NodeKind::SymbolInstance { .. })
            || c.appearance.effects.iter().chain(c.appearance.items.iter().flat_map(|i| i.effects())).any(|e| e.visible)
            || type_path_with_effects(c).is_some()
    };
    piece.try_walk(&mut |c| if special(c) { Break(()) } else { Continue(()) }).is_break()
}

/// The most that the Transform effects `placing` with Scale Strokes & Effects on enlarge a stroke in each
/// of the `places` that these effects put an image in ([`stage_maps`]), in the order of those places: at
/// least 1, and in the place of a copy once more for each step to it. Random takes a share of the scale.
/// When the effects stopped before their last copy, each place has the most of all the places.
fn strokes_enlarged_by<'a>(placing: impl Iterator<Item = &'a Effect>, places: usize) -> Vec<f64> {
    let steps: Vec<(f64, usize)> = placing
        .map(|e| {
            let p = crate::merged_params(&e.id, &e.params);
            let scale = |key| crate::util::num(&p, key, 100.0).abs() / 100.0;
            let strokes = crate::distort::TransformOptions::of(&p).strokes;
            let enlarges = if strokes { scale("scaleH").max(scale("scaleV")).max(1.0) } else { 1.0 };
            (enlarges, crate::distort::transform_map(Rect::ZERO, &p, 0).1)
        })
        .collect();
    let copied = |by: f64, copies: usize| by.powi(i32::try_from(copies).unwrap_or(i32::MAX));
    if steps.iter().fold(1, |n: usize, (_, copies)| n.saturating_mul(copies.saturating_add(1))) != places {
        return vec![steps.iter().map(|&(by, copies)| copied(by, copies.max(1))).product(); places];
    }
    let mut enlarged = vec![1.0];
    for (by, copies) in steps {
        if copies == 0 {
            enlarged.iter_mut().for_each(|k| *k *= by);
        } else {
            let before = enlarged.clone();
            enlarged.extend((1..=copies).flat_map(|copy| before.iter().map(move |k| k * copied(by, copy))));
        }
    }
    // The places are listed from the last copy to the original.
    enlarged.reverse();
    enlarged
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
/// built by [`drawn_container`] for actual trimming in [`Drawn::drawn_own_art`], sharing that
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
            let fill = FillLayer {
                opacity: st.opacity,
                blend: st.blend,
                visible: st.visible,
                overprint: st.overprint,
                darkened: st.darkened,
                ..FillLayer::new(st.paint.clone())
            };
            let ap = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() };
            pieces.push(Arc::new(Node::path(n.id, region, ap)));
        } else {
            plain.appearance.items.push(item.clone());
        }
    }
    if pieces.is_empty() {
        return None;
    }
    if plain.appearance.items.iter().any(draws) {
        pieces.push(Arc::new(plain));
    }
    Some(Node::group(n.id, pieces))
}

/// Intertwine group `n` of `children` as a plain group of its art with its visible geometry effects
/// and every raised part under the ids of the member it is drawn from
/// ([`vectorcraft_doc::intertwine::expand_keeping_ids`]). A Transform effect keeps the reference point
/// that the raster effects listed before it give ([`crate::raster::pin_list`]).
fn intertwine_group(n: &Node, children: &[Arc<Node>]) -> Node {
    let mut group = raised_group(n, children);
    let mut effects = n.appearance.effects.clone();
    crate::raster::pin_list(&mut effects);
    effects.retain(|e| e.visible && crate::is_geometry(&e.id));
    group.appearance.effects = effects;
    group
}

/// Intertwine group `n` of `children` as a plain group of its art without effects of its own, every
/// raised part under the ids of the member it is drawn from
/// ([`vectorcraft_doc::intertwine::expand_keeping_ids`]).
fn raised_group(n: &Node, children: &[Arc<Node>]) -> Node {
    let art = vectorcraft_doc::intertwine::expand_keeping_ids(children).into_iter().map(Arc::new).collect();
    let mut group = Node::group(n.id, art);
    group.visible = n.visible;
    (group.opacity, group.blend, group.isolate) = (n.opacity, n.blend, n.isolate);
    group.extras_mut().mask = n.extras().mask.clone();
    group
}

/// Group or layer `n` with each Intertwine group in it, in its groups and layers at any depth, as a
/// plain group of its art and effects whose raised parts keep the ids of the members they are drawn
/// from ([`raised_group`]), or `None` when it holds none. Those in a group or layer whose Pathfinder
/// operation or own fills and strokes take shapes from its members stay as they are: an Intertwine
/// group is no operand of an operation. Those in the clipping path of a clip group stay too: raised
/// parts take no part in the area it clips by.
/// `left` counts the objects the plain groups may still make: an Intertwine group that would make
/// more stays as it is.
fn with_raised_ids(n: &Node, left: &mut usize) -> Option<Node> {
    let mut raised = Vec::new();
    let clip = n.clipping_path_index();
    for (i, c) in n.children()?.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
        let art = match &c.kind {
            NodeKind::Intertwine { children } => {
                let made = children.iter().fold(0usize, |made, m| {
                    let copies = if m.visible { vectorcraft_doc::intertwine::tier_areas(m).count() } else { 0 };
                    let size = m.count_with_masks();
                    made.saturating_add(size).saturating_add(copies.saturating_mul(size.saturating_add(2)))
                });
                let Some(rest) = left.checked_sub(made) else { continue };
                *left = rest;
                let mut group = raised_group(c, children);
                group.appearance.effects = c.appearance.effects.iter().filter(|e| !is_pathfinder(&e.id)).cloned().collect();
                Some(with_raised_ids(&group, left).unwrap_or(group))
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if !has_pathfinder(c) && !has_own_paint(c) => with_raised_ids(c, left),
            _ => None,
        };
        raised.extend(art.map(|art| (i, Arc::new(art))));
    }
    if raised.is_empty() {
        return None;
    }
    let mut out = n.clone();
    let children = out.children_mut()?;
    for (i, art) in raised {
        if let Some(slot) = children.get_mut(i) {
            *slot = art;
        }
    }
    Some(out)
}

/// Whether `n` itself has a geometry effect that [`Drawn::own_art`] applies, its own or one of its
/// fill's or stroke's (a group, layer or type: also a Pathfinder effect).
pub(crate) fn reshapes(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            has_pathfinder(n) || !geometry_effects(n).is_empty() || n.appearance.items.iter().any(|i| draws(i) && has_geometry(i.effects()))
        }
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| draws(i) && has_geometry(i.effects()))
        }
        _ => needs_outline(n) && (!geometry_effects(n).is_empty() || has_item_geometry(n) || n.combines_letters()),
    }
}

/// Path or compound path `n` as a group of paths: its geometry after its own geometry effects
/// painted by its fills and strokes without geometry effects, and that geometry after the
/// geometry effects of each other fill or stroke that draws, painted by that fill or stroke, as
/// the renderer draws them. The first path is left out when only fills or strokes with geometry
/// effects draw. The paths keep `n`'s id and fill rule and carry no effects.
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
    let (own, plain): (Vec<&AppearanceItem>, Vec<&AppearanceItem>) = n.appearance.items.iter().partition(|i| draws(i) && has_geometry(i.effects()));
    let mut pieces = vec![];
    if own.is_empty() || plain.iter().any(|i| draws(i)) {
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
    /// How many times this thread built the art of a 3D effect ([`Drawn::build_projected_art`]).
    static SOLIDS_BUILT: Cell<usize> = const { Cell::new(0) };
    /// Whether each place is measured by itself, with nothing shared ([`Drawn::shared`]).
    static PLACES_ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Tests for measuring trimmed strokes and nested placed images.
#[cfg(test)]
mod tests {
    use vectorcraft_doc::color::Paint;

    use super::*;

    #[test]
    fn individual_boxes_match_separate_measurements() {
        let mut doc = Document::new(400.0, 300.0);
        let layer = doc.layers[0].id;
        let ids = [0.0_f64, 30.0, 60.0].map(|angle| {
            let id = doc.alloc_id();
            let path = craft_geom::shapes::rectangle(Rect::new(20.0, 40.0, 100.0, 60.0));
            let mut node = Node::path(id, path, Appearance::default_art());
            node.transform(Affine::rotate(-angle.to_radians()), false);
            doc.insert(Some(layer), 0, node).unwrap();
            id
        });
        let measure = Measure { preview: true, glyphs: false };
        for square in [false, true] {
            let boxes: Vec<_> = individual_box_bounds_with(&doc, &ids, measure, square).collect();
            let separate = ids.map(|id| (id, box_bounds_with(&doc, &[id], measure, square).unwrap()));
            assert_eq!(boxes, separate);
        }
    }

    /// Of the two boxes measured together, a Transform effect moves both, and only the painted one takes
    /// in the room of raster effects and free halftone dots, which is the same on all sides.
    #[test]
    fn the_painted_box_takes_in_the_room_of_raster_effects() {
        let mut doc = Document::new(400.0, 300.0);
        let moved = ("distort.transform", serde_json::json!({"moveH": 90}));
        let shadow = ("stylize.dropShadow", serde_json::json!({"x": 30, "y": 0, "blur": 0}));
        let blur = ("blur.gaussian", serde_json::json!({"radius": 20}));
        let halftone = crate::addons::halftone::HALFTONE;
        let free_dots = (halftone, serde_json::json!({"frequency": 24, "clip": false}));
        // At 72 pixels per inch the image ends on whole points.
        let image = serde_json::json!({"useDocumentResolution": false, "resolution": 72, "clippingMask": true, "addAround": 30});
        let clipped = ("rasterize", image);
        let imaged = ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72}));
        let doubled = ("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200}));
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        let beside = Rect::new(90.0, 0.0, 100.0, 10.0);
        let make_effect = |(id, params): (&str, serde_json::Value)| Effect { id: id.into(), params, visible: true };
        let with_effects = |effects: Vec<(&str, serde_json::Value)>| {
            let black = Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(900), craft_geom::shapes::rectangle(square), black);
            n.appearance.effects = effects.into_iter().map(make_effect).collect();
            n
        };
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Dots".into(), art: Arc::new(with_effects(vec![free_dots.clone()])), dynamic: false });
        let (symbols, brushes) = (doc.symbol_boxes(), BrushBoxes::default());
        let mut instance = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
        instance.appearance.effects = [imaged.clone(), doubled.clone()].into_iter().map(make_effect).collect();
        let rows = [
            (vec![], square, 0.0),
            (vec![moved.clone()], beside, 0.0),
            (vec![shadow.clone()], square, 30.0),
            (vec![blur.clone()], square, 30.0),
            (vec![free_dots], square, 6.0),
            (vec![(halftone, serde_json::json!({"frequency": 24, "clip": true}))], square, 0.0),
            (vec![clipped.clone()], square, 30.0),
            (vec![moved, shadow], beside, 30.0),
            // The Transform effect enlarges the image with the room in it.
            (vec![blur.clone(), imaged, doubled.clone()], square.inflate(5.0, 5.0), 60.0),
            (vec![clipped, doubled], square.inflate(5.0, 5.0), 60.0),
        ];
        let mut fill_shadow = with_effects(vec![]);
        let transparent_shadow = ("stylize.dropShadow", serde_json::json!({"x": 30, "y": 0, "blur": 0, "opacity": 0}));
        fill_shadow.appearance.fill_mut().unwrap().effects.push(make_effect(transparent_shadow));
        let mut transparent_path = with_effects(vec![blur.clone()]);
        transparent_path.opacity = 0.0;
        let mut transparent_fill_path = with_effects(vec![]);
        let fill = transparent_fill_path.appearance.fill_mut().unwrap();
        fill.opacity = 0.0;
        fill.effects.push(make_effect(blur));
        let paths = rows.into_iter().map(|(effects, art, room)| (with_effects(effects), art, room));
        for (n, art, room) in paths.chain([
            (fill_shadow, square, 30.0),
            (transparent_path, square, 30.0),
            (transparent_fill_path, square, 30.0),
            (instance, square.inflate(5.0, 5.0), 12.0),
        ]) {
            for n in [n.clone(), Node::group(NodeId(901), vec![Arc::new(n)])] {
                let boxes = art_and_painted_bounds(&symbols, &brushes, &n);
                for (found, expected) in [(boxes.art, art), (boxes.painted, art.inflate(room, room))] {
                    let found = found.unwrap();
                    let off = farthest_side(found, expected).max(farthest_side(expected, found));
                    assert!(off < 1e-6, "{found:?} for {expected:?}");
                }
            }
        }
        // The painted box holds the crop marks.
        let n = with_effects(vec![("cropMarks", serde_json::json!({}))]);
        let marks = bounds_in(&symbols, &crop_marks_art(Some(&doc), &n).unwrap(), Affine::IDENTITY).unwrap();
        assert!(farthest_side(marks, square) > 1.0, "{marks:?}");
        for n in [n.clone(), Node::group(NodeId(901), vec![Arc::new(n)])] {
            let found = art_and_painted_bounds(&symbols, &brushes, &n).painted.unwrap();
            assert!(farthest_side(found, marks).max(farthest_side(marks, found)) < 1e-6, "{found:?} for {marks:?}");
        }
    }

    /// A group that holds only hidden members or guides and has a Transform effect keeps the box it is edited by,
    /// and has no painted box. Hidden members add nothing to the painted box beside a shown one.
    #[test]
    fn a_group_that_shows_no_member_has_no_painted_box() {
        let doc = Document::new(400.0, 300.0);
        let (symbols, brushes) = (doc.symbol_boxes(), BrushBoxes::default());
        let square = |id: u64, x: f64| {
            let black = Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), black)
        };
        let group = |id: u64, members: Vec<Node>| Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
        let hidden = || {
            let mut n = square(1, 0.0);
            n.visible = false;
            n
        };
        let guide = || {
            let mut n = square(2, 0.0);
            let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("expected a path") };
            *guide = true;
            n
        };
        let beside = Some(Rect::new(110.0, 0.0, 120.0, 10.0));
        for (what, members, painted) in [
            ("a hidden member", vec![hidden()], None),
            ("a guide", vec![guide()], None),
            ("a group with a hidden member", vec![group(10, vec![hidden()])], None),
            ("a hidden and a shown member", vec![hidden(), square(3, 20.0)], beside),
            ("a group with a hidden member and a shown one", vec![group(10, vec![hidden()]), square(3, 20.0)], beside),
        ] {
            let mut n = group(900, members);
            let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 90}), visible: true };
            n.appearance.effects.push(moved);
            let boxes = art_and_painted_bounds(&symbols, &brushes, &n);
            assert!(boxes.art.is_some(), "{what}");
            assert_eq!(boxes.painted.is_some(), painted.is_some(), "{what}: {:?}", boxes.painted);
            if let (Some(found), Some(expected)) = (boxes.painted, painted) {
                let off = farthest_side(found, expected).max(farthest_side(expected, found));
                assert!(off < 1e-6, "{what}: {found:?} for {expected:?}");
            }
        }
    }

    /// Asserts that [`individual_box_bounds_with`] gives each of `ids` the box it has alone, in this order and
    /// in the other, and returns the boxes.
    #[track_caller]
    fn assert_measured_alone(doc: &Document, ids: &[NodeId]) -> Vec<OrientedBox> {
        let measure = Measure { preview: true, glyphs: false };
        let alone: Vec<_> = ids.iter().map(|id| (*id, box_bounds_with(doc, &[*id], measure, true).unwrap())).collect();
        assert_eq!(individual_box_bounds_with(doc, ids, measure, true).collect::<Vec<_>>(), alone);
        let back: Vec<_> = ids.iter().rev().copied().collect();
        let mut turned: Vec<_> = individual_box_bounds_with(doc, &back, measure, true).collect();
        turned.reverse();
        assert_eq!(turned, alone);
        alone.into_iter().map(|(_, b)| b).collect()
    }

    /// Brush art that takes the whole limit of a measurement leaves the brush art of the other objects in
    /// their boxes.
    #[test]
    fn individual_boxes_hold_their_brush_art_after_an_object_past_the_limit() {
        use craft_geom::SubPath;

        let mut doc = Document::new(400.0, 300.0);
        let mut brushes = vectorcraft_brush::library(&doc);
        let round = brushes.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = round else { panic!("the 3 pt. Round brush") };
        nib.size = 40.0;
        vectorcraft_brush::store(&mut doc, &brushes);
        let mut look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_doc::color::Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let layer = doc.layers[0].id;
        let mut add = |points: &[Point]| {
            let id = doc.alloc_id();
            doc.insert(Some(layer), 0, Node::path(id, PathData::single(SubPath::polyline(points, false)), look.clone())).unwrap();
            id
        };
        let line = [Point::new(100.0, 200.0), Point::new(200.0, 200.0)];
        let zigzag: Vec<Point> = (0..=crate::MAX_LOOKED_AT).map(|i| Point::new(100.0 + (i % 100) as f64, 100.0 + (i % 2) as f64)).collect();
        let ids = [add(&line), add(&zigzag), add(&line.map(|p| p + craft_geom::Vec2::new(0.0, 50.0)))];
        let boxes = assert_measured_alone(&doc, &ids);
        // The nib reaches 20 pt to each side of the lines.
        let heights: Vec<f64> = boxes.iter().map(|b| b.rect.height()).collect();
        assert!((heights[0] - 40.0).abs() < 1.0 && (heights[2] - 40.0).abs() < 1.0 && heights[1] < 5.0, "{heights:?}");
    }

    /// Turned instances whose art takes more than half of the measuring work each keep the box of their
    /// art, and do not fall back to the box of the turned art box.
    #[test]
    fn individual_boxes_of_symbols_do_not_depend_on_the_work_of_the_others() {
        use craft_geom::SubPath;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{OpacityMask, RepeatKind, RepeatSpec, Symbol, TileType};

        // A linked mask of 36 Repeats of 250,000 copies counts 9 of the 16 million objects one measurement places.
        let mut doc = Document::new(400.0, 300.0);
        let dot = Arc::new(Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()));
        let grid =
            RepeatKind::Grid { h_spacing: 1.0, v_spacing: 1.0, rows: 500, cols: 500, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        let grid = Arc::new(Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec { kind: grid, source: vec![dot] })));
        let triangle = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(3), PathData::single(SubPath::polyline(&triangle, true)), look);
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(4), vec![grid; 36]), true)));
        doc.symbols.push(Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(art) });
        doc.raise_next_id(100);
        let layer = doc.layers[0].id;
        let ids = [45.0_f64, 40.0, 35.0].map(|angle| {
            let id = doc.alloc_id();
            let xf = Affine::translate((200.0, 100.0)) * Affine::rotate(angle.to_radians());
            doc.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Masked".into(), xf })).unwrap();
            id
        });
        let boxes = assert_measured_alone(&doc, &ids);
        // At an eighth of a turn, the triangle is half as high as its turned art box.
        let height = boxes[0].rect.height();
        assert!((height - 100.0 / 2.0_f64.sqrt()).abs() < 1e-6, "{height}");
    }

    /// An instance shows the root of its symbol's art also when that is hidden, so a 3D effect of the root or
    /// of its members counts. Those of a hidden member and of a hidden instance do not.
    #[test]
    fn a_3d_effect_counts_below_the_hidden_root_of_symbol_art() {
        use std::sync::Arc;
        use vectorcraft_doc::{Effect, Symbol};

        let solid = |visible: bool| {
            let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            n.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: serde_json::json!({"depth": 10}), visible: true });
            Node { visible, ..n }
        };
        let group = |visible: bool, member: Node| Node { visible, ..Node::group(NodeId(2), vec![Arc::new(member)]) };
        for (what, art, visible, expected) in [
            ("a hidden root", solid(false), true, true),
            ("a member of a hidden root", group(false, solid(true)), true, true),
            ("a hidden member", group(true, solid(false)), true, false),
            ("a hidden instance", solid(true), false, false),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            doc.symbols.push(Symbol { dynamic: false, name: "Solid".into(), art: Arc::new(art) });
            let kind = NodeKind::SymbolInstance { symbol: "Solid".into(), xf: craft_geom::Affine::IDENTITY };
            let instance = Node { visible, ..Node::new(NodeId(3), kind) };
            assert_eq!(holds_three_d(&doc.symbol_boxes(), &instance), expected, "{what}");
        }
    }

    /// A clipping path without a segment, empty or a lone anchor, has no region, and a line has its own box.
    #[test]
    fn a_clipping_path_without_a_segment_has_no_region_box() {
        use craft_geom::{Anchor, SubPath};

        let corners = |points: &[(f64, f64)]| points.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect::<Vec<_>>();
        let region = |path: PathData| clip_region_box(&Node::path(vectorcraft_doc::NodeId(1), path, Appearance::default()));
        assert_eq!(region(PathData::default()), None);
        assert_eq!(region(PathData::single(SubPath::new(corners(&[(40.0, 40.0)]), false))), None);
        assert_eq!(region(PathData::single(SubPath::new(corners(&[(40.0, 40.0), (60.0, 40.0)]), false))), Some(Rect::new(40.0, 40.0, 60.0, 40.0)));
    }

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

    /// The box of `n` with `effects` as its own and Use Preview Bounds, and how many times the art of a
    /// 3D effect was built to measure it.
    fn measured_solids(n: &Node, effects: &[Effect]) -> (Rect, usize) {
        let mut doc = Document::new(400.0, 300.0);
        doc.raise_next_id(1000);
        let mut n = n.clone();
        n.appearance.effects = effects.to_vec();
        let (id, layer) = (n.id, doc.layers[0].id);
        doc.insert(Some(layer), 0, n).unwrap();
        let before = SOLIDS_BUILT.get();
        let bounds = bounds_of(&doc, &[id], true).unwrap();
        (bounds, SOLIDS_BUILT.get() - before)
    }

    fn fx(id: &str, params: serde_json::Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    /// Extrude & Bevel with sides much wider than the squares of [`containers`].
    fn deep() -> Effect {
        fx("threeD.extrude", serde_json::json!({"depth": 100, "rotationX": 0, "rotationY": 45, "rotationZ": 0}))
    }

    fn drop_shadow(x: f64, y: f64, blur: f64) -> Effect {
        fx("stylize.dropShadow", serde_json::json!({"x": x, "y": y, "blur": blur}))
    }

    /// Two black 20 pt squares at x 100 and 150 and y 100.
    fn two_squares() -> Vec<Arc<Node>> {
        use vectorcraft_doc::color::Color;

        let square = |id: u64, x: f64| {
            let path = craft_geom::shapes::rectangle(Rect::new(x, 100.0, x + 20.0, 120.0));
            Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        vec![square(101, 100.0), square(102, 150.0)]
    }

    /// The [`two_squares`] in each kind of object whose 3D effect draws its members as solids.
    fn containers() -> [(&'static str, Node); 5] {
        let clip = Node::path(NodeId(103), craft_geom::shapes::rectangle(Rect::new(90.0, 90.0, 180.0, 130.0)), Appearance::default());
        let mut clipped = Node::group(NodeId(100), std::iter::once(Arc::new(clip)).chain(two_squares()).collect());
        clipped.set_clips(true);
        let mut layer = Node::layer(NodeId(100), "Squares", vectorcraft_doc::LayerColor::Preset(0));
        layer.children_mut().unwrap().extend(two_squares());
        let mut shape = Node::group(NodeId(100), two_squares());
        shape.extras_mut().compound_shape = true;
        [
            ("a group", Node::group(NodeId(100), two_squares())),
            ("a clip group", clipped),
            ("a layer", layer),
            ("a compound shape", shape),
            ("an Intertwine group", Node::new(NodeId(100), NodeKind::Intertwine { children: two_squares() })),
        ]
    }

    /// Whether the sides of `a` and `b` are at the same places.
    fn same_box(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().fold(0.0, |far: f64, d| far.max(d.abs())) < 1e-6
    }

    /// Of the members of a clip group, only the clipping path can paint past it, below or above the art it clips.
    #[test]
    fn the_shown_art_of_a_clip_group_is_its_clipping_path() {
        let mut members = two_squares();
        Arc::make_mut(&mut members[1]).set_clipping_path(true);
        let on_top = members.clone();
        members.reverse();
        for children in [members, on_top] {
            let group = Node::new(NodeId(100), NodeKind::Group { children, clip: true });
            let mut seen = vec![];
            walk_shown_art(&group, &mut |n| seen.push(n.id.0));
            assert_eq!(seen, [100, 102], "the clipping path at {:?}", group.clipping_path_index());
        }
    }

    /// The Drop Shadow of a container with a 3D effect falls from the solids, listed before or after
    /// the 3D effect and with a Transform effect after it. The solids are built once with and without it.
    #[test]
    fn a_shadow_falls_from_the_solids_of_a_container() {
        let moved = || fx("distort.transform", serde_json::json!({"moveV": 40}));
        for (what, n) in containers() {
            let (flat, none) = measured_solids(&n, &[]);
            assert_eq!(none, 0, "{what}");
            for (x, y, blur) in [(60.0, 60.0, 0.0), (-60.0, -60.0, 0.0), (60.0, 0.0, 4.0), (-60.0, 0.0, 4.0)] {
                let shadow = || drop_shadow(x, y, blur);
                let stacks = [
                    ("after", vec![deep()], vec![deep(), shadow()]),
                    ("before", vec![deep()], vec![shadow(), deep()]),
                    ("before a Transform", vec![deep(), moved()], vec![deep(), shadow(), moved()]),
                ];
                for (order, plain, shadowed) in stacks {
                    let (solids, alone) = measured_solids(&n, &plain);
                    assert!(solids.width() > flat.width() + 20.0, "{what}: the solids are {solids:?}, the members {flat:?}");
                    let (measured, built) = measured_solids(&n, &shadowed);
                    let want = solids.union((solids + Vec2::new(x, y)).inflate(blur, blur));
                    assert!(same_box(measured, want), "{what}, a shadow at {x}, {y} {order}: {measured:?}, not {want:?}");
                    assert_eq!((alone, built), (1, 1), "{what}, a shadow {order}");
                }
            }
        }
    }

    /// Copies of a container have its id. The solids of each are built once, also with a shadow.
    #[test]
    fn the_solids_of_each_copy_of_a_container_are_built_once() {
        let copies = |effects: &[Effect]| {
            let copy = |right: f64| {
                let mut members = two_squares();
                for m in &mut members {
                    Arc::make_mut(m).transform(Affine::translate((right, 0.0)), true);
                }
                let mut copy = Node::group(NodeId(200), members);
                copy.appearance.effects = effects.to_vec();
                Arc::new(copy)
            };
            measured_solids(&Node::group(NodeId(100), vec![copy(0.0), copy(120.0), copy(-60.0)]), &[])
        };
        let ((solids, alone), (shadowed, built)) = (copies(&[deep()]), copies(&[deep(), drop_shadow(60.0, 60.0, 0.0)]));
        let want = solids.union(solids + Vec2::new(60.0, 60.0));
        assert!(same_box(shadowed, want), "{shadowed:?}, not {want:?}");
        assert_eq!((alone, built), (3, 3));
    }

    /// The copy that a Transform effect makes of the solids has the shadow listed before that effect,
    /// and nothing around both copies draws it again. The solids are built once.
    #[test]
    fn each_copy_of_the_solids_of_a_container_has_one_shadow() {
        let copied = || fx("distort.transform", serde_json::json!({"moveV": 200, "copies": 1}));
        for (what, n) in containers() {
            let (solids, _) = measured_solids(&n, &[deep()]);
            let shaded = solids.union(solids + Vec2::new(60.0, 60.0));
            let want = shaded.union(shaded + Vec2::new(0.0, 200.0));
            for effects in [[deep(), drop_shadow(60.0, 60.0, 0.0), copied()], [drop_shadow(60.0, 60.0, 0.0), deep(), copied()]] {
                let (measured, built) = measured_solids(&n, &effects);
                assert!(same_box(measured, want), "{what}: {measured:?}, not {want:?}");
                assert_eq!(built, 1, "{what}");
            }
        }
    }

    /// An image on white around a container with a 3D effect covers its solids.
    #[test]
    fn an_image_on_white_covers_the_solids_of_a_container() {
        let image = || fx("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 10}));
        for (what, n) in containers() {
            let (solids, _) = measured_solids(&n, &[deep()]);
            let (measured, built) = measured_solids(&n, &[deep(), image()]);
            // The image has whole pixels, 1 pt wide.
            let (inside, outside) = (solids.inflate(10.0 - 1e-6, 10.0 - 1e-6), solids.inflate(12.0, 12.0));
            assert!(measured.contains_rect(inside) && outside.contains_rect(measured), "{what}: {measured:?} around {solids:?}");
            assert_eq!(built, 1, "{what}");
        }
    }

    /// The solids of a container do not draw the shadows of its members, which the box leaves out. A
    /// group without a 3D effect is measured with them and with its own shadow.
    #[test]
    fn a_members_shadow_is_measured_only_where_it_is_drawn() {
        let mut members = two_squares();
        Arc::make_mut(&mut members[1]).appearance.effects = vec![drop_shadow(200.0, 0.0, 0.0)];
        let shaded = Node::group(NodeId(100), members);
        let plain = Node::group(NodeId(100), two_squares());
        for effects in [vec![deep()], vec![deep(), drop_shadow(0.0, 60.0, 0.0)]] {
            let ((with, _), (without, _)) = (measured_solids(&shaded, &effects), measured_solids(&plain, &effects));
            assert!(same_box(with, without), "{with:?}, and {without:?} without the member's shadow");
        }
        let flat = measured_solids(&shaded, &[drop_shadow(0.0, 60.0, 0.0)]);
        assert!(same_box(flat.0, Rect::new(100.0, 100.0, 370.0, 180.0)), "{flat:?}");
        assert_eq!(flat.1, 0);
    }

    /// The raised part of an Intertwine group in a group takes the id of its member. An Intertwine group
    /// whose plain group would make more objects than are left stays as it is, and the ones after it
    /// still get theirs.
    #[test]
    fn raised_parts_keep_their_members_ids_within_the_objects_left() {
        use craft_geom::shapes;

        let square = |id, raised: bool| {
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
            if raised {
                n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0))));
            }
            Arc::new(n)
        };
        let woven = |id, members| Arc::new(Node::new(NodeId(id), NodeKind::Intertwine { children: members }));
        let large = woven(10, (11..=40).map(|id| square(id, true)).collect());
        let small = woven(50, vec![square(51, true), square(52, false)]);
        let group = Node::group(NodeId(1), vec![large, small]);
        // The Intertwine groups left in `left` objects, and how often member 51 is in the art.
        let made = |left: usize| {
            let art = with_raised_ids(&group, &mut { left })?;
            let (mut kept, mut copies) = (vec![], 0);
            art.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Intertwine { .. }) {
                    kept.push(n.id.0);
                }
                copies += usize::from(n.id == NodeId(51) && matches!(n.kind, NodeKind::Path { .. }));
            });
            Some((kept, copies))
        };
        assert_eq!(made(MAX_LIVE_OBJECTS), Some((vec![], 2)), "the member and its raised part");
        assert_eq!(made(20), Some((vec![10], 2)), "the large one makes more than 20 objects");
        assert_eq!(made(0), None);
        let plain = Node::group(NodeId(2), vec![square(3, true)]);
        assert_eq!(with_raised_ids(&plain, &mut { MAX_LIVE_OBJECTS }).map(|n| n.id), None, "no Intertwine group");

        // One in the clipping path of a clip group stays, and one in the art it clips does not.
        let mask = Arc::new(Node::group(NodeId(4), vec![woven(60, vec![square(61, true), square(62, false)])]));
        let mut clip = Node::group(NodeId(5), vec![mask, woven(70, vec![square(71, true), square(72, false)])]);
        clip.set_clips(true);
        let art = with_raised_ids(&clip, &mut { MAX_LIVE_OBJECTS }).unwrap();
        let mut kept = vec![];
        art.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Intertwine { .. }) {
                kept.push(n.id.0);
            }
        });
        assert_eq!(kept, [60], "only the clipping path's stays");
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
    /// that is moved, then a shadow around it, all of it in `copies` more places.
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

    /// A Rasterize on white in each copy of nested repeats is measured in passes with allowances of
    /// their own, which share the work left for the whole object.
    #[test]
    fn the_passes_over_nested_repeats_share_the_work_of_one_object() {
        use craft_geom::shapes;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, RepeatSpec};

        let doc = Document::new(400.0, 300.0);
        let frame = Rect::new(0.0, 0.0, 10.0, 10.0);
        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let mut art = Node::path(NodeId(1), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(effect("stylize.dropShadow", serde_json::json!({"x": 0, "y": 5, "blur": 0})));
        for id in [2, 4, 6] {
            let grid = Node::new(NodeId(id), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(art)], 10.0, 10.0)));
            art = Node::group(NodeId(id + 1), vec![Arc::new(grid)]);
            art.appearance.effects.push(effect("rasterize", serde_json::json!({"background": "white", "addAround": 1})));
        }
        // The box that work `left` for the object gives, the work it takes, and whether it was enough.
        let measured = |left: usize| {
            let symbols = doc.symbol_boxes();
            let drawn = Drawn::new(&symbols);
            drawn.work.set(left);
            let b = drawn.visual_bounds(&art);
            let r = drawn.with_raster_reach(&art, Affine::IDENTITY, b, &|c| drawn.visual_bounds(c)).unwrap();
            (r, left - drawn.work.get(), !drawn.ran_out.get())
        };
        let (whole, used, enough) = measured(MAX_WORK);
        // The innermost of three levels of 9 copies alone make more objects than this.
        assert!(enough && used > 9 * 9 * 9, "{used}");
        assert_eq!(measured(used + 1), (whole, used, true));
        let (short, taken, enough) = measured(used / 2);
        assert!(!enough && taken == used / 2, "{taken} of {used}");
        assert!(whole.contains(craft_geom::Point::new(short.x0, short.y0)) && short.y1 <= whole.y1, "{short:?}, {whole:?}");
    }

    /// The second pass over the art of a symbol instance is not charged for the instances and the live
    /// objects that the first pass over the same object took. A pass over another object is.
    #[test]
    fn a_pass_over_one_object_does_not_pay_for_a_pass_over_another() {
        use craft_geom::shapes;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, RepeatSpec, Symbol};

        let mut doc = Document::new(400.0, 300.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        art.appearance.effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 0, "y": 5, "blur": 0}),
            visible: true,
        });
        let grid = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(art)], 10.0, 10.0)));
        doc.symbols.push(Symbol { name: "Grid".into(), dynamic: false, art: Arc::new(grid) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Grid".into(), xf: Affine::IDENTITY });
        let symbols = doc.symbol_boxes();
        // Whether the second pass measures all of the art with nothing left of one allowance.
        let measured = |same_object: bool, spend: &dyn Fn(&Drawn)| {
            let drawn = Drawn::new(&symbols);
            assert!(drawn.measure_symbol_art(&instance, Affine::IDENTITY, SymbolPass::Paint).is_some() && !drawn.ran_out.get());
            if !same_object {
                drawn.next();
            }
            spend(&drawn);
            drawn.measure_symbol_art(&instance, Affine::IDENTITY, SymbolPass::WholePaint).is_some() && !drawn.ran_out.get()
        };
        let no_live_objects = |drawn: &Drawn| drawn.live_objects.set(0);
        let no_instances = |drawn: &Drawn| drawn.instances.set(InstanceCount { left: 0, ..InstanceCount::FULL });
        assert!(measured(true, &no_live_objects) && measured(true, &no_instances), "the same object");
        assert!(!measured(false, &no_live_objects), "live objects of another object");
        assert!(!measured(false, &no_instances), "instances of another object");
    }

    /// The instances and the live objects in the art of a Rasterize image count once for all the
    /// places that a Transform effect turns or scales the image to, so the shadows in it keep their
    /// reach in every place.
    #[test]
    fn the_places_of_an_image_count_what_is_in_its_symbol_art_once() {
        use craft_geom::shapes;
        use serde_json::json;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{Effect, RepeatSpec, Symbol};

        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let mut doc = Document::new(400.0, 300.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        square.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 0, "y": 40, "blur": 0})));
        let grid = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square)], 10.0, 10.0)));
        // Two sizes of the nested symbol, which do not share their measurements.
        let nested = |id, scale| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Grid".into(), xf: Affine::scale(scale) });
        let art = Node::group(NodeId(5), vec![Arc::new(nested(3, 1.0)), Arc::new(nested(4, 2.0))]);
        for (name, art) in [("Grid", grid), ("Art", art)] {
            doc.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let symbols = doc.symbol_boxes();
        for more in [json!({"rotate": 10}), json!({"scaleH": 90, "scaleV": 90}), json!({"rotate": 10, "reflectX": true})] {
            // The paint of the image in the places that `copies` copies give it, what is left of the
            // allowances `left`, and whether they were enough.
            let measured = |copies: u32, left: (usize, usize)| {
                let mut params = more.clone();
                params["copies"] = json!(copies);
                let mut instance = Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((100.0, 100.0)) });
                let image = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent"});
                instance.appearance.effects = vec![effect("rasterize", image), effect("distort.transform", params)];
                let drawn = Drawn::new(&symbols);
                drawn.instances.set(InstanceCount { left: left.0, ..InstanceCount::FULL });
                drawn.live_objects.set(left.1);
                let bounds = drawn.staged_paint(&instance, Affine::IDENTITY).flatten().unwrap();
                (bounds, (drawn.instances.get().left, drawn.live_objects.get()), !drawn.ran_out.get())
            };
            let (_, left, enough) = measured(1, (MAX_INSTANCES, MAX_LIVE_OBJECTS));
            let used = (MAX_INSTANCES - left.0, MAX_LIVE_OBJECTS - left.1);
            // The instance and the two in its art.
            assert!(enough && used.0 == 3 && used.1 > 0, "{more}: {used:?}");
            let (whole, left, enough) = measured(10, (MAX_INSTANCES, MAX_LIVE_OBJECTS));
            assert_eq!((MAX_INSTANCES - left.0, MAX_LIVE_OBJECTS - left.1, enough), (used.0, used.1, true), "{more}");
            // What two places take is enough for eleven.
            assert_eq!(measured(10, used), (whole, (0, 0), true), "{more}");
        }
    }

    /// An envelope measures the art of a symbol instance as the instance draws it and as the envelope
    /// does, with the shadow on the fill of its type. The instance and the live objects in the art
    /// count once, also when the same art is beside the envelope.
    #[test]
    fn an_envelope_counts_what_is_in_the_symbol_art_it_bends_once() {
        use craft_geom::{Point, shapes};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::{CharStyle, Effect, RepeatSpec, Symbol, TextKind, TextObject};

        let shadow = |y: f64| Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 0, "y": y, "blur": 0}), visible: true };
        let frame = Rect::new(0.0, 0.0, 10.0, 10.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut square = Node::path(NodeId(1), shapes::rectangle(frame), look.clone());
        square.appearance.effects.push(shadow(5.0));
        let mirror = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(square)], 90.0, 10.0)));
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(frame) };
        text.type_path_paint = Some(Box::new(look.clone()));
        let mut letters = Node::new(NodeId(3), NodeKind::Text(Box::new(text)));
        letters.appearance = look.into();
        letters.appearance.fill_mut().unwrap().effects.push(shadow(60.0));
        let mut doc = Document::new(400.0, 300.0);
        let art = Node::group(NodeId(4), vec![Arc::new(mirror), Arc::new(letters)]);
        doc.symbols.push(Symbol { name: "Art".into(), dynamic: false, art: Arc::new(art) });
        // A faded instance does not share its measurements with others like it.
        let instance = |id: u64, faded: bool| {
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
            if faded {
                n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() }];
            }
            Arc::new(n)
        };
        let symbols = doc.symbol_boxes();
        // How far the envelope reaches, and the instances and live objects that its measurement takes.
        let measured = |faded: bool, beside: bool| {
            let drawn = Drawn::new(&symbols);
            if beside {
                drawn.source_extent(&instance(6, faded));
            }
            let left = (drawn.instances.get().left, drawn.live_objects.get());
            let reach = drawn.live_reach(&tight_envelope(NodeId(7), instance(8, faded)));
            assert!(!drawn.ran_out.get());
            (reach, left.0 - drawn.instances.get().left, left.1 - drawn.live_objects.get())
        };
        for faded in [false, true] {
            let drawn = Drawn::new(&symbols);
            drawn.source_extent(&instance(6, faded));
            let alone = (MAX_INSTANCES - drawn.instances.get().left, MAX_LIVE_OBJECTS - drawn.live_objects.get());
            assert!(alone.0 == 1 && alone.1 > 0, "{alone:?}");
            let (reach, instances, live_objects) = measured(faded, false);
            assert!(reach >= 30.0, "faded {faded}: {reach}");
            assert_eq!((instances, live_objects), alone, "faded {faded}");
        }
        let (reach, instances, live_objects) = measured(false, true);
        assert!(reach >= 30.0, "beside the same art: {reach}");
        assert_eq!((instances, live_objects), (0, 0), "beside the same art");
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

    /// A rectangle half a point high encloses an area at any length. A straight line encloses none at
    /// any length, nor does a long one whose middle point is rounded to three decimals.
    #[test]
    fn a_thin_rectangle_encloses_an_area_as_long_as_the_infinite_canvas() {
        for (x, rounded) in [(50.0, false), (2e6, true), (vectorcraft_doc::MAX_COORD_INFINITE, true)] {
            let rectangle = craft_geom::shapes::rectangle(Rect::new(-x, 10.0, x, 10.5)).to_bezpath();
            assert!(encloses_area(&rectangle, FillRule::EvenOdd), "a rectangle from {} to {x}", -x);
            let (start, end) = (Point::new(-x, -0.6 * x), Point::new(x, 0.7 * x));
            let third = start.lerp(end, 1.0 / 3.0);
            let decimals = Point::new((third.x * 1e3).round() / 1e3, (third.y * 1e3).round() / 1e3);
            let mut line = BezPath::new();
            line.move_to(start);
            line.line_to(if rounded { decimals } else { third });
            line.line_to(end);
            assert!(!encloses_area(&line, FillRule::NonZero), "a line from {start:?} to {end:?}");
        }
    }

    /// Contours that cancel one another by the fill rule enclose no area and give a clip group no
    /// region, and one that is left over does, though the longest edges cancel.
    #[test]
    fn contours_that_cancel_by_the_fill_rule_enclose_no_area() {
        let contour = |points: &[(f64, f64)]| {
            let mut path = BezPath::new();
            path.move_to(points[0]);
            points[1..].iter().for_each(|p| path.line_to(*p));
            path.close_path();
            path
        };
        let square = contour(&[(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)]);
        let reversed = contour(&[(0.0, 0.0), (0.0, 40.0), (40.0, 40.0), (40.0, 0.0)]);
        let hole = contour(&[(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)]);
        let circle = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0)).to_bezpath();
        // The middle of its upright edge is level with the point to its left.
        let triangle = contour(&[(175.74, 7.58), (224.04, -33.57), (224.04, 48.73)]);
        let turned = contour(&[(175.74, 7.58), (224.04, 48.73), (224.04, -33.57)]);
        // A strip 0.01 pt wide at its middle, and a line with a point rounded to three decimals.
        let strip = contour(&[(0.0, 0.005), (50.0, 0.0), (100.0, 0.005), (50.0, 0.01)]);
        let rounded = contour(&[(0.0, 0.0), (33.333, 23.333), (100.0, 70.0)]);
        // A triangle, and its reverse with that point on one side.
        let slope = contour(&[(0.0, 0.0), (100.0, 70.0), (0.0, 70.0)]);
        let slope_turned = contour(&[(0.0, 0.0), (0.0, 70.0), (100.0, 70.0), (33.333, 23.333)]);
        let cases = [
            ("a thin strip", vec![&strip], true, true),
            ("a line with a rounded point", vec![&rounded], false, false),
            ("a triangle and its reverse with a rounded point", vec![&slope, &slope_turned], false, false),
            ("a square with a hole", vec![&square, &hole], true, true),
            ("a square twice", vec![&square, &square], true, false),
            ("a square and its reverse", vec![&square, &reversed], false, false),
            ("a square, its reverse and a smaller square", vec![&square, &reversed, &hole], true, true),
            ("a circle twice", vec![&circle, &circle], true, false),
            ("a triangle and its reverse", vec![&triangle, &turned], false, false),
        ];
        for (name, contours, nonzero, evenodd) in cases {
            let outline: BezPath = contours.into_iter().flat_map(|c| c.elements().iter().copied()).collect();
            for (rule, encloses) in [(FillRule::NonZero, nonzero), (FillRule::EvenOdd, evenodd)] {
                assert_eq!(encloses_area(&outline, rule), encloses, "{name}, {rule:?}");
                assert_eq!(ClipRegion::new(&outline, rule, Affine::IDENTITY).is_some(), encloses, "the region of {name}, {rule:?}");
            }
        }
        // A small square is left over beside large ones that cancel.
        let large = contour(&[(0.0, 0.0), (1e6, 0.0), (1e6, 1e6), (0.0, 1e6)]);
        let small = contour(&[(10.0, 10.0), (14.0, 10.0), (14.0, 14.0), (10.0, 14.0)]);
        let outline: BezPath = [&large, &large, &small].into_iter().flat_map(|c| c.elements().iter().copied()).collect();
        assert!(encloses_area(&outline, FillRule::EvenOdd));
        // A bent line traced back to its start.
        let back = contour(&[(0.0, 0.0), (30.0, 10.0), (40.0, 40.0), (30.0, 10.0)]);
        assert!(!encloses_area(&back, FillRule::NonZero));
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
            let evaluated = drawn_container(Some(&doc), &group).unwrap();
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
            let evaluated = drawn_container(Some(&doc), &group).unwrap();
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

    /// The area of an image without a background is its path in each place, or a rectangle when the path in
    /// all the places is past the budget.
    #[test]
    fn the_areas_of_placed_images_stay_within_the_anchor_budget() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_doc::color::Color;

        let doc = Document::new(100.0, 100.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let past = Budget::EFFECTS.shared_by(64).anchors + 1;
        for (anchors, drawn) in [(5, 5), (past, 4)] {
            let top = (0..anchors - 2).map(|i| Point::new(40.0 * i as f64 / (anchors - 3) as f64, 0.0));
            let points: Vec<Point> = top.chain([Point::new(40.0, 20.0), Point::new(0.0, 20.0)]).collect();
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, true)), look);
            let raster = serde_json::json!({"background": "transparent"});
            let copies = serde_json::json!({"moveH": 1, "copies": 63});
            n.appearance.effects = vec![effect(crate::RASTERIZE, raster), effect("distort.transform", copies)];
            let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
            let mut made = vec![];
            areas.walk(&mut |c| made.extend(c.path_data().map(|p| Budget::of(p).anchors)));
            assert_eq!(made, [drawn; 64], "{anchors} anchors");
        }
    }

    /// A scale can put the lines of the silhouettes over their shared budget.
    #[test]
    fn the_areas_of_scaled_images_share_the_placed_line_budget() {
        use craft_geom::{Anchor, SubPath};
        use vectorcraft_doc::color::Color;

        let curves = 50_000;
        let anchors = (0..=curves).map(|i| {
            let x = f64::from(2 * i - curves);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        });
        let path = PathData::single(SubPath::new(anchors.collect(), true));
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), path, look);
        let mut scaled = n.clone();
        scaled.transform(Affine::scale(40.0), true);
        let share = Budget::EFFECTS.shared_by(2);
        let placed = art_cost(&scaled);
        assert!(share.fits(art_cost(&n)) && Budget::EFFECTS.fits(placed) && placed.lines > share.lines);

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        n.appearance.effects = vec![
            effect(crate::RASTERIZE, serde_json::json!({"background": "transparent"})),
            effect("distort.transform", serde_json::json!({"scaleH": 4000, "scaleV": 4000})),
            effect("distort.transform", serde_json::json!({"moveH": 1, "copies": 1})),
        ];
        let doc = Document::new(100.0, 100.0);
        let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
        let mut made = vec![];
        areas.walk(&mut |c| made.extend(c.path_data().map(PathData::anchor_count)));
        assert_eq!(made, [4, 4]);
    }

    /// Two fills whose silhouettes fit the budget one at a time, but not together.
    #[test]
    fn the_areas_of_the_images_of_two_fills_share_the_anchor_budget() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_doc::color::Color;

        let doc = Document::new(100.0, 100.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let past = Budget::EFFECTS.shared_by(64).anchors + 1;
        for (anchors, drawn) in [(5, 5), (past, 4)] {
            let top = (0..anchors - 2).map(|i| Point::new(40.0 * i as f64 / (anchors - 3) as f64, 0.0));
            let points: Vec<Point> = top.chain([Point::new(40.0, 20.0), Point::new(0.0, 20.0)]).collect();
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, true)), look);
            let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
            fill.effects = vec![
                effect(crate::RASTERIZE, serde_json::json!({"background": "transparent"})),
                effect("distort.transform", serde_json::json!({"moveH": 1, "copies": 31})),
            ];
            n.appearance.items = vec![AppearanceItem::Fill(fill.clone()), AppearanceItem::Fill(fill)];
            STAGES_MADE.set(0);
            let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
            assert_eq!(STAGES_MADE.get(), 2, "the rectangles use the stages already made");
            let mut made = vec![];
            areas.walk(&mut |c| made.extend(c.path_data().map(|p| Budget::of(p).anchors)));
            assert_eq!(made, [drawn; 64], "{anchors} anchors");
        }
    }

    /// Rasterize with Create Clipping Mask on an object is measured with the boxes of the images on white
    /// in the object, including a member beside a placed image and a reflected repeat copy.
    /// A hidden member and an image without a background add none.
    #[test]
    fn a_clipped_rasterize_is_measured_with_the_white_images_in_its_object() {
        use vectorcraft_doc::color::Color;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let image = |background: &str| {
            let params = serde_json::json!({"useDocumentResolution": false, "resolution": 72, "background": background, "addAround": 8});
            effect(crate::RASTERIZE, params)
        };
        let square = |id: u64, own: Vec<Effect>, on_fill: Vec<Effect>| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), look);
            n.appearance.effects = own;
            *n.appearance.items[0].effects_mut() = on_fill;
            n
        };
        let group = |member: Node| Node::group(NodeId(9), vec![Arc::new(member)]);
        let mut hidden = square(2, vec![image("white")], vec![]);
        hidden.visible = false;
        let mut inner = group(square(1, vec![image("white")], vec![]));
        inner.id = NodeId(8);
        let mut beside = group(square(1, vec![], vec![]));
        beside.children_mut().unwrap().push(Arc::new(hidden));
        let mut scaled = square(
            1,
            vec![image("transparent"), effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200, "reference": 4}))],
            vec![image("white")],
        );
        if let NodeKind::Path { path, rule, .. } = &mut scaled.kind {
            *rule = FillRule::EvenOdd;
            path.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(110.0, 110.0, 130.0, 130.0)).subpaths);
        }
        let moved = square(9, vec![image("transparent"), effect("distort.transform", serde_json::json!({"moveH": 50}))], vec![]);
        let beside_placed = Node::group(NodeId(9), vec![Arc::new(moved), Arc::new(square(9, vec![], vec![image("white")]))]);
        let repeated = Node::new(
            NodeId(3),
            NodeKind::Repeat(vectorcraft_doc::RepeatSpec {
                kind: RepeatKind::Mirror { angle: 90.0, center: Point::new(100.0, 0.0) },
                source: vec![Arc::new(square(1, vec![], vec![image("white")]))],
            }),
        );
        let cases = [
            ("the fill of a path", square(1, vec![], vec![image("white")]), 8.0),
            ("a member", group(square(1, vec![image("white")], vec![])), 8.0),
            ("the fill of a member", group(square(1, vec![], vec![image("white")])), 8.0),
            ("the fill of a member rasterized and scaled", group(scaled.clone()), 36.0),
            ("a member in a group", group(inner), 8.0),
            ("a hidden member", beside, 0.0),
            ("a fill without a background", square(1, vec![], vec![image("transparent")]), 0.0),
            ("a fill beside a placed image", beside_placed, 8.0),
            ("the fill of a reflected repeat copy", group(repeated), 48.0),
        ];
        let doc = Document::new(300.0, 300.0);
        let symbols = doc.symbol_boxes();
        let ((outline, rule), maps) = Drawn::new(&symbols).image_places(&scaled).unwrap();
        let (outline, rule) = crate::placed_outline(&(outline, rule), &maps);
        for point in [Point::new(70.0, 120.0), Point::new(90.0, 90.0), Point::new(120.0, 120.0)] {
            let winding = outline.winding(point);
            let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            assert!(inside, "the placed white image covers {point:?}");
        }
        for (name, mut n, around) in cases {
            n.appearance.effects.push(effect(crate::RASTERIZE, serde_json::json!({"background": "transparent", "clippingMask": true})));
            let fx = raster_effects_of(&n.appearance.effects, n.id.0);
            let b = Drawn::new(&symbols).raster_clip(&n, None, &fx).unwrap().bounding_box();
            let left = 100.0 - b.x0;
            assert!((left - around).abs() <= 1.0, "{name}: the clip starts {left} pt left of the square");
        }
    }

    /// The pointer finds a moved image in the hole of an even-odd path whose fill is an image on white,
    /// which covers the hole.
    #[test]
    fn the_area_of_a_clipped_image_covers_the_hole_under_a_fills_white_image() {
        use vectorcraft_doc::color::Color;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut ring = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0));
        ring.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(110.0, 110.0, 130.0, 130.0)).subpaths);
        let mut n = Node::path(NodeId(1), ring, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        n.appearance.effects = vec![
            effect(crate::RASTERIZE, serde_json::json!({"background": "white", "clippingMask": true})),
            effect("distort.transform", serde_json::json!({"moveH": 60})),
        ];
        let doc = Document::new(300.0, 300.0);
        let symbols = doc.symbol_boxes();
        let hole = Point::new(180.0, 120.0);
        for (background, covered) in [("transparent", false), ("white", true)] {
            *n.appearance.items[0].effects_mut() = vec![effect(crate::RASTERIZE, serde_json::json!({"background": background}))];
            let areas = placed_image_areas(&symbols, &n).unwrap();
            let (outline, rule) = crate::clip_outline(&areas).unwrap();
            let winding = outline.winding(hole);
            let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            assert_eq!(inside, covered, "a fill with a {background} background");
        }
    }

    /// The outline of what a group paints covers the places where a symbol instance lies on a path of the group, for
    /// both fill rules of the path and for an instance that mirrors its art.
    #[test]
    fn a_painted_outline_covers_the_path_that_an_instance_lies_on() {
        use vectorcraft_doc::Symbol;
        use vectorcraft_doc::color::Color;

        let square = |id: u64, rect: Rect| {
            Node::path(NodeId(id), craft_geom::shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let frame = Rect::new(-20.0, -20.0, 20.0, 20.0);
        let mut doc = Document::new(300.0, 300.0);
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square(1, frame)), dynamic: false });
        let symbols = doc.symbol_boxes();
        for path_rule in [FillRule::EvenOdd, FillRule::NonZero] {
            for mirror in [1.0, -1.0] {
                let mut path = square(2, frame);
                if let NodeKind::Path { rule, .. } = &mut path.kind {
                    *rule = path_rule;
                }
                let xf = Affine::translate((20.0, 0.0)) * Affine::scale_non_uniform(mirror, 1.0);
                let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Square".into(), xf });
                let group = Node::group(NodeId(4), vec![Arc::new(path), Arc::new(instance)]);
                let (outline, rule) = Drawn::new(&symbols).painted_outline(&group).expect("the group has an outline");
                // The path covers -20..20 pt and the instance 0..40 pt.
                for (x, inside) in [(-30.0, false), (-10.0, true), (10.0, true), (30.0, true), (50.0, false)] {
                    let winding = outline.winding(Point::new(x, 0.0));
                    let covered = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
                    assert_eq!(covered, inside, "a path filled by {path_rule:?} and an instance scaled by {mirror}, at {x}");
                }
            }
        }
    }

    /// When the union takes more work than is left, the outline has the contours one after the other, and the measure
    /// counts as limited. Contours without area, such as those of a straight line, are not in a united outline.
    #[test]
    fn a_painted_outline_that_is_not_united_marks_the_measure_as_limited() {
        use vectorcraft_doc::Symbol;
        use vectorcraft_doc::color::Color;

        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = craft_geom::shapes::rectangle(Rect::new(-20.0, -20.0, 20.0, 20.0));
        let mut doc = Document::new(300.0, 300.0);
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(Node::path(NodeId(1), square.clone(), look.clone())), dynamic: false });
        let mut even_odd = Node::path(NodeId(2), square, look.clone());
        if let NodeKind::Path { rule, .. } = &mut even_odd.kind {
            *rule = FillRule::EvenOdd;
        }
        let ends = [Point::new(-90.0, -10.0), Point::new(-60.0, 10.0)];
        let line = Node::path(NodeId(2), PathData::single(craft_geom::SubPath::polyline(&ends, false)), look);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((20.0, 0.0)) });
        // The left edge of the outline and whether it covers 10 pt, where the square path and the instance overlap,
        // united and not.
        for (what, path, united, appended) in [("a square", even_odd, (-20.0, true), (-20.0, false)), ("a line", line, (0.0, true), (-90.0, true))] {
            let group = Node::group(NodeId(4), vec![Arc::new(path), Arc::new(instance.clone())]);
            for (limited, (left, covered)) in [(false, united), (true, appended)] {
                let symbols = doc.symbol_boxes();
                let drawn = Drawn::new(&symbols);
                let outline = || drawn.painted_outline(&group).expect("the group has an outline");
                let (outline, rule) = if limited { vectorcraft_three_d::within_geometry_work(0, outline) } else { outline() };
                assert_eq!(symbols.bounds_work_limit_hit(), limited, "{what}");
                let bounds = PathData::from_bezpath(&outline).bounds().expect("the outline has bounds");
                assert!((bounds.x0 - left).abs() < 1e-6, "{what}, limited {limited}: {bounds:?} starts at {left}");
                let winding = outline.winding(Point::new(10.0, 0.0));
                let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
                assert_eq!(inside, covered, "{what}, limited {limited}");
            }
        }
    }

    #[test]
    fn a_painted_outline_keeps_an_even_odd_symbols_hole_open() {
        use vectorcraft_doc::Symbol;
        use vectorcraft_doc::color::Color;

        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut ring = craft_geom::shapes::rectangle(Rect::new(-20.0, -20.0, 20.0, 20.0));
        ring.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)).subpaths);
        let mut art = Node::path(NodeId(1), ring, look.clone());
        if let NodeKind::Path { rule, .. } = &mut art.kind {
            *rule = FillRule::EvenOdd;
        }
        let mut doc = Document::new(300.0, 300.0);
        doc.symbols.push(Symbol { name: "Ring".into(), art: Arc::new(art), dynamic: false });
        let path = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(10.0, 30.0, 30.0, 50.0)), look);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Ring".into(), xf: Affine::translate((60.0, 40.0)) });
        let group = Node::group(NodeId(4), vec![Arc::new(path), Arc::new(instance)]);
        let symbols = doc.symbol_boxes();
        let (outline, rule) = Drawn::new(&symbols).painted_outline(&group).expect("the group has an outline");
        for (x, inside) in [(20.0, true), (45.0, true), (60.0, false)] {
            let winding = outline.winding(Point::new(x, 40.0));
            let covered = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            assert_eq!(covered, inside, "group coverage at {x}");
        }
    }

    #[test]
    fn a_clipped_white_image_with_a_scaled_fill_paints_only_inside_the_image() {
        use vectorcraft_doc::color::Color;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), look);
        n.appearance.items[0].effects_mut().push(effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50})));
        n.appearance.effects = vec![
            effect(crate::RASTERIZE, serde_json::json!({"background": "white", "clippingMask": true})),
            effect("distort.transform", serde_json::json!({"moveH": 60})),
        ];
        let doc = Document::new(300.0, 300.0);
        let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
        let area = &areas.children().unwrap()[0];
        let NodeKind::Group { children, clip: true } = &area.kind else { panic!("expected the outline clipped to the image") };
        let (clip, _) = crate::clip_outline(&children[0]).unwrap();
        let (outline, _) = crate::clip_outline(&children[1]).unwrap();
        let blank = Point::new(165.0, 120.0);
        assert_ne!(outline.winding(blank), 0);
        assert_eq!(clip.winding(blank), 0);
        assert_ne!(clip.winding(Point::new(180.0, 120.0)), 0);
    }

    /// The clipped white image of two overlapping copies of an even-odd path that carry a shadow is
    /// there for the pointer where the copies overlap too.
    #[test]
    fn a_clipped_image_of_even_odd_copies_covers_where_they_overlap() {
        use serde_json::json;
        use vectorcraft_doc::color::Color;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        n.appearance.effects = vec![
            effect("stylize.dropShadow", json!({"x": 0, "y": 5, "blur": 0})),
            effect("distort.transform", json!({"moveH": 20, "copies": 1})),
            effect(crate::RASTERIZE, json!({"background": "white", "clippingMask": true})),
            effect("distort.transform", json!({"moveH": 60})),
        ];
        let doc = Document::new(300.0, 300.0);
        let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
        let (outline, rule) = crate::clip_outline(&areas.children().unwrap()[0]).unwrap();
        // The copies cover 60..100 pt and 80..120 pt.
        for (x, inside) in [(50.0, false), (70.0, true), (90.0, true), (110.0, true), (130.0, false)] {
            let winding = outline.winding(Point::new(x, 20.0));
            let covered = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            assert_eq!(covered, inside, "at {x}");
        }
    }

    #[test]
    fn a_transparent_image_leaves_the_gap_between_copies_empty_with_or_without_a_mask() {
        use serde_json::json;
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::hit::{HitOptions, hit_test_visible};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let black = || Paint::solid(Color::BLACK);
        for (filled, clipping_mask) in [(false, false), (false, true), (true, false), (true, true)] {
            let look = if filled { Appearance::basic(black(), Paint::None, 0.0) } else { Appearance::basic(Paint::None, black(), 4.0) };
            let mut doc = Document::new(300.0, 300.0);
            let mut n = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
            n.appearance.effects = vec![
                effect("stylize.dropShadow", json!({"x": 0, "y": 5, "blur": 0})),
                effect("distort.transform", json!({"moveH": 80, "copies": 1})),
                effect(crate::RASTERIZE, json!({"background": "transparent", "clippingMask": clipping_mask})),
                effect("distort.transform", json!({"moveH": 60})),
            ];
            let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
            let area = &areas.children().unwrap()[0];
            assert_eq!(area.clips(), clipping_mask, "filled: {filled}, mask: {clipping_mask}");
            let mut carried_shadows = 0;
            area.walk(&mut |node| {
                carried_shadows += node.appearance.effects.iter().filter(|effect| effect.id == "stylize.dropShadow").count();
            });
            assert_eq!(carried_shadows, 2, "filled: {filled}, mask: {clipping_mask}");
            let areas = doc.reid(&areas);
            doc.insert(doc.default_layer(), 0, areas).unwrap();
            let options = HitOptions { tol: 0.0, ..Default::default() };
            for (x, y, painted) in [
                (59.0, 20.0, !filled && !clipping_mask),
                (61.0, 20.0, true),
                (80.0, 20.0, filled),
                (120.0, 20.0, false),
                (141.0, 20.0, true),
                (160.0, 20.0, filled),
            ] {
                let hit = hit_test_visible(&doc, Point::new(x, y), options);
                assert_eq!(hit.is_some(), painted, "at ({x}, {y}), filled: {filled}, mask: {clipping_mask}");
            }
        }
    }

    #[test]
    fn a_placed_image_of_an_open_path_keeps_the_clip_of_an_earlier_rasterize() {
        use craft_geom::SubPath;
        use serde_json::json;
        use vectorcraft_doc::color::Color;

        let doc = Document::new(300.0, 300.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let points = [Point::new(140.0, 100.0), Point::new(100.0, 120.0), Point::new(140.0, 140.0)];
        for (background, unclipped) in [("white", false), ("transparent", false), ("transparent", true)] {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
            let mut n = Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, false)), look);
            n.appearance.effects = vec![effect(crate::RASTERIZE, json!({"background": background, "clippingMask": true}))];
            if unclipped {
                n.appearance.effects.push(effect(crate::RASTERIZE, json!({"background": background, "clippingMask": false})));
            }
            n.appearance.effects.push(effect("distort.transform", json!({"moveH": 60})));

            let areas = placed_image_areas(&doc.symbol_boxes(), &n).unwrap();
            let area = &areas.children().unwrap()[0];
            let outline = if background == "white" {
                area.as_ref()
            } else {
                assert!(area.clips(), "a second image without a mask: {unclipped}");
                area.children().unwrap()[0].as_ref()
            };
            let path = outline.path_data().unwrap();
            assert!(path.is_closed(), "{background}, {unclipped}");
            assert_ne!(path.to_bezpath().winding(Point::new(190.0, 120.0)), 0, "{background}, {unclipped}");
        }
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
