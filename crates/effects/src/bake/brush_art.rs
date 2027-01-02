//! The live effects in the art that brushes draw along a stroke.
//!
//! Scatter, Art and Pattern brushes keep their art outside the layers, symbols and patterns that
//! [`super::bake_document`] goes through, and their effects apply to each copy after the brush has scaled,
//! turned or bent it: an Offset Path of 10 pt is 10 pt in a copy of any size. So a writer that draws brush
//! art bakes the pieces of each stroke, not the art that the brush holds.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::{BezPath, Rect, Shape, union_opt};
use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{AppearanceItem, Document, Effect, MAX_COORD, Node, NodeKind, StrokeLayer, SymbolBoxes};

use super::{
    ArtAllowance, EffectFiles, WrittenLayers, bake, bake_art_for_export_within, bends_before_effects, bends_file_effects, blend_steps_left_out,
    discarding_losses, drawn_symbols, graphics, item_effects, keeping_spot_blends, needs_bake, raster_staging_losses,
};

/// Bakes the brush art of the strokes that a writer draws, one stroke after another. All of them share the
/// limits on what effects may make. A stroke that the writer draws again, for a sheet copy or a second
/// try, is baked with what was left the first time and takes nothing more. Strokes that lie in one place
/// with the same art, whatever its paints, are not told apart from one drawn again, so they count once
/// together ([`key`]).
pub struct BrushArtBaker {
    clip_slices: bool,
    state: RefCell<Option<State>>,
}

/// The fallback reach for unmeasurable brush art, equal to the full span of an infinite canvas on either axis.
pub const UNMEASURED_REACH: f64 = 2.0 * vectorcraft_doc::MAX_COORD_INFINITE;

/// What the strokes baked so far leave for the next.
struct State {
    /// The document without its layers and brushes, to bake the pieces in, with the images made so far.
    doc: Document,
    /// What tells the document that `doc` was made of ([`Self::is_of`]): its symbols' art, the keys of its
    /// images and its print plate.
    of: (Vec<Arc<Node>>, Vec<String>, Option<vectorcraft_doc::BrushPlate>),
    /// The symbols whose art needs baking, or shows one that does.
    symbols: HashSet<String>,
    /// The placed files whose effects apply after an envelope in the symbols or in a piece bends them. Empty until
    /// an envelope asks for them ([`Self::files_for`]).
    files: OnceCell<Option<Arc<EffectFiles>>>,
    limits: Limits,
    /// The limits of the strokes that [`BrushArtBaker::reach`] and [`BrushArtBaker::reach_past_paths`] measure,
    /// which take nothing from `limits`.
    reach_limits: Limits,
    /// The limits of the strokes that [`BrushArtBaker::note_incomplete`] looks at, which take nothing from the
    /// others.
    note_limits: Limits,
}

/// What the strokes that share limits have left of them.
struct Limits {
    left: Left,
    /// What was left before each stroke so far, by [`key`].
    before: HashMap<u64, Left>,
}

impl Limits {
    fn whole() -> Self {
        Self { left: Left::whole(), before: HashMap::new() }
    }
}

/// What baking the art of a stroke takes from the limits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// What it makes, from the limits of the strokes that are written.
    Written,
    /// What it makes, from the limits of the strokes whose reach is measured ([`State::reach_limits`]).
    Reach,
    /// What it makes, from the limits of the strokes looked at for an incomplete effect ([`State::note_limits`]).
    Notes,
    Nothing,
}

/// What the effects in brush art may still make.
#[derive(Clone, Copy)]
struct Left {
    art: ArtAllowance,
    /// How many objects the art of symbol instances may still have.
    symbol_nodes: u64,
}

impl Left {
    /// What may be made while nothing is made yet.
    fn whole() -> Self {
        Self { art: ArtAllowance::new(vectorcraft_doc::live::max_generated()), symbol_nodes: vectorcraft_doc::MAX_SYMBOL_NODES }
    }
}

impl Default for BrushArtBaker {
    fn default() -> Self {
        Self { clip_slices: true, state: RefCell::new(None) }
    }
}

