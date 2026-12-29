//! The live effects in the art that brushes draw along a stroke.
//!
//! Scatter, Art and Pattern brushes keep their art outside the layers, symbols and patterns that
//! [`super::bake_document`] goes through, and their effects apply to each copy after the brush has scaled,
//! turned or bent it: an Offset Path of 10 pt is 10 pt in a copy of any size. So a writer that draws brush
//! art bakes the pieces of each stroke, not the art that the brush holds.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeKind};

use super::{ArtAllowance, WrittenLayers, bake, drawn_symbols, needs_bake};

/// Bakes the brush art of the strokes that a writer draws, one stroke after another. All of them share the
/// limits on what effects may make.
pub struct BrushArtBaker {
    clip_slices: bool,
    state: RefCell<Option<State>>,
}

/// What the strokes baked so far leave for the next.
struct State {
    /// The document without its layers and brushes, to bake the pieces in.
    doc: Document,
    /// The symbols whose art needs baking, or shows one that does.
    symbols: HashSet<String>,
    left: ArtAllowance,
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
    /// the writer writes, the same one in each call. Pieces past the limits stay as they are and count
    /// for the export's warning ([`super::art_left_out`]).
    pub fn bake(&self, doc: &Document, pieces: Vec<Node>) -> Vec<Node> {
        if !pieces.iter().any(|piece| may_need_baking(piece)) {
            return pieces;
        }
        let mut state = self.state.borrow_mut();
        let state = state.get_or_insert_with(|| State::of(doc));
        if !pieces.iter().any(|piece| state.needs_baking(piece)) {
            return pieces;
        }
        let before: usize = pieces.iter().map(Node::count_with_masks).sum();
        state.doc.layers = pieces.into_iter().map(Arc::new).collect();
        let (scratch, most) = (&state.doc, state.symbol_nodes);
        let baked = state.left.spend(|| bake(scratch, Some((self.clip_slices, most, WRITTEN))));
        let pieces = std::mem::take(&mut state.doc.layers);
        let Some(mut baked) = baked else { return pieces.into_iter().map(Arc::unwrap_or_clone).collect() };
        // The next stroke's new objects get other ids.
        state.doc.raise_next_id(baked.peek_next_id());
        let mut pieces: Vec<Node> = std::mem::take(&mut baked.layers).into_iter().map(Arc::unwrap_or_clone).collect();
        let after: usize = pieces.iter().map(Node::count_with_masks).sum();
        state.symbol_nodes = state.symbol_nodes.saturating_sub(after.saturating_sub(before) as u64);
        pieces.iter_mut().for_each(|piece| hold_new_images(piece, doc, &baked));
        pieces
    }
}

impl State {
    fn of(doc: &Document) -> Self {
        let mut scratch = doc.clone();
        scratch.layers = vec![];
        scratch.unknown.remove("brushes");
        Self {
            symbols: drawn_symbols(&scratch, WRITTEN),
            doc: scratch,
            left: ArtAllowance::new(vectorcraft_doc::live::max_generated()),
            symbol_nodes: vectorcraft_doc::MAX_SYMBOL_NODES,
        }
    }

    fn needs_baking(&self, piece: &Node) -> bool {
        any_with_masks(piece, &mut |n| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol)))
            || any_with_masks(piece, &mut |n| n.extras().mask.as_ref().is_some_and(|mask| needs_bake(&mask.art)))
            || needs_bake(piece)
    }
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
