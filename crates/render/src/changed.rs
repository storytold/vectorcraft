//! What draws differently after an edit, or once placed documents' bitmaps are ready, so a view
//! can draw again only there.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::bez::{CORNER_COS, has_length, tangent};
use craft_geom::{Affine, CubicBez, ParamCurve, PathData, PathSeg, Point, Rect, SubPath, Vec2};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, Document, Knockout, LineCap, LineJoin, MAX_INLINE_DEPTH, Node, NodeExtras, NodeId, NodeKind, StrokeAlign,
    StrokeLayer, SymbolBoxes,
};

use crate::placed_document::{LayerMode, enter_layer};

/// What may draw differently in a document than in its version before an edit ([`changed`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Changed {
    Nothing,
    /// This area of the document, outside of which every pixel draws as before.
    Area(Rect),
    Everything,
}

impl Changed {
    /// What may draw differently after this change and `other`: everything when either is,
    /// else both areas.
    pub fn and(self, other: Changed) -> Changed {
        match (self, other) {
            (Changed::Everything, _) | (_, Changed::Everything) => Changed::Everything,
            (Changed::Area(a), Changed::Area(b)) => Changed::Area(a.union(b)),
            (Changed::Area(a), Changed::Nothing) | (Changed::Nothing, Changed::Area(a)) => Changed::Area(a),
            (Changed::Nothing, Changed::Nothing) => Changed::Nothing,
        }
    }
}

/// What draws differently in `doc` once the bitmaps of the placed documents' `files` are ready
/// ([`crate::placed_document::made_between`]): the bounds of everything the objects that show
/// them paint, measured as [`changed`] measures an object that changed. Everything when the art
/// of a symbol, a graph design, a pattern or a brush shows one of them (it draws wherever it is
/// used), or while a pattern is edited.
pub fn placed_area(doc: &Document, files: &HashSet<String>) -> Changed {
    if files.is_empty() {
        return Changed::Nothing;
    }
    let mut elsewhere =
        doc.symbols.iter().map(|s| &s.art).chain(doc.graph_designs.iter().map(|g| &g.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    if doc.pattern_edit.is_some()
        || elsewhere.any(|n| shows(n, files))
        || vectorcraft_brush::library(doc).iter().any(|b| b.art().into_iter().any(|n| shows(n, files)))
    {
        return Changed::Everything;
    }
    let symbols = doc.symbol_boxes();
    let mut area = None;
    for layer in &doc.layers {
        add_placed(&symbols, layer, files, &mut area);
    }
    area.map_or(Changed::Nothing, Changed::Area)
}

/// Does `n`, a member of it or the art of an opacity mask in it show one of `files`?
fn shows(n: &Node, files: &HashSet<String>) -> bool {
    matches!(&n.kind, NodeKind::PlacedDocument(p) if files.contains(&p.key))
        || n.extras().mask.as_ref().is_some_and(|m| shows(&m.art, files))
        || n.children().is_some_and(|c| c.iter().any(|c| shows(c, files)))
}

/// Add to `area` what `n` paints where it shows one of `files`: each member of a group or layer
/// whose members draw each on their own (unless its opacity mask shows one), and any other object
/// whole.
fn add_placed(symbols: &SymbolBoxes, n: &Node, files: &HashSet<String>, area: &mut Option<Rect>) {
    match members(n) {
        Some(children) if !n.extras().mask.as_ref().is_some_and(|m| shows(&m.art, files)) => {
            for c in children {
                add_placed(symbols, c, files, area);
            }
        }
        _ if shows(n, files) => *area = craft_geom::union_opt(*area, crate::painted_bounds_with(symbols, n)),
        _ => {}
    }
}

/// What may draw differently in `new` than in `old`, the version before an edit: the bounds of
/// everything the objects that changed paint, before and after the edit ([`crate::painted_bounds`]),
/// or everything when more than the art in the layers changed, or while a pattern is edited (its
/// art also draws in the copies round it). Objects that an edit doesn't touch
/// keep their identity, so this costs what changed, not the size of the document.
pub fn changed(old: &Document, new: &Document) -> Changed {
    changed_with(old, new, None, &crate::RenderOptions::default(), 0.0, &mut None, &|_| false)
}

impl crate::Renderer {
    /// [`changed`], measured through this renderer (`Renderer::bounds_of`): what it drew of `old`
    /// it measured to draw it, and what it measures of `new`, a 3D effect's art included, it holds
    /// to draw that with `opts`; the objects `opts` leaves out (hidden, templates and guides the
    /// view hides, the instance a symbol is edited from) draw nothing. The view that drew `old`
    /// with this renderer and `opts` asks this. With Overprint Preview or Separations Preview the
    /// renderer draws copies of the objects (`proof::prepare`), so they are measured afresh and
    /// nothing is held. Strokes are measured at their own weight; [`Self::changed_at`] measures them
    /// as a view draws them.
    pub fn changed(&mut self, old: &Document, new: &Document, opts: &crate::RenderOptions) -> Changed {
        self.changed_at(old, new, opts, 0.0)
    }

    /// [`Self::changed`] in a view of `px` points per output pixel, which draws thin strokes wider
    /// than their weight: the area takes in what their miters and caps paint there. Arrowheads are
    /// drawn at the stroke's own weight in every view.
    pub fn changed_at(&mut self, old: &Document, new: &Document, opts: &crate::RenderOptions, px: f64) -> Changed {
        self.changed_until(old, new, opts, px, &|_| false)
    }

    /// [`Self::changed_at`] that gives [`Changed::Everything`] as soon as `whole` holds for the area that the
    /// objects compared so far changed, and measures no more objects then. `whole` must hold for every area
    /// that contains one it holds for.
    pub fn changed_until(&mut self, old: &Document, new: &Document, opts: &crate::RenderOptions, px: f64, whole: &dyn Fn(Rect) -> bool) -> Changed {
        // What is measured here is held to be drawn with `opts`.
        let _reads = crate::placed_document::CanvasReads::of(opts);
        self.draft_three_d(opts.three_d_draft);
        // Trim View clips each draw when blending reaches the page and clips one composited
        // layer otherwise. Changing modes can change unchanged art at an artboard edge.
        if opts.trim && !old.artboards.is_empty() {
            // `children_blend` caches the groups it reads in `blends`, which holds their nodes,
            // so this counts as a measurement for `finish_measurement_only`.
            self.measuring = true;
            let before = crate::proof::prepare(old, opts, &mut self.proof_art);
            let after = crate::proof::prepare(new, opts, &mut self.proof_art);
            let overprints = crate::proof::overprints(opts);
            let old_symbols = before.symbol_boxes().with_darkened_files(overprints).with_brush_check(vectorcraft_brush::is_brush);
            let new_symbols = after.symbol_boxes().with_darkened_files(overprints).with_brush_check(vectorcraft_brush::is_brush);
            if self.children_blend(&old_symbols, &before.layers) != self.children_blend(&new_symbols, &after.layers) {
                return Changed::Everything;
            }
        }
        // A change outside the layers (symbol definitions among them) redraws everything without
        // measuring anything here; the caches still age so that bounds kept for the old
        // definitions expire.
        if new.pattern_edit.is_some() || !old.same_outside_layers(new) {
            self.measuring = true;
            return Changed::Everything;
        }
        // Both versions have the same symbols and brushes.
        self.measure_reaches_in(&[old, new]);
        let mut inks = self.placed_inks.take();
        let renderer = (!crate::proof::overprints(opts)).then_some(&mut *self);
        let changed = changed_with(old, new, renderer, opts, px, &mut inks, whole);
        self.placed_inks = inks;
        self.measure_reaches_in(&[]);
        changed
    }

    /// Let go of the art made to measure objects ([`crate::Renderer::changed`]) and held for this
    /// renderer to draw them: another one draws the frame.
    pub fn let_go_of_measured(&mut self) {
        self.measured.clear();
        self.measured_fx_geom.clear();
        self.measured_bytes = 0;
        self.pass_bounds.clear();
        self.pass_pieces.clear();
        self.pass_brushes.clear();
        self.pass_result_art.clear();
        self.three_d_bounds.retain(|_, e| e.0.strong_count() > 0);
        self.three_d_kept = self.three_d_bounds.len();
        self.rasterize_bounds.retain(|_, e| e.0.strong_count() > 0);
        self.shown_bounds.retain(|_, e| e.0.strong_count() > 0);
        self.shown_kept = self.shown_bounds.len();
        self.drawn_effects.retain(|_, e| e.0.strong_count() > 0);
    }

    /// The bytes of the art made to measure objects that this renderer holds to draw them
    /// ([`crate::Renderer::changed`]).
    pub fn measured_bytes(&self) -> usize {
        self.measured_bytes
    }
}

fn changed_with(
    old: &Document,
    new: &Document,
    renderer: Option<&mut crate::Renderer>,
    opts: &crate::RenderOptions,
    px: f64,
    inks: &mut Option<crate::proof::PlacedInks>,
    whole: &dyn Fn(Rect) -> bool,
) -> Changed {
    if new.pattern_edit.is_some()
        || !old.same_outside_layers(new)
        || crate::proof::placed_inks_changed(old, new, opts, inks)
        || crate::proof::drawn_symbols_changed(old, new, opts)
    {
        return Changed::Everything;
    }
    let (reach, sources) = (SymbolReach::widened(Some(px)), (None, None));
    let mut diff = Diff { old: old.symbol_boxes(), new: new.symbol_boxes(), area: None, whole, done: false, renderer, opts, px, reach, sources };
    // Measured as the frames with `opts` draw ([`crate::Renderer::cross_placed`]).
    let _mode = LayerMode { options: opts.dim_templates && !opts.skip_templates, outline: opts.outline, images: new.setup.outline_images }.enter();
    diff.children(&old.layers, &new.layers);
    if diff.done {
        return Changed::Everything;
    }
    diff.area.map_or(Changed::Nothing, Changed::Area)
}

/// The pixels of a `w`×`h` render through `view` that drawing `area` again covers, as x0, y0, x1,
/// y1: its box in the view, grown by two pixels: for the anti-aliased edges, and for the pieces of a
/// mesh-warped image, which are drawn up to 2^(1/4) pixels wider along both axes of the page
/// (`Renderer::widened_piece`). None when it covers none.
pub fn view_pixels(area: Rect, view: Affine, w: u32, h: u32) -> Option<[u32; 4]> {
    let r = view.transform_rect_bbox(area).inflate(2.0, 2.0);
    if ![r.x0, r.y0, r.x1, r.y1].iter().all(|c| c.is_finite()) {
        return None;
    }
    let (x0, y0) = (r.x0.floor().max(0.0), r.y0.floor().max(0.0));
    let (x1, y1) = (r.x1.ceil().min(f64::from(w)), r.y1.ceil().min(f64::from(h)));
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, x1 as u32, y1 as u32])
}

/// The objects that moved between two versions of a document, all by the same distance, when that
/// is all that changed ([`moved_rigidly`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Moved {
    /// The objects that moved, the outermost of them, in the order they are drawn. Empty when
    /// nothing moved.
    pub ids: Vec<NodeId>,
    /// How far they moved, in points.
    pub by: Vec2,
    /// The groups and layers that hold them ([`passes_through`]).
    within: HashSet<NodeId>,
}

impl Moved {
    /// The objects of `doc` to leave out to draw only what moved: each layer that holds none of it,
    /// and each other member of the groups and layers that hold it.
    pub fn others(&self, doc: &Document) -> HashSet<NodeId> {
        let moved: HashSet<NodeId> = self.ids.iter().copied().collect();
        let mut others = HashSet::new();
        let mut held: Vec<&[Arc<Node>]> = vec![&doc.layers];
        while let Some(nodes) = held.pop() {
            for n in nodes.iter().filter(|n| !moved.contains(&n.id)) {
                match members(n).filter(|_| self.within.contains(&n.id)) {
                    Some(m) => held.push(m),
                    None => {
                        others.insert(n.id);
                    }
                }
            }
        }
        others
    }