/// Brush art is drawn whole, also when the root of it is hidden. The patterns are baked with the document.
const WRITTEN: WrittenLayers = WrittenLayers { hidden: true, non_printing: true, hidden_objects: true, masks: true, tiles: false };

impl BrushArtBaker {
    /// For a writer that doesn't clip the cells of 9-slice art
    /// ([`super::bake_document_placing_symbols`]).
    pub fn with_unclipped_slices() -> Self {
        Self { clip_slices: false, ..Self::default() }
    }

    /// `pieces`, the art a brush draws along a stroke of `doc`, with their live effects applied where they
    /// lie, as the canvas draws them. Raster effects stay for the writer. `doc` is the baked document that
    /// the writer writes, the same one in each call: another one is copied, and has what is left of the
    /// limits. On its print plate ([`Document::brush_plate`]) the pieces still have the colors of their art,
    /// and so has what this makes of them. Pieces past the limits stay as they are and count for the export's
    /// warning ([`super::art_left_out`]). Incomplete effects count in [`crate::incomplete_bakes`], and
    /// each stroke baked with any incomplete effect counts once in [`crate::incomplete_brush_art`].
    pub fn bake(&self, doc: &Document, pieces: Vec<Node>) -> Vec<Node> {
        let before = crate::incomplete_bakes();
        let pieces = self.baked(doc, pieces, Takes::Written);
        if crate::incomplete_bakes() != before {
            crate::geometry::note_incomplete_brush_art();
        }
        pieces
    }

    /// Bake pieces for measurement within what the limits have left. This takes nothing from the
    /// limits or the [`crate::render_allowance`] and leaves the warning counts unchanged.
    pub fn measure(&self, doc: &Document, pieces: Vec<Node>) -> Vec<Node> {
        measuring(|| self.baked(doc, pieces, Takes::Nothing))
    }

    /// [`Self::measure`] for strokes that share the limits that `takes` names. Those are as large as the limits of
    /// the written strokes, so measuring many strokes makes no more than writing them. `None` when what the effects
    /// in `pieces` make doesn't fit in what the strokes measured before leave.
    fn measure_sharing(&self, doc: &Document, pieces: Vec<Node>, takes: Takes) -> Option<Vec<Node>> {
        measuring(|| {
            let losses = || (raster_staging_losses(), blend_steps_left_out());
            let before = losses();
            let pieces = self.baked(doc, pieces, takes);
            (losses() == before).then_some(pieces)
        })
    }

    /// Count a stroke whose brush art `art` has an effect left incomplete in [`crate::incomplete_brush_art`],
    /// for a caller that takes the art apart and doesn't [`Self::bake`] it. It counts only when `shows` says
    /// that the output shows the stroke. The strokes looked at share limits of their own, as large as those of
    /// the written ones: looking at many strokes makes no more than writing them, and takes nothing from what is
    /// written. A stroke that doesn't fit in what the strokes before it leave counts without `shows`, which can
    /// make its art again.
    pub fn note_incomplete(&self, doc: &Document, art: &Node, shows: impl FnOnce() -> bool) {
        let mut fits = true;
        let look = || fits = self.measure_sharing(doc, vec![art.clone()], Takes::Notes).is_some();
        if may_need_baking(art) && crate::geometry::probe_incomplete_effects(look) && (!fits || shows()) {
            crate::geometry::note_incomplete_brush_art();
        }
    }

