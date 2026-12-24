//! Bounds of the brush art that brushed strokes draw, for the exports whose page or crop is the size
//! of their art. [`super::effect_cull_bounds`] measures a brushed stroke by the plain stroke's width.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{BezPath, union_opt};
use vectorcraft_brush::{Brush, Room};
use vectorcraft_color::Paint;
use vectorcraft_doc::placed_document::ReadDocument;
use vectorcraft_doc::{Document, SymbolOverride, symbol_overrides::dynamic_art};

use super::bounds::{
    apply, effect_cull_bounds, effected_path, item_effects, item_raster, node_bezpath, painted_art, paints, places, ran, rasterize_stage,
    repeat_brush_room, spread, staged_reach, with_own_raster_reach, with_raster_reach,
};
use super::predicates::has_object_fx;
use super::{Affine, AppearanceItem, GeomContext, Node, NodeKind, Rect, Shape, SymbolBoxes, effects};

/// Budget for evaluating symbol instances, inline graphics, placed documents and live objects in one measurement.
/// Later placements use cached source brush bounds, and cull bounds grown by the farthest that the
/// brushes in the source can draw, as brush art with random variation differs in each placement.
const PLACEMENTS: usize = 4096;

/// The bounds of the brush art that the painted brushed strokes of `n` and of the objects in it draw,
/// with the raster effects on that art. The art is made along the path the stroke draws, after its
/// geometry effects. Hidden and fully transparent objects, guides and template layers draw none,
/// and a clip group or clipping layer only its clipping path's. Inline graphics are measured by
/// their placed symbol art. Blends, envelopes and repeats are measured by their evaluated art,
/// with cull bounds grown by the source members' brush reach as a fallback when
/// evaluation fails or the budget runs out. An object with a 3D effect gives the bounds of the
/// effect's art. `None` when no brush art is drawn.
pub(crate) fn brush_art_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    brush_art_bounds_within(symbols, n, PLACEMENTS)
}

/// [`brush_art_bounds`], with a budget of `placements` evaluations.
fn brush_art_bounds_within(symbols: &SymbolBoxes, n: &Node, placements: usize) -> Option<Rect> {
    let left = Cell::new(placements);
    Measure {
        symbols,
        brushes: Default::default(),
        brush_effects: Default::default(),
        left: &left,
        reach: Default::default(),
        depth: 0,
        inline_depth: Cell::new(0),
        symbol_brushes: Default::default(),
        file_brushes: &RefCell::new(HashMap::new()),
    }
    .object(n)
}

struct SymbolBrushBounds {
    inline_depth: u32,
    changes: Vec<SymbolOverride>,
    plate_strokes: Option<Box<[Option<Paint>]>>,
    bounds: Option<Rect>,
    reach: Reach,
}

type FileBrushKey = (*const Document, *const Node, usize, u32);
type BrushMeasurement = (Option<Rect>, Reach);

/// How far the brush art measured can paint past the paths it follows, apart for the art that a
/// symbol instance scales in different ways.
#[derive(Clone, Copy, Debug, Default)]
struct Reach {
    /// The art of strokes that keep their weights in an instance.
    strokes: Room,
    /// The art of strokes in inline graphics, whose weights scale with the instance.
    inlines: Room,
    /// The art that scales with the instance as a picture does: the art in placed files, and brush
    /// art with effects of its own.
    whole: f64,
}

impl Reach {
    fn max(self, other: Reach) -> Reach {
        Reach { strokes: self.strokes.max(other.strokes), inlines: self.inlines.max(other.inlines), whole: self.whole.max(other.whole) }
    }

    /// The farthest any of the art can paint.
    fn past(self) -> f64 {
        self.strokes.past().max(self.inlines.past()).max(self.whole)
    }

    /// The reach of art in the symbol named `symbol` once its instance `n` places it by `xf`,
    /// `inline`: as an inline graphic.
    fn placed(self, symbols: &SymbolBoxes, n: &Node, (symbol, xf): (&str, Affine), inline: bool) -> Reach {
        let (weight, scale) = (n.art_stroke_scale(), geometric_scale(xf));
        let scaled = |room: Room| room.placed_at(symbols, n, symbol, weight.max(scale));
        let whole = self.whole * weight.max(scale);
        if inline {
            return Reach { strokes: Room::default(), inlines: scaled(self.strokes.max(self.inlines)), whole };
        }
        Reach { strokes: self.strokes.placed_at(symbols, n, symbol, weight), inlines: scaled(self.inlines), whole }
    }