    /// `doc` without the objects that moved: each of them hidden where [`moved_rigidly`] found it.
    /// The objects that did not move stay as they are in `doc`, so a renderer that drew them keeps
    /// what it made for them.
    pub fn without(&self, doc: &Document) -> Document {
        let moved: HashSet<NodeId> = self.ids.iter().copied().collect();
        let mut out = doc.clone();
        hide_moved(&mut out.layers, &moved, &self.within);
        out
    }
}

/// Hide each of `nodes` that `moved` holds, and those among the members of the groups and layers
/// `within` holds ([`Moved::without`]).
fn hide_moved(nodes: &mut [Arc<Node>], moved: &HashSet<NodeId>, within: &HashSet<NodeId>) {
    for n in nodes {
        if moved.contains(&n.id) {
            Arc::make_mut(n).visible = false;
        } else if within.contains(&n.id)
            && members(n).is_some()
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            hide_moved(children, moved, within);
        }
    }
}

/// What moved in `new` since `old`, the version before an edit, when only that changed: objects
/// that each moved as a whole, all by the same distance, and draw the same wherever they are (a
/// path, compound path or group painted with solid colors in Normal mode, without effects:
/// [`draws_alone`]), held in groups and layers that draw their members each on their own and as
/// they are ([`passes_through`]). None when anything else changed, outside an RGB document, while a
/// pattern, an opacity mask or a symbol is edited, and when the page is a knockout group.
pub fn moved_rigidly(old: &Document, new: &Document) -> Option<Moved> {
    if new.color_mode != ColorMode::Rgb
        || new.pattern_edit.is_some()
        || new.mask_edit.is_some()
        || new.symbol_edit.is_some()
        || new.page_knockout
        || !old.same_outside_layers(new)
    {
        return None;
    }
    let mut rigid = Rigid { ids: Vec::new(), within: HashSet::new(), by: Distance::default() };
    rigid.children(&old.layers, &new.layers)?;
    Some(Moved { ids: rigid.ids, by: rigid.by.0.unwrap_or(Vec2::ZERO), within: rigid.within })
}

/// What a document draws with the objects that moved in it and after them
/// ([`crate::Renderer::drawn_around`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnAround {
    /// The box of what moved. None when it draws nothing.
    pub art: Option<Rect>,
    /// The box of each object that did not move, drawn after the first object that did.
    /// A box too large for drag layers calls for a whole frame.
    pub above: Vec<Rect>,
    /// More than two translucent paints of what moved draw over each other somewhere, by their
    /// boxes, or there are more than 256 of them. Drawn on their own first and then over the rest,
    /// they are rounded to whole levels in another order than in the document drawn whole, and with
    /// each more paint over a point the two can differ more there.
    pub stacked: bool,
}

impl crate::Renderer {
    /// What is drawn where `moved` moved to in `doc` ([`DrawnAround`]), measured as this renderer
    /// draws `doc` with `opts` at `px` points per device pixel, where it draws thin strokes wider.
    /// The members of a group or layer that draws them each on their own ([`members`]) are measured
    /// one by one, except those of an Image Trace object. The objects `opts` leaves out are not
    /// measured. What was measured before plug-ins, symbols, fonts or placed files changed is
    /// measured again, as a render does.
    pub fn drawn_around(&mut self, doc: &Document, moved: &Moved, opts: &crate::RenderOptions, px: f64) -> DrawnAround {
        self.drawn_around_with_symbol_budget(doc, moved, opts, px, SYMBOL_REACH_NODES)
    }

    /// Measure drag bounds with a shared budget for walking symbol art.
    pub(crate) fn drawn_around_with_symbol_budget(
        &mut self,
        doc: &Document,
        moved: &Moved,
        opts: &crate::RenderOptions,
        px: f64,
        nodes_left: usize,
    ) -> DrawnAround {
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        self.check_plugins(doc);
        self.check_symbols(doc);
        // What is measured here is held to be drawn with `opts`.
        let _reads = crate::placed_document::CanvasReads::of(opts);
        self.draft_three_d(opts.three_d_draft);
        self.measuring = true;
        let symbols = doc.symbol_boxes();
        // Measured as the frames with `opts` draw ([`crate::Renderer::cross_placed`]).
        let _mode =
            LayerMode { options: opts.dim_templates && !opts.skip_templates, outline: opts.outline, images: doc.setup.outline_images }.enter();
        let mut around = Around {
            moved: moved.ids.iter().copied().collect(),
            within: &moved.within,
            opts,
            symbol_reach: SymbolReach { px, nodes_left, ..Default::default() },
            art: None,
            above: Vec::new(),
            translucent: Translucent::default(),
            seen: false,
        };
        self.drawn_around_in(&symbols, doc, opts, &doc.layers, &mut around);
        DrawnAround { art: around.art, above: around.above, stacked: around.translucent.stacked }
    }

    /// The box of `n`, grown by its widened strokes, including those in inline graphics.
    /// When the reach cannot be measured, the box is too large for drag layers.
    fn drawn_box(&mut self, symbols: &SymbolBoxes, n: &Arc<Node>, around: &mut Around) -> Option<Rect> {
        let b = self.bounds_of(symbols, n)?;
        let stored = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !crate::fx::has_fx(n) && !crate::fx::has_object_fx(n);
        let (reach, _) = widened_reach(n, stored, symbols, None, &mut around.symbol_reach, 0);
        Some(b.inflate(reach, reach))
    }

    /// Count translucent paints in moved art. A faded object draws as one paint.
    /// A faded clipping path draws its fill and stroke separately.
    fn translucent_in(&mut self, symbols: &SymbolBoxes, n: &Arc<Node>, clipping: bool, around: &mut Around) {
        if n.opacity <= 0.0 || around.translucent.stacked || crate::node_checks::left_out(around.opts, symbols.document(), n) {
            return;
        }
        let paints = if n.opacity < 1.0 {
            if clipping {
                let paint = n.clip_paint();
                usize::from(paint.fill.is_some()) + usize::from(paint.stroke.is_some())
            } else {
                1
            }
        } else {
            if let NodeKind::Group { children, .. } = &n.kind {
                let clip = n.clipping_path_index();
                for (index, c) in children.iter().enumerate() {
                    self.translucent_in(symbols, c, clip == Some(index), around);
                }
            }
            let paints = |i: &&AppearanceItem| i.visible() && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
            n.appearance.items.iter().filter(paints).filter(|i| i.opacity() > 0.0 && i.opacity() < 1.0).count()
        };
        if paints > 0
            && let Some(b) = self.drawn_box(symbols, n, around)
        {
            for _ in 0..paints {
                around.translucent.add(b);
            }
        }
    }

    /// [`Self::drawn_around`] of `nodes`, objects of `doc`, into `around`.
    fn drawn_around_in(&mut self, symbols: &SymbolBoxes, doc: &Document, opts: &crate::RenderOptions, nodes: &[Arc<Node>], around: &mut Around) {
        for n in nodes {
            if crate::node_checks::left_out(opts, doc, n) {
                continue;
            }
            // A layer is measured in the mode its Layer Options draw it in.
            let _mode = enter_layer(n);
            if around.moved.contains(&n.id) {
                around.seen = true;
                around.art = craft_geom::union_opt(around.art, self.drawn_box(symbols, n, around));
                self.translucent_in(symbols, n, false, around);
            } else if let Some(m) = members(n).filter(|_| around.within.contains(&n.id) || around.seen && n.extras().trace.is_none()) {
                self.drawn_around_in(symbols, doc, opts, m, around);
            } else if around.seen
                && let Some(b) = self.drawn_box(symbols, n, around)
            {
                around.above.push(b);
            }
        }
    }
}

/// How symbol art was measured: whether its strokes keep their stored widths, whether its unpainted
/// strokes count as painted, and its linear placements. None covers every placement.
type MeasuredAs = (bool, bool, Option<Vec<[u64; 4]>>);

/// Stroke reach at one zoom, or at any, with symbol results by name and by how the art was
/// measured.
#[derive(Default)]
pub(crate) struct SymbolReach {
    px: f64,
    brushes: vectorcraft_brush::BrushLookup,
    // The lookup keeps each brush alive for this measurement.
    by_brush: HashMap<usize, f64>,
    /// The reach of symbol art, and whether it makes `outside` true.
    by_name: HashMap<String, HashMap<MeasuredAs, (f64, bool)>>,
    nodes_left: usize,
    /// Leave out the strokes known not to be drawn wider at this zoom.
    widened_only: bool,
    /// Count every stroke as one that some zoom draws wider, with the reach in output pixels
    /// (`px` is 1).
    any_zoom: bool,
    /// Count strokes without a paint or a weight, and a default stroke on art that has none: a
    /// symbol instance can paint them with its overrides.
    unpainted: bool,
    /// The reach depends on brushes, inline graphics or 9-slice scaling of character strokes.
    outside: bool,
    /// Symbol art nested in itself, or in too many inline graphics, was left out of the reach.
    too_deep: bool,
}

impl SymbolReach {
    /// For the strokes drawn wider at `px` points per output pixel, or for those that any zoom
    /// draws wider when `px` is None.
    pub(crate) fn widened(px: Option<f64>) -> Self {
        Self { px: px.unwrap_or(1.0), nodes_left: SYMBOL_REACH_NODES, widened_only: true, any_zoom: px.is_none(), ..Default::default() }
    }

    /// Whether this measures what [`Self::widened`] of `px` does.
    pub(crate) fn is_at(&self, px: Option<f64>) -> bool {
        px.map_or(self.any_zoom, |px| !self.any_zoom && self.px.to_bits() == px.to_bits())
    }

    /// How far the strokes of `n` that are drawn wider at this zoom
    /// ([`crate::renderer::min_display_width`]) can paint past its cull bounds, two output pixels
    /// included. 0 when every stroke is known to be drawn at its own weight. A stroke that can be
    /// drawn at another weight (in an object with effects, live art, an inline graphic, a type path
    /// or a symbol instance that scales strokes, or with a brush) counts as drawn at half an output
    /// pixel, whatever its own weight. An object whose reach cannot be measured counts for nothing.
    /// When the node budget runs out, keep the reach measured so far. Also whether the reach depends
    /// on the document's brushes, inline graphics or 9-slice scaling of character strokes, which can
    /// change while `n` stays the same.
    ///
    /// At any zoom it is an upper bound in output pixels: overridden symbol art is measured with all
    /// of its strokes painted, and art placed through 9-slice guides at the scales of all the cells.
    pub(crate) fn past_bounds(&mut self, symbols: &SymbolBoxes, n: &Node) -> (f64, bool) {
        fn past(n: &Node, symbols: &SymbolBoxes, known: &mut SymbolReach) -> f64 {
            if let Some(children) = members(n) {
                return children.iter().filter(|c| c.visible).map(|c| past(c, symbols, known)).fold(0.0, f64::max);
            }
            // Only the clipping path's own strokes paint past the region it clips the rest to.
            if let Some(clip) = clipping_member(n) {
                return past(clip, symbols, known);
            }
            let stored = known.any_zoom || keeps_stroke_widths(n, usize::MAX);
            widened_reach(n, stored, symbols, None, known, 0).0
        }
        (self.nodes_left, self.unpainted, self.outside, self.too_deep) = (SYMBOL_REACH_NODES, false, false, false);
        let reach = past(n, symbols, self);
        (reach, self.outside)
    }
}

