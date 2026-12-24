//! Bounds of the brush art that brushed strokes draw, for the exports whose page or crop is the size
//! of their art and for Fit to Artwork Bounds. [`super::effect_cull_bounds`] measures a brushed stroke
//! by the plain stroke's width.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{BezPath, union_opt};
use vectorcraft_brush::{ArtScale, BrushKind};
use vectorcraft_color::Paint;
use vectorcraft_doc::placed_document::ReadDocument;
use vectorcraft_doc::{Document, SymbolOverride, symbol_overrides::dynamic_art};

use super::bounds::{
    apply, effect_cull_bounds, effected_path, item_effects, item_raster, node_bezpath, painted_art, paints, ran, rasterize_stage, spread,
    staged_reach, with_own_raster_reach, with_raster_reach,
};
use super::predicates::{has_object_fx, keeps_undrawn};
use super::{Affine, AppearanceItem, GeomContext, Node, NodeKind, Rect, Shape, SymbolBoxes, effects};

/// Budget for evaluating symbol instances, inline graphics, placed documents and live objects in one measurement.
/// Later placements use cached source brush bounds, per-stroke reach and cull bounds. For brushes
/// with random variation, the estimate includes the variation the source draws.
const PLACEMENTS: usize = 4096;

/// The bounds of the brush art that the painted brushed strokes of `n` and of the objects in it draw,
/// with the raster effects on that art. The art is made along the path the stroke draws, after its
/// geometry effects. Hidden and fully transparent objects, guides and template layers draw none, but
/// for the template layers that the effects of a group or layer read ([`keeps_undrawn`]). A clip
/// group or clipping layer draws only its clipping path's. Inline graphics are measured by
/// their placed symbol art. Blends, envelopes and repeats are measured by their evaluated art,
/// with cull bounds grown by the brush reach of the source members and of a blend's steps as a
/// fallback when evaluation fails or the budget runs out. An object with a 3D effect gives the bounds of the
/// effect's art. `None` when no brush art is drawn.
pub(crate) fn brush_art_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    with_brush_art_bounds(symbols, |bounds, _| bounds(n))
}

/// Runs `f` with [`brush_art_bounds`] as a function that measures any number of objects of the
/// document `symbols` measures, which share one placement budget and the brushes read from the document.
/// The second function takes a path or compound path without effects whose contours are measured
/// next, each once and in order: their brush art gets the random values it has in the whole path.
/// `None` ends that.
pub(crate) fn with_brush_art_bounds<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>, &dyn Fn(Option<&Node>)) -> R) -> R {
    let (left, file_brushes) = (Cell::new(PLACEMENTS), RefCell::new(HashMap::new()));
    let measure = Measure {
        symbols,
        brushes: Default::default(),
        left: &left,
        reach: Cell::new(0.0),
        depth: 0,
        inline_depth: Cell::new(0),
        in_step: Cell::new(false),
        nested_blends: Cell::new(PLACEMENTS),
        symbol_brushes: Default::default(),
        file_brushes: &file_brushes,
        contours: Default::default(),
    };
    let contours = |of: Option<&Node>| {
        let values = |n: &Node| n.appearance.items.iter().map(|_| Default::default()).collect();
        measure.contours.replace(of.and_then(|n| Some((node_bezpath(n)?, values(n)))));
    };
    f(&|n| measure.object(n), &contours)
}

/// The bounds of the brush art that `clip` paints as the clipping object of a clip group or clipping
/// layer ([`Node::clip_paint`]), `of` giving those of an object. A group's members paint none there.
pub(crate) fn clip_brush_art_bounds(clip: &Node, of: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    let paint = clip.clip_paint();
    [&paint.background, &paint.stroke].into_iter().flatten().fold(None, |acc, part| union_opt(acc, of(part)))
}

struct SymbolBrushBounds {
    inline_depth: u32,
    /// Whether the template layers in the art count ([`reads_templates`]).
    templates: bool,
    changes: Vec<SymbolOverride>,
    plate_strokes: Option<Box<[Option<Paint>]>>,
    bounds: Option<Rect>,
    reach: f64,
}

type FileBrushKey = (*const Document, *const Node, usize, u32);
type BrushMeasurement = (Option<Rect>, f64);
// The retained read keeps both source addresses valid for the lifetime of the cache.
type FileBrushes = RefCell<HashMap<FileBrushKey, (Arc<ReadDocument>, BrushMeasurement)>>;