    /// The box of what the brush of `stroke` draws along `path` ([`BrushLookup::box_along`]), with the live
    /// effects in its art and the room of the raster effects among them. The pieces come off `left`.
    pub fn box_along(&self, symbols: &SymbolBoxes, brushes: &BrushLookup, path: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Option<Rect> {
        box_along_with(symbols, brushes, (path, stroke), left, |pieces| self.measure(symbols.document(), pieces))
    }

    /// How far past the box of `n` that `symbols` gives the brush art of `n` and of the objects in it paints,
    /// when a brush it draws with has live effects in its art. [`vectorcraft_brush::reach`] measures that art
    /// without them, so a writer that culls or crops by it adds this. 0 when no such brush is drawn, and
    /// [`MAX_COORD`] when the art can't be measured, also because its effects make more than the strokes
    /// measured before leave of the limits.
    pub fn reach(&self, symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node) -> f64 {
        if !draws_live_brush_art(symbols, brushes, n) {
            return 0.0;
        }
        let Some(b) = n.visual_bounds_with(symbols) else { return 0.0 };
        let mut left = crate::MAX_LOOKED_AT;
        let mut unmeasured = false;
        let mut brush = |path: &BezPath, stroke: &StrokeLayer, left: &mut usize| {
            box_along_with(symbols, brushes, (path, stroke), left, |pieces| {
                self.measure_sharing(symbols.document(), pieces, Takes::Reach).unwrap_or_else(|| {
                    unmeasured = true;
                    vec![]
                })
            })
        };
        let grow = |b: Rect, effects: &[Effect], seed: u64| {
            let room = crate::raster::outset(effects, b, seed);
            b.inflate(room, room)
        };
        let art = measuring(|| crate::brush_box::brush_art_box_grown(symbols.document(), n, &mut left, &mut brush, &grow));
        if unmeasured {
            return MAX_COORD;
        }
        match art {
            Ok(Some(Some(art))) => [b.x0 - art.x0, b.y0 - art.y0, art.x1 - b.x1, art.y1 - b.y1].into_iter().fold(0.0, f64::max).min(MAX_COORD),
            Ok(Some(None)) => 0.0,
            Ok(None) | Err(_) => MAX_COORD,
        }
    }

    /// How far past the paths they follow the brushed strokes of `n` and of the objects in it paint, when a
    /// brush they draw with has live effects in its art. Those are the paths as the effects of `n` and of the
    /// objects around them leave them, so a caller grows a box that holds them. 0 when no such brush is
    /// drawn, and [`UNMEASURED_REACH`] when the art can't be measured, also because its effects make more than
    /// the strokes measured before leave of the limits, as in [`Self::reach`].
    pub fn reach_past_paths(&self, symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node) -> f64 {
        let mut left = crate::MAX_LOOKED_AT;
        self.reach_past_paths_within(symbols, brushes, n, &mut left)
    }

    /// [`Self::reach_past_paths`], which counts the objects visited and the objects, anchors and bytes
    /// of type in the plain brush pieces and the pieces measured with live effects against `left`.
    /// A stroke whose plain pieces use up the count cannot be measured. If the baked pieces use up the
    /// count, that stroke is measured and later strokes are skipped. Returns [`UNMEASURED_REACH`] if the
    /// measurement is incomplete.
    pub fn reach_past_paths_within(&self, symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node, left: &mut usize) -> f64 {
        if !draws_live_brush_art(symbols, brushes, n) {
            return 0.0;
        }
        let (mut most, mut unmeasured) = (0.0_f64, false);
        let mut brush = |path: &BezPath, stroke: &StrokeLayer, left: &mut usize| {
            let mut made = 0;
            let art = box_along_with(symbols, brushes, (path, stroke), left, |pieces| {
                let pieces = self.measure_sharing(symbols.document(), pieces, Takes::Reach);
                unmeasured |= pieces.is_none();
                let pieces = pieces.unwrap_or_default();
                made = pieces.iter().map(vectorcraft_brush::piece_size).fold(0, usize::saturating_add);
                pieces
            });
            // Keep one count for the current stroke if its plain pieces fit with room left for baking.
            *left = left.saturating_sub(made).max(1.min(*left));
            let art = art?;
            let along = path.bounding_box();
            most = [along.x0 - art.x0, along.y0 - art.y0, art.x1 - along.x1, art.y1 - along.y1].into_iter().fold(most, f64::max);
            Some(art)
        };
        let measured = measuring(|| crate::brush_box::brush_art_box(symbols.document(), n, left, &mut brush));
        if measured.is_some() && !unmeasured { most } else { UNMEASURED_REACH }
    }

    /// `pieces` baked within the limits that `takes` names.
    fn baked(&self, doc: &Document, pieces: Vec<Node>, takes: Takes) -> Vec<Node> {
        if !pieces.iter().any(may_need_baking) {
            return pieces;
        }
        // The files of a bake around this one are not those of `doc`.
        let _around = EffectFiles::enter_found(None);
        let mut state = self.state.borrow_mut();
        if let Some(old) = state.take_if(|state| !state.is_of(doc)) {
            let State { limits, reach_limits, note_limits, .. } = old;
            *state = Some(State { limits, reach_limits, note_limits, ..State::of(doc) });
        }
        let state = state.get_or_insert_with(|| State::of(doc));
        state.swap_limits(takes);
        let rest = state.limits.left;
        let stroke = key(&pieces);
        let first = state.limits.before.get(&stroke).copied();
        if let Some(first) = first {
            state.limits.left = first;
        } else if takes != Takes::Nothing {
            state.limits.before.insert(stroke, rest);
        }
        let _files = EffectFiles::enter_found(state.files_for(&pieces));
        let bake = |state: &mut State| {
            if pieces.iter().any(|piece| state.places_art(piece)) {
                return state.bake_placing_symbols(pieces, self.clip_slices);
            }
            let State { doc, limits, .. } = state;
            pieces.into_iter().map(|piece| bake_art_for_export_within(doc, &piece, &mut limits.left.art).unwrap_or(piece)).collect()
        };
        // A separation blends spot inks one by one, once it has the pieces.
        let mut pieces = if doc.brush_plate.is_some() { keeping_spot_blends(|| bake(state)) } else { bake(state) };
        if first.is_some() || takes == Takes::Nothing {
            state.limits.left = rest;
        }
        state.swap_limits(takes);
        pieces.iter_mut().for_each(|piece| hold_new_images(piece, doc, &state.doc));
        pieces
    }
}

/// What `measure` gives, with the counts of the losses in the art it makes and the [`crate::render_allowance`]
/// put back. An image that no longer fits in the allowance keeps its own colors, which changes no size.
fn measuring<T>(measure: impl FnOnce() -> T) -> T {
    crate::render_allowance::put_back_after(|| discarding_losses(measure))
}

/// [`BrushArtBaker::box_along`] for a path and its stroke, where `measure` applies the live effects.
fn box_along_with(
    symbols: &SymbolBoxes,
    brushes: &BrushLookup,
    (path, stroke): (&BezPath, &StrokeLayer),
    left: &mut usize,
    measure: impl FnOnce(Vec<Node>) -> Vec<Node>,
) -> Option<Rect> {
    let doc = symbols.document();
    let (brush, stroke) = brushes.resolved_stroke(doc, stroke)?;
    if !has_live_art(&brush) {
        return brushes.box_along(symbols, path, &stroke, left);
    }
    let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, &stroke, left);
    // Pieces that already hold too much are measured as they are.
    let pieces = if *left == 0 { pieces } else { measure(pieces) };
    pieces.iter().filter_map(|piece| painted_box(symbols, piece)).reduce(|a, b| a.union(b))
}