/// The clipping path of a clip group or clipping layer that draws it and the members it clips each
/// on their own: no effects of its own and no Pathfinder effect.
fn clipping_member(n: &Node) -> Option<&Arc<Node>> {
    match &n.kind {
        NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. }
            if !crate::fx::has_object_fx(n) && !crate::effects::has_pathfinder(n) =>
        {
            n.clipping_path()
        }
        _ => None,
    }
}

/// How many symbol art nodes one reach measurement can visit.
const SYMBOL_REACH_NODES: usize = 65_536;

/// The most placements of symbol art whose 9-slice cells one walk of a nested symbol measures.
const MANY_PLACEMENTS: usize = 16;

/// A finite reach too large to draw in drag layers.
const UNMEASURED_REACH: f64 = f64::MAX / 4.0;

/// The longest reach of a widened stroke, in output pixels: past every view, and short enough that
/// a box grown by it stays finite in the view's pixels.
const LONGEST_REACH: f64 = 1e9;

/// The reach past an object's bounds, in output pixels, from which the box of its widened strokes
/// is measured along the path ([`grown_by_widened`]). A shorter reach grows the bounds on every
/// side: the few pixels cost less to draw than the path costs to measure.
const LONG_REACH: f64 = 16.0;

/// Whether `past` points past an object's bounds count as long at `px` points per output pixel
/// ([`LONG_REACH`]).
pub(crate) fn is_long_reach(past: f64, px: f64) -> bool {
    past > LONG_REACH * px
}

/// `bounds`, the cull bounds of `n`, grown by `past`, how far its strokes drawn wider at `px` points
/// per output pixel can paint past them. A long reach of a path or compound path is cut to the box
/// of the miters and caps its strokes paint at the drawn width, so that a large miter limit alone
/// does not grow the box. Other objects keep the whole reach ([`widened_box`]).
pub(crate) fn grown_by_widened(n: &Node, bounds: Rect, past: f64, px: f64) -> Rect {
    let grown = bounds.inflate(past, past);
    if !is_long_reach(past, px) {
        return grown;
    }
    widened_box(n, px).map_or(grown, |b| grown.intersect(bounds.union(b)))
}

/// The box that path or compound path `n` paints with its strokes at the width they are drawn at
/// `px` points per output pixel, with one output pixel around it. None for other objects, and when
/// effects or a brush draw the strokes.
pub(crate) fn widened_box(n: &Node, px: f64) -> Option<Rect> {
    let brushed = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
    if brushed || !keeps_stroke_widths(n, usize::MAX) {
        return None;
    }
    let (path, bounds) = (n.stroke_path()?, n.geometric_bounds()?);
    // Every subpath is drawn by whether the path ends closed: if so, a stroke aligned to one side is
    // drawn twice as wide and cut to that side, and if not, every subpath is stroked centered.
    let closed = crate::effects::stroke::is_closed(&path);
    let shaped = |st: &StrokeLayer| {
        let width = drawn_width(st, px, closed);
        let align = if closed && st.align == StrokeAlign::Inside { StrokeAlign::Inside } else { StrokeAlign::Center };
        // A stroke thinner than a pixel, whose curves are drawn as lines, has the miters of the curves
        // too ([`crate::stroke::outline`]).
        StrokeLayer { width, align, ..st.clone() }.bounds_on(&path, bounds)
    };
    let painted = n.appearance.stroked_bounds_by(bounds, || path.clone(), shaped);
    // Allow one pixel for stroke widening and the maximum sharp corner reach beyond the contour
    // distance already included in `painted`.
    let margin = px
        + n.appearance
            .painted_strokes()
            .filter_map(|s| s.paint.contour())
            .filter(|contour| contour.is_sharp())
            .map(|contour| contour.outset() - contour.distance)
            .fold(0.0, f64::max);
    Some(painted.inflate(margin, margin))
}

/// `bounds`, the cull bounds of `n`, grown by what its paths and compound paths with curves
/// ([`members`]) paint past them with strokes drawn thinner than a pixel at `px` points per output
/// pixel. The lines such a stroke's curves are drawn with can lie a little outside the curves, which
/// the cull bounds are measured along. The same bounds when `px` is 0: nothing is known of the lines.
fn grown_by_thin_curves(n: &Node, bounds: Rect, px: f64) -> Rect {
    let (mut past, mut painted) = (0.0, None);
    thin_curves(n, px, &mut past, &mut painted);
    let grown = bounds.inflate(past, past);
    painted.map_or(grown, |p| grown.union(p))
}

/// Measure the thin strokes along curves in `n` for [`grown_by_thin_curves`]: the farthest that those
/// with a short reach ([`is_long_reach`]) can paint past their paths, which costs no measurement
/// along them, into `past`, and the box of the paths with a longer one ([`widened_box`]) into
/// `painted`.
fn thin_curves(n: &Node, px: f64, past: &mut f64, painted: &mut Option<Rect>) {
    if px <= 0.0 {
        return;
    }
    if let Some(children) = members(n) {
        for c in children.iter().filter(|c| c.visible) {
            let _mode = enter_layer(c);
            // A layer in Outline view draws no strokes.
            if !LayerMode::now().is_some_and(|m| m.outline) {
                thin_curves(c, px, past, painted);
            }
        }
        return;
    }
    let closed = ends_closed(n);
    let drawn = n.appearance.painted_strokes().filter(|st| st.width > 0.0).map(|st| (st, drawn_width(st, px, closed)));
    let reaches = drawn.filter(|(_, width)| *width < px).map(|(st, width)| StrokeLayer { width, align: StrokeAlign::Center, ..st.clone() }.reach());
    let Some(reach) = reaches.reduce(f64::max) else { return };
    let curved = |p: &craft_geom::PathData| p.subpaths.iter().any(|s| (0..s.segment_count()).any(|k| !s.segment_is_line(k)));
    let curved = match &n.kind {
        NodeKind::Path { path, .. } => curved(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(curved),
        _ => false,
    };
    if !curved {
        return;
    }
    if !is_long_reach(reach, px) {
        *past = past.max(reach);
    } else if let (Some(drawn), Some(path)) = (widened_box(n, px), n.geometric_bounds()) {
        *painted = craft_geom::union_opt(*painted, Some(drawn.intersect(path.inflate(LONGEST_SPIKE, LONGEST_SPIKE))));
    }
}

/// The width that stroke `st` of a path or compound path is drawn with, centered on its path, at `px`
/// points per output pixel. `closed` says whether the path ends closed: a stroke aligned to one side
/// is then drawn twice as wide and cut to that side.
fn drawn_width(st: &StrokeLayer, px: f64, closed: bool) -> f64 {
    crate::effects::stroke::aligned_width(st, closed).max(crate::renderer::min_display_width(st, px, Affine::IDENTITY))
}

/// [`SymbolReach::past_bounds`] of `n` alone at `px` points per output pixel.
#[cfg(test)]
pub(crate) fn widened_past_bounds(symbols: &SymbolBoxes, n: &Node, px: f64) -> (f64, bool) {
    SymbolReach::widened(Some(px)).past_bounds(symbols, n)
}

/// Whether the strokes in `n` are drawn at their stored widths, or wider at a distant zoom: it
/// holds no effects and no live objects, which can change them. Returns `false` if the walk needs
/// more than `nodes_left` nodes. This check does not spend the shared budget.
fn keeps_stroke_widths(n: &Node, mut nodes_left: usize) -> bool {
    walk_drawn_art(n, &mut |m| {
        if nodes_left == 0 {
            return false;
        }
        nodes_left -= 1;
        !crate::fx::has_fx(m) && !crate::fx::has_object_fx(m) && !crate::effects::has_pathfinder(m) && !vectorcraft_doc::live::is_drawn_live(m)
    })
}

/// Visit the root and its visible source art until the visitor returns false.
fn walk_drawn_art<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node) -> bool) -> bool {
    if !f(n) {
        return false;
    }
    let children = match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    };
    children.iter().filter(|child| child.visible).all(|child| walk_drawn_art(child, f))
}

/// Charge the nodes that a copy of symbol art can hold ([`crate::instance_art`], or art placed
/// through 9-slice guides), including hidden art, and opacity masks when `masks` is set. Returns
/// `false` with `left` exhausted if the art exceeds the budget.
fn whole_art_fits(n: &Node, masks: bool, left: &mut usize) -> bool {
    if *left == 0 {
        return false;
    }
    *left -= 1;
    if masks
        && let Some(mask) = &n.extras().mask
        && !whole_art_fits(&mask.art, masks, left)
    {
        return false;
    }
    n.children().into_iter().flatten().all(|child| whole_art_fits(child, masks, left))
}

