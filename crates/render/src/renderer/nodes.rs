use std::borrow::Cow;

use craft_geom::PathData;
use vectorcraft_doc::Appearance;
use vectorcraft_doc::symbol_overrides::{instance_art, keeps_plate_paints, with_kept_paints};

use super::painted::outline_node;
use super::{
    Affine, AntiAlias, Arc, BezPath, BlendMode, ClipEntry, ClipPaintEntry, Compose, Composite, Document, FillRule, Frame, GeomEntry, Ink,
    MAX_GUIDE_DASHES, Mix, Node, NodeId, NodeKind, Rect, RenderContext, RenderOptions, Renderer, Shape, SnappedClipEntry, SymbolBoxes, TraceView,
    blend_mode, brush_fx, effects, fill_rule, fx, group, holds_instance, holds_plugin_effect, images, kurbo, lru, mask_value, painted_items,
    plain_image, polygon_length, rects_overlap, shape_masked_image, single_plain_fill, text_geom_snapped, white_shape_mask,
};
use crate::blobs::image_clip_area;
use crate::changed::{SymbolReach, grown_by_widened, is_long_reach, members, widened_box};
use crate::frame::{ArtInTypeGrid, FoundGrids, InlineSizes, MemberGrids, PlacedType, art_in_type_grid, art_in_view, text_snap};
use crate::kept_paths::{self, KeptPath};
use crate::live::painted_straight;
use crate::node_checks::{
    holds_measured_three_d, holds_named_art, holds_type_path_three_d, holds_white_image, measures_symbol_art, measures_three_d,
};
use crate::placed_document::{InMode, LayerMode, enter_layer};
use crate::text_geom::snapped_outline;
use crate::{AppearanceItem, FlatLayerBounds, MemberBox, WideLayerBoxes};

// The shortcut pays for a second, contiguous copy of the boxes only in large layers, and
// the one cached layer holds at most 2.5 MiB of boxes.
const FLAT_LAYER_CHILDREN: std::ops::RangeInclusive<usize> = 2_048..=65_536;

/// Cached frame background, character fills and character strokes of a clipping path.
type ClipPaintParts = (Option<Arc<Node>>, Option<Arc<Node>>, Option<Arc<Node>>);

/// The cull bounds of a wide layer's members, `None` for those not measured ([`WideLayerBoxes`]).
type MemberBoxes = Vec<Option<MemberBox>>;

/// How many zooms [`Renderer::reach_past`] keeps symbol art measured for: that of the frame, any
/// zoom, and those of art drawn offscreen at its own scale.
const REACHES_KEPT: usize = 4;

/// Whether box `b` meets the view of frame `f` with `reach` output pixels around it, two at least
/// for anti-aliased edges.
fn near_view(f: &Frame, b: Rect, reach: f64) -> bool {
    let pad = f.px * reach.max(2.0);
    rects_overlap(b.inflate(pad, pad), f.visible)
}

/// Is `n` a blend, repeat or intertwine drawn as the objects it evaluates to, with their type live? One
/// with visible effects is drawn from art whose type is outlined.
fn draws_copies(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }) && !fx::has_object_fx(n)
}

/// What [`Renderer::snapped_type`] puts the type in some art on whole pixels with.
pub(super) struct Snapping<'a, 'd> {
    pub(super) symbols: &'a SymbolBoxes<'d>,
    /// The grids the members with one of their own were drawn on. `None` when measuring art for
    /// output, which uses the grid of each Rasterize image ([`fx::own_image_grid`]).
    pub(super) grids: Option<&'a MemberGrids>,
    /// The frame that draws the art, when there is one. Without `grids`, a Rasterize image over its limits
    /// has the grid of the raster around it ([`Renderer::image_grid_within`]).
    pub(super) frame: Option<&'a Frame<'a>>,
    /// The members whose Rasterize image Transform effects place ([`FoundGrids::placed`]).
    pub(super) placed: Option<&'a std::collections::HashMap<usize, PlacedType>>,
    /// The quick boxes that place symbol art through nine-slice guides, shared by all the instances.
    pub(super) slice_boxes: Option<&'a SymbolBoxes<'d>>,
    /// The generated nine-slice cells in the source tree.
    pub(super) slice_cells: Option<&'a std::collections::HashSet<*const Node>>,
    /// Whether all that the art paints counts ([`Renderer::painted_object`]). In a clipping path, only
    /// what it clips by does.
    pub(super) painted: bool,
    /// What the outlines of the painted members count of their fills and strokes.
    pub(super) rows: fx::Rows,
    /// Whether a compound shape or a Pathfinder effect takes the art as shapes, without the images of its
    /// Rasterize effects.
    pub(super) cut: bool,
    /// How many more objects its blends, repeats and intertwines can draw together. `None` once they
    /// draw more: the type then stays where it is.
    pub(super) left: Option<usize>,
}

impl<'a, 'd> Snapping<'a, 'd> {
    pub(super) fn new(symbols: &'a SymbolBoxes<'d>, grids: Option<&'a MemberGrids>) -> Self {
        let left = Some(vectorcraft_doc::live::MAX_GENERATED);
        Self {
            symbols,
            grids,
            frame: None,
            placed: None,
            slice_boxes: None,
            slice_cells: None,
            painted: false,
            rows: fx::Rows::drawn(false),
            cut: false,
            left,
        }
    }
}

/// The members of group or layer `n` whose type shapes the outline of `n`, with their places in it:
/// the shown ones, and of a clip group the clipping path alone, shown or hidden. None for any other
/// object.
fn shaping_members(n: &Node) -> impl Iterator<Item = (usize, &Arc<Node>)> {
    let members = match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => &children[..],
        _ => &[],
    };
    let clips = matches!(n.kind, NodeKind::Group { clip: true, .. });
    // The clipping path can lie between the members it clips.
    let (at, shown) = if clips { (vectorcraft_doc::clipping_path_in(members).unwrap_or(0), 1) } else { (0, usize::MAX) };
    members.iter().enumerate().skip(at).take(shown).filter(move |(_, c)| clips || c.visible)
}

/// `a` with the inline graphics of its type, which are `inlines`, resolved from `doc`
/// ([`Document::inline_resolved_art`]). `None` when it holds none or their bounds are current.
pub(super) fn resolved_art(doc: &Document, a: &Arc<Node>, inlines: &InlineSizes) -> Option<Arc<Node>> {
    if inlines.is_empty() { None } else { doc.inline_resolved_art(a) }
}

/// How many output pixels past its bounds the widened strokes of an object smaller than a quarter
/// pixel can paint while it still counts as invisible ([`Renderer::too_small`]): the most that a
/// stroke reaches at the default miter limit of 10, with its width profile on one side of the path.
const SMALL_REACH: f64 = 5.0;

/// Runs of members that two versions of a layer share, as ranges of the members of each.
type SharedRuns = Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>;

/// The key of `a`'s cull bounds in [`Renderer::geom`]: its address, and in its lowest bits what the
/// bounds depend on besides `a`. For an object other than a path that is the mode it is measured in
/// ([`LayerMode`]): it sets the mode of the layers in it ([`enter_layer`]), a group's included, and
/// whether placed documents are crossed ([`vectorcraft_doc::placed_document::Crossed`]), since the
/// art its effects make from a placed document in it is the crossed box then. Placed documents are
/// crossed only in a mode. A node's address is aligned to 8 bytes, so no other node has that key.
pub(crate) fn geom_key(a: &Node) -> usize {
    let at = std::ptr::from_ref(a) as usize;
    match a.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => at,
        _ => at | mode_bits(),
    }
}

/// The bits of the raster effects resolution ([`Document::raster_ppi`]) that bounds are measured at
/// with `symbols`, that of their document. The reach of Rasterize, Outer Glow and some other effects
/// depends on it, in an object or in the symbol or brush art it draws, so bounds kept in
/// [`Renderer::geom`] and [`Renderer::wide_layers`] are used only at the resolution they were
/// measured at. Those of another document stay beside them.
pub(super) fn raster_ppi_bits(symbols: &SymbolBoxes) -> u64 {
    symbols.document().raster_ppi().to_bits()
}

/// The current [`LayerMode`] in three bits, `0` outside one.
fn mode_bits() -> usize {
    LayerMode::now().map_or(0, |m| usize::from(m.options) | usize::from(m.outline) << 1 | usize::from(m.images) << 2)
}

/// A layer with this many members keeps its members' cull bounds ([`WideLayerBoxes`]), up to
/// 3 MiB of boxes for one layer.
const WIDE_LAYER_CHILDREN: std::ops::RangeInclusive<usize> = 1_024..=65_536;

/// How many versions of one wide layer keep their member boxes ([`Renderer::keep_wide_layer_boxes`]).
const WIDE_LAYER_VERSIONS: usize = 2;

/// How many member boxes all wide layers keep together, about 6 MiB; those used longest ago are
/// let go first ([`Renderer::keep_wide_layer_boxes`]).
const WIDE_LAYER_BOXES: usize = 131_072;

#[cfg(test)]
thread_local! {
    /// The budget [`wide_layer_budget`] gives on this thread ([`with_wide_layer_budget`]).
    static TEST_WIDE_LAYER_BOXES: std::cell::Cell<usize> = const { std::cell::Cell::new(WIDE_LAYER_BOXES) };
}

/// How many member boxes all wide layers keep together: [`WIDE_LAYER_BOXES`].
#[cfg(not(test))]
fn wide_layer_budget() -> usize {
    WIDE_LAYER_BOXES
}

/// [`WIDE_LAYER_BOXES`], or the budget that [`with_wide_layer_budget`] sets.
#[cfg(test)]
fn wide_layer_budget() -> usize {
    TEST_WIDE_LAYER_BOXES.get()
}

/// What `run` returns with room for `boxes` member boxes in each renderer on this thread.
#[cfg(test)]
pub(crate) fn with_wide_layer_budget<T>(boxes: usize, run: impl FnOnce() -> T) -> T {
    let was = TEST_WIDE_LAYER_BOXES.replace(boxes);
    let out = run();
    TEST_WIDE_LAYER_BOXES.set(was);
    out
}

/// Whether `a` keeps its members' cull bounds ([`WideLayerBoxes`]): a layer with
/// [`WIDE_LAYER_CHILDREN`] members, with no Image Trace source, effects of its own or Pathfinder
/// effect, outside Outline view.
fn keeps_member_boxes(a: &Node) -> bool {
    matches!(&a.kind, NodeKind::Layer { children, clip: false, .. } if WIDE_LAYER_CHILDREN.contains(&children.len()))
        && LayerMode::now().is_none_or(|m| !m.outline)
        && a.extras().trace.is_none()
        && !fx::has_object_fx(a)
        && !effects::has_pathfinder(a)
}

const _: () = assert!(std::mem::align_of::<Node>() >= 8, "geom_key keeps three bits below a node's address");

/// Whether `node`'s cull bounds come from 3D art: its own 3D effect, the 3D effect of the type
/// path that type draws, or such art in a symbol an instance shows.
fn needs_three_d_bounds(symbols: &SymbolBoxes, node: &Node) -> bool {
    measures_three_d(node)
        || matches!(node.kind, NodeKind::Text(_)) && holds_type_path_three_d(node)
        || matches!(&node.kind, NodeKind::SymbolInstance { symbol, .. } if fx::symbol_art_is(symbols, "3D cull bounds", symbol, |art| {
            holds_measured_three_d(art) || holds_type_path_three_d(art) || holds_instance(art) && symbols.has_effects(symbol)
        }))
}

fn subtree_needs_three_d_bounds(symbols: &SymbolBoxes, node: &Node) -> bool {
    needs_three_d_bounds(symbols, node)
        || node.children().is_some_and(|children| children.iter().any(|child| subtree_needs_three_d_bounds(symbols, child)))
}

/// Ordinary paths can have their cull bounds checked before visiting the child. Paths that
/// keep an editable outline still go through the geometry cache on every visit.
fn flat_layer_path(n: &Node) -> bool {
    let NodeKind::Path { path, guide: false, clipping: false, live: None, .. } = &n.kind else { return false };
    let extra = n.extras();
    let plain_paint = |paint: &vectorcraft_color::Paint| matches!(paint, vectorcraft_color::Paint::None | vectorcraft_color::Paint::Solid { .. });
    n.visible
        && extra.mask.is_none()
        && extra.dimension.is_none()
        && extra.trace.is_none()
        && !fx::has_fx(n)
        && !fx::has_object_fx(n)
        && path.subpaths.iter().map(|p| p.anchors.len()).sum::<usize>() < kept_paths::KEPT_ANCHORS
        && n.appearance.items.iter().all(|item| match item {
            AppearanceItem::Fill(f) => plain_paint(&f.paint),
            AppearanceItem::Stroke(s) => s.brush.is_none() && plain_paint(&s.paint),
        })
}

/// Whether image `n` draws its pixels and nothing else: it has no paint or effects of its own.
fn only_pixels(n: &Node) -> bool {
    n.appearance.items.is_empty() && n.appearance.effects.is_empty()
}

impl Renderer {
    /// Cached cull bounds of a node (containers union their cached children), symbol instances
    /// measured by their art box from `symbols`.
    pub(crate) fn bounds_of(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<Rect> {
        self.bounds_with_patch(symbols, a, None, self.knockout)
    }

    /// `a` as it is drawn and measured in Outline view (`outline`): without its own effects, which
    /// Outline view does not draw, so it shows its original paths. Kept with `a` while `a` is drawn
    /// ([`Renderer::outline_plain`]). `None` when `outline` is false or `a` has no effects of its own.
    pub(crate) fn plain_in(&mut self, outline: bool, a: &Arc<Node>) -> Option<Arc<Node>> {
        if !outline || !fx::has_own_effects(a) {
            return None;
        }
        let key = Arc::as_ptr(a) as usize;
        let stamp = self.stamp;
        if let Some(e) = self.outline_plain.get_mut(&key)
            && Arc::ptr_eq(&e.0, a)
        {
            e.2 = stamp;
            return Some(e.1.clone());
        }
        let plain = Arc::new(fx::without_own_effects(a)?);
        self.outline_plain.insert(key, (a.clone(), plain.clone(), stamp));
        Some(plain)
    }

    /// `a`, a live object such as an envelope or a blend, as Outline view (`outline`) evaluates it:
    /// its sources, at every depth, without their own effects ([`fx::without_member_effects`]), so an
    /// envelope that distorts its sources' appearance draws their original paths. Kept with `a` while
    /// `a` is drawn ([`Renderer::outline_sources`]), so its evaluation is kept too; so is the answer
    /// that no source has effects. `None` when `outline` is false or no source has effects.
    pub(crate) fn sources_plain_in(&mut self, outline: bool, a: &Arc<Node>) -> Option<Arc<Node>> {
        if !outline {
            return None;
        }
        let key = Arc::as_ptr(a) as usize;
        let stamp = self.stamp;
        if let Some(e) = self.outline_sources.get_mut(&key)
            && Arc::ptr_eq(&e.0, a)
        {
            e.2 = stamp;
            return e.1.clone();
        }
        let plain = fx::without_member_effects(a).map(Arc::new);
        self.outline_sources.insert(key, (a.clone(), plain.clone(), stamp));
        plain
    }

    /// Whether `a` itself is drawn in Outline view in frame `f`: a layer by the mode its Layer
    /// Options give it ([`LayerMode::inside`]), any other object by the frame's.
    pub(crate) fn outline_for(&self, f: &Frame, a: &Node) -> bool {
        self.layer_mode(f).inside(a).map_or(f.opts.outline, |m| m.outline)
    }

    pub(crate) fn frame_bounds_of(&mut self, f: &Frame, a: &Arc<Node>) -> Option<Rect> {
        self.bounds_with_patch(f.symbols, a, f.patch.map(|_| f), self.knockout)
    }

    fn bounds_with_patch(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, patch: Option<&Frame<'_>>, enclosing_knockout: bool) -> Option<Rect> {
        if patch.is_some_and(Frame::patch_rejected) {
            return None;
        }
        self.stats.bounds_looked_up += 1;
        // In Outline view an object is measured without its effects, as it is drawn there.
        let outline = LayerMode::now().is_some_and(|m| m.outline);
        if let Some(plain) = self.plain_in(outline, a) {
            return self.bounds_with_patch(symbols, &plain, patch, enclosing_knockout);
        }
        // Undo may restore a layer that still has cached parent geometry. Rebuild its
        // child boxes once if this is the sole large layer and it has not been checked yet.
        let collect_flat = matches!(&a.kind, NodeKind::Layer { children, clip: false, template: false, .. }
            if FLAT_LAYER_CHILDREN.contains(&children.len()))
            && self.flat_layer_bounds.is_none()
            && patch.is_none()
            && matches!(symbols.document().layers.as_slice(), [layer] if Arc::ptr_eq(layer, a))
            && LayerMode::now().is_none_or(|mode| !mode.outline)
            && !fx::has_object_fx(a)
            && !effects::has_pathfinder(a);
        let (key, raster_ppi) = (geom_key(a), raster_ppi_bits(symbols));
        if !collect_flat
            && let Some(e) = self.geom.get_mut(&key)
            && Arc::ptr_eq(&e.node, a)
            && e.raster_ppi == raster_ppi
        {
            e.stamp = self.stamp;
            return e.bounds;
        }
        // The full renderer can reuse its 3D art. A cold scratch renderer may otherwise
        // build it while calculating cull bounds, including bounds of symbol definitions.
        if patch.is_some_and(|f| needs_three_d_bounds(symbols, a) && f.reject_patch()) {
            return None;
        }
        let b = match &a.kind {
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } if !fx::has_object_fx(a) => {
                let knockout = a.knocks_out(enclosing_knockout);
                let uses_shapes = effects::has_pathfinder(a) || a.is_compound_shape() || a.extras().shaper.is_some();
                let mut boxes = collect_flat.then(|| Vec::with_capacity(children.len()));
                let mut acc: Option<Rect> = None;
                // An Image Trace object's hidden source image shows in some of its views.
                let source = a.extras().trace.is_some().then(|| children.first()).flatten();
                // A wide layer measures only the members an edit replaced. Sublayers, and guides
                // and templates that a view can hide, are measured each time and culled as any
                // member is.
                let mut wide = self.wide_layer_boxes(a, raster_ppi);
                let dropped = self.wide_layers_dropped;
                for (i, c) in children.iter().enumerate() {
                    if c.visible || source.is_some_and(|s| Arc::ptr_eq(s, c)) {
                        let known = wide.as_ref().and_then(|(w, _)| w.get(i).copied().flatten());
                        let bounds = match known {
                            Some(known) => known.bounds,
                            None => {
                                let _mode = enter_layer(c);
                                let mut measure = || self.bounds_with_patch(symbols, c, patch, knockout);
                                let bounds = if effects::requires_whole_effects() && !outline && !knockout && !uses_shapes && c.opacity <= 0.0 {
                                    effects::measuring_effects(measure)
                                } else {
                                    measure()
                                };
                                if let Some(entry) = wide.as_mut().and_then(|(w, _)| w.get_mut(i))
                                    && !matches!(c.kind, NodeKind::Layer { .. })
                                    && !c.is_ruler_guide()
                                    && !c.hidden_by_view(true, true)
                                    && !patch.is_some_and(Frame::patch_rejected)
                                {
                                    *entry = Some(MemberBox { bounds, hairlines: self.hairlines_of(symbols, c) });
                                }
                                bounds
                            }
                        };
                        acc = craft_geom::union_opt(acc, bounds);
                        if let Some(boxes_so_far) = &mut boxes {
                            if let Some(b) = bounds.filter(kurbo::Rect::is_finite)
                                && flat_layer_path(c)
                            {
                                let hairlines = known.map_or_else(|| self.hairlines_of(symbols, c), |known| known.hairlines);
                                boxes_so_far.push((b, hairlines));
                            } else {
                                boxes = None;
                            }
                        }
                        if patch.is_some_and(Frame::patch_rejected) {
                            return None;
                        }
                    }
                }
                // A group with a Pathfinder effect also takes in the effect's result, which can draw past
                // its members: Add takes the art a clip hides, Outline strokes the edges of filled paths,
                // and a placed document's file art can reach past its box.
                if effects::has_pathfinder(a) {
                    if patch.is_some_and(|f| {
                        children.iter().any(|child| child.visible && subtree_needs_three_d_bounds(symbols, child)) && f.reject_patch()
                    }) {
                        return None;
                    }
                    acc = self.pathfinder_result_bounds(symbols, a, children, acc, patch);
                    if patch.is_some_and(Frame::patch_rejected) {
                        return None;
                    }
                }
                if let Some((boxes, from)) = wide
                    && self.wide_layers_dropped == dropped
                {
                    self.keep_wide_layer_boxes(a, boxes, from, raster_ppi);
                }
                if collect_flat && !effects::render_allowance::refused() {
                    self.flat_layer_bounds =
                        Some(FlatLayerBounds { layer: Arc::downgrade(a), children: boxes.filter(|b| b.len() == children.len()).map(Arc::from) });
                }
                acc
            }
            NodeKind::Layer { children, clip: true, .. } if effects::has_pathfinder(a) && !fx::has_object_fx(a) => {
                if patch
                    .is_some_and(|f| children.iter().any(|child| child.visible && subtree_needs_three_d_bounds(symbols, child)) && f.reject_patch())
                {
                    return None;
                }
                // The clip region and every visible result object contribute to viewport bounds.
                let pad = brush_fx::pad(symbols, a);
                let shown = fx::plain_cull_bounds(symbols, a).map(|b| b.inflate(pad, pad));
                let b = self.pathfinder_result_bounds(symbols, a, children, shown, patch);
                if patch.is_some_and(Frame::patch_rejected) {
                    return None;
                }
                b
            }
            // Outline view draws the members of a clip group or clipping layer whole, past the clip
            // ([`Self::draw_content`]).
            NodeKind::Layer { children, clip: true, .. } | NodeKind::Group { children, clip: true } if outline && !fx::has_object_fx(a) => {
                let mut acc: Option<Rect> = None;
                for c in children.iter().filter(|c| c.visible) {
                    let _mode = enter_layer(c);
                    acc = craft_geom::union_opt(acc, self.bounds_with_patch(symbols, c, patch, enclosing_knockout));
                    if patch.is_some_and(Frame::patch_rejected) {
                        return None;
                    }
                }
                acc
            }
            // A 3D effect's art, measured as this renderer draws and keeps it ([`Self::fx_art`]): one
            // build for the measure and the draw. Crop Marks and Vector Halftone draw other art, and
            // an object whose 3D effect builds nothing (Revolve on a group, a solid too complex) is
            // drawn otherwise, measured as below.
            _ if measures_three_d(a)
                && let Some((b, art)) = {
                    let art = self.measured_fx_art(symbols, a);
                    self.three_d_art_bounds(symbols, &art).map(|b| (b, art))
                } =>
            {
                // Culling leaves room for brush art as for any object ([`brush_fx::cull_bounds`]);
                // the measure is made again when the brush library changes ([`Self::check_symbols`]).
                self.note_brush_library(symbols);
                let pad = brush_fx::pad(symbols, a);
                let around = self.effects_around(&art).unwrap_or_else(|| effects::outer_effects(a));
                b.map(|b| fx::with_reach_around(symbols, around, a.id, b).inflate(pad, pad))
            }
            // The fallback measures the whole subtree without going through the cached
            // child traversal above. Reject cold measurement before entering it.
            _ if patch.is_some_and(|f| {
                a.children().is_some_and(|children| children.iter().any(|child| subtree_needs_three_d_bounds(symbols, child))) && f.reject_patch()
            }) =>
            {
                return None;
            }
            _ => self
                .kept_bounds(symbols, a)
                .or_else(|| self.measured_fill_effect_bounds(symbols, a))
                .unwrap_or_else(|| self.uncached_cull_bounds(symbols, a)),
        };
        // The room left for brush art comes from the brush definitions.
        if self.brush_library.is_none() && (subtree_needs_three_d_bounds(symbols, a) || brush_fx::measures_brushes(symbols, a)) {
            self.note_brush_library(symbols);
        }
        if !effects::render_allowance::refused() {
            self.geom
                .insert(key, GeomEntry { node: a.clone(), bounds: b, path: None, raster_ppi, hairlines: None, widened: None, stamp: self.stamp });
        }
        b
    }