impl State {
    /// Makes the limits that `takes` names the ones that baking takes from, and back.
    fn swap_limits(&mut self, takes: Takes) {
        match takes {
            Takes::Reach => std::mem::swap(&mut self.limits, &mut self.reach_limits),
            Takes::Notes => std::mem::swap(&mut self.limits, &mut self.note_limits),
            Takes::Written | Takes::Nothing => {}
        }
    }

    fn of(doc: &Document) -> Self {
        let mut scratch = doc.clone();
        scratch.layers = vec![];
        scratch.unknown.remove("brushes");
        // A plate's document has its symbols in the plate's ink already, and the pieces take it later.
        if let Some(plate) = &doc.brush_plate {
            scratch.keep_inline_sizes_of(doc);
            for symbol in &mut scratch.symbols {
                if let Some(art) = plate.source_symbol_art(&symbol.name) {
                    symbol.art = Arc::new(art.clone());
                }
            }
        }
        // An envelope in a symbol can ask for the files, and its symbol then needs baking.
        let around = EffectFiles::enter(&scratch, WRITTEN.masks, WRITTEN.masks);
        let symbols = drawn_symbols(&scratch, WRITTEN);
        let files = EffectFiles::entered().map_or_else(OnceCell::new, |found| OnceCell::from(Some(found)));
        drop(around);
        Self {
            symbols,
            files,
            of: (doc.symbols.iter().map(|s| s.art.clone()).collect(), doc.images.keys().cloned().collect(), doc.brush_plate.clone()),
            doc: scratch,
            limits: Limits::whole(),
            reach_limits: Limits::whole(),
            note_limits: Limits::whole(),
        }
    }