/// Widened stroke reach at this zoom, and whether it depends on placement.
/// `symbol_xfs` holds every placement that symbol art `n` can be drawn at, and the reach is the
/// largest over them. A symbol placement charges the walk to the shared budget. Offscreen regions
/// keep the reach that can be measured. Drag bounds give up when the reach cannot be measured.
fn widened_reach(
    n: &Node,
    stored: bool,
    symbols: &SymbolBoxes,
    symbol_xfs: Option<&[Affine]>,
    known: &mut SymbolReach,
    inline_depth: u32,
) -> (f64, bool) {
    use crate::renderer::{crop_reach, min_display_width};

    let mut reach: f64 = 0.0;
    let px = known.px;
    let placements = symbol_xfs.unwrap_or(&[Affine::IDENTITY]);
    let mut depends_on_placement = false;
    let mut has_live_art = false;
    let mut shown = Vec::new();
    let complete = walk_drawn_art(n, &mut |m| {
        if symbol_xfs.is_some() {
            if known.nodes_left == 0 {
                return false;
            }
            known.nodes_left -= 1;
        }
        // A page crop clips to the box. A crop to the art's bounds can draw wider strokes.
        if has_unmeasured_effect(m) || matches!(&m.kind, NodeKind::PlacedDocument(p) if p.bounding && symbols.document().images.contains_key(&p.key))
        {
            return known.widened_only;
        }
        let mut of_object = path_reach(&m.appearance, stored, symbols.document(), known);
        has_live_art |= vectorcraft_doc::live::is_drawn_live(m);
        match &m.kind {
            NodeKind::Text(t) => {
                known.outside |= t.runs.iter().any(|r| r.inline.is_some());
                if m.extras().perspective.is_none()
                    && let Some(appearance) = t.type_path_appearance()
                {
                    of_object = of_object.max(path_reach(appearance, false, symbols.document(), known));
                }
                shown.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| (art.symbol.as_str(), t.xf, placements, None)));
                let unpainted = known.unpainted;
                for xf in placements {
                    let text_xf = *xf * t.xf;
                    let [a, b, c, d, ..] = text_xf.as_coeffs();
                    let scale = a.hypot(c).max(b.hypot(d));
                    for run in t.runs.iter().filter(|r| unpainted || r.style.has_stroke()) {
                        depends_on_placement = true;
                        if known.any_zoom {
                            // A stroke drawn wider at some zoom has a weight below the drawn width
                            // there, and an outside stroke reaches twice its weight.
                            let stroke = run.style.stroke_layer();
                            let width = 2.0 * min_display_width(&stroke, px, text_xf) * scale;
                            of_object = of_object.max(crop_reach(&stroke, width, px, 0.0));
                            continue;
                        }
                        known.outside |= known.widened_only && symbol_xfs.is_some();
                        let stroke = run.style.stroke_layer();
                        let min_width = min_display_width(&stroke, px, text_xf);
                        if known.widened_only && !stored {
                            // An additional uniform scale cancels out of the widened stroke's reach.
                            let width = px * 0.5 * (scale / text_xf.determinant().abs().sqrt().max(1e-9));
                            of_object = of_object.max(crop_reach(&stroke, width, px, 0.0).min(UNMEASURED_REACH));
                        }
                        if known.widened_only && stroke.width >= min_width {
                            continue;
                        }
                        // An outside stroke reaches its whole width from the glyphs.
                        let width = (2.0 * stroke.width).max(min_width) * scale;
                        of_object = of_object.max(crop_reach(&stroke, width, px, 0.0).min(UNMEASURED_REACH));
                    }
                }
            }
            NodeKind::SymbolInstance { symbol, xf: placement } => {
                let e = m.extras();
                if !known.widened_only
                    && (!e.symbol_overrides.is_empty() || e.repeater_color.is_some() || vectorcraft_doc::symbol_overrides::scales_art_strokes(m))
                {
                    of_object = UNMEASURED_REACH;
                } else if placements.len() > MANY_PLACEMENTS && symbols.document().symbol_nine_slice(symbol).is_some() {
                    // Each level of guides multiplies the placements. Measure these one by one.
                    shown.extend(placements.chunks(1).map(|one| (symbol.as_str(), *placement, one, Some(m))));
                } else {
                    // One walk of the art measures every placement.
                    shown.push((symbol.as_str(), *placement, placements, Some(m)));
                }
            }
            _ => {}
        }
        if known.widened_only {
            of_object = of_object.min(LONGEST_REACH * px);
        }
        if of_object >= UNMEASURED_REACH {
            return known.widened_only;
        }
        reach = reach.max(of_object);
        true
    });
    if !complete {
        if known.widened_only {
            return (reach, depends_on_placement);
        }
        return (UNMEASURED_REACH, false);
    }
    for (name, placement, placements, instance) in shown {
        if known.widened_only && known.nodes_left == 0 {
            break;
        }
        let inline = instance.is_none();
        let placement = if known.widened_only && inline { placement * symbols.document().symbol_natural_xf(name) } else { placement };
        let slice_at = |outer: &Affine| if known.widened_only && !inline { symbols.slice_map(name, *outer * placement) } else { None };
        // Art shown at one placement can be placed through its guides. At several, it is measured in
        // the cells of all of them.
        // The reach at any zoom takes the scales of all the cells too, without placing the art.
        let slice = if let [outer] = placements
            && !known.any_zoom
        {
            slice_at(outer)
        } else {
            None
        };
        let overridden = instance.filter(|m| !m.extras().symbol_overrides.is_empty() || m.extras().repeater_color.is_some());
        // At any zoom, every stroke of overridden art counts as painted, without copying the art.
        let unpainted = known.unpainted || known.any_zoom && overridden.is_some();
        let overridden = overridden.filter(|_| !known.any_zoom);
        let scaled = instance.is_some_and(vectorcraft_doc::symbol_overrides::scales_art_strokes);
        // Overrides change paints, and the guides place art using the whole transform.
        let cacheable = overridden.is_none() && slice.is_none();
        let by_xf = known.by_name.get(name).filter(|_| cacheable);
        // Layout places inline art. Drag bounds also treat 9-slice placement as unknown.
        let placement_unknown = inline || !known.widened_only && symbols.document().symbol_nine_slice(name).is_some();
        // Art with unknown placement, instances that scale strokes, and art shown by an object
        // with effects or live art can be drawn with other stroke widths.
        let stored = known.any_zoom || stored && known.widened_only && !placement_unknown && !scaled;
        if let Some(&(r, outside)) = by_xf.and_then(|by_xf| by_xf.get(&(stored, unpainted, None))) {
            known.outside |= outside;
            if r >= UNMEASURED_REACH {
                if known.widened_only {
                    continue;
                }
                return (UNMEASURED_REACH, false);
            }
            reach = reach.max(r);
            continue;
        }
        let placed_by = |outer: &Affine| {
            let xf = *outer * placement;
            if known.widened_only {
                xf
            } else if placement_unknown {
                Affine::IDENTITY
            } else {
                xf.with_translation(Vec2::ZERO)
            }
        };
        let xfs: Vec<Affine> = if (placements.len() > 1 || known.any_zoom) && symbols.document().symbol_nine_slice(name).is_some() {
            placements.iter().flat_map(|outer| slice_at(outer).map_or_else(|| vec![placed_by(outer)], |map| map.cell_scales())).collect()
        } else {
            placements.iter().map(placed_by).collect()
        };
        let linear = |xf: &Affine| {
            let [a, b, c, d, ..] = xf.as_coeffs();
            [a, b, c, d].map(f64::to_bits)
        };
        let key = (stored, unpainted, Some(xfs.iter().map(linear).collect()));
        let (of_symbol, depends) = if let Some(&(r, outside)) = by_xf.and_then(|by_xf| by_xf.get(&key)) {
            known.outside |= outside;
            (r, true)
        } else {
            // Symbol depth checks follow instances. Bound recursion through inline graphics too.
            let depth = inline_depth + u32::from(inline);
            if known.nodes_left == 0 || depth > MAX_INLINE_DEPTH {
                known.too_deep |= depth > MAX_INLINE_DEPTH;
                if known.widened_only || symbols.symbol(name).is_none() {
                    continue;
                }
                return (UNMEASURED_REACH, true);
            }
            let whole_budget = known.nodes_left == SYMBOL_REACH_NODES;
            let outer_depth = std::mem::take(&mut known.too_deep);
            let outer = (std::mem::replace(&mut known.unpainted, unpainted), std::mem::take(&mut known.outside));
            let (r, depends) = symbols
                .measure_art(name, |art| {
                    let shown = if let Some(m) = overridden {
                        if !whole_art_fits(art, scaled, &mut known.nodes_left) {
                            return (0.0, false);
                        }
                        Some(crate::instance_art(art, m))
                    } else {
                        None
                    };
                    let art = shown.as_ref().unwrap_or(art.as_ref());
                    let stored = stored && (known.any_zoom || keeps_stroke_widths(art, known.nodes_left));
                    if let Some(map) = slice {
                        let mut left = known.nodes_left;
                        let mut needs_placement = false;
                        let complete = walk_drawn_art(art, &mut |n| {
                            if left == 0 {
                                return false;
                            }
                            left -= 1;
                            needs_placement |= match &n.kind {
                                NodeKind::Text(t) => t.runs.iter().any(|r| r.style.has_stroke() || r.inline.is_some()),
                                NodeKind::SymbolInstance { .. } => true,
                                _ => false,
                            };
                            true
                        });
                        // Placing copies hidden art and masks too. This stops at the budget, and
                        // `most_placed_with` counts all of the art.
                        let mut left = known.nodes_left;
                        if complete && needs_placement && whole_art_fits(art, true, &mut left) {
                            let boxes = symbols.document().symbol_boxes().quick();
                            if map.most_placed_with(art, &boxes) <= known.nodes_left as u64 {
                                let placed = map.place_with(art, &boxes);
                                return widened_reach(&placed, stored, symbols, Some(&[Affine::IDENTITY]), known, depth);
                            }
                        }
                        // The cell that places each object is not known here: measure in all of them.
                        return widened_reach(art, stored, symbols, Some(&map.cell_scales()), known, depth);
                    }
                    widened_reach(art, stored, symbols, Some(&xfs), known, depth)
                })
                .unwrap_or_else(|| {
                    known.too_deep = true;
                    (if !known.widened_only && symbols.symbol(name).is_some() { UNMEASURED_REACH } else { 0.0 }, false)
                });
            let outside = known.outside;
            (known.unpainted, known.outside) = (outer.0, outer.1 || outside);
            // Another object can have the whole budget, or show the art less deep in inline graphics:
            // art that ran out of a budget partly spent before it, or that was too deep, is measured
            // again there.
            let complete = !known.widened_only || !known.too_deep && (known.nodes_left > 0 || whole_budget);
            known.too_deep |= outer_depth;
            if cacheable && complete {
                known.by_name.entry(name.to_owned()).or_default().insert(if depends { key } else { (stored, unpainted, None) }, (r, outside));
            }
            (r, depends)
        };
        if of_symbol >= UNMEASURED_REACH && known.widened_only {
            continue;
        }
        if !known.widened_only && (of_symbol >= UNMEASURED_REACH || placement_unknown && depends) {
            return (UNMEASURED_REACH, false);
        }
        reach = reach.max(of_symbol);
        depends_on_placement |= depends;
    }
    // Live art can transform its source when it draws.
    if !known.widened_only && has_live_art && depends_on_placement {
        return (UNMEASURED_REACH, false);
    }
    (reach, depends_on_placement)
}

/// Some effects can draw strokes with a miter limit absent from the source.
fn has_unmeasured_effect(n: &Node) -> bool {
    if crate::effects::has_plugin_effect(n)
        || crate::effects::has_pathfinder(n) && n.appearance.effects.iter().any(|e| e.visible && e.id == "pathfinder.outline")
    {
        return true;
    }
    let NodeKind::Text(t) = &n.kind else { return false };
    t.type_path_appearance().is_some_and(|a| !a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty()))
        && n.type_path_shape().is_some_and(|path| crate::effects::has_plugin_effect(&path))
}

fn skips_stroke(st: &StrokeLayer) -> bool {
    !st.visible || st.paint.is_none() || st.width <= 0.0
}

fn hairline_reach(st: &StrokeLayer, px: f64) -> f64 {
    // A profile can put the full half pixel on one side.
    let width = if st.profile.is_some() { px } else { px / 2.0 };
    crate::renderer::crop_reach(st, width, px, 0.0)
}

/// Reach of widened path strokes. Placement transforms their geometry before they are stroked.
fn path_reach(appearance: &Appearance, stored: bool, doc: &Document, known: &mut SymbolReach) -> f64 {
    use crate::renderer::min_display_width;

    let mut reach: f64 = 0.0;
    let px = known.px;
    // An override paints art without a stroke with a new one.
    if known.unpainted && appearance.stroke().is_none() {
        reach = hairline_reach(&StrokeLayer::new(vectorcraft_color::Paint::None, 1.0), px);
    }
    for item in &appearance.items {
        let AppearanceItem::Stroke(st) = item else { continue };
        if skips_stroke(st) && !(known.unpainted && st.visible) {
            continue;
        }
        if !known.any_zoom && stored && st.brush.is_none() && st.width >= min_display_width(st, px, Affine::IDENTITY) {
            continue;
        }
        known.outside |= st.brush.is_some();
        reach = reach.max(hairline_reach(st, px));
        if let Some(brush) = known.brushes.stroke(doc, st) {
            let widened_only = known.widened_only;
            reach = reach.max(*known.by_brush.entry(Arc::as_ptr(&brush) as usize).or_insert_with(|| brush_reach(&brush, px, widened_only)));
        }
    }
    reach
}

/// Reach of widened strokes in a brush's own paths. Other art counts for nothing in offscreen
/// regions and can need a whole frame for drag layers.
fn brush_reach(brush: &vectorcraft_brush::Brush, px: f64, widened_only: bool) -> f64 {
    let mut reach = if widened_only { 0.0 } else { px / 4.0 * 500.0 };
    for art in brush.art() {
        art.walk_art(&mut |n| {
            if !matches!(
                n.kind,
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Image(_)
            ) {
                if !widened_only {
                    reach = UNMEASURED_REACH;
                }
                return;
            }
            for item in &n.appearance.items {
                if let AppearanceItem::Stroke(st) = item
                    && !skips_stroke(st)
                {
                    reach = reach.max(hairline_reach(st, px));
                }
            }
        });
    }
    reach
}