    /// The reach of art in a live object whose copies are up to `stretch` times as large and turned
    /// by any angle, which takes art up to √2 times as far along an axis. The copies keep the
    /// weights of their strokes. `keeps_turns`: as [`Room::scaled`] takes it, for art that has
    /// corners.
    fn copied(self, stretch: f64, keeps_turns: bool) -> Reach {
        let turned = std::f64::consts::SQRT_2;
        let scaled = |room: Room, weight: f64| room.scaled(turned * weight, stretch, keeps_turns || !room.has_corners());
        Reach { strokes: scaled(self.strokes, 1.0), inlines: scaled(self.inlines, stretch), whole: self.whole * turned * stretch }
    }

    /// The reach of art in an image placed `scale` times as large.
    fn enlarged(self, scale: f64) -> Reach {
        let scaled = |room: Room| room.scaled(scale, 1.0, true);
        Reach { strokes: scaled(self.strokes), inlines: scaled(self.inlines), whole: self.whole * scale }
    }
}

// The retained read keeps both source addresses valid for the lifetime of the cache.
type FileBrushes = RefCell<HashMap<FileBrushKey, (Arc<ReadDocument>, BrushMeasurement)>>;

struct Measure<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// The brushes of the document `symbols` measures.
    brushes: vectorcraft_brush::BrushLookup,
    /// [`Self::effects_past`] of the art of each brush in `brushes`, which keeps the brushes alive.
    brush_effects: RefCell<HashMap<*const Brush, f64>>,
    /// The remaining budget for evaluating placements and live art.
    left: &'a Cell<usize>,
    /// The farthest the brushes measured can draw past the paths they follow.
    reach: Cell<Reach>,
    /// How many placed documents the measured art is in.
    depth: usize,
    /// How many inline graphics enclose the measured art.
    inline_depth: Cell<u32>,
    /// Source brush bounds and reach, one per symbol and set of appearance changes in this document.
    symbol_brushes: RefCell<HashMap<String, Vec<SymbolBrushBounds>>>,
    /// Source brush bounds and reach of placed files, shared across documents at each placed document and inline nesting depth.
    file_brushes: &'a FileBrushes,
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
            let previous = self.reach.take();
            // The steps of a blend can draw brush art that its keys hide.
            if let NodeKind::Blend { children, spec } = &n.kind {
                vectorcraft_doc::blend::blend_steps_from_hidden(children, spec, |step| {
                    let _ = self.object(&step);
                });
            }
            for c in n.children().into_iter().flatten() {
                let _ = self.object(c);
            }
            let reach = self.reach.replace(previous);
            // The most a copy of a repeat stretches its source, which only a Repeater does.
            let stretch = match &n.kind {
                NodeKind::Repeat(r) if reach.past() > 0.0 => r.reach_of_copies(self.symbols, &[1.0]).max(1.0),
                _ => 1.0,
            };
            // The copies of a repeat keep the turns of the source's corners, and the steps of a blend
            // are taken to turn no more sharply than its objects do. Envelopes and copies distorted or
            // stretched unevenly can turn corners more sharply, and art without corners is taken to
            // stay without them.
            let keeps_turns = match &n.kind {
                NodeKind::Repeat(r) => {
                    let distorted =
                        matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.distorted || grid.boundary_distortion.is_some());
                    !distorted && !r.shears_copies()
                }
                NodeKind::Blend { .. } => true,
                _ => false,
            };
            return self.fallback(n, None, reach.copied(stretch, keeps_turns));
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
                    // The maps enlarge the brush art with the image they place.
                    let previous = self.reach.take();
                    let b = self.object(&stage);
                    let scale = maps.iter().filter(|m| places(**m)).map(|m| geometric_scale(*m)).fold(0.0, f64::max);
                    let reach = self.reach.replace(previous);
                    self.record(reach.enlarged(scale));
                    return staged_reach(&maps, b?);
                }
                let ran = ran(doc, n);
                let b = self.strokes(n, &ran, &effected_path(doc, n, &node_bezpath(n)?))?;
                Some(spread(self.symbols, &ran.appearance.effects, b))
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
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_instance(n, symbol, *xf, false),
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
                // The file's art is drawn once and then placed, so all of its reach scales alike.
                self.record(Reach { whole: reach.past() * geometric_scale(place), ..Default::default() });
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
            let xf = t.xf * ig.xf * doc.symbol_natural_xf(&art.symbol);
            let instance = Node::new(n.id, NodeKind::SymbolInstance { symbol: art.symbol.clone(), xf });
            union_opt(acc, self.symbol_instance(&instance, &art.symbol, xf, true))
        });
        self.inline_depth.set(depth);
        b
    }

    /// Measures a symbol placement, scaling strokes with the art for an inline graphic.
    fn symbol_instance(&self, n: &Node, symbol: &str, xf: Affine, inline: bool) -> Option<Rect> {
        if !self.take_placement() {
            let (bounds, reach) = self.symbol_brush_bounds(symbol, n);
            let b = bounds.map(|b| {
                let slice = if inline { None } else { self.symbols.slice_map(symbol, xf) };
                let placed = slice.as_ref().map_or_else(|| xf.transform_rect_bbox(b), |map| map.placement_bounds(b));
                with_own_raster_reach(self.symbols, n, placed)
            });
            return self.fallback(n, b, reach.placed(self.symbols, n, (symbol, xf), inline));
        }
        let doc = self.symbols.document();
        let art = self.symbols.measure_art(symbol, |source| {
            if inline {
                let mut art = crate::node_checks::place(source, xf, true, None);
                Arc::make_mut(&mut art).visible = true;
                Some(art)
            } else {
                effects::instance_as_art(Some(doc), n, Some(&dynamic_art(source, n))).map(Arc::new)
            }
        })??;
        if inline { self.object(&art) } else { self.art(&art) }
    }

    /// Measures brush bounds and per-stroke reach once per set of appearance changes and inline
    /// nesting depth after the placement budget runs out. Stroke scaling is applied at placement, so
    /// nested scales need no extra cache entries. The symbol boxes refuse recursive symbols, and an
    /// empty entry guards reentry during measurement.
    fn symbol_brush_bounds(&self, symbol: &str, n: &Node) -> BrushMeasurement {
        let extras = n.extras();
        let changes = &extras.symbol_overrides;
        let plate_strokes = &extras.plate_override_strokes;
        let matches = |entry: &SymbolBrushBounds| {
            entry.inline_depth == self.inline_depth.get()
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
                    changes: changes.clone(),
                    plate_strokes: plate_strokes.clone(),
                    bounds: None,
                    reach: Reach::default(),
                });
                index
            };
            let mut instance = n.clone();
            instance.extras_mut().art_stroke_scale = None;
            let mut art = dynamic_art(source, &instance);
            art.visible = true;
            let previous = self.reach.take();
            let b = self.object(&art);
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
            brush_effects: Default::default(),
            left: self.left,
            reach: Default::default(),
            depth: self.depth + 1,
            inline_depth: Cell::new(self.inline_depth.get()),
            symbol_brushes: Default::default(),
            file_brushes: self.file_brushes,
        };
        (file.object(&read.art), file.reach.get())
    }

    /// Leaves room for brush reach `reach`, as `n` places it, around the object's cull box, including
    /// its placement and effects. Returns `None` when there are no placed brush bounds and no reach.
    fn fallback(&self, n: &Node, placed: Option<Rect>, reach: Reach) -> Option<Rect> {
        let past = reach.past();
        if placed.is_none() && past <= 0.0 {
            return None;
        }
        self.record(reach);
        // Effects of the object's own can lengthen the brushed paths, which the reach leaves out.
        let own = if has_object_fx(n) { crate::brush_fx::pad(self.symbols, n) } else { 0.0 };
        // The cull box of a repeat holds room for its copies' brush art already.
        let held = repeat_brush_room(self.symbols, n);
        union_opt(crate::brush_fx::cull_bounds_leaving(self.symbols, n, past + own - held), placed)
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
        b.map(|b| spread(self.symbols, effects::outer_effects(piece), b))
    }

    /// The brush art of the members of group or layer `n`: those a clip leaves whole, which is its
    /// clipping path alone, and not a Shaper group's source art.
    fn members(&self, n: &Node) -> Option<Rect> {
        let children = n.children()?;
        let shown = if n.clips() { children.get(..1) } else { children.get(usize::from(n.extras().shaper.is_some())..) };
        shown.unwrap_or_default().iter().fold(None, |acc, c: &Arc<Node>| union_opt(acc, self.object(c)))
    }

    /// Measures the brush art of each stroke of `n` along `path`, with the stroke's raster effects in
    /// `ran`, a copy of `n`. It records the farthest that the stroke's brush can draw past the path
    /// it follows, as brush art with random variation differs along each copy of the path. A stroke
    /// whose path is too short for the brush to draw on has a reach too: a larger copy can draw.
    fn strokes(&self, n: &Node, ran: &Node, path: &BezPath) -> Option<Rect> {
        let doc = self.symbols.document();
        let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(n) };
        n.appearance.items.iter().zip(&ran.appearance.items).fold(None, |acc, (item, drawn)| {
            let AppearanceItem::Stroke(stroke) = item else { return acc };
            if !paints(item) || stroke.width <= 0.0 || stroke.opacity <= 0.0 {
                return acc;
            }
            let Some(brush) = self.brushes.stroke(doc, stroke) else { return acc };
            let along = apply(item_effects(item), path, &ctx.item(item));
            if along.elements().is_empty() {
                return acc;
            }
            let raster = item_raster(ran, drawn);
            let art = vectorcraft_brush::stroke_pieces(doc, &brush, &along, stroke).iter().fold(None, |acc, piece| union_opt(acc, self.piece(piece)));
            let art = art.map(|b| spread(self.symbols, &raster, b));
            let frame = along.bounding_box();
            let past = |b: Rect| (frame.x0 - b.x0).max(frame.y0 - b.y0).max(b.x1 - frame.x1).max(b.y1 - frame.y1);
            let room = vectorcraft_brush::room_along(self.symbols, &along, stroke);
            // With the raster effects on the art, the most the brush can draw and what it draws here.
            // The effects of the brush's own art reach past the room, and those that follow the size
            // of the art farther on a larger copy.
            let effects = self.brush_effects(&brush) * vectorcraft_brush::largest_copy(&brush, stroke).max(1.0);
            let most = Some(room.past()).filter(|p| *p > 0.0).map(|p| spread(self.symbols, &raster, frame.inflate(p + effects, p + effects)));
            let past = [most, art].into_iter().flatten().map(past).fold(0.0, f64::max);
            // An instance that lengthens the path can enlarge the art along it, and its effects with it.
            let whole = if effects > 0.0 { past } else { 0.0 };
            self.record(Reach { strokes: room.holding(past), whole, ..Default::default() });
            union_opt(acc, art)
        })
    }

    /// The largest [`Self::effects_past`] of the art of `brush`, one of [`Self::brushes`], measured
    /// once for all the strokes it paints.
    fn brush_effects(&self, brush: &Arc<Brush>) -> f64 {
        let key = Arc::as_ptr(brush);
        let kept = self.brush_effects.borrow().get(&key).copied();
        kept.unwrap_or_else(|| {
            let past = brush.art().into_iter().map(|art| self.effects_past(art)).fold(0.0, f64::max);
            self.brush_effects.borrow_mut().insert(key, past);
            past
        })
    }

    /// How far the live effects of brush art `art` paint past its visual box, whichever way the art
    /// turns around its center.
    fn effects_past(&self, art: &Node) -> f64 {
        let (Some(drawn), Some(b)) = (self.piece(art), art.visual_bounds_with(self.symbols)) else { return 0.0 };
        let center = art.geometric_bounds().unwrap_or(b).center();
        let radius = |b: Rect| (b.x1 - center.x).max(center.x - b.x0).hypot((b.y1 - center.y).max(center.y - b.y0));
        [b.x0 - drawn.x0, b.y0 - drawn.y0, drawn.x1 - b.x1, drawn.y1 - b.y1, radius(drawn) - radius(b)].into_iter().fold(0.0, f64::max)
    }

    /// Takes `reach` into the largest reach measured.
    fn record(&self, reach: Reach) {
        self.reach.set(self.reach.get().max(reach));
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
                            || super::instance_painted_brush(self.symbols, c).is_some()
                            || self.symbols.symbol(symbol).is_some_and(|s| {
                                // Symbols and inline graphics in the art can show brush art or placed documents.
                                crate::node_checks::holds_placed_document(&s.art)
                                    || crate::node_checks::holds_instance(&s.art)
                                    || crate::node_checks::holds_type(&s.art)
                            })
                    }
                    NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => true,
                    _ => vectorcraft_brush::reach(self.symbols, c) > 0.0 || effects::has_painted_effects(c),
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
            brush_effects: Default::default(),
            left: &Cell::new(0),
            reach: Default::default(),
            depth: 0,
            inline_depth: Cell::new(vectorcraft_doc::MAX_INLINE_DEPTH),
            symbol_brushes: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
        };
        measure.object(&node);
        assert_eq!(measure.reach.get().past(), 0.0, "at the deepest inline nesting");
        measure.inline_depth.set(0);
        measure.object(&node);
        let past = measure.reach.get().past();
        assert!(past > 1.0, "outside inline graphics: {past}");
    }

    /// A document whose Scatter brush draws 10 × 10 pt copies, each up to 100 pt to one side of the
    /// path.
    fn scatter_doc() -> Document {
        let square = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let scatter = vectorcraft_brush::Scatter { art: square, scatter: (0.0, 1000.0), ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        let kind = vectorcraft_brush::BrushKind::Scatter(scatter);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind }]);
        d
    }

    /// A line `length` long to the right of (`x`, 0) with a 1 pt stroke the Scatter brush paints: one
    /// copy when it is 10 pt long, none under 5 pt.
    fn scatter_line(x: f64, length: f64) -> Node {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Scatter".into());
        Node::path(NodeId(2), shapes::line(Point::new(x, 0.0), Point::new(x + length, 0.0)), look)
    }

    /// The brush art of `n` measured one by one, and once the placement budget is spent.
    fn exact_and_estimate(d: &Document, n: &Node) -> (Option<Rect>, Option<Rect>) {
        let symbols = d.symbol_boxes();
        (brush_art_bounds(&symbols, n), brush_art_bounds_within(&symbols, n, 0))
    }

    /// Of the variations the Scatter brush draws along 10 pt lines, the line whose copy is the
    /// nearest to it, and how far that copy reaches past the line.
    fn least_scattered(d: &Document) -> (Node, f64) {
        let past = |n: &Node| off_path(brush_art_bounds(&d.symbol_boxes(), n).unwrap());
        let lines = (0..64).map(|i| scatter_line(f64::from(i) * 20.0, 10.0));
        lines.map(|n| (past(&n), n)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(past, n)| (n, past)).unwrap()
    }

    /// How far past the path at y = 0 `b` reaches above or below it.
    fn off_path(b: Rect) -> f64 {
        (-b.y0).max(b.y1)
    }

    /// The effects on a scatter brush's art count at the farthest a copy can lie, not only at the
    /// place of the source's copy, and at the size of the largest copy.
    #[test]
    fn copies_past_the_budget_hold_the_effects_of_scattered_art() {
        // Each size and spacing draws one copy along a 10 pt line.
        let blur = ("blur.gaussian", serde_json::json!({"radius": 40}), (100.0, 100.0));
        let larger = ("distort.transform", serde_json::json!({"scaleH": 500, "scaleV": 500}), (300.0, 60.0));
        for (id, params, (size, spacing)) in [blur, larger] {
            let mut d = scatter_doc();
            let mut brushes = vectorcraft_brush::library(&d);
            for brush in &mut brushes {
                let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
                (s.size, s.spacing) = ((size, size), (spacing, spacing));
                s.art.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: params.clone(), visible: true });
            }
            vectorcraft_brush::store(&mut d, &brushes);
            let (line, near) = least_scattered(&d);
            d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
            let mut far = 0.0f64;
            for i in 0..64 {
                let xf = Affine::translate((f64::from(i) * 20.0, 0.0));
                let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
                let (exact, estimate) = exact_and_estimate(&d, &instance);
                assert_holds(estimate.unwrap(), exact.unwrap(), id);
                far = far.max(off_path(exact.unwrap()));
            }
            assert!(far > near + 30.0, "{id}: a copy reaches {far} pt, the source {near} pt");
        }
    }

    /// A scatter copy that turns reaches as far as the corner of its art as the art's effect
    /// enlarges it.
    #[test]
    fn turned_copies_past_the_budget_hold_the_effects_of_their_art() {
        let mut d = scatter_doc();
        let mut brushes = vectorcraft_brush::library(&d);
        for brush in &mut brushes {
            let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
            (s.scatter, s.rotation) = ((0.0, 0.0), (0.0, 90.0));
            let params = serde_json::json!({"scaleH": 500, "scaleV": 500});
            s.art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        vectorcraft_brush::store(&mut d, &brushes);
        let (line, near) = least_scattered(&d);
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
        let mut far = 0.0f64;
        for i in 0..64 {
            let xf = Affine::translate((f64::from(i) * 20.0, 0.0));
            let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
            let (exact, estimate) = exact_and_estimate(&d, &instance);
            assert_holds(estimate.unwrap(), exact.unwrap(), "a turned copy");
            far = far.max(off_path(exact.unwrap()));
        }
        assert!(far > near + 5.0, "a copy reaches {far} pt, the source {near} pt");
    }

    /// Art along a path that an instance lengthens is longer, and its effect reaches farther. A
    /// repeat of such an instance past the placement budget is measured with it.
    #[test]
    fn a_repeat_past_the_budget_holds_the_effects_of_art_an_instance_enlarges() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, -1.0, 10.0, 1.0)), look);
        let params = serde_json::json!({"scaleH": 500, "scaleV": 500});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let brush = vectorcraft_brush::ArtBrush { art, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind: vectorcraft_brush::BrushKind::Art(brush) }]);
        d.symbols.push(Symbol { dynamic: false, name: "Line".into(), art: Arc::new(scatter_line(0.0, 10.0)) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::scale(10.0) });
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 100.0, 100.0);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(4), NodeKind::Repeat(spec)));
        assert_holds(estimate.unwrap(), exact.unwrap(), "the repeat");
    }

    /// Past the placement budget, art scaled in proportion widens as much as an instance lengthens
    /// its path, as the instance keeps the stroke's weight, and a blend of straight lines gets no
    /// room for corners.
    #[test]
    fn estimates_past_the_budget_stay_near_the_art() {
        let square = |y: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, y, 10.0, y + 10.0)), look)
        };
        let art = vectorcraft_brush::ArtBrush { art: square(-5.0), scale: vectorcraft_brush::ArtScale::Proportional, ..Default::default() };
        let source = Some(vectorcraft_brush::CornerSource::AutoSliced);
        let pattern = vectorcraft_brush::PatternBrush { side: square(-5.0), outer_source: source, inner_source: source, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        let brushes = [("Art", vectorcraft_brush::BrushKind::Art(art)), ("Pattern", vectorcraft_brush::BrushKind::Pattern(pattern))];
        vectorcraft_brush::store(&mut d, &brushes.map(|(name, kind)| vectorcraft_brush::Brush { name: name.into(), kind }));
        let line = |brush: &str, y: f64| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some(brush.into());
            Node::path(NodeId(2), shapes::line(Point::new(0.0, y), Point::new(10.0, y)), look)
        };
        d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(line("Art", 0.0)) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::scale(10.0) });
        let children = vec![Arc::new(line("Pattern", 0.0)), Arc::new(line("Pattern", 50.0))];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children, spec: Default::default() });
        for (what, n) in [("an instance 10 times as large", instance), ("a blend of lines", blend)] {
            let (exact, estimate) = exact_and_estimate(&d, &n);
            let (exact, estimate) = (exact.unwrap(), estimate.unwrap());
            assert_holds(estimate, exact, what);
            assert!(exact.y0 - estimate.y0 < 40.0, "above {what}: {estimate:?} for {exact:?}");
            assert!(estimate.y1 - exact.y1 < 40.0, "below {what}: {estimate:?} for {exact:?}");
        }
    }

    /// Past the placement budget, a repeat of a line with a wide scatter brush, or of an instance
    /// with such a line, leaves the room for brush art once: 107 pt for the farthest copy, and √2
    /// times that for copies that turn.
    #[test]
    fn a_repeat_past_the_budget_leaves_the_room_for_brush_art_once() {
        let mut d = scatter_doc();
        let line = scatter_line(0.0, 10.0);
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line.clone()) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
        for (what, source) in [("a line", line), ("an instance", instance)] {
            let repeat = Node::new(NodeId(4), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 100.0, 100.0)));
            let (exact, estimate) = exact_and_estimate(&d, &repeat);
            let estimate = estimate.unwrap();
            assert_holds(estimate, exact.unwrap(), what);
            let paths = repeat.visual_bounds_with(&d.symbol_boxes()).unwrap();
            for room in [paths.x0 - estimate.x0, paths.y0 - estimate.y0, estimate.x1 - paths.x1, estimate.y1 - paths.y1] {
                assert!((107.0..160.0).contains(&room), "{what}: {room} pt of room");
            }
        }
    }

    /// A Repeater that fits its copies to the cells of a grid can enlarge a path too short for a
    /// scatter brush, and the copies draw brush art. Their strokes keep their weight, so the art
    /// reaches no farther than on a path of that length.
    #[test]
    fn a_repeater_past_the_budget_holds_art_its_source_is_too_short_for() {
        let d = scatter_doc();
        let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(scatter_line(0.0, 4.0))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.clipped) = (40.0, 40.0, false);
        let repeater = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let (exact, estimate) = exact_and_estimate(&d, &repeater);
        let (exact, estimate) = (exact.unwrap(), estimate.unwrap());
        assert_holds(estimate, exact, "the Repeater");
        // The least room a brush is given, the room for the farthest copy turned by 45°, and the
        // farthest that the copies' art can lie inside the paths' box.
        assert!(exact.y0 - estimate.y0 < 400.0, "{estimate:?} for {exact:?}");
    }

    /// The backdrop of a Repeater can enlarge the copies it fits to cells. Art scaled in proportion
    /// widens as much as the copy's path lengthens, 16 times here: to 80 pt on each side.
    #[test]
    fn a_repeater_past_the_budget_holds_art_its_backdrop_enlarges() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, -5.0, 10.0, 5.0)), look);
        let brush = vectorcraft_brush::ArtBrush { art, scale: vectorcraft_brush::ArtScale::Proportional, ..Default::default() };
        let mut d = Document::new(200.0, 100.0);
        vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Scatter".into(), kind: vectorcraft_brush::BrushKind::Art(brush) }]);
        let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(scatter_line(0.0, 10.0))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.clipped) = (40.0, 40.0, false);
        grid.backdrop.scaling = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        (grid.backdrop.scale_min, grid.backdrop.scale_max) = (400.0, 400.0);
        let repeater = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let (exact, estimate) = exact_and_estimate(&d, &repeater);
        let (exact, paths) = (exact.unwrap(), repeater.visual_bounds_with(&d.symbol_boxes()).unwrap());
        assert!(paths.y0 - exact.y0 > 60.0, "{exact:?} past {paths:?}");
        assert_holds(estimate.unwrap(), exact, "the Repeater");
    }

    /// Transform effects listed after a Rasterize effect enlarge the image with the brush art in it.
    /// The copies of such a path past the placement budget are measured with the larger art.
    #[test]
    fn copies_past_the_budget_hold_brush_art_in_an_enlarged_image() {
        let d = scatter_doc();
        let (mut line, _) = least_scattered(&d);
        for (id, params) in [("rasterize", serde_json::json!({})), ("distort.transform", serde_json::json!({"scaleH": 500, "scaleV": 500}))] {
            line.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        }
        assert!(rasterize_stage(&d, &line).is_some(), "the Transform effect places an image");
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line)], 100.0, 100.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
        (*rows, *cols) = (1, 64);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(3), NodeKind::Repeat(spec)));
        // A copy lies up to 100 pt off its line, five times as far in the enlarged image.
        let far = off_path(exact.unwrap());
        assert!(far > 400.0, "a copy draws {far} pt away");
        assert_holds(estimate.unwrap(), exact.unwrap(), "the repeat");
    }

    /// The effects of a brush's art are measured once for all the strokes the brush paints.
    #[test]
    fn the_effects_of_brush_art_are_measured_once_per_brush() {
        let mut d = scatter_doc();
        let mut brushes = vectorcraft_brush::library(&d);
        for brush in &mut brushes {
            let vectorcraft_brush::BrushKind::Scatter(s) = &mut brush.kind else { panic!("a scatter brush") };
            let params = serde_json::json!({"radius": 40});
            s.art.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params, visible: true });
        }
        vectorcraft_brush::store(&mut d, &brushes);
        let symbols = d.symbol_boxes();
        let measure = Measure {
            symbols: &symbols,
            brushes: Default::default(),
            brush_effects: Default::default(),
            left: &Cell::new(0),
            reach: Default::default(),
            depth: 0,
            inline_depth: Cell::new(0),
            symbol_brushes: Default::default(),
            file_brushes: &RefCell::new(HashMap::new()),
        };
        measure.object(&scatter_line(0.0, 10.0));
        // A second measurement takes what the first one kept.
        for past in measure.brush_effects.borrow_mut().values_mut() {
            assert!(*past > 1.0, "the blur reaches {past} pt");
            *past = 5000.0;
        }
        measure.object(&scatter_line(50.0, 4.0));
        assert_eq!(measure.brush_effects.borrow().len(), 1);
        let past = measure.reach.get().past();
        assert!(past > 5000.0, "{past}");
    }

    fn assert_holds(estimate: Rect, exact: Rect, what: &str) {
        let held = estimate.union(exact);
        let off = (estimate.x0 - held.x0).max(estimate.y0 - held.y0).max(held.x1 - estimate.x1).max(held.y1 - estimate.y1);
        assert!(off < 1e-6, "{what}: {estimate:?} does not hold {exact:?}");
    }

    /// A brush with random variation draws another variation along each copy of a path. Past the
    /// placement budget, a repeat, moved symbol instances and enlarged inline graphics whose source
    /// draws close to its path are measured as far as their copies can draw.
    #[test]
    fn copies_past_the_budget_hold_every_variation_of_a_random_brush() {
        let mut d = scatter_doc();
        let (line, near) = least_scattered(&d);
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(line.clone())], 100.0, 100.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
        (*rows, *cols) = (1, 64);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(3), NodeKind::Repeat(spec)));
        let exact = exact.unwrap();
        // The square of a copy is 10 pt high, and the estimate allows for the source turned by 45°.
        let far = off_path(exact);
        assert!(far > near * 1.5 + 5.0, "a copy draws {far} pt away, the source {near} pt");
        assert_holds(estimate.unwrap(), exact, "the repeat");

        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(line) });
        for i in 0..64 {
            let xf = Affine::translate((0.0, f64::from(i) * 20.0));
            let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Dots".into(), xf });
            let (exact, estimate) = exact_and_estimate(&d, &instance);
            assert_holds(estimate.unwrap(), exact.unwrap(), "a moved instance");
            let style = CharStyle { size: 200.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(0.0, f64::from(i) * 20.0), "A", style.clone());
            t.runs.push(TextRun::inline(InlineArt::new("Dots"), style));
            let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(5), NodeKind::Text(Box::new(t))));
            assert_holds(estimate.unwrap(), exact.unwrap(), "an inline graphic");
        }
    }

    /// A symbol whose path is too short for a scatter brush to draw a copy has no brush art, and an
    /// instance that enlarges it does. Past the placement budget the instance is measured with it,
    /// and so is a repeat of the instance.
    #[test]
    fn an_enlarged_instance_past_the_budget_holds_art_its_symbol_is_too_short_for() {
        let mut d = scatter_doc();
        let short = scatter_line(0.0, 4.0);
        assert_eq!(brush_art_bounds(&d.symbol_boxes(), &short), None, "the first copy is 5 pt along the path");
        d.symbols.push(Symbol { dynamic: false, name: "Short".into(), art: Arc::new(short) });
        let xf = Affine::scale(4.0);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Short".into(), xf });
        let (exact, estimate) = exact_and_estimate(&d, &instance);
        assert_holds(estimate.unwrap(), exact.unwrap(), "the enlarged instance");
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 100.0, 100.0);
        let (exact, estimate) = exact_and_estimate(&d, &Node::new(NodeId(4), NodeKind::Repeat(spec)));
        assert_holds(estimate.unwrap(), exact.unwrap(), "a repeat of the enlarged instance");
    }
}