struct Measure<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// The brushes of the document `symbols` measures.
    brushes: vectorcraft_brush::BrushLookup,
    /// The remaining budget for evaluating placements and live art.
    left: &'a Cell<usize>,
    /// The largest reach of a measured brush past the path it follows.
    reach: Cell<f64>,
    /// How many placed documents the measured art is in.
    depth: usize,
    /// How many inline graphics enclose the measured art.
    inline_depth: Cell<u32>,
    /// Whether the measured art is a step of a blend.
    in_step: Cell<bool>,
    /// The remaining blends inside steps whose painted keys count.
    nested_blends: Cell<usize>,
    /// Source brush bounds and reach, one per symbol and set of appearance changes in this document.
    symbol_brushes: RefCell<HashMap<String, Vec<SymbolBrushBounds>>>,
    /// Source brush bounds and reach of placed files, shared across documents at each placed document and inline nesting depth.
    file_brushes: &'a FileBrushes,
    /// The whole path of the contours measured one by one, and the random values of each of its
    /// appearance items so far.
    contours: RefCell<Option<(BezPath, Vec<vectorcraft_brush::ContourValues>)>>,
}

impl Measure<'_, '_> {
    fn object(&self, n: &Node) -> Option<Rect> {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return None;
        }
        let doc = self.symbols.document();
        // Plain groups and layers are looked into; everything below evaluates art to measure it.
        let plain_group = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !has_object_fx(n) && !effects::has_pathfinder(n);
        if plain_group {
            return self.members(n);
        }
        if !self.may_draw_brush(n) {
            return None;
        }
        // The effects of `n` read the art of the template layers in it, which counts as other art does.
        if reads_templates(n) && holds_shown_template(n) {
            let mut shown = n.clone();
            show_templates(&mut shown);
            return self.object(&shown);
        }
        if let Some(art) = effects::crop_marks_art(n) {
            return self.object(&art);
        }
        if effects::addons::halftone::has_halftone(n) {
            let reach = effects::addons::halftone::reach(n);
            return self.object(&effects::addons::halftone::split(n).0).map(|b| b.inflate(reach, reach));
        }
        if effects::has_revolve(n) || effects::has_solid(n) {
            // This measures the art of the 3D effect, the brush art of its strokes included.
            return effect_cull_bounds(self.symbols, n);
        }
        if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
            if self.take_placement() {
                if has_object_fx(n)
                    && let Some(art) = effects::reshape(Some(doc), n, None)
                {
                    return self.art(&art);
                }
                let mut left = self.left.get();
                let art = effects::expanded_live_group_charged(Some(doc), n, &mut left);
                self.left.set(left);
                if let Some((art, _)) = art {
                    let b = if has_object_fx(&art) { self.object(&art) } else { self.art(&art) };
                    return b.map(|b| with_own_raster_reach(self.symbols, n, b));
                }
            }
            let previous = self.reach.replace(0.0);
            let mut scale = 1.0_f64;
            // The steps of a blend can draw brush art that its keys do not, or draw it wider: a step
            // takes the brush of the nearer key, and its opacity, stroke weight and shape lie between
            // those of both keys. A step copies the blends in its keys: painted keys count in the first
            // `PLACEMENTS` blends met inside steps, as each level of nested blends multiplies the steps.
            if let NodeKind::Blend { children, spec } = &n.kind {
                let in_step = self.in_step.replace(true);
                let undrawn = |n: &Node| {
                    let faint =
                        |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && (s.opacity <= 0.0 || s.width <= 0.0));
                    !n.visible || n.opacity <= 0.0 || n.appearance.items.iter().any(faint)
                };
                let left = self.nested_blends.get();
                if in_step {
                    self.nested_blends.set(left.saturating_sub(1));
                }
                let painted = |n: &Node| {
                    (!in_step || left > 0)
                        && (vectorcraft_brush::has_brush(n) || effects::has_painted_effects(n) || n.children().is_none() && self.may_draw_brush(n))
                };
                vectorcraft_doc::blend::blend_steps_from_undrawn(children, spec, undrawn, painted, |step| {
                    let _ = self.object(&step);
                });
                self.in_step.set(in_step);
            }
            for c in n.children().into_iter().flatten() {
                let _ = self.object(c);
                if let NodeKind::Repeat(r) = &n.kind
                    && let vectorcraft_doc::RepeatKind::Repeater(grid) = &r.kind
                    && grid.geometry == vectorcraft_doc::repeater::RepeaterGeometry::Grid
                    && let Some(frame) = c.bounds_in_frame(self.symbols, grid.source_frame(), false)
                    && let Some(fit) = vectorcraft_doc::repeater::fit_scale(grid, frame)
                {
                    scale = scale.max(fit);
                }
            }
            // Allow for rotation of the source brush reach as well as scaling.
            let reach = self.reach.replace(previous);
            return self.fallback(n, None, reach, scale * std::f64::consts::SQRT_2);
        }
        if effects::has_container_appearance(n) {
            let art = effects::evaluate_container(Some(doc), n);
            return self.members(art.as_ref().unwrap_or(n)).map(|b| with_own_raster_reach(self.symbols, n, b));
        }
        if let Some(art) = painted_art(self.symbols, n) {
            // `art` carries the raster effects of `n`, which `with_raster_reach` adds once.
            let b = art.children().into_iter().flatten().fold(None, |acc, c| union_opt(acc, self.pieces(c)));
            return b.map(|b| with_raster_reach(self.symbols, n, b));
        }
        if has_object_fx(n)
            && !matches!(n.kind, NodeKind::SymbolInstance { .. })
            && let Some(art) = effects::reshape(Some(doc), n, None)
        {
            return self.art(&art);
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                if let Some((stage, maps)) = rasterize_stage(doc, n) {
                    return staged_reach(&maps, self.object(&stage)?);
                }
                let ran = ran(doc, n);
                let b = self.strokes(n, &ran, &effected_path(doc, n, &node_bezpath(n)?))?;
                Some(spread(self.symbols, &effects::raster_effects_of(&ran.appearance.effects, n.id.0), b))
            }
            NodeKind::Text(t) => {
                // The type path is painted below the characters, and type's own strokes along the
                // glyphs' outlines.
                let below = n.type_path_shape().and_then(|shape| self.object(&shape));
                let own = vectorcraft_brush::has_brush(n)
                    .then(|| {
                        let mut path = crate::text_geom::text_geom(t).stroke(None).into_owned();
                        path.apply_affine(t.xf);
                        self.strokes(n, n, &path)
                    })
                    .flatten();
                let inlines = self.inlines(n, t);
                union_opt(union_opt(below, own), inlines).map(|b| with_own_raster_reach(self.symbols, n, b))
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                // A Pathfinder effect draws its result, in a clipping layer without the clip.
                let items = crate::bounds::container_result_members(doc, n)?;
                items.iter().fold(None, |acc, c| union_opt(acc, self.object(c)))
            }
            NodeKind::Intertwine { children } => children.iter().fold(None, |acc, c| union_opt(acc, self.object(c))),
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_instance(n, symbol, *xf, None),
            NodeKind::PlacedDocument(p) => {
                if self.depth >= vectorcraft_doc::placed_document::MAX_DEPTH {
                    return None;
                }
                let read = p.art_read(Some(doc)).0?;
                let place = p.art_xf(read.frame)?;
                let exact = self.take_placement();
                let (b, reach) = if exact {
                    self.file_brush_bounds(&read)
                } else {
                    let key = (Arc::as_ptr(&read.doc), Arc::as_ptr(&read.art), self.depth, self.inline_depth.get());
                    let cached = self.file_brushes.borrow().get(&key).map(|(_, b)| *b);
                    if let Some(b) = cached {
                        b
                    } else {
                        let b = self.file_brush_bounds(&read);
                        self.file_brushes.borrow_mut().insert(key, (read, b));
                        b
                    }
                };
                self.reach.set(self.reach.get().max(reach * geometric_scale(place)));
                let b = b.map(|b| with_own_raster_reach(self.symbols, n, place.transform_rect_bbox(b)));
                if exact || b.is_none() { b } else { union_opt(crate::brush_fx::cull_bounds(self.symbols, n), b) }
            }
            _ => None,
        }
    }

    /// Measures inline graphics with their layout transforms and the renderer's nesting limit.
    fn inlines(&self, n: &Node, t: &vectorcraft_doc::TextObject) -> Option<Rect> {
        let depth = self.inline_depth.get();
        if depth >= vectorcraft_doc::MAX_INLINE_DEPTH || !t.runs.iter().any(|r| r.inline.is_some()) {
            return None;
        }
        let doc = self.symbols.document();
        let t = doc.inline_resolved(t);
        self.inline_depth.set(depth + 1);
        let b = crate::text_geom::text_geom(&t).inlines.iter().fold(None, |acc, ig| {
            let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { return acc };
            let placement = doc.inline_placement(&art.symbol, t.xf * ig.xf);
            let instance = Node::new(n.id, NodeKind::SymbolInstance { symbol: art.symbol.clone(), xf: placement.xf });
            union_opt(acc, self.symbol_instance(&instance, &art.symbol, placement.xf, Some(placement.stroke_scale)))
        });
        self.inline_depth.set(depth);
        b
    }

    /// Measures a symbol placement: an instance, or an inline graphic whose strokes scale by `inline`.
    fn symbol_instance(&self, n: &Node, symbol: &str, xf: Affine, inline: Option<f64>) -> Option<Rect> {
        if !self.take_placement() {
            let (bounds, reach) = self.symbol_brush_bounds(symbol, n);
            let b = bounds.map(|b| {
                let slice = if inline.is_some() { None } else { self.symbols.slice_map(symbol, xf) };
                let placed = slice.as_ref().map_or_else(|| xf.transform_rect_bbox(b), |map| map.placement_bounds(b));
                with_own_raster_reach(self.symbols, n, placed)
            });
            // The strokes of an inline graphic scale by `inline`; allow for the rotation of the type too.
            let strokes = inline.map_or(0.0, |s| s * std::f64::consts::SQRT_2);
            return self.fallback(n, b, reach, geometric_scale(xf).max(strokes));
        }
        let doc = self.symbols.document();
        let art = self.symbols.measure_art(symbol, |source| {
            if inline.is_some() {
                let mut art = crate::node_checks::place(source, xf, inline, None);
                Arc::make_mut(&mut art).visible = true;
                Some(art)
            } else {
                effects::instance_as_art(Some(doc), n, Some(&dynamic_art(source, n))).map(|mut art| {
                    if reads_templates(n) {
                        show_templates(&mut art);
                    }
                    Arc::new(art)
                })
            }
        })??;
        if inline.is_some() { self.object(&art) } else { self.art(&art) }
    }

    /// Measures brush bounds and per-stroke reach once per set of appearance changes and inline
    /// nesting depth after the placement budget runs out. Stroke scaling is applied at placement, so
    /// nested scales need no extra cache entries. The symbol boxes refuse recursive symbols, and an
    /// empty entry guards reentry during measurement.
    fn symbol_brush_bounds(&self, symbol: &str, n: &Node) -> BrushMeasurement {
        let extras = n.extras();
        let changes = &extras.symbol_overrides;
        let plate_strokes = &extras.plate_override_strokes;
        let templates = reads_templates(n);
        let matches = |entry: &SymbolBrushBounds| {
            entry.inline_depth == self.inline_depth.get()
                && entry.templates == templates
                && entry.plate_strokes == *plate_strokes
                && if plate_strokes.is_some() {
                    entry.changes == *changes
                } else {
                    entry.changes.iter().filter(|o| !o.is_empty()).eq(changes.iter().filter(|o| !o.is_empty()))
                }
        };
        if let Some(entry) = self.symbol_brushes.borrow().get(symbol).and_then(|entries| entries.iter().find(|entry| matches(entry))) {
            return (entry.bounds, entry.reach);
        }
        let measured = self.symbols.measure_art(symbol, |source| {
            let index = {
                let mut cache = self.symbol_brushes.borrow_mut();
                let entries = cache.entry(symbol.into()).or_default();
                let index = entries.len();
                entries.push(SymbolBrushBounds {
                    inline_depth: self.inline_depth.get(),
                    templates,
                    changes: changes.clone(),
                    plate_strokes: plate_strokes.clone(),
                    bounds: None,
                    reach: 0.0,
                });
                index
            };
            let mut instance = n.clone();
            instance.extras_mut().art_stroke_scale = None;
            let mut art = dynamic_art(source, &instance);
            art.visible = true;
            if templates {
                show_templates(&mut art);
            }
            let previous = self.reach.replace(0.0);
            // The entry also counts for instances outside a blend's steps.
            let in_step = self.in_step.replace(false);
            let b = self.object(&art);
            self.in_step.set(in_step);
            let reach = self.reach.replace(previous);
            if let Some(entry) = self.symbol_brushes.borrow_mut().get_mut(symbol).and_then(|entries| entries.get_mut(index)) {
                entry.bounds = b;
                entry.reach = reach;
            }
            (b, reach)
        });
        measured.unwrap_or_default()
    }

    fn file_brush_bounds(&self, read: &ReadDocument) -> BrushMeasurement {
        // The file's strokes draw with its own brushes, and its type with its composite fonts.
        let _reads = read.doc.use_prepared_placed_reads();
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        let symbols = read.doc.symbol_boxes();
        let file = Measure {
            symbols: &symbols,
            brushes: Default::default(),
            left: self.left,
            reach: Cell::new(0.0),
            depth: self.depth + 1,
            inline_depth: Cell::new(self.inline_depth.get()),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            file_brushes: self.file_brushes,
            contours: Default::default(),
        };
        (file.object(&read.art), file.reach.get())
    }

    /// Leaves room for the brush reach around the object's cull box, including its placement and effects.
    /// Returns `None` when there are no placed brush bounds and the reach is zero or less.
    fn fallback(&self, n: &Node, placed: Option<Rect>, reach: f64, scale: f64) -> Option<Rect> {
        if placed.is_none() && reach <= 0.0 {
            return None;
        }
        let reach = reach * n.art_stroke_scale().max(scale) * self.effect_scale(n);
        self.reach.set(self.reach.get().max(reach));
        union_opt(crate::brush_fx::cull_bounds(self.symbols, n).map(|b| b.inflate(reach, reach)), placed)
    }

    /// How many times farther the Transform effects of `n`, and those a symbol instance's top stroke
    /// gives the strokes in its art, can make its brush art reach.
    fn effect_scale(&self, n: &Node) -> f64 {
        let passes = |s: &&vectorcraft_doc::StrokeLayer| s.visible && s.opacity > 0.0 && matches!(n.kind, NodeKind::SymbolInstance { .. });
        let row = n.appearance.stroke().filter(passes).map_or(&[][..], |s| &s.effects);
        let (own, row) = (effects::transform_growth(&n.appearance.effects, Some(n.id.0)), effects::transform_growth(row, None));
        let (strokes, paths) = (own.strokes * row.strokes, own.paths * row.paths);
        // Without larger paths, no art needs more room than its strokes do.
        let grown = if paths > 1.0 { self.art_growth(n, strokes, paths) } else { strokes };
        let turned = if own.turned || row.turned { std::f64::consts::SQRT_2 } else { 1.0 };
        (grown * turned).max(1.0)
    }

    /// How many times wider the brush art in `n` gets, and in the symbols it shows, when its strokes
    /// get `strokes` times wider and its paths `paths` times longer. Placed files and raster effects
    /// scale as the paths do, and an art brush with Scale Proportionately widens with its path too.
    fn art_growth(&self, n: &Node, strokes: f64, paths: f64) -> f64 {
        let doc = self.symbols.document();
        let (mut whole, mut proportional) = (false, false);
        let mut seen = HashSet::new();
        let mut names = vec![];
        let mut look = |art: &Node, names: &mut Vec<String>| {
            art.walk(&mut |c| {
                whole = whole || matches!(c.kind, NodeKind::PlacedDocument(_)) || effects::has_raster_effects(c);
                proportional = proportional
                    || c.appearance.items.iter().any(|item| {
                        let AppearanceItem::Stroke(s) = item else { return false };
                        let brush = self.brushes.stroke(doc, s);
                        brush.is_some_and(|b| matches!(&b.kind, BrushKind::Art(a) if a.scale == ArtScale::Proportional))
                    });
                match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => names.push(symbol.clone()),
                    NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.clone())),
                    _ => {}
                }
            });
        };
        look(n, &mut names);
        while let Some(name) = names.pop() {
            if let Some(symbol) = self.symbols.symbol(&name)
                && seen.insert(name)
            {
                look(&symbol.art, &mut names);
            }
        }
        match (whole, proportional) {
            (_, true) => strokes.max(1.0) * paths,
            (true, false) => strokes.max(paths),
            (false, false) => strokes,
        }
    }

    /// The brush art of `art`, the evaluated form of a live object, an object with effects or a symbol instance.
    fn art(&self, art: &Node) -> Option<Rect> {
        if !art.visible || art.opacity <= 0.0 {
            return None;
        }
        match &art.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.members(art).map(|b| with_own_raster_reach(self.symbols, art, b)),
            _ => self.object(art),
        }
    }

    /// The brush art of `piece`, a piece or a group of pieces in the art [`painted_art`] makes, with
    /// the raster effects the plug-in gives it. A plug-in can return a piece at 0% opacity, which
    /// draws none.
    fn pieces(&self, piece: &Node) -> Option<Rect> {
        if !piece.visible || piece.opacity <= 0.0 {
            return None;
        }
        let b = match &piece.kind {
            NodeKind::Group { children, .. } => children.iter().fold(None, |acc, c| union_opt(acc, self.pieces(c))),
            _ if vectorcraft_brush::has_brush(piece) => self.strokes(piece, piece, &node_bezpath(piece)?),
            _ => None,
        };
        b.map(|b| spread(self.symbols, &effects::raster_effects_of(effects::outer_effects(piece), piece.id.0), b))
    }

    /// The brush art of the members of group or layer `n`: those a clip leaves whole, which is its
    /// clipping path alone, as far as it paints there, and not a Shaper group's source art.
    fn members(&self, n: &Node) -> Option<Rect> {
        let children = n.children()?;
        if n.clips() {
            let clip = children.first().filter(|clip| self.may_draw_brush(clip))?;
            return clip_brush_art_bounds(clip, |part| self.object(part));
        }
        let shown = children.get(usize::from(n.extras().shaper.is_some())..);
        shown.unwrap_or_default().iter().fold(None, |acc, c: &Arc<Node>| union_opt(acc, self.object(c)))
    }

    /// Measures the brush art of each stroke of `n` along `path` and records its reach past the path
    /// it follows, including the stroke's raster effects in `ran`, a copy of `n`.
    fn strokes(&self, n: &Node, ran: &Node, path: &BezPath) -> Option<Rect> {
        let doc = self.symbols.document();
        let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(n) };
        n.appearance.items.iter().zip(&ran.appearance.items).enumerate().fold(None, |acc, (i, (item, drawn))| {
            let AppearanceItem::Stroke(stroke) = item else { return acc };
            if !paints(item) || stroke.width <= 0.0 || stroke.opacity <= 0.0 {
                return acc;
            }
            let Some(brush) = self.brushes.stroke(doc, stroke) else { return acc };
            let along = apply(item_effects(item), path, &ctx.item(item));
            let pieces = match self.contours.borrow_mut().as_mut().and_then(|(whole, values)| Some((whole, values.get_mut(i)?))) {
                Some((whole, values)) => vectorcraft_brush::contour_pieces(doc, &brush, whole, &along, stroke, values),
                None => vectorcraft_brush::stroke_pieces(doc, &brush, &along, stroke),
            };
            let art = pieces.iter().fold(None, |acc, piece| union_opt(acc, self.piece(piece)));
            let Some(art) = art else { return acc };
            let (b, frame) = (spread(self.symbols, &item_raster(ran, drawn), art), along.bounding_box());
            let reach = (frame.x0 - b.x0).max(frame.y0 - b.y0).max(b.x1 - frame.x1).max(b.y1 - frame.y1);
            self.reach.set(self.reach.get().max(reach));
            union_opt(acc, Some(b))
        })
    }

    /// The bounds of `piece` of a stroke's brush art, without the unpainted objects in it such as a
    /// tile's frame. A piece draws whatever its own visibility.
    fn piece(&self, piece: &Node) -> Option<Rect> {
        if !crate::bounds::result_piece_paints(piece) {
            return None;
        }
        let mut art = crate::bounds::painted_result_art(self.symbols.document(), piece);
        art.visible = true;
        effect_cull_bounds(self.symbols, &art)
    }

    /// Can `n` or an object in it draw brush art, as far as its strokes, its plug-in effects and the
    /// art of its symbols, with the paint its instances change, tell?
    fn may_draw_brush(&self, n: &Node) -> bool {
        let mut found = false;
        n.walk(&mut |c| {
            found = found
                || match &c.kind {
                    NodeKind::PlacedDocument(_) => true,
                    NodeKind::SymbolInstance { symbol, .. } => {
                        self.symbols.instance_brush_width(c, symbol).is_some()
                            || super::painted_brush_width(self.symbols, symbol).is_some()
                            || self.symbols.symbol(symbol).is_some_and(|s| {
                                // Symbols and inline graphics in the art can show brush art or placed documents.
                                crate::node_checks::holds_placed_document(&s.art)
                                    || crate::node_checks::holds_instance(&s.art)
                                    || crate::node_checks::holds_type(&s.art)
                            })
                    }
                    NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => true,
                    _ => vectorcraft_brush::reach(c) > 0.0 || effects::has_painted_effects(c),
                };
        });
        found
    }

    /// Takes one evaluation from the placement budget; false when it is exhausted.
    fn take_placement(&self) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(1));
        left > 0
    }
}