/// [`changed`] in progress: the symbols' boxes of both versions, the area so far, whether an area
/// counts as the whole view ([`crate::Renderer::changed_until`]) and whether the area so far does,
/// the renderer that measures, if any (else each object is measured afresh), the options of the frames it
/// measures for, their points per output pixel (0 measures strokes at their own weight), the reach
/// of widened strokes at that zoom (both versions have the same symbols and brushes), and the hidden
/// source image, in each version, of the Image Trace object whose members it compares.
struct Diff<'a, 'r> {
    old: SymbolBoxes<'a>,
    new: SymbolBoxes<'a>,
    area: Option<Rect>,
    whole: &'r dyn Fn(Rect) -> bool,
    done: bool,
    renderer: Option<&'r mut crate::Renderer>,
    opts: &'r crate::RenderOptions,
    px: f64,
    reach: SymbolReach,
    sources: (Option<NodeId>, Option<NodeId>),
}

impl Diff<'_, '_> {
    /// Members in the same order compare one by one. Members added, removed or restacked count
    /// before and after, except those that kept their place unchanged. Some from all over the list
    /// come first ([`spread`]), and no more are compared once the area counts as the whole view.
    fn children(&mut self, mut old: &[Arc<Node>], mut new: &[Arc<Node>]) {
        if old.len() >= 1024 && old.len() == new.len() {
            // On wide layers the unchanged ends already agree in order and draw identically.
            let same_node = |(a, b)| Arc::ptr_eq(a, b);
            let Some(first) = old.iter().zip(new).position(|pair| !same_node(pair)) else { return };
            let suffix = old[first..].iter().zip(&new[first..]).rev().take_while(|&pair| same_node(pair)).count();
            let end = old.len() - suffix;
            (old, new) = (&old[first..end], &new[first..end]);
        }
        let same_members = old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.id == b.id);
        for i in spread(old.len().max(new.len())) {
            if self.done {
                return;
            }
            match (old.get(i), new.get(i)) {
                (Some(a), Some(b)) if Arc::ptr_eq(a, b) => {}
                (Some(a), Some(b)) if same_members => self.node(a, b),
                (a, b) => {
                    self.add_old(a);
                    self.add_new(b);
                }
            }
        }
    }

    /// [`Self::node_in`], the members of a layer that draws in the same mode in both versions
    /// measured in that mode ([`LayerMode::inside`]). The two versions of a layer that draw in
    /// different modes are each measured in their own ([`Self::bounds`]).
    fn node(&mut self, old: &Arc<Node>, new: &Arc<Node>) {
        let modes = LayerMode::now().map(|m| (m.inside(old), m.inside(new)));
        let _mode = modes.and_then(|(a, b)| if a == b { b } else { None }).map(LayerMode::enter);
        self.node_in(old, new);
    }

    /// A group or layer that only its members changed in, without a clipping mask or effects of
    /// its own that draw from all of them, changed where they did. An object whose painted bounds
    /// move with it is measured before the move and counts there and that far along
    /// ([`moved_with_its_box`]). A path or compound path that
    /// only had anchors moved, and not many that span most of it, changed around those
    /// ([`moved_anchors`]). Any other object that changed counts whole, before and after, and so does a group whose
    /// members make the previews of overprints draw it apart or not ([`Self::drawn_apart_otherwise`]).
    fn node_in(&mut self, old: &Arc<Node>, new: &Arc<Node>) {
        if Arc::ptr_eq(old, new) || self.unseen(Side::Old, old) && self.unseen(Side::New, new) {
            return;
        }
        if let (Some(a), Some(b)) = (members(old), members(new))
            && same_but_members(old, new)
            && !self.drawn_apart_otherwise(old, new)
        {
            // An Image Trace object draws its hidden source image, its first member, in some views.
            // Each version's own: an edit can put another member first (undoing Send to Back).
            let first = |n: &Node, m: &[Arc<Node>]| n.extras().trace.is_some().then(|| m.first().map(|s| s.id)).flatten();
            let outer = std::mem::replace(&mut self.sources, (first(old, a), first(new, b)));
            self.children(a, b);
            self.sources = outer;
        } else if let Some(by) = moved_with_its_box(old, new)
            && !self.unseen(Side::Old, old)
            && !self.unseen(Side::New, new)
        {
            let before = self.bounds(Side::Old, old);
            self.add(before);
            self.add(before.map(|b| moved_box(b, by)));
        } else if let Some(m) = moved_anchors(old, new, self.stroke_px())
            // One moved anchor can decide whether an object this small is drawn at all.
            && !within_a_pixel(old, self.px)
            && !within_a_pixel(new, self.px)
        {
            if m.whole {
                self.add_old(Some(old));
                self.add_new(Some(new));
            } else if m.moved <= FEW_MOVED && m.anchors >= MANY_ANCHORS {
                self.add(m.area());
            } else {
                // The object's box before and after holds every pixel that changed too, and so
                // does where the two overlap.
                let whole = craft_geom::union_opt(self.bounds(Side::Old, old), self.bounds(Side::New, new));
                self.add(m.area().zip(whole).map(|(a, w)| a.intersect(w)));
            }
            // That box holds only the miters that were measured.
            self.add(m.room);
        } else {
            self.add_old(Some(old));
            self.add_new(Some(new));
        }
    }

    /// Do Overprint Preview and Separations Preview draw one of the versions of a group on its own first, and the
    /// other over what is below it ([`crate::proof::overprints_alone`])? All its members then blend otherwise.
    fn drawn_apart_otherwise(&self, old: &Node, new: &Node) -> bool {
        crate::proof::overprints(self.opts) && crate::proof::overprints_alone(old) != crate::proof::overprints_alone(new)
    }

    /// Does `n` of the `side` version draw nothing, as the renderer leaves it out
    /// (`node_checks::left_out`)? The source image of an Image Trace object draws in some views.
    /// The members of a group or layer left out are never compared ([`Self::node`]).
    fn unseen(&self, side: Side, n: &Node) -> bool {
        let (doc, source) = match side {
            Side::Old => (self.old.document(), self.sources.0),
            Side::New => (self.new.document(), self.sources.1),
        };
        source != Some(n.id) && crate::node_checks::left_out(self.opts, doc, n)
    }

    /// The points per output pixel that decide how wide the frames draw strokes: 0, which leaves them
    /// at their own weight, in Outline view, which draws paths as thin lines.
    fn stroke_px(&self) -> f64 {
        if LayerMode::now().is_some_and(|m| m.outline) { 0.0 } else { self.px.max(0.0) }
    }

    /// How far the strokes of `n` that the frames draw wider than their weight can paint past its
    /// cull bounds. 0 in Outline view.
    fn past(&mut self, side: Side, n: &Node) -> f64 {
        if self.stroke_px() <= 0.0 {
            return 0.0;
        }
        let symbols = match side {
            Side::Old => &self.old,
            Side::New => &self.new,
        };
        (self.reach.past_bounds(symbols, n).0 - 2.0 * self.px).max(0.0)
    }

    /// The cull bounds of `n` of the `side` version, with what its strokes drawn wider than their
    /// weight ([`Self::drawn_bounds`]) and those thinner than a pixel ([`grown_by_thin_curves`]) paint
    /// past them; `None` when it draws nothing ([`Self::unseen`]), as nothing is measured to draw it.
    fn bounds(&mut self, side: Side, n: &Arc<Node>) -> Option<Rect> {
        if self.unseen(side, n) {
            return None;
        }
        // A layer is measured in the mode its Layer Options draw it in.
        let _mode = enter_layer(n);
        let b = self.drawn_bounds(side, n)?;
        Some(grown_by_thin_curves(n, b, self.stroke_px()))
    }

    /// The cull bounds of `n` of the `side` version, through the renderer when there is one, with
    /// what its strokes drawn wider than their weight paint past them ([`Self::past`]).
    fn drawn_bounds(&mut self, side: Side, n: &Arc<Node>) -> Option<Rect> {
        let Diff { old, new, renderer, px, .. } = self;
        let symbols = match side {
            Side::Old => old,
            Side::New => new,
        };
        if let Some(r) = renderer {
            // Only a measurement ages the renderer's caches in `finish_measurement_only`.
            r.measuring = true;
            let b = r.bounds_of(symbols, n)?;
            return Some(if *px > 0.0 { r.with_widened_strokes(symbols, *px, n, b) } else { b });
        }
        let b = crate::brush_fx::cull_bounds(symbols, n)?;
        let past = self.past(side, n);
        // As `Renderer::with_widened_strokes` measures it: a long reach of a group or layer is cut by
        // measuring its members.
        if is_long_reach(past, self.px) && members(n).is_some() {
            return Some(self.widened_bounds(side, n).map_or(b, |w| b.union(w)));
        }
        Some(grown_by_widened(n, b, past, self.px))
    }

    /// The cull bounds of `n` of the `side` version, measured without the renderer, grown by what its
    /// strokes drawn wider than their weight paint past them; those of a group or layer are its
    /// members' ([`members`]), at every depth.
    fn widened_bounds(&mut self, side: Side, n: &Node) -> Option<Rect> {
        if let Some(children) = members(n) {
            return children.iter().filter(|c| c.visible).fold(None, |all, c| {
                let _mode = enter_layer(c);
                craft_geom::union_opt(all, self.widened_bounds(side, c))
            });
        }
        let symbols = match side {
            Side::Old => &self.old,
            Side::New => &self.new,
        };
        let b = crate::brush_fx::cull_bounds(symbols, n)?;
        Some(grown_by_widened(n, b, self.past(side, n), self.px))
    }

    fn add_old(&mut self, n: Option<&Arc<Node>>) {
        self.add_bounds(Side::Old, n);
    }

    fn add_new(&mut self, n: Option<&Arc<Node>>) {
        self.add_bounds(Side::New, n);
    }

    /// Takes the [`Self::bounds`] of `n` into the area. Nothing is measured once the area counts as the whole view.
    fn add_bounds(&mut self, side: Side, n: Option<&Arc<Node>>) {
        if !self.done {
            let b = n.and_then(|n| self.bounds(side, n));
            self.add(b);
        }
    }

    /// Takes `r` into the area, and asks whether the area counts as the whole view now if it grew.
    fn add(&mut self, r: Option<Rect>) {
        let area = craft_geom::union_opt(self.area, r);
        if !self.done && area != self.area {
            self.done = area.is_some_and(self.whole);
        }
        self.area = area;
    }
}

/// The most places that [`spread`] gives before the others.
const SPREAD: usize = 64;

/// The places `0..len`, [`SPREAD`] of them at most from all over the range first, then the others in order.
fn spread(len: usize) -> impl Iterator<Item = usize> {
    let step = len.div_ceil(SPREAD).max(1);
    (0..len).step_by(step).chain((0..len).filter(move |i| !i.is_multiple_of(step)))
}

/// Which version of the document [`Diff`] measures an object of.
#[derive(Clone, Copy)]
enum Side {
    Old,
    New,
}

/// The members of a group or layer whose members draw each on their own: no clipping mask, no
/// effects of its own, no Pathfinder effect and no pieces of a mesh-warped image, which draw past
/// their own bounds ([`crate::Renderer::draw_warp_pieces`]).
pub(crate) fn members(n: &Node) -> Option<&[Arc<Node>]> {
    match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false }
            if !crate::fx::has_object_fx(n) && !crate::effects::has_pathfinder(n) && !children.iter().any(|c| c.extras().warp_piece) =>
        {
            Some(children)
        }
        _ => None,
    }
}

/// Are `a` and `b` the same but for their members?
fn same_but_members(a: &Node, b: &Node) -> bool {
    let strip = |n: &Node| {
        let mut n = n.clone();
        if let Some(children) = n.children_mut() {
            children.clear();
        }
        n
    };
    strip(a) == strip(b)
}

/// The largest size of a coordinate, in points, that [`moved_anchors`] measures: past it, a path
/// drawn at a high zoom may stop being drawn at all (`crate::node_checks::drawable`).
const MOVED_LIMIT: f64 = 1e6;