    /// Measure a subtree outside the geometry cache, counting any 3D art made for its members.
    fn uncached_cull_bounds(&mut self, symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        let (bounds, solids) = effects::counting_three_d_members(|| brush_fx::cull_bounds(symbols, n));
        self.stats.three_d_built += solids;
        bounds
    }

    /// Unions `acc` with every visible object in the cached Pathfinder result of `a`.
    fn pathfinder_result_bounds(
        &mut self,
        symbols: &SymbolBoxes,
        a: &Arc<Node>,
        children: &[Arc<Node>],
        mut acc: Option<Rect>,
        patch: Option<&Frame<'_>>,
    ) -> Option<Rect> {
        let items = self.live_expanded(symbols, a, true);
        let members: std::collections::HashSet<*const Node> = children.iter().map(Arc::as_ptr).collect();
        for c in items.iter().filter(|c| c.visible) {
            let _mode = enter_layer(c);
            // Members use cached bounds; generated pieces stay outside the geometry cache.
            let b = if members.contains(&Arc::as_ptr(c)) {
                self.bounds_with_patch(symbols, c, patch, self.knockout)
            } else {
                self.uncached_cull_bounds(symbols, c)
            };
            acc = craft_geom::union_opt(acc, b);
            if patch.is_some_and(Frame::patch_rejected) {
                return None;
            }
        }
        acc
    }

    /// The kept path of long path or compound path `a` ([`KeptPath`]), made, or brought up to date
    /// from the one kept for its id, when it is not `a`'s yet. `None` when `a` has none.
    fn kept_path(&mut self, a: &Arc<Node>) -> Option<&mut KeptPath> {
        if !kept_paths::kept(a) {
            return None;
        }
        let stamp = self.stamp;
        let made = match self.kept.get_mut(&a.id) {
            Some(k) if Arc::ptr_eq(&k.node, a) => true,
            Some(k) => {
                // The object the path was made from, when no longer drawn, shares the path through
                // its `geom` entry: dropping that entry lets the path change in place.
                let old = Arc::as_ptr(&k.node) as usize;
                if self.geom.get(&old).is_some_and(|e| Arc::ptr_eq(&e.node, &k.node) && e.stamp != stamp) {
                    self.geom.remove(&old);
                }
                k.update(a)
            }
            None => false,
        };
        if !made {
            let k = KeptPath::new(a, stamp)?;
            self.kept.insert(a.id, k);
        }
        let k = self.kept.get_mut(&a.id)?;
        k.stamp = stamp;
        Some(k)
    }