    /// Was this made of `doc`, or of a copy of it that draws the same symbols and images?
    fn is_of(&self, doc: &Document) -> bool {
        let (arts, images, plate) = &self.of;
        let same = |(art, s): (&Arc<Node>, &vectorcraft_doc::Symbol)| Arc::ptr_eq(art, &s.art);
        arts.len() == doc.symbols.len() && arts.iter().zip(&doc.symbols).all(same) && images.iter().eq(doc.images.keys()) && *plate == doc.brush_plate
    }

    /// The files for [`EffectFiles::enter_found`] while `pieces` are baked. The placed files are looked through
    /// once, for the first piece with an envelope that asks for them.
    fn files_for(&self, pieces: &[Node]) -> Option<Arc<EffectFiles>> {
        if let Some(found) = self.files.get() {
            return found.clone();
        }
        if !pieces.iter().any(|piece| any_with_masks(piece, &mut bends_before_effects)) {
            return None;
        }
        self.files.get_or_init(|| EffectFiles::in_files(&self.doc, WRITTEN.masks, WRITTEN.masks).map(Arc::new)).clone()
    }

    /// Does `piece` show a symbol whose art needs baking, have an opacity mask with such art, or hold an envelope
    /// that bends placed files before their effects, which can have such masks? Only
    /// [`super::bake_document_placing_symbols`] bakes those.
    fn places_art(&self, piece: &Node) -> bool {
        any_with_masks(piece, &mut |n| {
            matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol))
                || n.extras().mask.as_ref().is_some_and(|mask| needs_bake(&mask.art))
                || bends_file_effects(n)
        })
    }

    /// `pieces` baked as the layers of a copy of the document.
    fn bake_placing_symbols(&mut self, pieces: Vec<Node>, clip_slices: bool) -> Vec<Node> {
        let objects = |pieces: &[Arc<Node>]| pieces.iter().map(|piece| piece.count_with_masks()).sum::<usize>();
        self.doc.layers = pieces.into_iter().map(Arc::new).collect();
        let before = objects(&self.doc.layers);
        let (scratch, most, allowance) = (&self.doc, self.limits.left.symbol_nodes, self.limits.left.art);
        let left = &mut self.limits.left.art;
        let baked = crate::counting_incomplete_bakes(|| {
            // A second run starts with the same allowance.
            *left = allowance;
            left.spend(|| graphics::without_baking_inline_graphics(|| bake(scratch, Some((clip_slices, most, WRITTEN)))))
        });
        let mut pieces = std::mem::take(&mut self.doc.layers);
        if let Some(baked) = baked {
            // The next stroke's new objects get other ids, and it can use the images made here.
            self.doc.raise_next_id(baked.peek_next_id());
            for (key, image) in baked.images {
                self.doc.images.entry(key).or_insert(image);
            }
            pieces = baked.layers;
            let nodes = &mut self.limits.left.symbol_nodes;
            *nodes = nodes.saturating_sub(objects(&pieces).saturating_sub(before) as u64);
        }
        pieces.into_iter().map(Arc::unwrap_or_clone).collect()
    }
}