/// The most anchors of an object that may move for [`Diff::node`] to take the area round them
/// without also measuring the whole object before and after, which costs as much as its anchors.
const FEW_MOVED: usize = 64;

/// The fewest anchors of an object that [`Diff::node`] leaves unmeasured whole when at most
/// [`FEW_MOVED`] of them moved.
const MANY_ANCHORS: usize = 1024;

/// An object that more than [`FEW_MOVED`] anchors moved in counts whole when their box is at least
/// this share as wide and as tall as the box of all its anchors.
const MOST_SPANNED: f64 = 0.75;

/// The longest miter spike [`MovedAnchors`] measures, in points: past every view, and short enough
/// that a box grown by it stays finite in the view's pixels.
const LONGEST_SPIKE: f64 = 1e9;

/// The most segments [`drawn_from`] passes on either side of a moved anchor to find those with length.
const MOST_PASSED: usize = 64;

/// The largest sine of a turn that a stroke draws without a join, with the fill tolerance at most a
/// quarter of an output pixel, for a stroke at least four tolerances wide
/// (`vectorcraft_doc::stroke_geometry::expand`). Thinner ones take a finer tolerance
/// ([`crate::stroke::outline`]). Only a stroke for which [`FINEST_TOLERANCE`] is coarser than that
/// draws larger turns without one.
const NO_JOIN: f64 = 0.5;

/// The finest tolerance, in points, that strokes are outlined with at any zoom
/// (`vectorcraft_doc::stroke_geometry`).
const FINEST_TOLERANCE: f64 = 1e-4;

/// Do all anchors of path or compound path `n` lie within a quarter of an output pixel, at `px`
/// points per pixel, across and down? The renderer draws an object that small only when its strokes
/// reach far enough past it (`Renderer::too_small`).
fn within_a_pixel(n: &Node, px: f64) -> bool {
    let mut paths: Vec<&craft_geom::PathData> = Vec::new();
    match &n.kind {
        NodeKind::Path { path, .. } => paths.push(path),
        NodeKind::Compound { children, .. } => paths.extend(children.iter().filter_map(|c| c.path_data())),
        _ => return false,
    }
    let mut all: Option<Rect> = None;
    for a in paths.iter().flat_map(|p| &p.subpaths).flat_map(|s| &s.anchors) {
        let r = all.map_or(Rect::from_points(a.p, a.p), |r| r.union_pt(a.p));
        if !(r.width() < px * 0.25 && r.height() < px * 0.25) {
            return false;
        }
        all = Some(r);
    }
    all.is_some()
}

