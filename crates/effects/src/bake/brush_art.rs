//! The live effects in the art that brushes draw along a stroke.
//!
//! Scatter, Art and Pattern brushes keep their art outside the layers, symbols and patterns that
//! [`super::bake_document`] goes through, and their effects apply to each copy after the brush has scaled,
//! turned or bent it: an Offset Path of 10 pt is 10 pt in a copy of any size. So a writer that draws brush
//! art bakes the pieces of each stroke, not the art that the brush holds.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeKind};

use super::{
    ArtAllowance, WrittenLayers, bake, bake_art_for_export_within, discarding_losses, drawn_symbols, graphics, item_effects, keeping_spot_blends,
    needs_bake,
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

/// What the strokes baked so far leave for the next.
struct State {
    /// The document without its layers and brushes, to bake the pieces in, with the images made so far.
    doc: Document,
    /// What tells the document that `doc` was made of ([`Self::is_of`]): its symbols' art, the keys of its
    /// images and its print plate.
    of: (Vec<Arc<Node>>, Vec<String>, Option<vectorcraft_doc::BrushPlate>),
    /// The symbols whose art needs baking, or shows one that does.
    symbols: HashSet<String>,
    left: Left,
    /// What was left before each stroke so far, by [`key`].
    before: HashMap<u64, Left>,
}

/// What the effects in brush art may still make.
#[derive(Clone, Copy)]
struct Left {
    art: ArtAllowance,
    /// How many objects the art of symbol instances may still have.
    symbol_nodes: u64,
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
        let pieces = self.baked(doc, pieces, true);
        if crate::incomplete_bakes() != before {
            crate::geometry::note_incomplete_brush_art();
        }
        pieces
    }

    /// Bake pieces for measurement within what the limits have left. This takes nothing from the
    /// limits and leaves the warning counts unchanged.
    pub fn measure(&self, doc: &Document, pieces: Vec<Node>) -> Vec<Node> {
        discarding_losses(|| self.baked(doc, pieces, false))
    }

    fn baked(&self, doc: &Document, pieces: Vec<Node>, counts: bool) -> Vec<Node> {
        if !pieces.iter().any(may_need_baking) {
            return pieces;
        }
        let mut state = self.state.borrow_mut();
        if let Some(old) = state.take_if(|state| !state.is_of(doc)) {
            *state = Some(State { left: old.left, before: old.before, ..State::of(doc) });
        }
        let state = state.get_or_insert_with(|| State::of(doc));
        let rest = state.left;
        let stroke = key(&pieces);
        let first = state.before.get(&stroke).copied();
        if let Some(first) = first {
            state.left = first;
        } else if counts {
            state.before.insert(stroke, rest);
        }
        let bake = |state: &mut State| {
            if pieces.iter().any(|piece| state.places_art(piece)) {
                return state.bake_placing_symbols(pieces, self.clip_slices);
            }
            let State { doc, left, .. } = state;
            pieces.into_iter().map(|piece| bake_art_for_export_within(doc, &piece, &mut left.art).unwrap_or(piece)).collect()
        };
        // A separation blends spot inks one by one, once it has the pieces.
        let mut pieces = if doc.brush_plate.is_some() { keeping_spot_blends(|| bake(state)) } else { bake(state) };
        if first.is_some() || !counts {
            state.left = rest;
        }
        pieces.iter_mut().for_each(|piece| hold_new_images(piece, doc, &state.doc));
        pieces
    }
}

impl State {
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
        Self {
            symbols: drawn_symbols(&scratch, WRITTEN),
            of: (doc.symbols.iter().map(|s| s.art.clone()).collect(), doc.images.keys().cloned().collect(), doc.brush_plate.clone()),
            doc: scratch,
            left: Left { art: ArtAllowance::new(vectorcraft_doc::live::max_generated()), symbol_nodes: vectorcraft_doc::MAX_SYMBOL_NODES },
            before: HashMap::new(),
        }
    }

    /// Was this made of `doc`, or of a copy of it that draws the same symbols and images?
    fn is_of(&self, doc: &Document) -> bool {
        let (arts, images, plate) = &self.of;
        let same = |(art, s): (&Arc<Node>, &vectorcraft_doc::Symbol)| Arc::ptr_eq(art, &s.art);
        arts.len() == doc.symbols.len() && arts.iter().zip(&doc.symbols).all(same) && images.iter().eq(doc.images.keys()) && *plate == doc.brush_plate
    }

    /// Does `piece` show a symbol whose art needs baking, or have an opacity mask with such art? Only
    /// [`super::bake_document_placing_symbols`] bakes those.
    fn places_art(&self, piece: &Node) -> bool {
        any_with_masks(piece, &mut |n| {
            matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol))
                || n.extras().mask.as_ref().is_some_and(|mask| needs_bake(&mask.art))
        })
    }

    /// `pieces` baked as the layers of a copy of the document.
    fn bake_placing_symbols(&mut self, pieces: Vec<Node>, clip_slices: bool) -> Vec<Node> {
        let objects = |pieces: &[Arc<Node>]| pieces.iter().map(|piece| piece.count_with_masks()).sum::<usize>();
        self.doc.layers = pieces.into_iter().map(Arc::new).collect();
        let before = objects(&self.doc.layers);
        let (scratch, most, allowance) = (&self.doc, self.left.symbol_nodes, self.left.art);
        let left = &mut self.left.art;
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
            self.left.symbol_nodes = self.left.symbol_nodes.saturating_sub(objects(&pieces).saturating_sub(before) as u64);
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

/// Can `piece` need baking, as far as it tells without the symbols of the document?
fn may_need_baking(piece: &Node) -> bool {
    needs_bake(piece) || any_with_masks(piece, &mut |n| matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.extras().mask.is_some())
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