/// Tells the art of one stroke from that of another by what kinds of objects it has, the art of its opacity
/// masks included, where each lies and what effects it has. Art of two strokes with one key only counts once
/// toward the limits.
pub(super) fn key(pieces: &[Node]) -> u64 {
    fn add(hash: &mut DefaultHasher, values: &[f64]) {
        values.iter().for_each(|v| v.to_bits().hash(hash));
    }
    let mut hash = DefaultHasher::new();
    for piece in pieces {
        vectorcraft_doc::swatches::walk_with_masks(piece, &mut |n| {
            let hash = &mut hash;
            // Tells how many objects there are and where the values of each begin.
            std::mem::discriminant(&n.kind).hash(hash);
            match &n.kind {
                NodeKind::Path { path, .. } => {
                    path.subpaths.len().hash(hash);
                    for subpath in &path.subpaths {
                        subpath.anchors.len().hash(hash);
                        subpath.closed.hash(hash);
                        for a in &subpath.anchors {
                            add(hash, &[a.p.x, a.p.y, a.h_in.x, a.h_in.y, a.h_out.x, a.h_out.y]);
                        }
                    }
                }
                NodeKind::SymbolInstance { symbol, xf } => {
                    symbol.hash(hash);
                    add(hash, &xf.as_coeffs());
                }
                NodeKind::Text(t) => {
                    std::mem::discriminant(&t.kind).hash(hash);
                    t.runs.len().hash(hash);
                    for run in &t.runs {
                        run.text.hash(hash);
                        run.style.size.to_bits().hash(hash);
                        run.inline.as_ref().map(|art| (&art.symbol, art.scale.to_bits(), art.baseline_shift.to_bits())).hash(hash);
                    }
                    add(hash, &t.xf.as_coeffs());
                }
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => {
                    children.len().hash(hash)
                }
                // A blend, a repeat and the like can differ in what they make of the same members.
                live => format!("{live:?}").hash(hash),
            }
            for effects in std::iter::once(&n.appearance.effects[..]).chain(n.appearance.items.iter().map(item_effects)) {
                effects.len().hash(hash);
                effects.iter().for_each(|e| (&e.id, e.visible, &e.params).hash(hash));
            }
        });
    }
    hash.finish()
}

/// Can `piece` need baking, as far as it tells without the symbols and placed files of the document?
fn may_need_baking(piece: &Node) -> bool {
    needs_bake(piece)
        || any_with_masks(piece, &mut |n| matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.extras().mask.is_some() || bends_before_effects(n))
}

/// Does the art of `brush` have a visible live effect, or a symbol instance or placed file, whose art can have
/// one?
fn has_live_art(brush: &vectorcraft_brush::Brush) -> bool {
    let live = |art: &Node| {
        any_with_masks(art, &mut |n| {
            let mut effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(item_effects));
            matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_)) || effects.any(|e| e.visible)
        })
    };
    brush.art().into_iter().any(|art| needs_bake(art) || live(art))
}

/// Can `n`, an object in it or the art of a symbol or placed file they show draw with a brush whose art has
/// live effects, or symbol instances or placed files, whose art can have them?
pub fn draws_live_brush_art(symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node) -> bool {
    let (live, shown) = live_strokes(symbols, brushes, n);
    live || shown.iter().any(|name| *symbols.kept("live brush art of a symbol", name, || symbol_draws_live_brush_art(symbols, brushes, name)))
}

/// [`draws_live_brush_art`] of the art of the symbol `name`. The art of each symbol that it shows is looked
/// at once, so the search ends at a symbol that shows itself, in its own art or through other symbols.
fn symbol_draws_live_brush_art(symbols: &SymbolBoxes, brushes: &BrushLookup, name: &str) -> bool {
    // The symbols looked through before without finding one: all that they show has none either.
    let without = symbols.kept("symbols without live brush art", "", RefCell::<HashSet<String>>::default);
    let mut seen = HashSet::from([name.to_owned()]);
    let mut next = vec![name.to_owned()];
    while let Some(name) = next.pop() {
        if without.borrow().contains(&name) {
            continue;
        }
        let look = || symbols.symbol(&name).map_or_else(Default::default, |s| live_strokes(symbols, brushes, &s.art));
        let kept = symbols.kept("live strokes and symbols in the art of a symbol", &name, look);
        let (live, shown) = &*kept;
        if *live {
            return true;
        }
        next.extend(shown.iter().filter(|name| seen.insert((*name).clone())).cloned());
    }
    without.borrow_mut().extend(seen);
    false
}