    /// Cull bounds of long path or compound path `a` measured from its kept path
    /// ([`Self::kept_path`]): the same as [`brush_fx::cull_bounds`]. `None` when it has no kept path
    /// or is measured another way ([`brush_fx::path_cull_bounds`]).
    fn kept_bounds(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<Option<Rect>> {
        let k = self.kept_path(a)?;
        brush_fx::path_cull_bounds(symbols, a, || {
            let b = k.geometric()?;
            let bp = k.path.clone();
            let shaped = |s: &vectorcraft_doc::StrokeLayer| {
                let tips = k.tips(s);
                s.bounds_with_tips(&bp, b, tips)
            };
            Some(a.appearance.stroked_bounds_by(b, || BezPath::clone(&bp), shaped))
        })
    }

    /// Drop the cached bounds of objects that hold a placed document or a symbol instance when a
    /// placed file has been read or let go, or the files this thread may read have changed, since
    /// the last check ([`vectorcraft_doc::placed_document::reads_state`]), along with kept live expansions
    /// of objects that hold a placed document or a symbol instance. Drop the bounds of objects
    /// that hold type, a placed document or a symbol instance when the fonts have changed
    /// ([`vectorcraft_text::layout_inputs`]): they measured the art shown before. A symbol in an opacity mask
    /// counts where a Repeat measures it ([`measures_symbol_art`]). The same rules
    /// apply to bounds kept for a pass over artboards, except that [`Self::let_go_of_pass_brush_art`]
    /// drops all of those that hold brush art. The places of the Rasterize images of type
    /// ([`crate::fx::rasterize_stage`]) and the regions that clipping paths of type clip to
    /// ([`Self::clip_of`]) are dropped when the fonts have changed, and the places of the images of
    /// symbol instances in both cases.
    pub(crate) fn check_reads_and_fonts(&mut self) {
        let reads = vectorcraft_doc::placed_document::reads_state();
        if reads != self.placed_reads {
            self.placed_reads = reads;
            self.pass_bounds.retain(|_, e| !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            self.let_go_of_pass_brush_art();
            self.pass_result_art.retain(|_, e| !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            self.geom.retain(|_, e| !crate::holds_placed_document(&e.node) && !holds_named_art(&e.node));
            self.forget_wide_layers(|n| crate::holds_placed_document(n) || holds_named_art(n));
            self.live.expanded.retain(|e| !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            // The Transform effects of a symbol instance turn about the box of its art, and those of a group
            // about the box of the placed documents and the instances in it.
            self.fx_stages.retain(|_, e| !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            self.painted_clips.clear();
        }
        let fonts = vectorcraft_text::layout_inputs();
        if fonts != self.layout_fonts {
            self.layout_fonts = fonts;
            self.pass_bounds.retain(|_, e| !crate::holds_type(&e.0) && !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            self.let_go_of_pass_brush_art();
            self.pass_result_art.retain(|_, e| !crate::holds_type(&e.0) && !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
            self.geom.retain(|_, e| !crate::holds_type(&e.node) && !crate::holds_placed_document(&e.node) && !holds_named_art(&e.node));
            self.forget_wide_layers(|n| crate::holds_type(n) || crate::holds_placed_document(n) || holds_named_art(n));
            // The region that a clipping path of type clips to is the outlines of its glyphs.
            self.clips.retain(|(node, _, _, text, _)| !text && !crate::holds_placed_document(node) && !measures_symbol_art(node));
            self.snapped_clips.clear();
            self.painted_clips.clear();
            // The places of the Rasterize image of type follow the outlines of its glyphs, and symbol
            // art and placed documents can hold type.
            self.fx_stages.retain(|_, e| !crate::holds_type(&e.0) && !crate::holds_placed_document(&e.0) && !measures_symbol_art(&e.0));
        }
    }

    /// Drop the bounds kept for a pass over artboards that hold brush art. An object names its
    /// brushes and does not hold their art, so nothing in it tells whether that art shows a placed
    /// document, type or a plug-in effect.
    fn let_go_of_pass_brush_art(&mut self) {
        self.pass_pieces.clear();
        self.pass_brushes.clear();
    }

    /// Drop the cached bounds of symbol instances, of type with inline graphics, of 3D effects with symbols
    /// on their faces, of brushed strokes and of the objects that hold them when `doc`'s symbols are not
    /// those of the document last drawn (by name and art): those bounds measured symbol art, that in brush
    /// art too ([`holds_named_art`]). They follow the symbols' 9-slice guides and natural sizes too. What
    /// was found in the documents of this frame ([`Self::doc_inputs`]) is then found again.
    /// Likewise drop those, and the ones of objects measured by a 3D effect's art and of the objects that
    /// hold them, when the brush library has changed.
    /// Also run [`Self::check_reads_and_fonts`].
    pub(crate) fn check_symbols(&mut self, doc: &Document) {
        self.check_reads_and_fonts();
        self.measure_reaches_in(&[doc]);
        if self
            .flat_layer_bounds
            .as_ref()
            .is_some_and(|bounds| !matches!(doc.layers.as_slice(), [layer] if std::ptr::eq(bounds.layer.as_ptr(), Arc::as_ptr(layer))))
        {
            self.flat_layer_bounds = None;
        }
        let same = self.symbols.len() == doc.symbols.len()
            && self.symbols.iter().zip(&doc.symbols).all(|((name, art), s)| *name == s.name && std::ptr::eq(art.as_ptr(), Arc::as_ptr(&s.art)));
        let scales = [vectorcraft_doc::SYMBOL_NINE_SLICE, vectorcraft_doc::SYMBOL_SIZES].map(|key| doc.unknown.get(key));
        let same_scales = self.symbol_scales.iter().zip(scales).all(|(was, now)| was.as_ref() == now);
        if !same_scales {
            self.symbol_scales = scales.map(Option::<&_>::cloned);
        }
        if !same || !same_scales {
            self.geom.retain(|_, e| !holds_named_art(&e.node));
            self.fx_stages.retain(|_, e| !measures_symbol_art(&e.0));
            self.forget_wide_layers(holds_named_art);
            // The copies of a repeat are placed by the size of the symbol art in them, and the outline of
            // placed images holds the inline graphics of the type in them.
            self.clips.retain(|(node, ..)| !measures_symbol_art(node));
            self.snapped_clips.retain(|(node, ..)| node.upgrade().is_some_and(|n| !measures_symbol_art(&n)));
            // An image on white is as large as the brush art in it.
            self.painted_clips.retain(|(node, ..)| node.upgrade().is_some_and(|n| !holds_named_art(&n)));
            // Between frames, `doc` may be the document of the last frame, edited in place: what 3D art
            // reads from it is looked up again.
            for ((_, address), _) in self.doc_inputs.iter_mut().flatten() {
                *address = 0;
            }
            self.symbols = doc.symbols.iter().map(|s| (s.name.clone(), Arc::downgrade(&s.art))).collect();
        }
        // Brushed strokes are measured by their brush definitions, 3D art with the art its brushed
        // strokes draw ([`Self::bounds_of`]), and the reach of a brushed stroke with the strokes in its
        // brush ([`Self::hairlines_of`]). Without such bounds, nothing is checked.
        if let Some(was) = self.brush_library
            && self.brushes.library_key_now(doc, self.stamp) != was
        {
            let brushed = |n: &Node| holds_measured_three_d(n) || holds_type_path_three_d(n) || holds_named_art(n);
            self.geom.retain(|_, e| !brushed(&e.node));
            self.painted_clips.retain(|(node, ..)| node.upgrade().is_some_and(|n| !brushed(&n)));
            self.forget_wide_layers(brushed);
            self.brush_library = None;
        }
    }

    /// Keep the key of the brush library that something measured with `symbols` depends on, for
    /// [`Self::check_symbols`] to compare. The library of a placed file drawn in a frame of another
    /// document is left out: it does not change while the file's art stays the same, and it is not
    /// the library that the next frame is checked with.
    fn note_brush_library(&mut self, symbols: &SymbolBoxes) {
        let doc = symbols.document();
        if self.brush_library.is_some() || crate::placed_document::is_inside() && !self.measures_in(doc) {
            return;
        }
        self.brush_library = Some(self.brushes.library_key_now(doc, self.stamp));
    }

    /// How frame `f` draws art ([`LayerMode`]).
    pub(crate) fn layer_mode(&self, f: &Frame) -> LayerMode {
        LayerMode { options: f.opts.dim_templates && !f.opts.skip_templates, outline: f.opts.outline, images: self.shows_outline_images(f) }
    }

    /// Draw and measure art in frame `f`'s mode ([`Self::layer_mode`]) until the guard returned is
    /// dropped: placed documents' art ([`vectorcraft_doc::PlacedDocument::art`]) is their box
    /// crossed from corner to corner in Outline mode without Document Setup → Show Images in
    /// Outline Mode ([`Self::crosses_placed`]), else their file's art.
    pub(crate) fn cross_placed(&self, f: &Frame) -> InMode {
        self.layer_mode(f).enter()
    }

    /// When the stroke trimming key changed since the last check
    /// ([`effects::stroke::trim_key`]), drop every cached outline and piece of
    /// geometry or art that can hold one: stroke outlines and gradient slices, effect geometry and
    /// art, bounds, clipping regions, measured art, placed document art, live object evaluations,
    /// cached type pixels, and the rasters of raster effects.
    pub(crate) fn check_trim_lobes(&mut self) {
        let key = effects::stroke::trim_key();
        if key == self.trim_key {
            return;
        }
        self.trim_key = key;
        self.strokes.clear();
        self.moved_strokes.clear();
        self.char_strokes.clear();
        self.effect_strokes.clear();
        self.clear_drawn_pixels();
        self.stroke_slices.clear();
        self.moved_slices.clear();
        self.geom.clear();
        self.forget_wide_layers(|_| true);
        self.fx_geom.clear();
        self.fx_stages.clear();
        self.fx_reach.clear();
        self.fx_arts.clear();
        self.clips.clear();
        self.snapped_clips.clear();
        self.painted_clips.clear();
        self.letters_grids.clear();
        self.clip_paints.clear();
        self.placed_arts.clear();
        self.live.clear();
        self.shown_bounds.clear();
        self.let_go_of_measured();
    }

    /// Clear cached shadows, raster effects and type edge rasters. The source geometry stays.
    pub(crate) fn clear_drawn_pixels(&mut self) {
        self.shadows.clear();
        self.shadows_kept = 0;
        self.pixel_fx.clear();
        self.type_edges.clear();
    }

    /// When a plug-in has been installed or removed since the last check
    /// ([`effects::plugin_revision`]), drop what the caches keep from plug-in effects: the effect
    /// geometry of paths with a plug-in effect, the cull bounds of objects that have one or hold one,
    /// of objects measured by symbol or brush art ([`holds_named_art`]) and placed documents and of the
    /// objects that hold them, the regions of clipping paths that
    /// have one or hold one, and the art drawn for the effects of
    /// objects that have a plug-in effect or hold one. Rasters of raster effects and evaluations of live objects hold
    /// the revision in their keys when what they draw has a plug-in effect (`fx::Inputs`,
    /// `live::resources_key`). Bounds kept for a pass over artboards are dropped for objects that
    /// hold a plug-in effect, symbol or brush art or a placed document, and all the brush art kept for
    /// it is dropped ([`Self::let_go_of_pass_brush_art`]).
    ///
    /// The same caches are dropped when a live-effect plug-in that paints its pieces is installed
    /// and the names of `doc`'s swatches or patterns have changed since the last check: whether its
    /// pieces are used depends on those names. Before that, [`Self::check_trim_lobes`] runs.
    pub(crate) fn check_plugins(&mut self, doc: &Document) {
        self.check_trim_lobes();
        let revision = effects::plugin_revision();
        let mut stale = false;
        if revision != self.plugin_revision {
            self.plugin_revision = revision;
            self.painting_plugins = effects::any_plugin_paints_output();
            stale = true;
        }
        if self.painting_plugins {
            let names = fx::paint_names(doc);
            stale |= names != self.paint_names;
            self.paint_names = names;
        }
        if stale {
            // The art of symbols, brushes and placed documents can hold a plug-in effect.
            let measures = |n: &Node| holds_plugin_effect(n) || holds_named_art(n) || crate::holds_placed_document(n);
            self.pass_bounds.retain(|_, e| !measures(&e.0));
            self.let_go_of_pass_brush_art();
            self.pass_result_art.retain(|_, e| !holds_plugin_effect(&e.0) && !measures_symbol_art(&e.0) && !crate::holds_placed_document(&e.0));
            self.fx_geom.retain(|e| !effects::has_plugin_effect(&e.node));
            // The members of a group, symbol art and placed documents can hold a plug-in effect.
            self.fx_stages.retain(|_, e| !holds_plugin_effect(&e.0) && !holds_instance(&e.0) && !crate::holds_placed_document(&e.0));
            self.fx_reach.retain(|_, e| !holds_plugin_effect(&e.group));
            self.shown_bounds.retain(|_, e| e.0.upgrade().is_some_and(|n| !measures(&n)));
            self.geom.retain(|_, e| !measures(&e.node));
            self.forget_wide_layers(measures);
            // The art of a group holds what its members' plug-in effects draw.
            self.fx_arts.retain(|(node, ..)| !holds_plugin_effect(node));
            // A clipping path's plug-in effects shape the region it clips to.
            self.clips.retain(|(node, ..)| !holds_plugin_effect(node));
            self.snapped_clips.retain(|(node, ..)| node.upgrade().is_some_and(|n| !holds_plugin_effect(&n)));
            // The symbol art in the region can hold a plug-in effect.
            self.painted_clips.clear();
            self.letters_grids.retain(|(node, _)| node.upgrade().is_some_and(|n| !holds_plugin_effect(&n)));
        }
    }

    /// The region that the clipping path `a` of a clip group clips to in frame `f`: its type clips
    /// where the frame draws it.
    pub(super) fn frame_clip_of(&mut self, f: &Frame, a: &Arc<Node>) -> Option<Arc<(BezPath, FillRule)>> {
        let frame = (f.view, f.opts.anti_alias);
        if matches!(a.kind, NodeKind::Text(_)) && !a.appearance.effects.is_empty() && !effects::draws_type_live(a) {
            if let Some(region) = self.placed_clip_of(f, a) {
                return Some(region);
            }
            let image = self.clip_image_grid(f, a);
            self.keep_letters_grid(a, frame, image);
            return self.clip_on_grid(f.doc, a, image);
        }
        // Without Type anti-aliasing, only members with an image of their own can have type on whole pixels.
        let snaps = frame.1 == AntiAlias::Type || !self.letters_grids.is_empty();
        self.clip_on_grid(f.doc, a, snaps.then_some(frame))
    }

    /// The region that type `a`, a clipping path, clips to in frame `f` where Transform effects place
    /// the image of its Rasterize effect: the letters on the whole pixels of the image of its fills, or
    /// of its strokes when it has no fill, in each of those places. `None` when no Transform effect
    /// places an image of `a`, and when the image does not put its letters on whole pixels.
    fn placed_clip_of(&mut self, f: &Frame, a: &Arc<Node>) -> Option<Arc<(BezPath, FillRule)>> {
        if f.opts.outline || !effects::outlines_type(a) {
            return None;
        }
        let paint = self.clip_letters_paint(f, a)?;
        let (stage, maps) = self.placed_type(f, &paint)?;
        let placed = self.placed_type_grids(f, &stage, &maps)?;
        if placed.iter().all(|(grid, _)| grid.1 != AntiAlias::Type) {
            return None;
        }
        let grids: MemberGrids = placed.iter().map(|(grid, _)| (art_in_type_grid(&stage, grid.0), *grid)).collect();
        let key = art_in_view(a, f.view);
        if let Some((node, region, fallback, inlines, _, drawn)) = self.snapped_clips.get(&key, self.stamp)
            && std::ptr::eq(node.as_ptr(), Arc::as_ptr(a))
            && inlines.hold_in(f.doc)
            && *drawn == grids
        {
            if *fallback {
                effects::stroke::note_lobe_fallback();
            }
            return region.clone();
        }
        let inlines = InlineSizes::of(f.doc, a);
        let (region, fallback) = effects::stroke::with_lobe_fallback(|| {
            let mut placements = effects::OutlinePlacements::default();
            let mut outlines = Vec::with_capacity(placed.len());
            for (grid, maps) in &placed {
                let letters = self.clip_on_grid(f.doc, &stage, Some(*grid))?;
                outlines.push(placements.place(&letters, maps));
            }
            fx::united(&stage, &outlines).map(Arc::new)
        });
        let path = region.as_ref().map_or(0, |r| lru::path_bytes(&r.0));
        let members = grids.capacity() * size_of::<(ArtInTypeGrid, (Affine, AntiAlias))>();
        let bytes = size_of_val(&key) + size_of::<(SnappedClipEntry, Node)>() + path + inlines.bytes() + members;
        self.snapped_clips.insert(key, (Arc::downgrade(a), region.clone(), fallback, inlines, AntiAlias::Type, grids), bytes, self.stamp);
        region
    }

    /// The view and edge smoothing that the image of a Rasterize effect of `a`, type that is a clipping
    /// path, draws its letters with in frame `f`: the image of its fills, or of its strokes when it has no
    /// fill ([`Self::clip_paint_of`]). `None` when no image draws them, when effects draw them as
    /// outlines, and when Transform effects place the image ([`Self::placed_clip_of`]).
    fn clip_image_grid(&mut self, f: &Frame, a: &Arc<Node>) -> Option<(Affine, AntiAlias)> {
        if f.opts.outline || effects::outlines_type(a) {
            return None;
        }
        let paint = self.clip_letters_paint(f, a)?;
        self.type_image_grid(f, &paint)
    }

    /// Cached region a clip group's clipping path `a` of `doc` clips to ([`effects::clip_outline`]):
    /// outlining text and uniting shapes is too slow to repeat every frame. Type is laid out around
    /// the art that its inline graphics have in `doc`, as it is drawn
    /// ([`Document::inline_resolved`]).
    pub(crate) fn clip_of(&mut self, doc: &Document, a: &Arc<Node>) -> Option<Arc<(BezPath, FillRule)>> {
        self.clip_on_grid(doc, a, None)
    }

    /// The kept region of a clipping path or of art that effects are drawn around. If `grid` is set,
    /// live type clips where a drawing with that view and edge smoothing puts its glyphs
    /// ([`Self::drawn_clip_of`]).
    pub(crate) fn clip_on_grid(&mut self, doc: &Document, a: &Arc<Node>, grid: Option<(Affine, AntiAlias)>) -> Option<Arc<(BezPath, FillRule)>> {
        let key = Arc::as_ptr(a) as usize;
        if let Some((node, region, fallback, text, inlines)) = self.clips.get(&key, self.stamp)
            && Arc::ptr_eq(node, a)
        {
            if let Some(grid) = grid
                && *text
            {
                return self.drawn_clip_of(doc, a, grid);
            }
            if inlines.hold_in(doc) {
                if *fallback {
                    effects::stroke::note_lobe_fallback();
                }
                return region.clone();
            }
        }
        let text = crate::holds_type(a);
        if let Some(grid) = grid
            && text
        {
            return self.drawn_clip_of(doc, a, grid);
        }
        let inlines = InlineSizes::of(doc, a);
        let art = resolved_art(doc, a, &inlines);
        let art = art.as_deref().unwrap_or(a);
        let (region, fallback) = effects::stroke::with_lobe_fallback(|| effects::clip_outline_for_output(art).map(Arc::new));
        let bytes = size_of::<ClipEntry>() + region.as_ref().map_or(0, |r| lru::path_bytes(&r.0)) + inlines.bytes();
        self.clips.insert(key, (a.clone(), region.clone(), fallback, text, inlines), bytes, self.stamp);
        region
    }

    /// [`Self::clip_of`] for art `a` with type, drawn with the view and edge smoothing `grid`: its live
    /// type clips where that drawing puts the glyphs, on whole pixels with [`AntiAlias::Type`], also in
    /// members that rasters or Rasterize images of their own draw on other pixels
    /// ([`Self::keep_letters_grid`]).
    fn drawn_clip_of(&mut self, doc: &Document, a: &Arc<Node>, grid: (Affine, AntiAlias)) -> Option<Arc<(BezPath, FillRule)>> {
        let mut found = FoundGrids::default();
        self.find_member_grids(a, grid.0, &mut found);
        let grids = found.grids;
        if grid.1 != AntiAlias::Type && !grids.values().any(|(_, anti_alias)| *anti_alias == AntiAlias::Type) {
            return self.clip_of(doc, a);
        }
        let key = art_in_view(a, grid.0);
        if let Some((node, region, fallback, inlines, anti_alias, drawn)) = self.snapped_clips.get(&key, self.stamp)
            && std::ptr::eq(node.as_ptr(), Arc::as_ptr(a))
            && inlines.hold_in(doc)
            && *anti_alias == grid.1
            && *drawn == grids
        {
            if *fallback {
                effects::stroke::note_lobe_fallback();
            }
            return region.clone();
        }
        let inlines = InlineSizes::of(doc, a);
        let art = resolved_art(doc, a, &inlines);
        let art = art.as_deref().unwrap_or(a);
        // Type with a Rasterize effect comes here with the grid of its image ([`Self::frame_clip_of`]).
        let live = effects::draws_type_live(art) || matches!(art.kind, NodeKind::Text(_)) && !effects::outlines_type(art);
        let symbols = doc.symbol_boxes();
        let mut snap = Snapping::new(&symbols, Some(&grids));
        let snapped = if live { self.snapped_type(&mut snap, (art, a), grid).filter(|_| snap.left.is_some()) } else { None };
        let (region, fallback) = effects::stroke::with_lobe_fallback(|| match &snapped {
            Some(snapped) => effects::clip_outline_for_output(snapped).map(Arc::new),
            None => self.clip_of(doc, a),
        });
        let path = region.as_ref().map_or(0, |r| lru::path_bytes(&r.0));
        let members = grids.capacity() * size_of::<(ArtInTypeGrid, (Affine, AntiAlias))>();
        let bytes = size_of_val(&key) + size_of::<(SnappedClipEntry, Node)>() + path + inlines.bytes() + members;
        self.snapped_clips.insert(key, (Arc::downgrade(a), region.clone(), fallback, inlines, grid.1, grids), bytes, self.stamp);
        region
    }

    /// The region of all that type `a` paints as its outlines on whole pixels in a drawing with the view
    /// and edge smoothing `grid` ([`Self::type_rows_on_pixels`]): the letters, bars, frame and inline
    /// graphics. `None` when the drawing does not put them there. It is kept for type without inline
    /// graphics, whose symbols can change while `a` does not.
    pub(crate) fn type_rows_region(&mut self, doc: &Document, a: &Arc<Node>, grid: (Affine, AntiAlias)) -> Option<Arc<(BezPath, FillRule)>> {
        if !fx::snaps_type_rows(a, grid) {
            return None;
        }
        let key = art_in_view(a, grid.0);
        // The grid of `a` itself, which the region of its letters alone does not have
        // ([`Self::drawn_clip_of`]).
        let grids = MemberGrids::from([(art_in_type_grid(a, grid.0), grid)]);
        if let Some((node, region, fallback, _, _, drawn)) = self.snapped_clips.get(&key, self.stamp)
            && std::ptr::eq(node.as_ptr(), Arc::as_ptr(a))
            && *drawn == grids
        {
            if *fallback {
                effects::stroke::note_lobe_fallback();
            }
            return region.clone();
        }
        let (region, fallback) = effects::stroke::with_lobe_fallback(|| {
            let art = self.type_rows_on_pixels(&doc.symbol_boxes(), a, grid)?;
            self.clip_of(doc, &art)
        });
        let inlines = InlineSizes::of(doc, a);
        if inlines.is_empty() {
            let path = region.as_ref().map_or(0, |r| lru::path_bytes(&r.0));
            let members = grids.capacity() * size_of::<(ArtInTypeGrid, (Affine, AntiAlias))>();
            let bytes = size_of_val(&key) + size_of::<(SnappedClipEntry, Node)>() + path + members;
            self.snapped_clips.insert(key, (Arc::downgrade(a), region.clone(), fallback, inlines, grid.1, grids), bytes, self.stamp);
        }
        region
    }

    /// `art` with its live type, at any depth of its groups, layers, blends, repeats and intertwines, as
    /// the glyph outlines that a drawing with the view and edge smoothing `grid` fills when it puts type
    /// on whole pixels ([`text_snap`]). `None` when no glyph of it moves. Of a clip group, only the
    /// clipping path changes, whether it is shown or hidden, since that is what the group clips to. The
    /// inline graphics of the type have their bounds resolved, as they need not be in `source`, the art
    /// that is drawn. A member in [`Snapping::grids`] takes its view and edge smoothing from there, also
    /// one that its own Rasterize effect draws. With [`Snapping::painted`], all that the art paints is in
    /// it, outside its clipping paths ([`Self::painted_object`]).
    pub(super) fn snapped_type(&mut self, snap: &mut Snapping, (art, source): (&Node, &Arc<Node>), grid: (Affine, AntiAlias)) -> Option<Node> {
        if snap.painted && snap.slice_cells.is_some_and(|cells| cells.contains(&Arc::as_ptr(source))) {
            return self.slice_cell_shape(snap, (art, source), grid);
        }
        if snap.painted
            && let Some(shape) = self.painted_object(snap, (art, source), grid)
        {
            return Some(shape);
        }
        if let NodeKind::Text(t) = &art.kind {
            let outline = snapped_outline(t, text_snap(grid, t)?)?;
            let mut glyphs = Node::path(art.id, PathData::from_bezpath(&outline), Appearance::default());
            glyphs.visible = art.visible;
            glyphs.set_clipping_path(art.is_clipping_path());
            return Some(glyphs);
        }
        if draws_copies(art) {
            return self.snapped_copies(snap, source, grid);
        }
        let mut snapped: Option<Node> = None;
        let clip = art.clipping_path_index();
        let cuts = effects::cuts_members(art);
        for ((i, c), (_, drawn)) in shaping_members(art).zip(shaping_members(source)) {
            let (painted, cut) = (snap.painted, snap.cut);
            snap.painted = painted && clip != Some(i);
            snap.cut = cut || cuts;
            let member = self.snapped_part(snap, (c, drawn), grid, clip == Some(i));
            (snap.painted, snap.cut) = (painted, cut);
            if let Some(mut member) = member
                && let Some(slot) = snapped.get_or_insert_with(|| art.clone()).children_mut().and_then(|members| members.get_mut(i))
            {
                member.take_shape_mode(c);
                *slot = Arc::new(member);
            }
        }
        snapped
    }

    /// [`Self::snapped_type`] of member `art` on its own grid when it has one. For output, text whose
    /// Rasterize image is moved or copied uses the outline in each place the image is drawn. A text
    /// clipping path takes its grid from the paint that draws its letters. With [`Snapping::painted`], a
    /// member that its effects draw as an image on white is the box of that image. A member with Crop
    /// Marks is the object inside them ([`Self::snapped_in_marks`]).
    pub(super) fn snapped_part(
        &mut self,
        snap: &mut Snapping,
        (art, source): (&Node, &Arc<Node>),
        grid: (Affine, AntiAlias),
        clip: bool,
    ) -> Option<Node> {
        if let Some(image) = self.white_image(snap, art) {
            return Some(image);
        }
        let placed = self.placed_letters(snap, (art, source), clip);
        if let Some(letters) = placed.or_else(|| self.placed_in_symbol(snap, (art, source), grid, clip)) {
            return Some(letters);
        }
        if !clip && effects::has_outer_crop_marks(art) {
            return self.snapped_in_marks(snap, (art, source), grid);
        }
        let live = effects::draws_type_live(art);
        let paint;
        let image = if snap.grids.is_none() && clip && !live && matches!(art.kind, NodeKind::Text(_)) {
            let parts = source.clip_paint();
            paint = parts.fill.or(parts.stroke);
            paint.as_ref()
        } else {
            Some(art)
        };
        if snap.grids.is_none()
            && snap.frame.is_none()
            && let Some(outline) = image.and_then(|n| fx::placed_type_outline_on_pixels(snap.symbols, n, grid, clip || !snap.painted))
        {
            return Some(outline_node(art, outline));
        }
        if let Some(outline) = self.reshaped_member(snap, art) {
            return Some(outline);
        }
        let own = match snap.grids {
            Some(grids) => grids.get(&art_in_type_grid(source, grid.0)).copied(),
            None if live || effects::outlines_type(art) => None,
            None => image.and_then(|n| match snap.frame {
                Some(f) => self.image_grid_within(f, n, grid),
                None => fx::own_image_grid(snap.symbols, n),
            }),
        };
        let grid = match own {
            Some(own) => own,
            None if live => grid,
            // The type stays where it is, and what is painted beside it is added.
            None if snap.painted && !effects::outlines_type(art) => (grid.0, AntiAlias::None),
            None => return None,
        };
        self.snapped_type(snap, (art, source), grid)
    }

    /// [`Self::snapped_part`] of the object that member `art` draws inside its Crop Marks, without the
    /// marks: its type is drawn as that of an object without them.
    fn snapped_in_marks(&mut self, snap: &mut Snapping, (art, source): (&Node, &Arc<Node>), grid: (Affine, AntiAlias)) -> Option<Node> {
        let object = self.kept_in_marks(source).unwrap_or_else(|| Arc::new(effects::without_outer_crop_marks(source)));
        if effects::has_outer_crop_marks(&object) {
            return None;
        }
        let resolved = snap.symbols.document().inline_resolved_art(&object);
        let mut shape = self.snapped_part(snap, (resolved.as_ref().unwrap_or(&object), &object), grid, false)?;
        shape.visible = art.visible;
        Some(shape)
    }

    /// The object that `a` was last drawn as inside its Crop Marks ([`effects::crop_marks_art`]), when
    /// that art is still kept. The grids of its type are kept under this object.
    fn kept_in_marks(&mut self, a: &Arc<Node>) -> Option<Arc<Node>> {
        if !effects::has_outer_crop_marks(a) {
            return None;
        }
        let (node, art, ..) = self.fx_arts.get(&(Arc::as_ptr(a) as usize), self.stamp)?;
        let object = art.children()?.first()?;
        (Arc::ptr_eq(node, a) && object.id == a.id && !effects::has_outer_crop_marks(object)).then(|| Arc::clone(object))
    }

    /// [`Self::snapped_type`] of blend, repeat or intertwine `a`: a group of the objects it draws
    /// ([`Self::live_expanded`]). `None` too when it draws none, as past the limits of an evaluation, or
    /// more than [`Snapping::left`].
    fn snapped_copies(&mut self, snap: &mut Snapping, a: &Arc<Node>, grid: (Affine, AntiAlias)) -> Option<Node> {
        if snap.left.is_none() || !(crate::holds_type(a) || snap.painted && (holds_instance(a) || holds_white_image(a))) {
            return None;
        }
        let doc = snap.symbols.document();
        let copies = self.live_expanded(snap.symbols, a, true);
        for copy in copies.iter() {
            snap.left = snap.left.and_then(|left| left.checked_sub(copy.count()));
        }
        let mut moved = false;
        let mut members = Vec::with_capacity(copies.len());
        for copy in copies.iter() {
            snap.left?;
            let resolved = doc.inline_resolved_art(copy);
            let art = resolved.as_ref().unwrap_or(copy);
            let snapped = if art.visible { self.snapped_part(snap, (art, copy), grid, false) } else { None };
            moved |= snapped.is_some();
            members.push(snapped.map_or_else(|| Arc::clone(art), Arc::new));
        }
        let mut group = Node::group(a.id, members);
        group.visible = a.visible;
        group.set_clipping_path(a.is_clipping_path());
        moved.then_some(group)
    }

    /// `art`, which an image draws with the view and edge smoothing `grid`, with its live type as the
    /// glyph outlines on the image's whole pixels ([`Self::snapped_type`]). `None` when no glyph of it
    /// moves.
    pub(crate) fn type_on_pixels(&mut self, symbols: &SymbolBoxes, art: &Arc<Node>, grid: (Affine, AntiAlias)) -> Option<Node> {
        if effects::outlines_type(art) {
            return None;
        }
        let resolved = symbols.document().inline_resolved_art(art);
        let mut snap = Snapping::new(symbols, None);
        self.snapped_type(&mut snap, (resolved.as_ref().unwrap_or(art), art), grid).filter(|_| snap.left.is_some())
    }

    /// Keeps the view and edge smoothing `drawn` that the last raster of `a` drew its type with while
    /// `a` was drawn with those in `frame`, for the effects of the groups around it
    /// ([`Self::drawn_clip_of`]). The lookup uses the linear coefficients and fractional translation
    /// of `frame`'s view, so a cropped offscreen with a whole-pixel offset shares the enclosing view's
    /// key. Nothing is kept when the two grids are the same and `a` has no Rasterize effect. When neither
    /// puts type on whole pixels, `drawn` is kept only beside other grids, as one of them can be that of
    /// a member of `a`.
    pub(crate) fn keep_letters_grid(&mut self, a: &Arc<Node>, frame: (Affine, AntiAlias), drawn: Option<(Affine, AntiAlias)>) {
        let key = art_in_type_grid(a, frame.0);
        let snaps = |grid: &(Affine, AntiAlias)| grid.1 == AntiAlias::Type || frame.1 == AntiAlias::Type || !self.letters_grids.is_empty();
        match drawn.filter(|grid| (*grid != frame || !effects::draws_type_live(a)) && snaps(grid)) {
            Some(grid) if crate::holds_type(a) => {
                let bytes = size_of_val(&key) + size_of::<(std::sync::Weak<Node>, (Affine, AntiAlias), Node)>();
                self.letters_grids.insert(key, (Arc::downgrade(a), grid), bytes, self.stamp);
            }
            _ => self.letters_grids.remove(&key),
        }
    }

    /// Marks those that [`Self::keep_letters_grid`] kept for the members of `n`, at any depth, as used in
    /// this frame, while the unused ones are dropped, and with them the art whose objects have those grids:
    /// the objects inside Crop Marks and those of blends, repeats and intertwines. A frame that draws `n`
    /// from its kept raster, made through `view`, doesn't draw the members, and nothing works out their
    /// grids again once they are gone.
    pub(crate) fn keep_member_grids(&mut self, n: &Arc<Node>, view: Affine) {
        if self.letters_grids.crowded() || self.fx_arts.crowded() || self.live.expanded.crowded() {
            self.find_member_grids(n, view, &mut FoundGrids::default());
        }
    }

    /// Adds to `found` those that [`Self::keep_letters_grid`] kept for the members of `n`, at any depth,
    /// while `n` was drawn through `view`. The members of a blend, repeat or intertwine with type are the
    /// objects it was drawn with, when they are still kept. With [`FoundGrids::frame`], the type whose Rasterize
    /// image Transform effects place is added too ([`Self::find_placed_type`]).
    pub(super) fn find_member_grids(&mut self, n: &Arc<Node>, view: Affine, found: &mut FoundGrids) {
        if self.letters_grids.is_empty() && found.frame.is_none() {
            return;
        }
        if draws_copies(n) {
            if !crate::holds_type(n) {
                return;
            }
            for copy in self.kept_copies(n).iter().flat_map(|copies| copies.iter()).filter(|copy| copy.visible) {
                self.find_grid_of(copy, view, found, false);
            }
            return;
        }
        let clip = n.clipping_path_index();
        for (i, c) in shaping_members(n) {
            self.find_grid_of(c, view, found, clip == Some(i));
        }
    }

    /// [`Self::find_member_grids`] of the group around `c`, for `c` and its members. `clip` says whether
    /// `c` is the clipping path of that group.
    fn find_grid_of(&mut self, c: &Arc<Node>, view: Affine, found: &mut FoundGrids, clip: bool) {
        if self.find_placed_type(c, view, found, clip) {
            return;
        }
        if !clip
            && effects::has_outer_crop_marks(c)
            && crate::holds_type(c)
            && let Some(object) = self.kept_in_marks(c)
        {
            self.find_grid_of(&object, view, found, false);
            return;
        }
        let (mut inner, around) = (view, found.anti_alias);
        if !c.appearance.effects.is_empty() && !effects::outlines_type(c) {
            let key = art_in_type_grid(c, view);
            if let Some((_, grid)) = self.letters_grids.get(&key, self.stamp) {
                found.grids.insert(key, *grid);
                inner = grid.0;
                found.anti_alias = Some(grid.1);
            }
        }
        self.find_member_grids(c, inner, found);
        found.anti_alias = around;
    }

    /// The fill of a clipping path, or its stroke when it has no fill.
    pub(super) fn clip_letters_paint(&mut self, f: &Frame, a: &Arc<Node>) -> Option<Arc<Node>> {
        let (_, fill, stroke) = self.clip_paint_of(f, a);
        fill.or(stroke)
    }

    /// Cached background, fills and strokes of clipping path `a` ([`Node::clip_paint`]): the parts keep their
    /// allocations between frames, so their own geometry stays cached. In Separations Preview, a type
    /// path with a 3D effect has its own colors, which frame `f` separates once the 3D art is made.
    fn clip_paint_of(&mut self, f: &Frame, a: &Arc<Node>) -> ClipPaintParts {
        let key = Arc::as_ptr(a) as usize;
        if let Some((node, background, fill, stroke)) = self.clip_paints.get(&key, self.stamp)
            && Arc::ptr_eq(node, a)
        {
            return (background.clone(), fill.clone(), stroke.clone());
        }
        let paint = a.clip_paint();
        let (mut background, fill, stroke) = (paint.background.map(Arc::new), paint.fill.map(Arc::new), paint.stroke.map(Arc::new));
        if let Some(part) = &mut background
            && self.separates_art(f, part, false)
        {
            crate::proof::take_kept_colors(Arc::make_mut(part));
        }
        let bytes =
            size_of::<ClipPaintEntry>() + [&background, &fill, &stroke].iter().filter_map(|p| p.as_deref()).map(lru::node_bytes).sum::<usize>();
        self.clip_paints.insert(key, (a.clone(), background.clone(), fill.clone(), stroke.clone()), bytes, self.stamp);
        (background, fill, stroke)
    }

    /// The parts of clipping path `clip` ([`Self::clip_paint_of`]) that frame `f` draws: in
    /// Separations Preview, a part drawn through 3D art has its own colors until that art is made.
    fn clip_parts(&mut self, f: &Frame, clip: &Arc<Node>) -> ClipPaintParts {
        let (mut background, mut fill, mut stroke) = self.clip_paint_of(f, clip);
        if self.separates_art(f, clip, true) {
            // The parts of a clipping path in its own colors: those without a 3D effect of their own
            // separate here.
            for part in [&mut background, &mut fill, &mut stroke].into_iter().flatten() {
                if let Some(made) = self.separated_arts(f, f.doc, std::slice::from_ref(part), true).0.pop() {
                    *part = made;
                }
            }
        }
        (background, fill, stroke)
    }

    /// Whether blending inside clip group or clipping layer `n`, drawn in frame `f`, reaches the frame
    /// or type path that its clipping path paints behind the clip
    /// ([`vectorcraft_doc::node::ClipPaint::background`]).
    pub(crate) fn blends_over_frame(&mut self, f: &Frame, n: &Node) -> bool {
        n.clipping_path().is_some_and(|clip| self.clip_paint_of(f, clip).0.is_some()) && self.blends_through(f.symbols, n)
    }

    /// Cached BezPath of a path or compound path node (its bounds cached with it, see
    /// [`Self::bounds_of`]).
    fn path_of(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<Arc<BezPath>> {
        let key = Arc::as_ptr(a) as usize;
        if let Some(e) = self.geom.get(&key)
            && Arc::ptr_eq(&e.node, a)
            && let Some(p) = &e.path
        {
            return Some(p.clone());
        }
        let p = match self.kept_path(a) {
            Some(k) => k.path.clone(),
            None => Arc::new(a.stroke_path()?),
        };
        let bounds = self.bounds_of(symbols, a);
        if effects::render_allowance::refused() {
            return Some(p);
        }
        let (path, raster_ppi) = (Some(p.clone()), raster_ppi_bits(symbols));
        // The reaches measured with the bounds stay with them.
        let (hairlines, widened) = self
            .geom
            .get(&key)
            .filter(|e| Arc::ptr_eq(&e.node, a) && e.raster_ppi == raster_ppi && e.bounds == bounds)
            .map_or((None, None), |e| (e.hairlines, e.widened));
        self.geom.insert(key, GeomEntry { node: a.clone(), bounds, path, raster_ppi, hairlines, widened, stamp: self.stamp });
        Some(p)
    }

    /// The cached path of path or compound path `n` ([`Self::path_of`]) when the frame is in
    /// Outline view and `n` is `fx_owner`, else `None`.
    fn outline_path(&mut self, f: &Frame, n: &Node) -> Option<Arc<BezPath>> {
        if !f.opts.outline {
            return None;
        }
        self.owner_path(f, n)
    }

    /// The cached path of path or compound path `n` ([`Self::path_of`]) when `n` is `fx_owner`,
    /// else `None`.
    fn owner_path(&mut self, f: &Frame, n: &Node) -> Option<Arc<BezPath>> {
        let owner = self.fx_owner.as_ref().filter(|o| std::ptr::eq(&***o, n)).cloned()?;
        self.path_of(f.symbols, &owner)
    }

    /// Whether `a` is left out of this frame: hidden, a skipped template or guide, the instance a
    /// symbol is edited from, or culled.
    fn skipped(&mut self, f: &Frame, a: &Arc<Node>) -> bool {
        if crate::node_checks::left_out(f.opts, f.doc, a) {
            return true;
        }
        // A layer is measured in the mode its Layer Options draw it in ([`Self::draw_node`]).
        let _mode = self.layer_mode(f).inside(a).map(LayerMode::enter);
        let bounds = self.frame_bounds_of(f, a);
        if f.patch_rejected() {
            return true;
        }
        match bounds {
            Some(b) => {
                let culled = !self.in_view(f, a, b) || self.too_small(f, a, b);
                self.stats.culled += culled as usize;
                culled
            }
            None => !a.is_container(),
        }
    }

    pub(crate) fn draw_arc(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        // Outline view draws an object's paths without its effects. An object left out is not copied.
        if !crate::node_checks::left_out(f.opts, f.doc, a)
            && let Some(plain) = self.plain_in(self.outline_for(f, a), a)
        {
            return self.draw_arc(ctx, f, &plain);
        }
        if self.adds_nothing_strictly(f, a) {
            return;
        }
        if f.patch_rejected() || self.layer_is_full() || self.skipped(f, a) || self.past_made_art(f, a) {
            return;
        }
        self.render_queued(ctx);
        // An image masked by one white shape painted straight into the shape, as an image in a
        // clip group is (envelopes with Preserve Shape Using Transparency cut distorted images into
        // many such pieces).
        if let Some(m) = a.extras().mask.as_deref()
            && !f.opts.outline
            && !self.is_shape(a)
            && let NodeKind::Image(im) = &a.kind
            && !a.is_distorted_image()
            && white_shape_mask(m)
            && let Some(region) = self.clip_of(f.doc, &m.art)
            && shape_masked_image(a, im, (!self.in_warp_run).then_some(&region.0))
        {
            effects::stroke::note_baked_lobe_fallback(a);
            self.draw_image_in(ctx, f, &f.doc.shown_image(a, im), Some(&region), images::frame_image_tint(f, a), a.extras());
            self.stats.drawn += 1;
            return;
        }
        if self.draw_masked_arc(ctx, f, a, false) {
            return;
        }
        self.draw_arc_body(ctx, f, a);
    }

    /// Whether `a` is at 0% opacity, where it adds nothing, in a render that requires complete outlines
    /// or whole effects: what `a` can't draw in full does not count then. In a knockout group it still
    /// removes the art below it.
    fn adds_nothing_strictly(&self, f: &Frame, a: &Node) -> bool {
        let strict = effects::requires_complete_outlines() || effects::requires_whole_effects();
        strict && !f.opts.outline && !self.knockout && self.object_composite(f, a).0 <= 0.0
    }

    /// Whether clip group or clipping layer `n`, whose members do not knock each other out, draws
    /// nothing in a render that requires complete outlines or whole effects: neither the `parts` that
    /// its clipping path paints nor what the path clips. An effect that can't be applied on the path
    /// does not count then.
    fn clip_draws_nothing_strictly(&self, f: &Frame, n: &Node, parts: [&Option<Arc<Node>>; 3]) -> bool {
        let strict = effects::requires_complete_outlines() || effects::requires_whole_effects();
        if !strict || self.is_shape(n) || fx::has_object_fx(n) {
            return false;
        }
        let left_out = |c: &Node| crate::node_checks::left_out(f.opts, f.doc, c);
        // The clipping path itself comes first.
        let clipped = n.children_over_clipping_path().skip(1);
        !parts.into_iter().flatten().chain(clipped).any(|c| crate::node_checks::may_draw(c, false, &left_out))
    }

    /// Draw `a` through its opacity mask when it has one. Forced roots draw regardless of their
    /// visibility and bounds.
    fn draw_masked_arc(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, force: bool) -> bool {
        let Some(m) = a.extras().mask.as_deref().filter(|m| !m.disabled && !f.opts.outline && !self.is_shape(a)) else { return false };
        // A masked object is a non-isolated group of its own, drawn over its own pixels: the
        // mask is rendered over those only.
        let bounds = self.offscreen_bounds_of(f, a);
        if f.patch_rejected() {
            return true;
        }
        let Some((r, sub)) = group::area(ctx, f, bounds) else { return true };
        let Some(mask) = self.object_mask_values(&sub, m, r.w, r.h) else { return true };
        let normal = vectorcraft_color::BlendMode::Normal;
        let own = self.object_composite(f, a).1;
        let inside = !a.isolate && self.object_blends(f.symbols, a);
        // With its backdrop out of reach the group is isolated ([`Self::group`]): the object's blend
        // mode then applies to the group, scaled by the mask. In an element of a knockout group, so
        // is an object that only blends as a whole, which saves the copy of its backdrop. An editor
        // visibility probe follows the marks the object holds through a group in Normal mode, so it
        // copies the backdrop where it can.
        let apart = self.nested > 0 || self.knockout_passes > 0 && !inside && f.editor_probe.is_none();
        let blends = inside || own != normal && !apart;
        let lifted = if !apart || self.outline_for(f, a) { normal } else { own };
        let marks = lifted != normal && f.editor_probe.is_some() && !f.neutral_editor_marks && crate::proof::raster_can_hold_editor_marks(f, a);
        let frame = f.blended(lifted);
        let blend = if marks { normal } else { lifted };
        // A piece of a mesh-warped image that isn't painted straight into its mask's shape, as those
        // at the image's edge aren't: only the pixels under the shape show.
        let piece = matches!(a.kind, NodeKind::Image(_)) && a.extras().warp_piece && only_pixels(a) && white_shape_mask(m);
        let clip = if piece { self.clip_of(f.doc, &m.art) } else { None };
        self.group(ctx, &frame, Composite { mask: Some(group::Mask::Scale(mask)), blend, blends, bounds, ..Default::default() }, &mut |r, c, fr| {
            r.piece_clip = clip.as_ref().map(|region| region.0.clone());
            if force {
                r.draw_node(c, fr, a, true);
            } else {
                r.draw_arc_body(c, fr, a);
            }
            r.piece_clip = None;
        });
        true
    }

    /// Draw an `Arc` regardless of its visibility and bounds, applying its opacity mask.
    pub(crate) fn draw_forced_arc(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        if let Some(plain) = self.plain_in(self.outline_for(f, a), a) {
            return self.draw_forced_arc(ctx, f, &plain);
        }
        if self.adds_nothing_strictly(f, a) {
            return;
        }
        if !self.draw_masked_arc(ctx, f, a, true) {
            self.draw_node(ctx, f, a, true);
        }
    }

    /// The coverage of opacity mask `m` per output pixel (row-major): its art rendered offscreen,
    /// as luminance ([`mask_value`]).
    pub(crate) fn mask_values(&mut self, f: &Frame, m: &vectorcraft_doc::OpacityMask, w: u16, h: u16) -> Option<Vec<u8>> {
        if f.reject_patch() {
            return None;
        }
        if !effects::render_allowance::take_image(u64::from(w) * u64::from(h)) {
            return None;
        }
        let _shapes = vectorcraft_effects::TypeOnOnePath::separate();
        self.masks_drawn += 1;
        let mut mctx = f.offscreen_context(w, h);
        // Mask art is a picture of its own: it takes no part in a knockout group around the object,
        // shares no masks with it, and its luminance is that of its screen colours. Isolation mode
        // doesn't dim it: it is no object around the isolated one.
        let shared_masks = std::mem::take(&mut self.shared_masks);
        let settled = std::mem::replace(&mut self.isolation_settled, true);
        let brush = std::mem::take(&mut self.brush_overprints);
        let outer = (
            std::mem::take(&mut self.knockout),
            std::mem::take(&mut self.nested),
            self.backdrop.take(),
            std::mem::take(&mut self.clip_paths),
            self.picture.take(),
            std::mem::take(&mut self.queued),
            std::mem::take(&mut self.held),
        );
        let image_left_out = self.image_left_out.replace(false);
        let failures = crate::paint::decode_failures();
        let pattern_images_left_out = crate::pattern::images_left_out();
        // A proof that preserves the colors' numbers leaves the mask's images as they are, as it
        // leaves its colors: the frame's, or the ink's in a pattern's tile drawn for that proof.
        let preserving = crate::proof::preserving(f.opts).is_some() || crate::ink::proof_of(f.ink).is_some_and(|p| crate::proof::preserves(&p));
        let separating = f.opts.proof.as_ref().is_some_and(|p| p.separations.is_some());
        // Separation settings describe the object's inks, never the mask's luminance. This
        // applies to colorized images, ordinary images and generated art inside the mask.
        let symbols = f.mask_source;
        let original = symbols.map(crate::SymbolBoxes::document);
        // Linked art draws without Darken in masks, even when the preview flag stays on, and no brush or
        // character overprints on the plate there.
        let [darkens_files, _, brush_plate] = f.symbols.darkened_overprints();
        let mask_symbols = (symbols.is_none() && (darkens_files || brush_plate))
            .then(|| f.symbols.unmeasured().quick().with_brush_plate(false).with_brush_check(vectorcraft_brush::is_brush));
        let opts = RenderOptions {
            proof: if original.is_some() { None } else { f.opts.proof.clone().filter(|p| p.separations.is_none()) },
            overprint_preview: original.is_none() && f.opts.overprint_preview,
            coverage_opacity: false,
            coverage_bands: false,
            ..f.opts.clone()
        };
        let frame = Frame {
            mt: false,
            exact_pans: true,
            ink: Ink::Display,
            plates: if preserving || separating || original.is_some() { None } else { f.plates },
            doc: original.unwrap_or(f.doc),
            symbols: symbols.or(mask_symbols.as_ref()).unwrap_or(f.symbols),
            opts: &opts,
            unseparated: None,
            bitmap_source: None,
            mask_source: None,
            brush_plate: None,
            unseparated_art: None,
            neutral_editor_marks: false,
            editor_marks: None,
            blended_editor_marks: None,
            editor_probe: None,
            ..*f
        };
        self.mask_art_depth += 1;
        self.draw_kept_node(&mut mctx, &frame, &m.art);
        self.mask_art_depth -= 1;
        let incomplete = self.image_left_out.unwrap_or(false)
            || crate::pattern::images_left_out() > pattern_images_left_out
            || (!f.opts.mark_undecoded_images && crate::paint::decode_failures() > failures);
        self.image_left_out = image_left_out.map(|outer| outer || incomplete);
        let pm = self.finish(&mut mctx, self.raster);
        (self.knockout, self.nested, self.backdrop, self.clip_paths, self.picture, self.queued, self.held) = outer;
        self.shared_masks = shared_masks;
        self.isolation_settled = settled;
        self.brush_overprints = brush;
        if incomplete {
            if matches!(self.rasterize_band, Some(crate::RasterizeBand::Drawing)) {
                self.rasterize_band = Some(crate::RasterizeBand::Rejected);
            }
            return None;
        }
        Some(pm.data().iter().map(|p| mask_value(p.r, p.g, p.b, p.a, m.clip, m.invert)).collect())
    }

    /// What [`Self::draw_arc`] does after culling and the object's opacity mask. The isolated object itself draws the art
    /// made for it (brush art, or a repeat isolated to edit its source, #5054) as usual, as an
    /// isolated group draws its members in [`Self::draw_layer_node`].
    fn draw_arc_body(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        let outer = self.isolation_settled;
        self.isolation_settled = outer || f.opts.isolated == Some(a.id);
        self.in_blend_of(a, |r| r.draw_arc_now(ctx, f, a));
        self.isolation_settled = outer;
    }

    /// `draw`s `n`. In the art of a brush that blends as one picture, the inline graphics of type cover what is
    /// below them in it, so [`Self::brush_overprints`] is off there.
    fn in_blend_of(&mut self, n: &Node, draw: impl FnOnce(&mut Self)) {
        let outer = self.brush_overprints;
        self.brush_overprints &= n.blend == vectorcraft_color::BlendMode::Normal;
        draw(self);
        self.brush_overprints = outer;
    }

    /// [`Self::draw_arc_body`] with isolation mode's dimming settled for the isolated object.
    fn draw_arc_now(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        effects::stroke::note_baked_lobe_fallback(a);
        // A layer with effects of its own draws them in the mode its Layer Options give it, as
        // `draw_node` draws any other layer.
        if let Some(mode) = self.layer_mode(f).inside(a) {
            let opts = RenderOptions { outline: mode.outline, ..f.opts.clone() };
            let _mode = mode.enter();
            return self.draw_arc_now(ctx, &Frame { opts: &opts, ..*f }, a);
        }
        // Fast path for plain paths: cached geometry, opacity folded into the paint.
        // A blend mode on a single plain fill applies per draw (exact for one paint operation);
        // a blend layer would composite the whole viewport.
        let (opacity, blend) = self.object_composite(f, a);
        let blended = blend != vectorcraft_color::BlendMode::Normal;
        if let NodeKind::Path { rule, guide: false, .. } = &a.kind
            && !f.opts.outline
            && (!blended || single_plain_fill(a))
            && !a.isolate
            && !fx::has_fx(a)
            && (opacity >= 1.0 || painted_items(a) == 1 && !self.draws_brush_shapes(f, a))
            && let Some(bp) = self.path_of(f.symbols, a)
        {
            self.alpha = opacity.clamp(0.0, 1.0);
            self.cur = Some(a.clone());
            if blended {
                ctx.set_blend_mode(blend_mode(blend));
            }
            self.draw_shape(ctx, f, a, &bp, *rule);
            if blended {
                ctx.set_blend_mode(blend_mode(vectorcraft_color::BlendMode::Normal));
            }
            self.cur = None;
            self.alpha = 1.0;
            self.stats.drawn += 1;
            return;
        }
        if fx::has_object_fx(a) {
            if let NodeKind::Layer { template: true, dim_images: Some(p), dim_all_art: true, .. } = &a.kind
                && f.opts.dim_templates
                && !f.opts.skip_templates
            {
                let p = *p;
                return self.with_template_dim(ctx, f, a, p, &mut |r, c, fr| r.draw_object_fx(c, fr, a, true));
            }
            return self.draw_object_fx(ctx, f, a, true);
        }
        if let NodeKind::Text(t) = &a.kind
            && opacity >= 1.0
            && blend == vectorcraft_color::BlendMode::Normal
            && !a.isolate
            && !fx::has_fx(a)
        {
            self.draw_type_path(ctx, f, a);
            let t = &*f.doc.inline_resolved(t);
            let (g, kept) = match f.text_snap(t) {
                Some(xf) => (Arc::new(text_geom_snapped(t, Some(xf))), false),
                None => self.text_geom_of(a, t),
            };
            self.draw_text_geom(ctx, f, a, t, &g, kept);
            self.stats.drawn += 1;
            return;
        }
        if vectorcraft_doc::live::is_drawn_live(a) || effects::has_pathfinder(a) {
            return self.draw_live(ctx, f, a);
        }
        // Its live-effect geometry depends on the node alone, and for plug-in effects on the
        // plug-ins installed (`check_plugins`), so it can be kept across frames.
        let outer = self.fx_owner.replace(a.clone());
        self.draw_node(ctx, f, a, true);
        self.fx_owner = outer;
    }

    pub(crate) fn draw_node(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, force: bool) {
        if !force && (!n.visible || f.opts.hidden.contains(&n.id)) {
            return;
        }
        // A cancelled export stops drawing; whoever asked for the picture drops it (see `cancel`).
        if f.patch_rejected() || f.patch.is_some() && measures_three_d(n) && f.reject_patch() || vectorcraft_doc::cancel::is_cancelled() {
            return;
        }
        if force {
            // Bounds were already checked by draw_arc (or the caller wants it drawn regardless).
        } else if let Some(b) = fx::cull_bounds(f.symbols, n) {
            if !self.in_view(f, n, b) {
                self.stats.culled += n.count();
                return;
            }
        } else if !n.is_container() {
            return;
        }
        // Layer Options on screen: a layer whose Preview is off draws in outline; Dim Images
        // fades the images of a layer, and with Dim All Art enabled on a template layer it fades
        // all of that layer's art (#11321). Exports and thumbnails, which leave templates out,
        // ignore both.
        if let NodeKind::Layer { dim_images, dim_all_art, .. } = &n.kind
            && f.opts.dim_templates
            && !f.opts.skip_templates
        {
            // A template layer stays in Preview while the view is in Outline (and whatever its own
            // Preview option says): its picture is there to be traced (#1486).
            if let Some(mode) = self.layer_mode(f).inside(n) {
                let opts = RenderOptions { outline: mode.outline, ..f.opts.clone() };
                let _mode = mode.enter();
                return self.draw_node(ctx, &Frame { opts: &opts, ..*f }, n, force);
            }
            if let Some(p) = *dim_images {
                if n.is_template() && *dim_all_art {
                    return self.with_template_dim(ctx, f, n, p, &mut |r, c, fr| r.draw_layer_node(c, fr, n));
                }
                let outer = self.dim_images;
                let dim = f32::from(p).clamp(0.0, 100.0) / 100.0;
                self.dim_images = Some(outer.map_or(dim, |o| o.min(dim)));
                self.draw_layer_node(ctx, f, n);
                self.dim_images = outer;
                return;
            }
        }
        // In Outline view, the glyph outlines that effects or live objects made of live type (a
        // group marked as type's outlines with the type's id) draw filled, as the type does. Type
        // converted to outlines is a group with an id of its own, or one marked as converted type
        // where it shares an id with live type ([`crate::fx::outline_type_art`]), and stays hollow.
        if f.opts.outline && !self.outline_type && n.extras().type_outlines && !n.extras().converted_type && self.outline_type_ids.contains(&n.id) {
            self.outline_type = true;
            self.draw_layer_node(ctx, f, n);
            self.outline_type = false;
            return;
        }
        // The inline graphics among them draw hollow, as they do in live type, with the type in
        // their art filled.
        if self.outline_type && n.extras().inline_art {
            self.outline_type = false;
            self.draw_layer_node(ctx, f, n);
            self.outline_type = true;
            return;
        }
        self.draw_layer_node(ctx, f, n);
    }

    /// Runs `draw` inside a template layer's Dim All Art group, fading vectors, type, layer
    /// effects, and images together to the smallest enclosing percentage.
    fn with_template_dim(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, p: u8, draw: &mut group::Content) {
        let dim = f32::from(p).clamp(0.0, 100.0) / 100.0;
        let outer = self.template_dim;
        let base = outer.unwrap_or(1.0);
        let eff = base.min(dim);
        self.template_dim = Some(eff);
        if base > 0.0 && eff >= base {
            draw(self, ctx, f);
        } else {
            let blends = self.blends_through(f.symbols, n) || self.object_composite(f, n).1 != vectorcraft_color::BlendMode::Normal;
            let comp = Composite { opacity: if base > 0.0 { eff / base } else { 0.0 }, blends, ..Default::default() };
            self.group(ctx, f, comp, draw);
        }
        self.template_dim = outer;
    }

    /// The white fade still to apply to images inside the current Layer Options, after any
    /// enclosing template group's opacity has already dimmed the whole layer.
    pub(crate) fn image_fade(&self) -> Option<f32> {
        let img = self.dim_images?;
        let fade = match self.template_dim {
            Some(tpl) if img < tpl && tpl > 0.0 => img / tpl,
            Some(_) => 1.0,
            None => img,
        };
        (fade < 1.0).then_some(fade)
    }

    /// [`Self::draw_node`] after culling and Layer Options.
    fn draw_layer_node(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        self.in_blend_of(n, |r| r.draw_layer_node_in_brush(ctx, f, n));
    }

    /// [`Self::draw_layer_node`] with [`Self::brush_overprints`] as `n` has it.
    fn draw_layer_node_in_brush(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        // Isolation mode: the art around the isolated container draws dimmed (#833).
        if let Some((isolated, path)) = self.isolation_path(f) {
            // A container on the way down to it draws as usual: its members decide.
            if path.contains(&n.id) && n.id != isolated {
                return self.draw_layer_node_now(ctx, f, n);
            }
            self.isolation_settled = true;
            if n.id == isolated {
                self.draw_layer_node_now(ctx, f, n);
            } else {
                let blends = self.blends_through(f.symbols, n) || self.object_composite(f, n).1 != vectorcraft_color::BlendMode::Normal;
                let blending = blends.then(|| self.offscreen_node_bounds(f, n));
                self.dimmed(ctx, f, blending, &mut |r, c, fr| r.draw_layer_node_now(c, fr, n));
            }
            self.isolation_settled = false;
            return;
        }
        self.draw_layer_node_now(ctx, f, n);
    }

    /// In isolation mode, while drawing outside the isolated container and the art dimmed around
    /// it: the isolated container and its layers and groups, from the top layer down to it.
    pub(crate) fn isolation_path(&mut self, f: &Frame) -> Option<(NodeId, Vec<NodeId>)> {
        // Opacity-mask editing isolates the temporary layer for tools; that layer is not painted on
        // the page (the mask applies on the object), so canvas dimming would wash out everything.
        // At 100% nothing is dimmed: everything draws as it does outside isolation mode.
        let dims = f.doc.mask_edit.is_none() && !self.isolation_settled && f.opts.isolation_dim < 1.0;
        let isolated = f.opts.isolated.filter(|_| dims)?;
        let doc = std::ptr::from_ref(f.doc) as usize;
        if self.isolation.as_ref().is_none_or(|(stamp, d, id, _)| (*stamp, *d, *id) != (self.stamp, doc, isolated)) {
            self.isolation = Some((self.stamp, doc, isolated, f.doc.ancestry(isolated).unwrap_or_default()));
        }
        let path = self.isolation.as_ref().map(|(.., path)| path.clone()).filter(|p| !p.is_empty())?;
        Some((isolated, path))
    }

    /// `draw` at [`RenderOptions::isolation_dim`], with nothing inside dimmed again.
    /// Applies in both Preview and Outline modes. `blending` is given for art that blends with the art
    /// below it, as it then does undimmed too: the box it is drawn in, or `None` for the whole canvas.
    fn dimmed(&mut self, ctx: &mut RenderContext, f: &Frame, blending: Option<Option<Rect>>, draw: &mut group::Content) {
        let settled = std::mem::replace(&mut self.isolation_settled, true);
        let opacity = f.opts.isolation_dim.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            self.isolation_settled = settled;
            return;
        }
        let blending = blending.filter(|_| !f.opts.outline);
        let comp = Composite { opacity, blends: blending.is_some(), bounds: blending.flatten(), ..Default::default() };
        self.group(ctx, f, comp, draw);
        self.isolation_settled = settled;
    }

    /// [`Self::draw_layer_node`] past isolation mode's dimming.
    fn draw_layer_node_now(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        effects::stroke::note_baked_lobe_fallback(n);
        if fx::has_object_fx(n) {
            return self.draw_object_fx(ctx, f, &Arc::new(n.clone()), false);
        }
        let outline = f.opts.outline;
        let (opacity, blend) = self.object_composite(f, n);
        // Whether this container's children knock each other out.
        let knockout = !outline && n.knocks_out(self.knockout);
        let enclosing = std::mem::replace(&mut self.knockout, knockout);
        if !outline && (opacity < 1.0 || blend != vectorcraft_color::BlendMode::Normal || n.isolate || knockout) {
            let blends = self.blends_through(f.symbols, n);
            let editor_marks = f.editor_probe.is_some() && !f.neutral_editor_marks && crate::proof::raster_can_hold_editor_marks(f, n);
            let bounds = if blends || editor_marks { self.offscreen_node_bounds(f, n) } else { None };
            let comp = Composite { blend, editor_marks, opacity, isolated: n.isolate, blends, bounds, ..Default::default() };
            self.group(ctx, f, comp, &mut |r, c, fr| r.draw_content(c, fr, n, knockout));
        } else {
            self.draw_content(ctx, f, n, knockout);
        }
        self.knockout = enclosing;
        self.stats.drawn += 1;
    }

    /// The area that image node `image` (`im`), the only art of clip group `n`, can be painted
    /// straight into: `region` itself for a piece of a mesh-warped image, else [`image_clip_area`].
    fn straight_area<'a>(
        &self,
        f: &Frame,
        n: &Node,
        (image, im): (&Node, &vectorcraft_doc::ImageObject),
        region: &'a (BezPath, FillRule),
    ) -> Option<Cow<'a, (BezPath, FillRule)>> {
        match (self.in_warp_run, n.extras().warp_piece) {
            (true, _) => plain_image(image, im, None).then_some(Cow::Borrowed(region)),
            (false, true) => plain_image(image, im, Some(&region.0)).then_some(Cow::Borrowed(region)),
            (false, false) => {
                let member = std::ptr::from_ref(n) as usize;
                let around = self.member_clip.as_ref().filter(|(drawn, _)| *drawn == member).map(|(_, clip)| &**clip);
                image_clip_area(image, im, region, around, f.view)
            }
        }
    }

    /// What `n` draws inside its transparency group (`knockout`: its children knock each other out).
    fn draw_content(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, knockout: bool) {
        match &n.kind {
            NodeKind::Group { children, clip: false } if f.opts.trace_view(n) != TraceView::Result => {
                self.draw_trace_view(ctx, f, n, children, knockout)
            }
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                // A knockout group reads its own ([`Self::draw_knockout_elements`]).
                let read = self.read_warp_tiles(f, if knockout { &[] } else { children }, !f.opts.outline);
                if !knockout && let Some(boxes) = self.flat_layer_boxes(f, n) {
                    for (i, (&(bounds, hairlines), child)) in boxes.iter().zip(children).enumerate() {
                        if near_view(f, bounds, hairlines) {
                            self.draw_member(ctx, f, child, self.strips_beside(f, children, i));
                        } else {
                            self.stats.culled += 1;
                        }
                    }
                } else if !knockout && let Some(boxes) = self.wide_layer_drawn(f, n).or_else(|| self.wide_layer_remeasured(f, n)) {
                    // A member whose kept box is out of view is culled without being looked at;
                    // the others are drawn as any member is.
                    for (i, (kept, child)) in boxes.iter().zip(children).enumerate().take_while(|_| !f.patch_rejected()) {
                        match kept {
                            Some(MemberBox { bounds: Some(b), hairlines }) if !near_view(f, *b, *hairlines) => self.stats.culled += 1,
                            _ => self.draw_member(ctx, f, child, self.strips_beside(f, children, i)),
                        }
                    }
                } else {
                    self.draw_children(ctx, f, children, knockout);
                }
                self.warp_tiles.truncate(read);
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } if f.opts.outline => {
                // Inside live type (a color glyph's clip box), the clipping path draws hollow and
                // clips the filled layers, as it does in Preview.
                if self.outline_type {
                    let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
                    // A mask without a clipping outline hides all glyph layers.
                    let Some(region) = self.frame_clip_of(f, clip) else { return };
                    self.outline_type = false;
                    self.draw_outline_member(ctx, f, clip);
                    self.outline_type = true;
                    let comp = Composite { clip: Some((&region.0, region.1)), ..Default::default() };
                    self.group(ctx, f, comp, &mut |r, c, fr| {
                        for m in rest.clone() {
                            r.draw_outline_member(c, fr, m);
                        }
                    });
                    return;
                }
                // A piece of a mesh-warped image: the copy of the image it clips is not crossed.
                let piece = n.warp_piece_image();
                for c in children {
                    let outer = self.in_warp_piece;
                    self.in_warp_piece = piece.is_some_and(|image| std::ptr::eq(image, &**c));
                    // A clipping path only bounds what the type draws (a color glyph's clip box),
                    // so it stays hollow inside live type.
                    let type_outer = self.outline_type;
                    self.outline_type &= !matches!(c.kind, NodeKind::Path { clipping: true, .. });
                    self.draw_outline_member(ctx, f, c);
                    self.outline_type = type_outer;
                    self.in_warp_piece = outer;
                }
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let (background, fill, stroke) = n.clipping_path().map(|clip| self.clip_parts(f, clip)).unwrap_or_default();
                if !knockout && self.clip_draws_nothing_strictly(f, n, [&background, &fill, &stroke]) {
                    return;
                }
                // Outlined clipping type uses the source inks of the same painted part.
                let source = [&fill, &stroke]
                    .into_iter()
                    .flatten()
                    .find(|part| fx::draws_type_rows(part))
                    .and_then(|part| f.unseparated_node(part.id))
                    .map(Node::clip_paint);
                let mut shared = self.shared_masks_of(ctx, f, [&background, &fill, &stroke].into_iter().flatten());
                if let Some(background) = &background {
                    self.draw_clip_part(ctx, f, background, &mut shared, None);
                }
                // Nothing to clip by hides the clipped art (as in the SVG and PDF output). A clip
                // group doesn't isolate: blending inside it reaches the art below. The clipping
                // path's fill paints behind the clipped art and its stroke over it, unclipped. In a
                // knockout group the fill is the lowest element, and the background and the stroke
                // are outside the group of the elements.
                if let Some((clip, rest)) = split_clip(children)
                    && let Some(region) = self.frame_clip_of(f, clip)
                {
                    let outer_piece = std::mem::replace(&mut self.in_warp_piece, n.extras().warp_piece);
                    // An image inside its own frame painted straight into the clipping path, without
                    // a clip layer (envelopes cut distorted images into many such pieces).
                    if let ([image], None, None) = (&*rest, &fill, &stroke)
                        && let NodeKind::Image(im) = &image.kind
                        && !crate::node_checks::left_out(f.opts, f.doc, image)
                        && !self.is_around_isolated(f, image)
                        && !image.is_distorted_image()
                        && let Some(area) = self.straight_area(f, n, (image, im), &region)
                    {
                        let im = f.doc.shown_image(image, im);
                        self.stacked = self.stack_of(f, image);
                        self.draw_image_in(ctx, f, &im, Some(&*area), images::frame_image_tint(f, image), image.extras());
                        self.in_warp_piece = outer_piece;
                        self.stats.drawn += 1;
                        return;
                    }
                    let blends = self.blends_through(f.symbols, n);
                    let bounds = if blends { Some(region.0.bounding_box()) } else { None };
                    let comp = Composite { clip: Some((&region.0, region.1)), blends, bounds, ..Default::default() };
                    // A piece at the edge of a mesh-warped image reaches past the image's frame, so it
                    // is no [`plain_image`]. Only the pixels under its clip are taken, when nothing
                    // but the image itself draws in it.
                    let piece = rest.len() == 1 && n.warp_piece_image().is_some_and(|image| image.has_default_transparency() && only_pixels(image));
                    self.clipped_group(ctx, f, comp, (knockout, background.is_some()), &mut |r, c, fr| {
                        if let Some(fill) = &fill {
                            r.draw_clip_part(c, fr, fill, &mut shared, source.as_ref().and_then(|p| p.fill.as_ref()));
                        }
                        r.piece_clip = piece.then(|| region.0.clone());
                        let outer_clip = r.members_clip.replace(region.clone());
                        r.draw_children(c, fr, &rest, knockout);
                        r.members_clip = outer_clip;
                        r.piece_clip = None;
                    });
                    self.in_warp_piece = outer_piece;
                    self.draw_clip_stroke(ctx, f, stroke.as_ref(), &mut shared, source.as_ref());
                } else {
                    self.draw_stroke_without_region(ctx, f, n, stroke.as_ref(), &mut shared, source.as_ref());
                }
            }
            NodeKind::Path { path, rule, guide, .. } => {
                let bp = self.outline_path(f, n).unwrap_or_else(|| Arc::new(path.to_bezpath()));
                if *guide {
                    let ([r, g, b], dots) = f.opts.guide;
                    let mut screen = BezPath::clone(&bp);
                    screen.apply_affine(f.view);
                    // The rasterizer makes every dash of the whole path before clipping: a guide
                    // running far off screen (from a file) asked for millions of them. Past
                    // [`MAX_GUIDE_DASHES`] (by its control polygon, which is at least as long) it
                    // is drawn solid.
                    let h = self.hairline;
                    let stroke = if dots && polygon_length(&screen) / (4.0 * h) <= MAX_GUIDE_DASHES {
                        kurbo::Stroke::new(1.5 * h).with_dashes(0.0, [1.5 * h, 2.5 * h])
                    } else {
                        kurbo::Stroke::new(h)
                    };
                    ctx.set_transform(Affine::IDENTITY);
                    ctx.set_stroke(stroke);
                    ctx.set_paint(f.editor_paint([r, g, b, 255]));
                    ctx.stroke_path(&screen);
                } else {
                    self.draw_shape(ctx, f, n, &bp, *rule);
                }
            }
            NodeKind::Compound { rule, .. } => {
                // Its members assembled once and kept with the node in `geom`, as plain paths are
                // (`path_of`): a compound path of thousands of members is not assembled again in
                // every frame.
                if let Some(bp) = self.owner_path(f, n).or_else(|| n.stroke_path().map(Arc::new)) {
                    effects::stroke::note_baked_compound_lobe_fallback(n);
                    self.draw_shape(ctx, f, n, &bp, *rule);
                }
            }
            NodeKind::Text(t) => self.draw_text(ctx, f, n, t),
            NodeKind::Image(im) if !n.is_distorted_image() => {
                self.stacked = self.stack_of(f, n);
                self.draw_image_in(ctx, f, &f.doc.shown_image(n, im), None, images::frame_image_tint(f, n), n.extras());
                // Crossed by the node's own link: a color mask's copy of the image has none.
                self.cross_linked_image(ctx, f, n);
            }
            NodeKind::SymbolInstance { symbol, xf } => self.draw_symbol_instance(ctx, f, n, symbol, *xf),
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => match self.live_root.clone().filter(|a| std::ptr::eq(&**a, n)) {
                Some(a) => self.draw_live_body(ctx, f, &a, true),
                None => self.draw_live_node(ctx, f, n),
            },
            // The canvas draws ruler guides over the art; the renderer draws nothing for them.
            NodeKind::RulerGuide { .. } => {}
        }
    }

    /// Place a symbol instance and draw its art with the corresponding source paints.
    fn draw_symbol_instance(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, symbol: &str, xf: Affine) {
        if let Some(sym) = f.symbols.symbol(symbol).filter(|sym| !self.is_in_symbol_art(&sym.art)) {
            // The instance draws when the frame has room for its art's objects; a symbol
            // with 9-slice guides is placed cell by cell (`Self::sliced_art`).
            let mut used = self.symbol_nodes;
            let repainted = self.repaints_three_d(f, n, symbol);
            let art = f.source_symbol(symbol).filter(|_| repainted).map_or(&sym.art, |source| &source.art);
            let placed = match f.symbols.slice_map(symbol, xf) {
                Some(m) => self.sliced_art(f.symbols, art, &m, xf, n, &mut used),
                None => {
                    let count = art.count() as u64;
                    let placed = vectorcraft_doc::charge_symbol_art(&mut used, count, || (self.placed_art(art, xf, None, Some(n)), count));
                    if placed.is_some() {
                        self.note_symbols_admitted(count);
                    }
                    placed
                }
            };
            self.symbol_nodes = used;
            let placed = placed.map(|(art, kept)| {
                if !repainted {
                    return (art, kept);
                }
                let (mut made, all) = self.separated_arts(f, f.doc, std::slice::from_ref(&art), kept);
                (made.pop().unwrap_or(art), all)
            });
            if let Some((art, kept)) = placed {
                let original = f.source_symbol(symbol).map(|sym| {
                    // A brush copy can share an ID with an edited page instance. A page
                    // instance restores the same paints it kept from its own source node.
                    let source = (!keeps_plate_paints(n)).then(|| f.unseparated_node(n.id)).flatten();
                    let own = source.map_or_else(|| Cow::Owned(with_kept_paints(n)), Cow::Borrowed);
                    instance_art(&sym.art, &own)
                });
                let source = original.as_ref().map(crate::frame::SourceArt::new);
                let frame = Frame { unseparated_art: source.as_ref().map(|art| art as &dyn crate::frame::SourceNodes), ..*f };
                self.in_symbol_art(&sym.art, |r| r.draw_placed_art(ctx, &frame, &art, kept));
            } else {
                self.note_symbol_left_out();
            }
        }
    }

    /// Whether frame `f` of Separations Preview draws art of the symbol named `symbol` that the paints of
    /// its instance `n` change before it is separated: 3D art, whose effects shade those paints, or art
    /// that the instance mixes its paints with. The instance keeps its own colors then
    /// ([`Self::separates_art`]), and the placed art is separated.
    fn repaints_three_d(&mut self, f: &Frame, n: &Node, symbol: &str) -> bool {
        !f.opts.outline
            && f.opts.proof.as_ref().is_some_and(|p| p.separations.is_some())
            && crate::node_checks::repaints_symbol(n)
            && (vectorcraft_doc::symbol_overrides::mixes_paints(n) || self.doc_inputs(f.doc).three_d(f.doc).symbol(symbol))
    }

    fn flat_layer_boxes(&self, f: &Frame, n: &Node) -> Option<Arc<[(Rect, f64)]>> {
        let boxes = self.flat_layer_bounds.as_ref()?;
        // Both the layer and its children are immutable for this identity. Options that change
        // which children draw, or contexts that can reject a patch, use the ordinary traversal.
        if !std::ptr::eq(boxes.layer.as_ptr(), n)
            || !matches!(f.doc.layers.as_slice(), [layer] if std::ptr::eq(Arc::as_ptr(layer), n))
            || f.patch.is_some()
            || !Self::culls_by_kept_boxes(f)
        {
            return None;
        }
        boxes.children.clone()
    }

    /// Whether frame `f` can cull a layer's members by boxes kept for them: no option or edit
    /// mode changes which members draw.
    fn culls_by_kept_boxes(f: &Frame) -> bool {
        let opts = f.opts;
        !(opts.outline
            || opts.trim
            || opts.overprint_preview
            || opts.proof.is_some()
            || !opts.hidden.is_empty()
            || opts.isolated.is_some()
            || f.doc.pattern_edit.is_some()
            || f.doc.symbol_edit.is_some()
            || f.doc.mask_edit.is_some())
    }

    /// The member boxes kept for layer `n` itself in the current layer mode at resolution
    /// `raster_ppi` ([`WideLayerBoxes`]).
    fn wide_layer_kept(&mut self, n: &Node, raster_ppi: u64) -> Option<&mut WideLayerBoxes> {
        let versions = self.wide_layers.get_mut(&(n.id, mode_bits()))?;
        versions.iter_mut().find(|e| std::ptr::eq(Arc::as_ptr(&e.layer), n) && e.raster_ppi == raster_ppi)
    }

    /// The member boxes for wide layer `layer` ([`WideLayerBoxes`]) in the current layer mode at
    /// resolution `raster_ppi`, to be measured into, and the address of the version of the layer they
    /// come from: the boxes kept for the version that shares the most members with `layer` for those
    /// members, `None` for the others. A version with as many members shares those at the same
    /// place; another shares those at its start and end. `None` for a layer that does not keep them
    /// ([`keeps_member_boxes`]).
    fn wide_layer_boxes(&self, layer: &Arc<Node>, raster_ppi: u64) -> Option<(MemberBoxes, Option<usize>)> {
        let NodeKind::Layer { children, .. } = &layer.kind else { return None };
        if !keeps_member_boxes(layer) {
            return None;
        }
        let mut boxes = vec![None; children.len()];
        let same = |(a, b): (&Arc<Node>, &Arc<Node>)| Arc::ptr_eq(a, b);
        // The members of `kept` whose boxes carry over, as ranges of `kept`'s and `layer`'s members.
        let shared = |kept: &WideLayerBoxes| -> Option<SharedRuns> {
            let old = kept.layer.children().map_or(&[][..], Vec::as_slice);
            if kept.boxes.len() != old.len() || kept.raster_ppi != raster_ppi {
                return None;
            }
            if old.len() == children.len() {
                let mut runs: SharedRuns = vec![];
                for (i, pair) in old.iter().zip(children).enumerate() {
                    if !same(pair) {
                        continue;
                    }
                    match runs.last_mut() {
                        Some((from, to)) if from.end == i => (from.end, to.end) = (i + 1, i + 1),
                        _ => runs.push((i..i + 1, i..i + 1)),
                    }
                }
                return Some(runs);
            }
            let prefix = old.iter().zip(children).take_while(|&pair| same(pair)).count();
            let room = old.len().min(children.len()) - prefix;
            let suffix = old.iter().rev().zip(children.iter().rev()).take(room).take_while(|&pair| same(pair)).count();
            Some(vec![(0..prefix, 0..prefix), (old.len() - suffix..old.len(), children.len() - suffix..children.len())])
        };
        let count = |runs: &SharedRuns| runs.iter().map(|(from, _)| from.len()).sum::<usize>();
        let versions = self.wide_layers.get(&(layer.id, mode_bits())).map_or(&[][..], Vec::as_slice);
        let Some((kept, runs)) =
            versions.iter().filter_map(|kept| Some((kept, shared(kept)?))).filter(|(_, runs)| count(runs) > 0).max_by_key(|(_, runs)| count(runs))
        else {
            return Some((boxes, None));
        };
        for (from, to) in runs {
            if let (Some(to), Some(from)) = (boxes.get_mut(to), kept.boxes.get(from))
                && to.len() == from.len()
            {
                to.copy_from_slice(from);
            }
        }
        Some((boxes, Some(Arc::as_ptr(&kept.layer) as usize)))
    }

    /// Whether the member boxes of wide layer `n` in the current layer mode fit beside those used in
    /// this frame: in [`WIDE_LAYER_BOXES`], and in the [`WIDE_LAYER_VERSIONS`] of its id.
    fn wide_layer_fits(&self, n: &Node) -> bool {
        let in_use = |e: &&WideLayerBoxes| e.stamp == self.stamp;
        let boxes: usize = self.wide_layers.values().flatten().filter(in_use).map(|e| e.boxes.len()).sum();
        let versions = self.wide_layers.get(&(n.id, mode_bits())).map_or(0, |versions| versions.iter().filter(in_use).count());
        boxes + n.children().map_or(0, Vec::len) <= wide_layer_budget() && versions < WIDE_LAYER_VERSIONS
    }

    /// Keep `boxes`, measured for wide layer `layer` in the current layer mode at resolution
    /// `raster_ppi` from those of the version of the layer at address `from`. Each layer id keeps the
    /// boxes of up to [`WIDE_LAYER_VERSIONS`] versions, letting go of those of `from` first and then
    /// of those used longest ago: a renderer that draws two documents, or two versions of one, in
    /// turn keeps the boxes of each. One layer at two resolutions counts as two versions. All layers
    /// together keep up to [`WIDE_LAYER_BOXES`] boxes, letting go of those used longest ago, and of
    /// `from`'s before others used as long ago. Boxes used in this frame stay; when `boxes` do not
    /// fit beside them, `boxes` are not kept.
    fn keep_wide_layer_boxes(&mut self, layer: &Arc<Node>, boxes: MemberBoxes, from: Option<usize>, raster_ppi: u64) {
        if effects::render_allowance::refused() {
            return;
        }
        let kept = (layer.id, mode_bits());
        let stamp = self.stamp;
        // Boxes are measured from others at the same resolution only ([`Self::wide_layer_boxes`]).
        let is_source = |e: &WideLayerBoxes| Some(Arc::as_ptr(&e.layer) as usize) == from && e.raster_ppi == raster_ppi;
        if let Some(versions) = self.wide_layers.get_mut(&kept) {
            versions.retain(|e| !Arc::ptr_eq(&e.layer, layer) || e.raster_ppi != raster_ppi);
        }
        if !self.wide_layer_fits(layer) {
            return;
        }
        let versions = self.wide_layers.entry(kept).or_default();
        while versions.len() >= WIDE_LAYER_VERSIONS
            && let Some((at, _)) = versions.iter().enumerate().filter(|(_, e)| e.stamp != stamp).min_by_key(|(_, e)| (!is_source(e), e.stamp))
        {
            versions.swap_remove(at);
        }
        while self.wide_layers.values().flatten().map(|e| e.boxes.len()).sum::<usize>() + boxes.len() > wide_layer_budget()
            && let Some((key, at)) = self
                .wide_layers
                .iter()
                .flat_map(|(key, versions)| versions.iter().enumerate().map(move |(at, e)| (*key, at, e)))
                .filter(|(_, _, e)| e.stamp != stamp)
                .min_by_key(|(_, _, e)| (e.stamp, !is_source(e)))
                .map(|(key, at, _)| (key, at))
            && let Some(versions) = self.wide_layers.get_mut(&key)
        {
            versions.swap_remove(at);
        }
        let entry = WideLayerBoxes { layer: layer.clone(), boxes: boxes.into(), raster_ppi, stamp };
        self.wide_layers.entry(kept).or_default().push(entry);
        self.wide_layers.retain(|_, versions| !versions.is_empty());
    }

    /// The member boxes kept for layer `n` ([`Self::wide_layer_boxes`]) when frame `f` can cull
    /// its members by them ([`Self::culls_by_kept_boxes`]): they were measured for `n` in the
    /// current layer mode.
    fn wide_layer_drawn(&mut self, f: &Frame, n: &Node) -> Option<Arc<[Option<MemberBox>]>> {
        if !matches!(&n.kind, NodeKind::Layer { children, clip: false, .. } if WIDE_LAYER_CHILDREN.contains(&children.len()))
            || !Self::culls_by_kept_boxes(f)
        {
            return None;
        }
        let stamp = self.stamp;
        let kept = self.wide_layer_kept(n, raster_ppi_bits(f.symbols))?;
        kept.stamp = stamp;
        Some(kept.boxes.clone())
    }

    /// The member boxes of wide layer `n`, drawn in frame `f`, made again from its members when they
    /// were let go while its bounds were kept, for example after undo brings back an earlier
    /// version of the layer, or to make room for others. `None` when they would not fit beside the
    /// boxes used in this frame ([`Self::wide_layer_fits`]), and in a patch frame, where
    /// measuring a member the draw would skip could reject the patch: the members are then drawn as
    /// in any layer.
    fn wide_layer_remeasured(&mut self, f: &Frame, n: &Node) -> Option<Arc<[Option<MemberBox>]>> {
        if f.patch.is_some() || !Self::culls_by_kept_boxes(f) || !keeps_member_boxes(n) || !self.wide_layer_fits(n) {
            return None;
        }
        let (key, raster_ppi) = (geom_key(n), raster_ppi_bits(f.symbols));
        let layer = self.geom.get(&key).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n) && e.raster_ppi == raster_ppi)?.node.clone();
        self.geom.remove(&key);
        self.frame_bounds_of(f, &layer);
        self.wide_layer_drawn(f, n)
    }

    /// Drop the member boxes of the wide layers for which `stale` holds ([`Self::wide_layer_boxes`]):
    /// `geom` let go of the bounds of those layers.
    pub(crate) fn forget_wide_layers(&mut self, stale: impl Fn(&Node) -> bool) {
        for versions in self.wide_layers.values_mut() {
            versions.retain(|e| !stale(&e.layer));
        }
        self.wide_layers.retain(|_, versions| !versions.is_empty());
        self.wide_layers_dropped += 1;
    }

    /// Draw symbol art `art` as [`Self::placed_art`] placed it for an instance or an inline graphic, or a
    /// copy of the art of a placed file (`kept`: kept between frames, see [`Self::draw_kept_node`]).
    pub(crate) fn draw_placed_art(&mut self, ctx: &mut RenderContext, f: &Frame, art: &Arc<Node>, kept: bool) {
        let outer = std::mem::replace(&mut self.made_again, !kept);
        // The type in a symbol is part of that symbol's picture, not of a brush's art.
        let brush = std::mem::take(&mut self.brush_overprints);
        if kept {
            self.draw_kept_node(ctx, f, art);
        } else {
            self.draw_forced_arc(ctx, f, art);
        }
        self.brush_overprints = brush;
        self.made_again = outer;
    }

    /// Whether `art`, the art of a symbol, is being drawn for an instance now. An instance of a symbol
    /// inside that symbol's own art would draw without end, so it draws nothing, as
    /// [`Document::limit_depth`] leaves it out.
    pub(crate) fn is_in_symbol_art(&self, art: &Arc<Node>) -> bool {
        self.open_symbols.contains(&(Arc::as_ptr(art) as usize))
    }

    /// Run `draw`, which draws `art`, the art of a symbol, for an instance
    /// ([`Self::is_in_symbol_art`]). An instance in it is charged also when it has the id of the one
    /// that shows it.
    pub(crate) fn in_symbol_art(&mut self, art: &Arc<Node>, draw: impl FnOnce(&mut Self)) {
        let stage_instance = self.fx_stage_instance.take();
        self.open_symbols.push(Arc::as_ptr(art) as usize);
        draw(self);
        self.open_symbols.pop();
        self.fx_stage_instance = stage_instance;
    }

    /// [`Self::draw_node`] of `a` (drawn whatever its visibility and bounds), whose `Arc` stays the
    /// same from frame to frame while the art does. When `a` is a live object,
    /// [`Self::draw_content`] draws its evaluation from the live cache ([`Self::live_root`]).
    pub(crate) fn draw_kept_node(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        if let Some(plain) = self.plain_in(self.outline_for(f, a), a) {
            return self.draw_kept_node(ctx, f, &plain);
        }
        let live = vectorcraft_doc::live::is_drawn_live(a).then(|| a.clone());
        let outer = std::mem::replace(&mut self.live_root, live);
        self.draw_forced_arc(ctx, f, a);
        self.live_root = outer;
    }

    /// Draws the hidden source image and traced shapes as the Image Trace object's view shows them.
    fn draw_trace_view(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, children: &[Arc<Node>], knockout: bool) {
        let Some((_, shapes)) = children.split_first() else { return };
        let view = f.opts.trace_view(n);
        let source = f.opts.trace_view_source(n);
        if view == TraceView::Split {
            // Each side is drawn once under a plain clip (no layer and no second render), in the
            // image's own pixels so the divider turns with the image: the source image on the part
            // of the image left of the divider, and the traced shapes everywhere else, art past any
            // of the image's edges included. Without an image, with one of no size or that can't
            // be inverted, or with the divider at the image's left edge, the traced shapes draw as
            // they are.
            let Some(source) = source else { return self.draw_children(ctx, f, shapes, knockout) };
            let NodeKind::Image(im) = &source.kind else { return self.draw_children(ctx, f, shapes, knockout) };
            let (w, h) = (f64::from(im.width), f64::from(im.height));
            let at = w * n.trace_split();
            // The result's side covers the image and the traced shapes' cached bounds with their
            // widened strokes, two screen pixels more so anti-aliased edges are not cut, in the
            // image's pixels, less the source's side.
            let inverse = im.xf.inverse();
            let (mut x0, mut x1, mut y0, mut y1) = (0.0_f64, w, 0.0_f64, h);
            for c in shapes {
                if let Some(b) = self.offscreen_bounds_of(f, c).map(|b| b.inflate(f.px * 2.0, f.px * 2.0)) {
                    for q in [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)] {
                        let p = inverse * kurbo::Point::new(q.0, q.1);
                        if p.x.is_finite() && p.y.is_finite() {
                            (x0, x1, y0, y1) = (x0.min(p.x), x1.max(p.x), y0.min(p.y), y1.max(p.y));
                        }
                    }
                }
            }
            let part = |p: &mut BezPath, x0: f64, x1: f64, y0: f64, y1: f64| {
                p.move_to(im.xf * kurbo::Point::new(x0, y0));
                p.line_to(im.xf * kurbo::Point::new(x1, y0));
                p.line_to(im.xf * kurbo::Point::new(x1, y1));
                p.line_to(im.xf * kurbo::Point::new(x0, y1));
                p.close_path();
            };
            let (mut left, mut right) = (BezPath::new(), BezPath::new());
            part(&mut left, 0.0, at, 0.0, h);
            part(&mut right, x0, x1, y0, y1);
            part(&mut right, 0.0, at, 0.0, h);
            let comp = Composite { clip: Some((&left, FillRule::NonZero)), blends: true, ..Default::default() };
            self.group(ctx, f, comp, &mut |r, c, fr| r.draw_forced_arc(c, fr, source));
            let comp = Composite { clip: Some((&right, FillRule::EvenOdd)), blends: true, ..Default::default() };
            self.group(ctx, f, comp, &mut |r, c, fr| r.draw_children(c, fr, shapes, knockout));
            return;
        }
        if let Some(source) = source {
            self.draw_forced_arc(ctx, f, source);
        }
        if view.shows_result() {
            self.draw_children(ctx, f, shapes, knockout);
        }
        if view.shows_outlines() {
            let opts = RenderOptions { outline: true, ..f.opts.clone() };
            let frame = Frame { opts: &opts, ..*f };
            let _crossed = self.cross_placed(&frame);
            // An Abutting trace's seam fills hold no traced outline: a clip group of paths that are
            // each stroked without a fill or (on a stretched image, the strokes' outlines) filled
            // without a stroke, named "Seam Fills" or, renamed, still the lowest shape, where the
            // trace puts it.
            let seam_fills = |i: usize, c: &Arc<Node>| {
                let one_paint = |m: &Arc<Node>| {
                    matches!(m.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                        && m.appearance.fill_paint().is_none() != m.appearance.stroke_paint().is_none()
                };
                (i == 0 || c.name.as_deref() == Some("Seam Fills"))
                    && matches!(&c.kind, NodeKind::Group { clip: true, children }
                    if vectorcraft_doc::split_clipping_path(children)
                        .is_some_and(|(_, mut members)| members.clone().next().is_some() && members.all(one_paint)))
            };
            for (_, c) in shapes.iter().enumerate().filter(|(i, c)| !seam_fills(*i, c)) {
                self.draw_outline_member(ctx, &frame, c);
            }
        }
    }

    /// [`Self::draw_node`] for `c`, a member of a clip group or a shape of an Image Trace object in
    /// Outline view, culled by its cached bounds ([`Self::bounds_of`]) and drawn with `c` as
    /// `fx_owner`, so its path, its live-effect geometry and, through [`Self::draw_kept_node`], a
    /// live object's evaluation come from the caches.
    fn draw_outline_member(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>) {
        // Left out as any object is ([`Self::skipped`]).
        if crate::node_checks::left_out(f.opts, f.doc, c) {
            return;
        }
        if let Some(plain) = self.plain_in(self.outline_for(f, c), c) {
            return self.draw_outline_member(ctx, f, &plain);
        }
        // A layer is measured in the mode its Layer Options draw it in, as in [`Self::skipped`].
        let in_view = {
            let _mode = self.layer_mode(f).inside(c).map(LayerMode::enter);
            let bounds = self.frame_bounds_of(f, c);
            if f.patch_rejected() {
                return;
            }
            bounds.map(|b| self.in_view(f, c, b))
        };
        match in_view {
            Some(true) => {}
            Some(false) => {
                self.stats.culled += c.count();
                return;
            }
            None if !c.is_container() => return,
            None => {}
        }
        let outer = self.fx_owner.replace(c.clone());
        self.draw_kept_node(ctx, f, c);
        self.fx_owner = outer;
    }

    /// The children of a group: as the elements of a knockout group when `knockout`.
    pub(super) fn draw_children(&mut self, ctx: &mut RenderContext, f: &Frame, children: &[Arc<Node>], knockout: bool) {
        let isolation = self.isolation_path(f);
        if knockout {
            match isolation {
                Some((isolated, path)) => self.draw_knockout_around(ctx, f, children, (isolated, &path)),
                None => self.draw_knockout(ctx, f, children),
            }
        } else if let Some((_, path)) = isolation {
            // Isolation mode, in a container on the way down to the isolated one: each run of
            // members around it draws dimmed as one (#833).
            let mut rest = children;
            while let Some(i) = rest.iter().position(|c| path.contains(&c.id)) {
                let (around, from) = rest.split_at(i);
                self.draw_dimmed_run(ctx, f, around);
                let Some((on_path, after)) = from.split_first() else { break };
                self.draw_arc(ctx, f, on_path);
                rest = after;
            }
            self.draw_dimmed_run(ctx, f, rest);
        } else {
            self.draw_members(ctx, f, children);
        }
    }

    /// Draw the members of a container in order, widening neighboring thin strips.
    fn draw_members(&mut self, ctx: &mut RenderContext, f: &Frame, children: &[Arc<Node>]) {
        for (i, c) in children.iter().enumerate().take_while(|_| !f.patch_rejected()) {
            self.draw_member(ctx, f, c, self.strips_beside(f, children, i));
        }
    }

    /// Check whether member `i` of `children` meets a neighboring thin strip, including neighbors outside the view.
    fn strips_beside(&self, f: &Frame, children: &[Arc<Node>], i: usize) -> bool {
        !f.opts.outline
            && self.shows_thin(f)
            && children.len() > 1
            && crate::thin::side_by_side(f.view, children, i, |n| {
                self.object_composite(f, n).0 > 0.0 && !crate::node_checks::left_out(f.opts, f.doc, n)
            })
    }

    /// Draw member `c` of a container. With `strip`, it is a thin strip beside another ([`Self::strips_beside`]).
    fn draw_member(&mut self, ctx: &mut RenderContext, f: &Frame, c: &Arc<Node>, strip: bool) {
        let outer = std::mem::replace(&mut self.beside_strip, strip.then_some(c.id));
        let clip = self.members_clip.take();
        let outer_clip = self.enter_member(c, clip.as_ref());
        self.draw_arc(ctx, f, c);
        self.member_clip = outer_clip;
        self.members_clip = clip;
        self.beside_strip = outer;
    }

    /// Note `c` as the member being drawn of a clip group whose clipping path is `clip`, if it is one
    /// ([`Self::member_clip`]). Returns what was noted before, to put back after `c`.
    fn enter_member(&mut self, c: &Arc<Node>, clip: Option<&Arc<(BezPath, FillRule)>>) -> Option<(usize, Arc<(BezPath, FillRule)>)> {
        std::mem::replace(&mut self.member_clip, clip.map(|clip| (Arc::as_ptr(c) as usize, clip.clone())))
    }

    /// Draw `run`, members of a container around the isolated object that follow each other, dimmed as
    /// one. A run of ruler guides alone draws nothing, so it gets no dimmed pass.
    fn draw_dimmed_run(&mut self, ctx: &mut RenderContext, f: &Frame, run: &[Arc<Node>]) {
        if run.iter().all(|c| c.is_ruler_guide()) {
            return;
        }
        if f.opts.isolation_dim <= 0.0 || f.opts.outline || !self.children_blend(f.symbols, run) {
            return self.dimmed(ctx, f, None, &mut |r, c, fr| r.draw_members(c, fr, run));
        }
        // Blending art is drawn over a copy of what is below it: only what is in view, over its bounds.
        let mut shown = run.to_vec();
        shown.retain(|c| !self.skipped(f, c));
        if shown.is_empty() || f.patch_rejected() {
            return;
        }
        let blending = self.children_blend(f.symbols, &shown).then(|| self.offscreen_bounds_of_all(f, &shown));
        self.dimmed(ctx, f, blending, &mut |r, c, fr| r.draw_members(c, fr, &shown));
    }

    /// The box `nodes` are drawn offscreen in together ([`Self::offscreen_bounds_of`]).
    fn offscreen_bounds_of_all(&mut self, f: &Frame, nodes: &[Arc<Node>]) -> Option<Rect> {
        let mut all: Option<Rect> = None;
        for n in nodes {
            let bounds = self.offscreen_bounds_of(f, n)?;
            all = Some(all.map_or(bounds, |b| b.union(bounds)));
        }
        all
    }

    /// Draw `part` of what a clipping path paints with `draw`, dimmed when the clipping path is art
    /// around the isolated object.
    pub(crate) fn dimmed_around(&mut self, ctx: &mut RenderContext, f: &Frame, part: &Arc<Node>, draw: &mut group::Content) {
        if !self.is_around_isolated(f, part) {
            return draw(self, ctx, f);
        }
        let part = std::slice::from_ref(part);
        let blending = self.children_blend(f.symbols, part).then(|| self.offscreen_bounds_of_all(f, part));
        self.dimmed(ctx, f, blending, draw);
    }

    /// Cull bounds of `n` (symbol instances measured by their art box from `symbols`): cached when
    /// it is a node of the tree being drawn.
    fn node_bounds(&mut self, symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        match self.geom.get(&geom_key(n)) {
            // The entry keeps its node alive, so the address is that node's.
            Some(e) if std::ptr::eq(Arc::as_ptr(&e.node), n) && e.raster_ppi == raster_ppi_bits(symbols) => e.bounds,
            _ => fx::cull_bounds(symbols, n),
        }
    }

    /// The box `a` is drawn offscreen in: its cull bounds ([`Self::frame_bounds_of`]) grown as
    /// [`Self::with_widened_strokes`] grows them. `None`, for the whole canvas, when they don't
    /// follow the art of a symbol that `a` shows ([`Self::shows_unmeasured_symbol`]).
    pub(crate) fn offscreen_bounds_of(&mut self, f: &Frame, a: &Arc<Node>) -> Option<Rect> {
        if self.shows_unmeasured_symbol(f, a) {
            return None;
        }
        let bounds = self.frame_bounds_of(f, a)?;
        Some(self.with_widened_strokes(f.symbols, f.px, a, bounds))
    }

    /// Whether `n`, drawn in `f`, shows a symbol that holds itself or nests too deep
    /// ([`SymbolBoxes::depth`]), as an instance or in type ([`crate::node_checks::draws_symbol`]). The
    /// bounds of `n` don't follow the art of that symbol, which can paint outside them.
    fn shows_unmeasured_symbol(&mut self, f: &Frame, n: &Node) -> bool {
        let symbols = f.symbols;
        if symbols.document().symbols.is_empty() || !self.doc_inputs(symbols.document()).has_unmeasured_symbols(symbols) {
            return false;
        }
        crate::node_checks::draws_symbol(f.opts, f.doc, n, &|name: &str| symbols.symbol(name).is_some() && symbols.depth(name).is_none())
    }

    /// [`Self::offscreen_bounds_of`] of a node reached through the tree walk ([`Self::node_bounds`]).
    fn offscreen_node_bounds(&mut self, f: &Frame, n: &Node) -> Option<Rect> {
        if self.shows_unmeasured_symbol(f, n) {
            return None;
        }
        let bounds = self.node_bounds(f.symbols, n)?;
        Some(self.with_widened_strokes(f.symbols, f.px, n, bounds))
    }

    /// `bounds`, the cull bounds of `n`, grown by how far the strokes that a frame of `px` points
    /// per output pixel draws wider than their weight can paint past them, less the two output
    /// pixels that an offscreen region leaves around its box ([`group::area`]). A long reach is cut
    /// to what the strokes paint: a path's by its shape ([`grown_by_widened`]), and a group's or
    /// layer's by its members. The box is kept with the cached bounds, unless it depends on the
    /// document's brushes, inline graphics or 9-slice scaling of character strokes.
    pub(crate) fn with_widened_strokes(&mut self, symbols: &SymbolBoxes, px: f64, n: &Node, bounds: Rect) -> Rect {
        if self.hairlines_of(symbols, n) <= 2.0 {
            return bounds;
        }
        let key = geom_key(n);
        let entry = self.geom.get(&key).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n));
        if let Some((at, grown)) = entry.and_then(|e| e.widened)
            && at == px.to_bits()
        {
            return grown;
        }
        let (reach, outside) = self.reach_past(symbols, n, Some(px));
        let past = (reach - px * 2.0).max(0.0);
        let grown = match members(n) {
            Some(children) if is_long_reach(past, px) => {
                let mut all = bounds;
                for c in children.iter().filter(|c| c.visible) {
                    let _mode = enter_layer(c);
                    if let Some(b) = self.bounds_of(symbols, c) {
                        all = all.union(self.with_widened_strokes(symbols, px, c, b));
                    }
                }
                all
            }
            _ => grown_by_widened(n, bounds, past, px),
        };
        if !outside && let Some(e) = self.geom.get_mut(&key).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n)) {
            e.widened = Some((px.to_bits(), grown));
        }
        grown
    }

    /// The most that the strokes of `n` drawn wider than their weight can paint past its cull bounds
    /// at any zoom, in output pixels, two of them included: 0 without strokes, and in Outline view,
    /// which draws paths as thin lines. Kept with the cached bounds, so that culling measures an
    /// object once whatever the view shows; the bounds are let go when the symbols or brushes it
    /// depends on change ([`Self::check_symbols`]).
    fn hairlines_of(&mut self, symbols: &SymbolBoxes, n: &Node) -> f64 {
        let members = members(n);
        if members.is_none() && LayerMode::now().is_some_and(|m| m.outline) {
            return 0.0;
        }
        let key = geom_key(n);
        let entry = self.geom.get(&key).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n));
        if let Some(most) = entry.and_then(|e| e.hairlines) {
            return most;
        }
        let most = match members {
            Some(children) => {
                let mut most: f64 = 0.0;
                for c in children.iter().filter(|c| c.visible) {
                    let _mode = enter_layer(c);
                    most = most.max(self.hairlines_of(symbols, c));
                }
                most
            }
            None => {
                let (most, outside) = self.reach_past(symbols, n, None);
                if outside {
                    self.note_brush_library(symbols);
                }
                most
            }
        };
        if let Some(e) = self.geom.get_mut(&key).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n)) {
            e.hairlines = Some(most);
        }
        most
    }

    /// How far the strokes of `n` drawn wider at `px` points per output pixel can paint past its cull
    /// bounds, or at any zoom when `px` is None, in output pixels, and whether that depends on the
    /// document outside `n` ([`SymbolReach::past_bounds`]). What symbol art adds is kept for the
    /// other objects of the frame that show it.
    fn reach_past(&mut self, symbols: &SymbolBoxes, n: &Node, px: Option<f64>) -> (f64, bool) {
        #[cfg(test)]
        {
            self.reaches_measured += 1;
        }
        if !self.measures_in(symbols.document()) {
            return SymbolReach::widened(px).past_bounds(symbols, n);
        }
        let at = self.reaches.iter().position(|r| r.is_at(px)).unwrap_or_else(|| {
            if self.reaches.len() >= REACHES_KEPT {
                self.reaches.remove(0);
            }
            self.reaches.push(SymbolReach::widened(px));
            self.reaches.len() - 1
        });
        match self.reaches.get_mut(at) {
            Some(known) => known.past_bounds(symbols, n),
            None => SymbolReach::widened(px).past_bounds(symbols, n),
        }
    }

    /// Start measuring widened strokes in `docs`, which have the same symbols and brushes
    /// ([`Self::reach_past`]), and let go of what was measured before.
    pub(crate) fn measure_reaches_in(&mut self, docs: &[&Document]) {
        self.reaches.clear();
        self.reaches_of = docs.iter().map(|doc| std::ptr::from_ref(*doc) as usize).collect();
    }

    /// Whether widened strokes are being measured in `doc` ([`Self::measure_reaches_in`]).
    fn measures_in(&self, doc: &Document) -> bool {
        self.reaches_of.contains(&(std::ptr::from_ref(doc) as usize))
    }

    /// Whether `n` with cull bounds `b` can paint in frame `f`: its bounds meet the view, or its
    /// strokes drawn wider than their weight reach into it from outside.
    fn in_view(&mut self, f: &Frame, n: &Node, b: Rect) -> bool {
        near_view(f, b, 2.0)
            || near_view(f, b, self.hairlines_of(f.symbols, n)) && near_view(f, self.with_widened_strokes(f.symbols, f.px, n, b), 2.0)
    }

    /// Level of detail: whether `n` with cull bounds `b` is a leaf smaller than a quarter pixel in
    /// frame `f`, which is invisible, unless its strokes drawn wider than their weight reach more than
    /// [`SMALL_REACH`] output pixels past its bounds. A path is measured by the miters it has. Any
    /// other object is measured by its miter limits, and twice the reach is let by: type counts its
    /// strokes at twice the width they are drawn at.
    fn too_small(&mut self, f: &Frame, n: &Node, b: Rect) -> bool {
        if n.is_container() || b.width() >= f.px * 0.25 || b.height() >= f.px * 0.25 {
            return false;
        }
        // The kept reach includes two output pixels, and the box of the widened strokes one.
        let reach = self.hairlines_of(f.symbols, n) - 2.0;
        let near = b.inflate(f.px * (SMALL_REACH + 1.0), f.px * (SMALL_REACH + 1.0));
        reach <= SMALL_REACH || widened_box(n, f.px).map_or(reach <= SMALL_REACH * 2.0, |drawn| near.contains_rect(drawn))
    }

    /// The children of a knockout group ([`Node::knockout_elements`]). Each element first erases
    /// what the elements below it drew wherever it paints (its knockout shape: its coverage at full
    /// object opacity without its opacity mask, or as drawn when its opacity and mask define the
    /// knockout shape), then adds itself: it composites against the group's backdrop instead of
    /// over the elements below it (the art below the group when the group is non-isolated and
    /// drawn over a copy of it, see [`Self::group`] and [`Self::knockout_over`]). An element that may
    /// draw nested knockout groups is drawn once after [`group::MAX_KNOCKOUT_PASSES`] enclosing
    /// elements drawn in passes ([`Self::knockout_once`]).
    pub(crate) fn draw_knockout(&mut self, ctx: &mut RenderContext, f: &Frame, children: &[Arc<Node>]) {
        self.draw_knockout_elements(ctx, f, children, false);
    }

    /// [`Self::draw_knockout`], or with `as_shape` only the area that the elements knock out together.
    fn draw_knockout_elements(&mut self, ctx: &mut RenderContext, f: &Frame, children: &[Arc<Node>], as_shape: bool) {
        if f.reject_patch() {
            return;
        }
        let backdrop = self.backdrop.take();
        let clip = self.members_clip.take();
        /// Visit the elements in paint order, applying frame exclusions before flattening neutral containers.
        fn elements(f: &Frame, children: &[Arc<Node>], draw: &mut impl FnMut(&Arc<Node>)) {
            for c in children.iter().filter(|c| !crate::node_checks::left_out(f.opts, f.doc, c)) {
                match c.children() {
                    Some(ch) if c.passes_knockout_through() => elements(f, ch, draw),
                    _ => draw(c),
                }
            }
        }
        let mut pieces: Vec<Arc<Node>> = vec![];
        let mut strip_candidates = (self.shows_thin(f) && !f.opts.outline).then(Vec::new);
        if !f.opts.outline {
            elements(f, children, &mut |c| {
                if c.extras().warp_piece {
                    pieces.push(c.clone());
                }
                if let Some(elements) = &mut strip_candidates {
                    elements.push(c.clone());
                }
            });
        }
        // The area that the pieces knock out needs no pixels.
        let read = self.read_warp_tiles(f, if as_shape { &[] } else { &pieces }, true);
        if backdrop.is_some() {
            pieces.clear();
        }
        let images = self.warp_images(pieces);
        let edge_over = images.as_ref().and_then(|i| self.warp_edges(f, i));
        let outline = |image: usize| images.as_ref().and_then(|i| Some((i.outlines.get(image)?, i.shape(image)?)));
        // Each piece's image and the sides it stops at, in the order of the pieces.
        let mut places = images.iter().flat_map(|i| &i.image_of).zip(edge_over.iter().flat_map(|e| e.iter()));
        // The pieces of one mesh-warped image that follow each other, as they are drawn.
        let mut run: (usize, Vec<Arc<Node>>) = (0, vec![]);
        let mut draw = |c: &Arc<Node>, index: Option<usize>| {
            let place = if c.extras().warp_piece { places.next() } else { None };
            let straight = c.extras().warp_piece && painted_straight(c);
            if self.layer_is_full() || straight && effects::collapsed_warp_piece(c) {
                return;
            }
            if straight
                && let Some((&Some(image), sides)) = place
                && let Some(drawn) = self.widened_piece(f, c, Some(*sides))
            {
                if image != run.0 {
                    self.draw_warp_pieces(ctx, f, outline(run.0), std::mem::take(&mut run.1), as_shape);
                    run.0 = image;
                }
                if !self.layer_is_full() {
                    run.1.push(drawn);
                }
                return;
            }
            self.draw_warp_pieces(ctx, f, outline(run.0), std::mem::take(&mut run.1), as_shape);
            // A piece over a backdrop, or given another look, reaches past its triangle too.
            let widened = self.widened_piece(f, c, None);
            let c = widened.as_ref().unwrap_or(c);
            if self.layer_is_full() || self.skipped(f, c) {
                return;
            }
            let beside = index.is_some_and(|i| self.strips_beside(f, strip_candidates.as_deref().unwrap_or_default(), i));
            let outer = std::mem::replace(&mut self.beside_strip, beside.then_some(c.id));
            let outer_clip = self.enter_member(c, clip.as_ref());
            self.draw_knockout_element(ctx, f, c, (as_shape, beside), backdrop.as_ref());
            self.member_clip = outer_clip;
            self.beside_strip = outer;
        };
        if let Some(strips) = &strip_candidates {
            for (i, c) in strips.iter().enumerate() {
                draw(c, Some(i));
            }
        } else {
            elements(f, children, &mut |c| draw(c, None));
        }
        self.draw_warp_pieces(ctx, f, outline(run.0), run.1, as_shape);
        self.warp_tiles.truncate(read);
        self.members_clip = clip;
        self.backdrop = backdrop;
    }

    /// Draw one knockout element or its shape.
    fn draw_knockout_element(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        c: &Arc<Node>,
        (as_shape, beside): (bool, bool),
        backdrop: Option<&Arc<vello_cpu::Pixmap>>,
    ) {
        // The passes of an element open layers, so what the context holds is rendered before them.
        self.render_queued(ctx);
        // An opaque fill with binary coverage replaces its knockout shape exactly. At smooth
        // edges, the intermediate rounding of the erase and add passes can differ from source-over.
        if f.opts.anti_alias == AntiAlias::None
            && crate::node_checks::opaque_knockout_fill(c)
            && (beside || !self.shows_thin(f) || !self.knockout_fill_has_smooth_edges(f, c))
        {
            self.draw_arc(ctx, f, c);
            return;
        }
        // Each pass draws the element, and so every knockout group in it, again. Elements
        // drawing only plain leaves, type and effects included, cannot multiply the work of
        // nested groups, and neither can a piece of a mesh-warped image that is erased by its
        // outline.
        let nests = !crate::node_checks::draws_only_leaves(c) && c.knocked_out_outline().is_none();
        if !as_shape && nests && self.knockout_passes >= group::MAX_KNOCKOUT_PASSES {
            return self.knockout_once(ctx, f, c, backdrop);
        }
        self.knockout_passes += u32::from(nests);
        if as_shape {
            self.knockout_pass(ctx, f, c, Compose::SrcOver);
        } else {
            let made = self.made_art();
            self.knockout_pass(ctx, f, c, Compose::DestOut);
            self.drawing_again(made, |r| r.knockout_add(ctx, f, c, backdrop));
        }
        self.knockout_passes -= u32::from(nests);
    }

    /// Check whether a knockout fill has smooth edges in the part of its path that the frame draws.
    fn knockout_fill_has_smooth_edges(&mut self, f: &Frame, c: &Arc<Node>) -> bool {
        if f.opts.outline {
            return false;
        }
        let rule = match c.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => rule,
            _ => return false,
        };
        let Some(path) = self.path_of(f.symbols, c) else { return false };
        let path = if crate::guard::needs_cut(path.control_box(), f.view) {
            let band = crate::guard::band(f.visible, 0.0);
            Cow::Owned(crate::guard::clip_fill(&path, band, super::paint::cut_tolerance(f)))
        } else {
            Cow::Borrowed(path.as_ref())
        };
        crate::thin::has_smooth_shapes(f.view, &path, crate::thin::Outline::Fill(rule))
    }

    /// The children of a knockout group on the way down to the isolated object, whose id and ancestry
    /// `isolation` holds: the elements on the way draw as usual, and each run of elements around them
    /// draws dimmed as one ([`Self::draw_dimmed_knockout`]).
    fn draw_knockout_around(&mut self, ctx: &mut RenderContext, f: &Frame, children: &[Arc<Node>], isolation: (NodeId, &[NodeId])) {
        if f.reject_patch() {
            return;
        }
        let mut runs = vec![];
        knockout_runs(f, children, isolation, false, &mut runs);
        for (place, elements) in &runs {
            if f.patch_rejected() {
                return;
            }
            match place {
                KnockoutPlace::Around => self.draw_dimmed_knockout(ctx, f, elements),
                KnockoutPlace::OnTheWay => self.draw_knockout(ctx, f, elements),
                KnockoutPlace::Isolated => {
                    let settled = std::mem::replace(&mut self.isolation_settled, true);
                    self.draw_knockout(ctx, f, elements);
                    self.isolation_settled = settled;
                }
            }
        }
    }

    /// Draw `elements` of a knockout group, which follow each other, at
    /// [`RenderOptions::isolation_dim`]: what the group shows below them fades out where they knock it
    /// out, and they fade in as they draw together.
    fn draw_dimmed_knockout(&mut self, ctx: &mut RenderContext, f: &Frame, elements: &[Arc<Node>]) {
        if f.opts.isolation_dim <= 0.0 {
            return;
        }
        let mut shown = elements.to_vec();
        // Keep warp pieces for shared-edge detection and cull them after widening.
        shown.retain(|c| c.extras().warp_piece || (!c.is_ruler_guide() && !self.skipped(f, c)));
        if shown.is_empty() || f.patch_rejected() {
            return;
        }
        let settled = std::mem::replace(&mut self.isolation_settled, true);
        // What the context holds is rendered before the layers open.
        self.render_queued(ctx);
        let made = self.made_art();
        self.faded_knockout(ctx, f, &shown, Compose::DestOut);
        self.drawing_again(made, |r| r.faded_knockout(ctx, f, &shown, Compose::Plus));
        self.isolation_settled = settled;
    }

    /// Draw `elements` of a knockout group in a layer composited with `compose` at
    /// [`RenderOptions::isolation_dim`]: the area they knock out (`DestOut`), or the elements (`Plus`).
    fn faded_knockout(&mut self, ctx: &mut RenderContext, f: &Frame, elements: &[Arc<Node>], compose: Compose) {
        let dim = f.opts.isolation_dim.clamp(0.0, 1.0);
        let as_shape = compose == Compose::DestOut;
        ctx.set_transform(Affine::IDENTITY);
        ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, compose)), Some(dim), None, None);
        self.nested += 1;
        self.layer_content(ctx, f, &mut |r, c, fr| r.draw_knockout_elements(c, fr, elements, as_shape));
        self.nested -= 1;
        ctx.pop_layer();
    }

    /// Whether `n` is art around the isolated object, which draws dimmed, and not dimmed with the art
    /// it is part of already.
    fn is_around_isolated(&mut self, f: &Frame, n: &Node) -> bool {
        self.isolation_path(f).is_some_and(|(_, path)| !path.contains(&n.id))
    }

    /// Draw `pieces` of one mesh-warped image ([`Self::widened_piece`]), which follow each other in a
    /// knockout group, as one element. In a layer of their own they knock each other out and fill
    /// every pixel the image touches, so no seams show. `outline`, the area that all the pieces of
    /// the image show, then clips the layer. It keeps them out of the other images of the group and
    /// gives the image's outer edge its coverage once however many pieces meet there. With it comes
    /// the area that they knock out, which reaches past an image that covers less than its pieces. The
    /// limit on made art admits or leaves out all of them, so it erases nothing under a piece that isn't
    /// drawn. With `as_shape`, only the area that they knock out is drawn.
    fn draw_warp_pieces(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        outline: Option<(&BezPath, &BezPath)>,
        mut pieces: Vec<Arc<Node>>,
        as_shape: bool,
    ) {
        if pieces.is_empty() || f.patch_rejected() || self.layer_is_full() {
            return;
        }
        pieces.retain(|c| {
            if self.skipped(f, c) {
                return false;
            }
            let left_out = self.leaves_out_made(f, c);
            if left_out {
                self.count_left_out();
            }
            !left_out
        });
        if pieces.is_empty() {
            return;
        }
        self.render_queued(ctx);
        let layer = |ctx: &mut RenderContext, clip: Option<&BezPath>, compose: Compose| {
            ctx.set_transform(f.view);
            ctx.set_fill_rule(fill_rule(FillRule::NonZero));
            ctx.push_layer(clip, Some(BlendMode::new(Mix::Normal, compose)), None, None, None);
        };
        let (shown, shape) = outline.unzip();
        layer(ctx, shape, if as_shape { Compose::SrcOver } else { Compose::DestOut });
        ctx.set_paint(f.ink.fixed([255, 255, 255, 255]));
        // One after the other, as they are painted below: in a pixel that two pieces cover in part, one
        // path of both would erase the sum of what they cover, which is more than they paint there.
        for shape in pieces.iter().filter_map(|p| p.knockout_outline()?.path_data()) {
            ctx.fill_path(&shape.to_bezpath());
        }
        ctx.pop_layer();
        if as_shape {
            return;
        }
        // The outline cuts the pieces before they are added, as a clip does in
        // [`Self::group_offscreen`].
        layer(ctx, None, Compose::Plus);
        if shown.is_some() {
            layer(ctx, shown, Compose::SrcOver);
        }
        self.nested += 1;
        let outer = std::mem::replace(&mut self.in_warp_run, true);
        for piece in &pieces {
            let made = self.made_art();
            self.knockout_pass(ctx, f, piece, Compose::DestOut);
            self.drawing_again(made, |r| r.knockout_pass(ctx, f, piece, Compose::Plus));
        }
        self.in_warp_run = outer;
        self.nested -= 1;
        if shown.is_some() {
            ctx.pop_layer();
        }
        ctx.pop_layer();
    }

    /// Whether `n` is the knockout element being drawn as its shape (see [`Self::draw_knockout`]).
    pub(super) fn is_shape(&self, n: &Node) -> bool {
        self.shape_of == n as *const Node as usize
    }
}