/// Do the effects of `n` read the art of the template layers in it, or in its symbol's art?
fn reads_templates(n: &Node) -> bool {
    has_object_fx(n) && keeps_undrawn(n)
}

/// Does `n` hold a visible template layer?
fn holds_shown_template(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= c.visible && c.is_template());
    holds
}

/// Make the template layers in `n` ordinary layers.
fn show_templates(n: &mut Node) {
    if let NodeKind::Layer { template, .. } = &mut n.kind {
        *template = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_shown_template(c) {
            show_templates(Arc::make_mut(c));
        }
    }
}

/// The largest axis-aligned expansion of a square under the linear transform.
fn geometric_scale(xf: Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a.abs() + c.abs()).max(b.abs() + d.abs())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, CharStyle, LinkInfo, NodeId, PlacedDocument, Symbol, TextObject};

    use super::*;

    /// A document whose symbol Nib is a line drawn with a 100 pt nib, and type that shows the symbol
    /// inline.
    fn inline_nib_file() -> (Document, Node) {
        let mut file = Document::new(200.0, 100.0);
        let mut lib = vectorcraft_brush::library(&file);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = 100.0;
        vectorcraft_brush::store(&mut file, &lib);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let line = Node::path(NodeId(1), shapes::line(Point::new(50.0, 40.0), Point::new(50.0, 60.0)), look);
        file.symbols.push(Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "A", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new("Nib"), style));
        (file, Node::new(NodeId(2), NodeKind::Text(Box::new(t))))
    }

    /// Past the placement budget, a placed file's cached measurement counts for one inline nesting
    /// depth: at the deepest one its type draws no inline graphics, and outside inline graphics it
    /// does.
    #[test]
    fn the_cached_brush_reach_of_a_placed_file_is_per_inline_depth() {
        let (file, art) = inline_nib_file();
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "inline-depth".into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(200.0, 100.0);
        doc.keep_placed_read(&placed, Arc::new(b"inline nib".to_vec()), (file, art, Rect::new(0.0, 0.0, 200.0, 100.0)));
        let _reads = doc.use_prepared_placed_reads();
        let node = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed)));

        let symbols = doc.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: Default::default(),
            left: &Cell::new(0),
            reach: Cell::new(0.0),
            depth: 0,
            inline_depth: Cell::new(vectorcraft_doc::MAX_INLINE_DEPTH),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            contours: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
        };
        measure.object(&node);
        assert_eq!(measure.reach.get(), 0.0, "at the deepest inline nesting");
        measure.inline_depth.set(0);
        measure.object(&node);
        assert!(measure.reach.get() > 1.0, "outside inline graphics: {}", measure.reach.get());
    }

    /// Past the placement budget, the brush art of an inline graphic in type turned by 45° has room for
    /// the turned corners of its 50 pt reach, also when the symbol's natural size is a tenth of its art.
    #[test]
    fn the_estimated_brush_reach_of_an_inline_graphic_allows_for_turned_type() {
        let (mut doc, mut node) = inline_nib_file();
        doc.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Nib": [2.0, 2.0] }));
        let NodeKind::Text(t) = &mut node.kind else { panic!("type") };
        t.xf = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let symbols = doc.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: Default::default(),
            left: &Cell::new(0),
            reach: Cell::new(0.0),
            depth: 0,
            inline_depth: Cell::new(0),
            in_step: Cell::new(false),
            nested_blends: Cell::new(PLACEMENTS),
            symbol_brushes: Default::default(),
            contours: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
        };
        measure.object(&node);
        let reach = measure.reach.get();
        assert!(reach >= 70.0, "the room for the turned reach: {reach}");
    }
}