/// Whether `n`, an object in it or a placed file they show draws with a brush whose art has live effects,
/// symbol instances or placed files, and the names of the symbols they show, as far as it looked before it
/// found one.
fn live_strokes(symbols: &SymbolBoxes, brushes: &BrushLookup, n: &Node) -> (bool, Vec<String>) {
    let doc = symbols.document();
    let mut shown = vec![];
    let live = |i: &AppearanceItem| match i {
        AppearanceItem::Stroke(s) if s.visible && s.brush.is_some() => brushes.stroke(doc, s).is_some_and(|brush| has_live_art(&brush)),
        _ => false,
    };
    let found = any_with_masks(n, &mut |n| {
        n.appearance.items.iter().any(live)
            || match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => {
                    shown.push(symbol.clone());
                    false
                }
                NodeKind::Text(t) => {
                    shown.extend(t.runs.iter().filter_map(|run| run.inline.as_ref()).map(|art| art.symbol.clone()));
                    t.type_path_appearance().is_some_and(|a| a.items.iter().any(live))
                }
                NodeKind::PlacedDocument(p) => {
                    let looked = || {
                        let read = p.art_read(Some(doc)).0;
                        read.is_some_and(|read| read.doc.has_placed() || vectorcraft_brush::library(&read.doc).iter().any(has_live_art))
                    };
                    *symbols.kept("live brush art of a placed file", &p.key, looked)
                }
                _ => false,
            }
    });
    (found, shown)
}

/// The box of `piece`, with the art of the files placed in it ([`crate::file_art_box`]) and the room of the
/// raster effects in it.
fn painted_box(symbols: &SymbolBoxes, piece: &Node) -> Option<Rect> {
    fn room(n: &Node, b: Rect) -> f64 {
        let outset = |effects: &[Effect]| crate::raster::outset(effects, b, n.id.0);
        let items = n.appearance.items.iter().map(|i| outset(item_effects(i))).fold(0.0, f64::max);
        let members = n.children().into_iter().flatten().map(|c| room(c, b)).fold(0.0, f64::max);
        outset(&n.appearance.effects) + items + members
    }
    let b = union_opt(piece.visual_bounds_with(symbols), crate::file_art_box(symbols, piece))?;
    let room = room(piece, b);
    Some(b.inflate(room, room))
}

/// Is `found` true of `n` or of anything in it, the art of its opacity masks included?
fn any_with_masks(n: &Node, found: &mut impl FnMut(&Node) -> bool) -> bool {
    let mut any = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| any = any || found(n));
    any
}

/// Give the images in `n` that baking made in `baked` their pixels, which `doc` doesn't have.
fn hold_new_images(n: &mut Node, doc: &Document, baked: &Document) {
    if let NodeKind::Image(im) = &mut n.kind
        && im.pixels.is_none()
        && !doc.images.contains_key(&im.key)
    {
        im.pixels = baked.images.get(&im.key).cloned().map(Arc::new);
    }
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut())
        && holds_new_image(&mask.art, doc)
    {
        hold_new_images(Arc::make_mut(&mut mask.art), doc, baked);
    }
    for child in n.children_mut().into_iter().flatten() {
        if holds_new_image(child, doc) {
            hold_new_images(Arc::make_mut(child), doc, baked);
        }
    }
}

fn holds_new_image(n: &Node, doc: &Document) -> bool {
    any_with_masks(n, &mut |n| matches!(&n.kind, NodeKind::Image(im) if im.pixels.is_none() && !doc.images.contains_key(&im.key)))
}