/// What path or compound path `old` changed in `new` when only anchors of its paths moved (in
/// place, with as many anchors in each subpath, each closed or open as before), its strokes drawn as
/// wide as at `px` points per output pixel (0: at their own weight). Outside [`MovedAnchors::area`]
/// and [`MovedAnchors::room`] the path's segments, their fill and their strokes' joints stay as they
/// were, unless [`MovedAnchors::whole`] is set. None when anything else changed, when it paints with
/// something its whole shape decides (effects, an opacity mask, a paint other than a solid color,
/// dashes, a width profile, arrowheads or a brush), when more than [`FEW_MOVED`] anchors that span
/// most of it moved ([`MOST_SPANNED`]), when a coordinate measured is not finite or larger in size
/// than [`MOVED_LIMIT`], or when more than [`MOST_PASSED`] segments without length lie beside a moved
/// anchor.
fn moved_anchors(old: &Node, new: &Node, px: f64) -> Option<MovedAnchors> {
    if !same_but_anchors(old, new) || !local_paint(old) {
        return None;
    }
    // The paths that can have moved anchors, before and after, and those that stay.
    let (mut paths, mut kept, mut anchors) = (Vec::new(), Vec::new(), 0);
    match (&old.kind, &new.kind) {
        (NodeKind::Path { path: a, .. }, NodeKind::Path { path: b, .. }) => {
            anchors = b.anchor_count();
            paths.push((a, b));
        }
        (NodeKind::Compound { children: a, .. }, NodeKind::Compound { children: b, .. }) => {
            for (x, y) in a.iter().zip(b) {
                anchors += y.path_data().map_or(0, |p| p.anchor_count());
                if Arc::ptr_eq(x, y) {
                    kept.extend(y.path_data());
                    continue;
                }
                match (&x.kind, &y.kind) {
                    (NodeKind::Path { path: p, .. }, NodeKind::Path { path: q, .. }) if same_but_anchors(x, y) => paths.push((p, q)),
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    // Comparing the anchors costs little beside measuring round those that moved, which gains little
    // where they span most of the object.
    let subpaths = || paths.iter().flat_map(|(a, b)| a.subpaths.iter().zip(&b.subpaths));
    let pairs = || subpaths().flat_map(|(x, y)| x.anchors.iter().zip(y.anchors.iter()));
    let moved = pairs().filter(|(p, q)| p != q).count();
    if moved > FEW_MOVED {
        let around = |all: Option<Rect>, r: Rect| Some(all.map_or(r, |a| a.union(r)));
        let across = pairs().filter(|(p, q)| p != q).map(|(p, q)| Rect::from_points(p.p, q.p)).fold(None, around);
        let stay = kept.iter().flat_map(|p| &p.subpaths).flat_map(|s| s.anchors.iter()).chain(pairs().filter(|(p, q)| p == q).map(|(p, _)| p));
        let whole = stay.map(|a| Rect::from_points(a.p, a.p)).fold(across, around);
        if let (Some(r), Some(w)) = (across, whole)
            && r.width() >= w.width() * MOST_SPANNED
            && r.height() >= w.height() * MOST_SPANNED
        {
            return None;
        }
    }
    let closed = ends_closed(old);
    let drawn = |st: &StrokeLayer| StrokeLayer { width: drawn_width(st, px, closed), align: StrokeAlign::Center, ..st.clone() };
    let strokes = old.appearance.painted_strokes().filter(|st| st.width > 0.0).map(drawn).collect();
    let mut m = MovedAnchors { px, strokes, points: None, spikes: None, room: None, whole: false, moved, anchors };
    for (a, b) in paths {
        m.add(a, b)?;
    }
    Some(m)
}

/// Does the path that the strokes of path or compound path `n` follow ([`Node::stroke_path`]) end
/// closed?
fn ends_closed(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, .. } => crate::effects::stroke::ends_closed(std::iter::once(path)),
        NodeKind::Compound { children, .. } => crate::effects::stroke::ends_closed(children.iter().filter_map(|c| c.path_data())),
        _ => false,
    }
}

/// Are `a` and `b` the same but for where the anchors of their paths are: two paths, or two
/// compound paths with the same members by id, without live shapes, guides, or clipping? The only
/// extras allowed are the axes of the connector ports.
fn same_but_anchors(a: &Node, b: &Node) -> bool {
    let Node { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras: _ } = a;
    let kinds = match (kind, &b.kind) {
        (
            NodeKind::Path { path: p, rule: r, live: None, clipping: false, guide: false },
            NodeKind::Path { path: q, rule: s, live: None, clipping: false, guide: false },
        ) => {
            r == s
                && p.subpaths.len() == q.subpaths.len()
                && p.subpaths.iter().zip(&q.subpaths).all(|(x, y)| x.anchors.len() == y.anchors.len() && x.closed == y.closed)
        }
        (NodeKind::Compound { children: c, rule: r }, NodeKind::Compound { children: d, rule: s }) => {
            r == s && c.len() == d.len() && c.iter().zip(d).all(|(x, y)| x.id == y.id)
        }
        _ => false,
    };
    kinds
        && *id == b.id
        && *name == b.name
        && *visible == b.visible
        && *locked == b.locked
        && *opacity == b.opacity
        && *blend == b.blend
        && *isolate == b.isolate
        && *knockout == b.knockout
        && *knockout_shape == b.knockout_shape
        && *appearance == b.appearance
        && *bbox_angle == b.bbox_angle
        && a.extras().only_ports()
        && b.extras().only_ports()
}

/// Does `n` paint each pixel from the segments near it alone: no effects, every visible fill and
/// stroke a solid color, and no stroke with dashes, a width profile, pressure, tilt, bearing,
/// rotation or wheel, arrowheads, a brush or effects?
fn local_paint(n: &Node) -> bool {
    use vectorcraft_doc::AppearanceItem;
    let solid = |p: &vectorcraft_color::Paint| matches!(p, vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None);
    n.appearance.effects.is_empty()
        && !crate::fx::has_fx(n)
        && !crate::fx::has_object_fx(n)
        && n.appearance.items.iter().all(|i| match i {
            AppearanceItem::Fill(f) => solid(&f.paint) && f.effects.is_empty(),
            AppearanceItem::Stroke(s) => {
                solid(&s.paint)
                    && s.effects.is_empty()
                    && s.dash.is_none()
                    && s.profile.is_none()
                    && s.pressure.is_none()
                    && s.tilt.is_none()
                    && s.bearing.is_none()
                    && s.rotation.is_none()
                    && s.wheel.is_none()
                    && s.start_arrow.is_none()
                    && s.end_arrow.is_none()
                    && s.brush.is_none()
            }
        })
}

/// Where a path draws differently after some of its anchors moved ([`moved_anchors`]).
struct MovedAnchors {
    /// Points per output pixel, 0 when unknown.
    px: f64,
    /// The strokes the path draws, each centered on it at the width it is drawn with.
    strokes: Vec<StrokeLayer>,
    /// The box of the anchors and handles of the segments that start or end at a moved anchor, of
    /// the segments they join whose stroke depends on them ([`Self::joints`]), and of the line that
    /// closes the fill of an open subpath at a moved end, before and after. None when no anchor moved.
    points: Option<Rect>,
    /// The box of the miter spikes where those segments join each other and the segments beside them.
    spikes: Option<Rect>,
    /// Room for the spikes that were not measured, as far as the miter limit lets them reach.
    room: Option<Rect>,
    /// Whether all of a thin stroke can draw differently, not only near those anchors
    /// ([`Self::outlined_anew`]).
    whole: bool,
    /// How many anchors moved, and how many the path has.
    moved: usize,
    anchors: usize,
}

impl MovedAnchors {
    /// The box outside of which the path draws as before, but for [`Self::room`].
    fn area(&self) -> Option<Rect> {
        let points = self.points?;
        let across = |st: &StrokeLayer| st.side_reach(false) * if st.cap == LineCap::Square { std::f64::consts::SQRT_2 } else { 1.0 };
        let side = self.strokes.iter().map(across).fold(0.0, f64::max).min(LONGEST_SPIKE);
        let body = points.inflate(side, side);
        Some(self.spikes.map_or(body, |s| body.union(s)).intersect(points.inflate(LONGEST_SPIKE, LONGEST_SPIKE)))
    }

    /// Measure around the anchors that moved from `a` to `b`, paths with the same subpaths by anchor
    /// count and closing. None when a coordinate there is not finite or larger in size than
    /// [`MOVED_LIMIT`], or when [`Self::joints`] gives None.
    fn add(&mut self, a: &craft_geom::PathData, b: &craft_geom::PathData) -> Option<()> {
        for (x, y) in a.subpaths.iter().zip(&b.subpaths) {
            self.whole |= self.outlined_anew(x, y);
            let n = x.anchors.len();
            for i in (0..n).filter(|&i| x.anchors[i] != y.anchors[i]) {
                // The anchors before and after it, round the end of an open subpath too: its fill
                // closes it with a line from the last anchor to the first.
                let (before, after) = ((i + n - 1) % n, (i + 1) % n);
                for sp in [x, y] {
                    let (at, from, to) = (&sp.anchors[i], &sp.anchors[before], &sp.anchors[after]);
                    for p in [at.p, at.h_in, at.h_out, from.p, from.h_out, to.p, to.h_in] {
                        self.point(p)?;
                    }
                    self.joints(sp, i)?;
                }
            }
        }
        Some(())
    }

    /// Can the anchors that moved from subpath `x` to `y` change how the whole of a stroke thinner than
    /// a pixel is outlined ([`crate::stroke::outline`])? Its curves are drawn as lines when it has some,
    /// unless a closed subpath is no wider or taller than the stroke or trimming removes an inner lobe.
    /// Otherwise the stroke is fitted along its curves, and its joins differ slightly everywhere. So a
    /// segment that turns from a line into a curve or back counts, and so do a narrow subpath and, with
    /// trimming on, a tight turn that moved.
    fn outlined_anew(&self, x: &craft_geom::SubPath, y: &craft_geom::SubPath) -> bool {
        let thin = self.strokes.iter().map(|st| st.width).filter(|&w| self.px <= 0.0 || w < self.px);
        let Some(width) = thin.reduce(f64::max) else { return false };
        if x.anchors == y.anchors {
            return false;
        }
        let trims = crate::effects::stroke::trims_inner_lobes();
        let tight = |sp: &craft_geom::SubPath, k: usize| {
            trims && !sp.segment_is_line(k) && crate::effects::stroke::curve_may_have_inner_lobe(sp.segment(k), width / 2.0)
        };
        let n = x.anchors.len();
        (0..x.segment_count())
            .filter(|&k| [k, (k + 1) % n].iter().any(|&i| x.anchors[i] != y.anchors[i]))
            .any(|k| x.segment_is_line(k) != y.segment_is_line(k) || tight(x, k) || tight(y, k))
            || narrow(x, width)
            || narrow(y, width)
    }

    fn point(&mut self, p: Point) -> Option<()> {
        if !(p.x.abs() <= MOVED_LIMIT && p.y.abs() <= MOVED_LIMIT) {
            return None;
        }
        self.points = craft_geom::union_opt(self.points, Some(Rect::from_points(p, p)));
        Some(())
    }

    /// Measure the joints at both ends of the segments of `sp` that start or end at anchor `i`, each
    /// between two segments with length, as a stroke passes the others by. The stroke of the segments
    /// joined there can depend on those that moved along its whole length: a curve is drawn as lines
    /// that depend on the curve it runs on into ([`crate::stroke::outline`]), and after a slight turn
    /// a line's sides start where those of the segment before it end ([`NO_JOIN`]). Such segments
    /// count whole. None when finding them passes more than [`MOST_PASSED`] segments, or when one of
    /// their coordinates is not finite or larger in size than [`MOVED_LIMIT`].
    fn joints(&mut self, sp: &craft_geom::SubPath, i: usize) -> Option<()> {
        let segs = sp.segment_count();
        if self.strokes.is_empty() || segs == 0 {
            return Some(());
        }
        let mut beside = drawn_from(sp, segment_before(sp, i), segment_before)?;
        beside.reverse();
        beside.extend(drawn_from(sp, (i < segs).then_some(i), segment_after)?);
        for s in beside.iter().filter(|s| !matches!(s, PathSeg::Line(_))) {
            self.whole(s)?;
        }
        for (a, b) in beside.iter().zip(beside.iter().skip(1)) {
            self.joint(a, b)?;
        }
        Some(())
    }

    /// Take in all the points of `s`.
    fn whole(&mut self, s: &PathSeg) -> Option<()> {
        let c = s.to_cubic();
        [c.p0, c.p1, c.p2, c.p3].into_iter().try_for_each(|p| self.point(p))
    }

    /// Measure where segment `b` follows segment `a`, both with length: the miter spikes, and all of
    /// `b` when it follows without a join. A stroke thinner than a pixel, whose curves are drawn as
    /// lines, has the same miters as a wider one ([`crate::stroke::outline`]).
    fn joint(&mut self, a: &PathSeg, b: &PathSeg) -> Option<()> {
        let at = a.end();
        let (u, v) = (tangent(a, 1.0), tangent(b, 0.0));
        let (sine, ahead) = (u.cross(v).abs(), u.dot(v) > 0.0);
        let mut room: f64 = 0.0;
        let mut joined = true;
        for st in &self.strokes {
            // Below 1e-4 the sides move by less than a millionth of the width.
            let slight = if self.px > 0.0 { NO_JOIN.min(self.px / (2.0 * st.width)) } else { NO_JOIN };
            let slight = slight.max(2.0 * FINEST_TOLERANCE / st.width);
            joined &= !(ahead && sine > 1e-4 && sine <= slight);
            if st.join != LineJoin::Miter {
                continue;
            }
            if hardly_directed(a) || hardly_directed(b) {
                room = room.max(st.reach());
            } else if let Some(tip) = st.miter_tip(false, a, b) {
                self.spikes = craft_geom::union_opt(self.spikes, Some(Rect::from_points(at, at).union_pt(tip)));
            }
        }
        if room > 0.0 {
            let room = room.min(LONGEST_SPIKE);
            self.room = craft_geom::union_opt(self.room, Some(Rect::from_points(at, at).inflate(room, room)));
        }
        if joined { Some(()) } else { self.whole(b) }
    }
}

/// Can the lines that draw `sp` for a stroke `width` wide span no more than `width` across or down
/// when it is closed, or no length when it is open? They come within a third of `width` of the box
/// of its anchors, so a closed subpath counts up to half as much again as `width`.
fn narrow(sp: &craft_geom::SubPath, width: f64) -> bool {
    let all = sp.anchors.iter().map(|a| Rect::from_points(a.p, a.p)).reduce(|a, b| a.union(b));
    all.is_some_and(|r| if sp.closed { r.width().min(r.height()) <= width * 1.5 } else { r.width().max(r.height()) <= 0.0 })
}

/// The segment of `sp`, which has some, before segment `k`, or the one that ends at anchor `k`: round
/// the start of a closed subpath, None at the start of an open one.
fn segment_before(sp: &craft_geom::SubPath, k: usize) -> Option<usize> {
    k.checked_sub(1).or_else(|| sp.closed.then(|| sp.segment_count().saturating_sub(1)))
}

/// The segment of `sp` after segment `k`: round the end of a closed subpath, None at the end of an
/// open one.
fn segment_after(sp: &craft_geom::SubPath, k: usize) -> Option<usize> {
    if k + 1 < sp.segment_count() { Some(k + 1) } else { sp.closed.then_some(0) }
}

/// The segments with length of `sp` from segment `first` on, in the order `next` gives, up to the
/// first one other than `first`. None when that passes more than [`MOST_PASSED`] segments.
fn drawn_from(sp: &craft_geom::SubPath, first: Option<usize>, next: fn(&craft_geom::SubPath, usize) -> Option<usize>) -> Option<Vec<PathSeg>> {
    let (mut found, mut at) = (Vec::new(), first);
    for passed in 0..sp.segment_count() {
        let Some(k) = at else { break };
        if passed > MOST_PASSED {
            return None;
        }
        let c = sp.segment(k);
        let s = if sp.segment_is_line(k) { PathSeg::Line(craft_geom::Line::new(c.p0, c.p3)) } else { PathSeg::Cubic(c) };
        if has_length(&s) {
            found.push(s);
            if at != first {
                break;
            }
        }
        at = next(sp, k);
    }
    Some(found)
}

/// Does `s` have points so close together, without being the same, that a stroke may take its
/// direction from other points than [`craft_geom::bez::tangent`] does?
fn hardly_directed(s: &PathSeg) -> bool {
    let c = s.to_cubic();
    let apart = [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0, c.p3 - c.p2, c.p3 - c.p1];
    apart.iter().any(|v| v.hypot2() > 0.0 && v.hypot2() <= 1e-12)
}

/// How far apart, in points, two distances may be for [`moved_rigidly`] to take them as one move,
/// and the shortest move it counts.
const SAME_MOVE: f64 = 1e-6;

/// [`moved_rigidly`] in progress: the objects found to move, the groups and layers that hold them,
/// and how far they moved.
struct Rigid {
    ids: Vec<NodeId>,
    within: HashSet<NodeId>,
    by: Distance,
}

impl Rigid {
    /// Members in the same order, by id, compare one by one: each is the same, moved as a whole
    /// ([`moved_whole`]), or a group or layer that passes its members through ([`passes_through`])
    /// and changed only in them. None otherwise.
    fn children(&mut self, old: &[Arc<Node>], new: &[Arc<Node>]) -> Option<()> {
        if old.len() != new.len() {
            return None;
        }
        for (a, b) in old.iter().zip(new) {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            if a.id != b.id {
                return None;
            }
            let mut by = Distance::default();
            if moved_whole(a, b, &mut by) {
                // An object that moved by less than SAME_MOVE draws where it was.
                if let Some(d) = by.0.filter(|d| d.hypot() > SAME_MOVE) {
                    if !self.by.take(d) {
                        return None;
                    }
                    self.ids.push(b.id);
                }
            } else if passes_through(b) && same_but_members(a, b) {
                self.within.insert(b.id);
                self.children(members(a)?, members(b)?)?;
            } else {
                return None;
            }
        }
        Some(())
    }
}

/// The one distance by which every anchor and handle compared moved, once one has been compared.
#[derive(Default)]
struct Distance(Option<Vec2>);

impl Distance {
    /// Take `d` as the distance: false when another one, farther than [`SAME_MOVE`] from it, was
    /// taken before.
    fn take(&mut self, d: Vec2) -> bool {
        match self.0 {
            Some(e) => (d - e).hypot() <= SAME_MOVE,
            None => {
                self.0 = Some(d);
                true
            }
        }
    }

    /// Did each anchor and handle of `a` move by the distance ([`Self::take`]) in `b`, a path with
    /// as many subpaths, each with as many anchors of the same kinds, closed or open as before?
    /// False when a coordinate is not finite or larger in size than [`MOVED_LIMIT`].
    fn paths(&mut self, a: &craft_geom::PathData, b: &craft_geom::PathData) -> bool {
        let near = |p: Point| p.x.abs() <= MOVED_LIMIT && p.y.abs() <= MOVED_LIMIT;
        a.subpaths.len() == b.subpaths.len()
            && a.subpaths.iter().zip(&b.subpaths).all(|(x, y)| {
                x.closed == y.closed
                    && x.anchors.len() == y.anchors.len()
                    && x.anchors.iter().zip(y.anchors.iter()).all(|(p, q)| {
                        p.kind == q.kind
                            && [(p.p, q.p), (p.h_in, q.h_in), (p.h_out, q.h_out)].into_iter().all(|(u, v)| near(u) && near(v) && self.take(v - u))
                    })
            })
    }
}

/// Did `a` move as a whole to become `b`, each anchor and handle of its paths by the distance in
/// `by` ([`Distance::take`]), with nothing else that draws changed? A path, compound path or group
/// that draws the same wherever it is ([`draws_alone`]), whose members did the same.
fn moved_whole(a: &Node, b: &Node, by: &mut Distance) -> bool {
    let Node { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras: _ } = a;
    let same = *id == b.id
        && *name == b.name
        && *visible == b.visible
        && *locked == b.locked
        && *opacity == b.opacity
        && *blend == b.blend
        && *isolate == b.isolate
        && *knockout == b.knockout
        && *knockout_shape == b.knockout_shape
        && *appearance == b.appearance
        && *bbox_angle == b.bbox_angle
        && draws_alone(b)
        && plain_extras(a.extras())
        && clip_marks(a.extras()) == clip_marks(b.extras());
    same && match (kind, &b.kind) {
        (
            NodeKind::Path { path: p, rule: r, live: l, clipping: c, guide: g },
            NodeKind::Path { path: q, rule: s, live: m, clipping: d, guide: h },
        ) => {
            // The renderer draws a live shape's path, not its parameters.
            r == s && l.is_some() == m.is_some() && c == d && g == h && by.paths(p, q)
        }
        (NodeKind::Compound { children: c, rule: r }, NodeKind::Compound { children: d, rule: s }) => r == s && members_moved(c, d, by),
        (NodeKind::Group { children: c, clip: r }, NodeKind::Group { children: d, clip: s }) => r == s && members_moved(c, d, by),
        _ => false,
    }
}

/// Did each of `old` move as a whole to become the member of `new` in its place ([`moved_whole`])?
fn members_moved(old: &[Arc<Node>], new: &[Arc<Node>], by: &mut Distance) -> bool {
    old.len() == new.len() && old.iter().zip(new).all(|(a, b)| moved_whole(a, b, by))
}

/// How far `old` moved to become `new`, when all of it moved by that distance, nothing else that draws
/// changed ([`moved_whole`]), its strokes turn the same corners in both ([`same_corners`]) and nothing in it
/// is clipped to where several paths overlap ([`clips_to_an_overlap`]). The [`moved_box`] of what `old` paints
/// then holds what `new` paints.
fn moved_with_its_box(old: &Node, new: &Node) -> Option<Vec2> {
    let mut by = Distance::default();
    if moved_whole(old, new, &mut by) && !clips_to_an_overlap(old) && same_corners(old, new) { by.0 } else { None }
}

/// Is `n`, or an object in it at any depth, a clip group whose region is the overlap of several paths or holds one
/// ([`Node::holds_clip_overlap`])? Paths that meet at an edge can overlap there in one place and lie apart in
/// another, as their coordinates round.
fn clips_to_an_overlap(n: &Node) -> bool {
    let overlap = n.clipping_path().is_some_and(|clip| clip.holds_clip_overlap());
    overlap || n.children().is_some_and(|members| members.iter().any(|m| clips_to_an_overlap(m)))
}

/// The box `b` of an object after a move by `by` ([`moved_with_its_box`]). It has room for points that went up to
/// [`SAME_MOVE`] farther, and for the tip of a miter, which [`same_corners`] lets move by a millionth of its length.
fn moved_box(b: Rect, by: Vec2) -> Rect {
    let room = 2.0 * SAME_MOVE * (1.0 + b.width().max(b.height()));
    (b + by).inflate(room, room)
}

/// The most, in points, that the way from one point of a segment to another may differ after a move for
/// [`same_corners`] to take it as the same, and the shortest way it takes a direction from.
const SAME_LEG: f64 = 1e-10;
const SHORTEST_LEG: f64 = 1e-2;

/// The highest miter limit that [`same_corners`] compares corners with, and how close to a limit, as a
/// share of it, the miter of a corner counts as at the limit.
const HIGHEST_LIMIT: f64 = 100.0;
const AT_LIMIT: f64 = 1e-3;

/// The cosine of half a turn up to which [`same_corners`] takes the path as turning back on itself.
const TURNED_BACK: f64 = 1e-3;

/// How close the cosine of a turn is to [`CORNER_COS`], past which a turn is a corner, where
/// [`same_corners`] takes the turn as one that is a corner in one place and none in another.
const BARELY_A_CORNER: f64 = 1e-7;

/// Do the strokes of `a` and `b`, an object before and after a move ([`moved_whole`]), draw the same joins
/// and caps? The coordinates of the two round differently, which turns each segment by a tiny angle. False
/// where that can change a join: at a corner whose miter is at the miter limit or where the path turns back on
/// itself, at a turn that is barely a corner or barely none ([`BARELY_A_CORNER`]), with a miter limit above
/// [`HIGHEST_LIMIT`], and where a segment has no length or two of its points almost meet. Also false where
/// a segment's interior tangent can become unstable and change the stroke's reach ([`has_forward_tangent`]).
fn same_corners(a: &Node, b: &Node) -> bool {
    let unstroked = a.appearance.painted_strokes().next().is_none();
    let at_limit = |half: f64, limit: f64| limit > HIGHEST_LIMIT || (half * limit - 1.0).abs() <= AT_LIMIT;
    let steady =
        |half: f64| half > TURNED_BACK && !a.appearance.painted_strokes().any(|st| st.join == LineJoin::Miter && at_limit(half, st.miter_limit));
    let same = |p: &PathData, q: &PathData| unstroked || p.subpaths.iter().zip(&q.subpaths).all(|(x, y)| same_joints(x, y, &steady));
    match (&a.kind, &b.kind) {
        (NodeKind::Path { path: p, .. }, NodeKind::Path { path: q, .. }) => same(p, q),
        (NodeKind::Compound { children: c, .. }, NodeKind::Compound { children: d, .. }) => {
            c.iter().zip(d).all(|(x, y)| x.path_data().zip(y.path_data()).is_some_and(|(p, q)| same(p, q)))
        }
        (NodeKind::Group { children: c, .. }, NodeKind::Group { children: d, .. }) => unstroked && c.iter().zip(d).all(|(x, y)| same_corners(x, y)),
        _ => false,
    }
}

/// Do the segments of `x` and `y`, a subpath before and after a move, keep their directions
/// ([`directions`]), is each joint clearly a corner or clearly none ([`BARELY_A_CORNER`]), and does `steady`
/// hold at each for the cosine of half the turn there?
fn same_joints(x: &SubPath, y: &SubPath, steady: &dyn Fn(f64) -> bool) -> bool {
    let joins = |a: Vec2, b: Vec2| {
        let turn = a.dot(b);
        (turn - CORNER_COS).abs() > BARELY_A_CORNER && steady(((1.0 + turn) / 2.0).max(0.0).sqrt())
    };
    let (mut first, mut last) = (None, None);
    for k in 0..x.segment_count() {
        let Some((leaves, arrives)) = directions(&x.segment(k), &y.segment(k)) else { return false };
        if last.is_some_and(|last| !joins(last, leaves)) {
            return false;
        }
        first = first.or(Some(leaves));
        last = Some(arrives);
    }
    !x.closed || last.zip(first).is_none_or(|(last, first)| joins(last, first))
}

/// Does the cubic have a forward tangent throughout its interior? Each control polygon edge must project
/// nonnegatively onto the nonzero chord. At least one projection is positive, and the derivative weights
/// all three edges positively between the endpoints.
fn has_forward_tangent(c: &CubicBez) -> bool {
    let chord = c.p3 - c.p0;
    chord != Vec2::ZERO && [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2].into_iter().all(|leg| leg.dot(chord) >= 0.0)
}

/// The directions in which segment `a` leaves its start and arrives at its end, as unit vectors. `None`
/// when either version can have an unstable interior tangent, or when one of the ways between its points
/// that give the directions is shorter than [`SHORTEST_LEG`] without being zero, or changes after the move
/// by more than [`SAME_LEG`].
fn directions(a: &CubicBez, b: &CubicBez) -> Option<(Vec2, Vec2)> {
    let legs = |c: &CubicBez| [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0, c.p3 - c.p2, c.p3 - c.p1];
    let (ways, moved) = (legs(a), legs(b));
    let same = |(u, v): (&Vec2, &Vec2)| {
        let long = u.hypot2() >= SHORTEST_LEG * SHORTEST_LEG && (*u - *v).hypot2() <= SAME_LEG * SAME_LEG;
        long || *u == Vec2::ZERO && *v == Vec2::ZERO
    };
    if !ways.iter().zip(&moved).all(same) || !has_forward_tangent(a) || !has_forward_tangent(b) {
        return None;
    }
    let first = |ways: [Vec2; 3]| ways.into_iter().find(|v| *v != Vec2::ZERO).map(Vec2::normalize);
    let [to_p1, to_p2, across, from_p2, from_p1] = ways;
    first([to_p1, to_p2, across]).zip(first([from_p2, from_p1, across]))
}

/// Does `n` draw the same wherever it is, and over what is below it as it draws on its own: in
/// Normal mode, not as a knockout group, without a Pathfinder effect, painted with solid colors in
/// Normal mode without effects ([`local_paint`]), and without extras that draw it from other
/// objects or other objects from it ([`plain_extras`])?
fn draws_alone(n: &Node) -> bool {
    n.blend == BlendMode::Normal
        && n.knockout != Knockout::On
        && !crate::effects::has_pathfinder(n)
        && local_paint(n)
        && n.appearance.items.iter().all(|i| i.blend() == BlendMode::Normal)
        && plain_extras(n.extras())
}

/// Does the group or layer `n` draw its members as if it were not there: each on its own
/// ([`members`]), over what is below them, fully opaque in Normal mode, not isolated and not as a
/// knockout group, without fills, strokes or effects of its own and without extras that draw from
/// its members ([`plain_extras`])?
fn passes_through(n: &Node) -> bool {
    members(n).is_some()
        && !n.isolate
        && n.opacity >= 1.0
        && n.blend == BlendMode::Normal
        && n.knockout != Knockout::On
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && plain_extras(n.extras())
}

/// Are `e` the extras of an object that draws as its kind and appearance say, wherever it is: none
/// but those that draw nothing (a layer's automatic name, the graphic style last applied, the
/// Attributes panel's, Align to Pixel Grid, the frame of its ports and the mark of art that took the
/// place of a symbol instance, which only a Pathfinder effect around it reads) and the marks of a
/// clipping path and of a clip group ([`clip_marks`])?
fn plain_extras(e: &NodeExtras) -> bool {
    *e == NodeExtras {
        auto_layer_name: e.auto_layer_name,
        graphic_style: e.graphic_style,
        attrs: e.attrs.clone(),
        pixel_aligned: e.pixel_aligned,
        port_frame: e.port_frame,
        port_segment_delta: e.port_segment_delta,
        instance_art: e.instance_art,
        clip_intersect: e.clip_intersect,
        clip_wrapper: e.clip_wrapper,
        clipping: e.clipping,
        ..NodeExtras::default()
    }
}

/// The marks in `e` of a clipping path and of a clip group made by Object › Clipping Mask › Make,
/// which move with the art they clip.
fn clip_marks(e: &NodeExtras) -> (bool, bool, bool) {
    (e.clip_intersect, e.clip_wrapper, e.clipping)
}

/// [`crate::Renderer::drawn_around`] in progress: what moved and the groups and layers that hold
/// it ([`Moved`]), the box of what moved so far, the boxes of the objects drawn after it, the
/// translucent paints of what moved, and whether an object that moved has been passed.
struct Around<'a> {
    moved: HashSet<NodeId>,
    within: &'a HashSet<NodeId>,
    opts: &'a crate::RenderOptions,
    symbol_reach: SymbolReach,
    art: Option<Rect>,
    above: Vec<Rect>,
    translucent: Translucent,
    seen: bool,
}

/// The most translucent paints [`Translucent`] compares. It takes more of them as stacked.
const MOST_TRANSLUCENT: usize = 256;

/// The boxes of the translucent paints that moved, added one by one, until more than two of them
/// share a point.
#[derive(Default)]
struct Translucent {
    /// Each box added.
    once: Vec<Rect>,
    /// The parts two of them share, which share no point with each other.
    twice: Vec<Rect>,
    /// Three of them share a point, or there are more than [`MOST_TRANSLUCENT`].
    stacked: bool,
}

impl Translucent {
    fn add(&mut self, b: Rect) {
        if self.stacked || self.once.len() >= MOST_TRANSLUCENT || self.twice.iter().any(|t| t.overlaps(b)) {
            self.stacked = true;
            return;
        }
        self.twice.extend(self.once.iter().filter(|o| o.overlaps(b)).map(|o| o.intersect(b)));
        self.once.push(b);
    }
}