/// Where an element of a knockout group lies from the isolated object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KnockoutPlace {
    /// It is the isolated object, or one of its members.
    Isolated,
    /// It holds the isolated object.
    OnTheWay,
    /// It is art around the isolated object.
    Around,
}

/// Add the elements among `children` of a knockout group to `runs`, in paint order: each element that
/// holds the isolated object alone, and the others that follow each other in one place together.
/// Containers that pass the knockout through give their members, as in [`Renderer::draw_knockout`].
/// `isolated` is the isolated object's id and its ancestry, and `inside` whether `children` are its own.
fn knockout_runs(f: &Frame, children: &[Arc<Node>], isolated: (NodeId, &[NodeId]), inside: bool, runs: &mut Vec<(KnockoutPlace, Vec<Arc<Node>>)>) {
    for c in children.iter().filter(|c| !crate::node_checks::left_out(f.opts, f.doc, c)) {
        let inside = inside || c.id == isolated.0;
        if let Some(members) = c.children().filter(|_| c.passes_knockout_through()) {
            knockout_runs(f, members, isolated, inside, runs);
            continue;
        }
        let place = if inside {
            KnockoutPlace::Isolated
        } else if isolated.1.contains(&c.id) {
            KnockoutPlace::OnTheWay
        } else {
            KnockoutPlace::Around
        };
        match runs.last_mut() {
            Some((last, run)) if *last == place && place != KnockoutPlace::OnTheWay => run.push(c.clone()),
            _ => runs.push((place, vec![c.clone()])),
        }
    }
}

/// A clipping path and the members it clips ([`split_clip`]).
type ClipSplit<'a> = (&'a Arc<Node>, Cow<'a, [Arc<Node>]>);

/// The clipping path among `children`, the members of a clip group or clipping layer
/// ([`vectorcraft_doc::clipping_path_in`]), and the members it clips, bottom to top: borrowed when
/// the clipping path is the bottom or top member, gathered when it lies between others.
fn split_clip(children: &[Arc<Node>]) -> Option<ClipSplit<'_>> {
    let (below, from) = children.split_at_checked(vectorcraft_doc::clipping_path_in(children)?)?;
    let (clip, above) = from.split_first()?;
    let rest = match (below, above) {
        ([], rest) | (rest, []) => Cow::Borrowed(rest),
        _ => Cow::Owned(below.iter().chain(above).cloned().collect()),
    };
    Some((clip, rest))
}
