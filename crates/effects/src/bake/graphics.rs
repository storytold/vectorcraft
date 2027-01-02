//! The inline graphics of type that show symbols whose art draws something baking changes.
//!
//! Type scales and turns the art of an inline graphic, and the canvas applies the effects in the art after
//! that. A writer places the art of the symbol that the graphic names. So each such graphic gets a symbol of
//! its own: the art as the type places it, baked, and taken back to symbol space. Graphics of one symbol at
//! the same scale and angle share it when their art moves together or they occupy the same position.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use vectorcraft_doc::{Document, InlinePlacement, Node, NodeKind, symbol_overrides};

use super::{
    BakedMask, Before, DROPPED_NODES, INSTANCE_DEPTH, MaskKey, PLACED_NODES, PLACING, Placing, UNWRITTEN, bake_node, copies, count_left_out_art,
    count_left_out_instance, made, one_deeper, only_clips, placed_fits, placed_have_room, with_clipping_path,
};

thread_local! {
    static KEEP_INLINE_GRAPHICS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Keep the symbols named by inline graphics when the caller only keeps the baked layers.
pub(super) fn without_baking_inline_graphics<T>(bake: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            KEEP_INLINE_GRAPHICS.set(self.0);
        }
    }
    let _restore = Restore(KEEP_INLINE_GRAPHICS.replace(true));
    bake()
}

/// Whether the symbols named by inline graphics are kept ([`without_baking_inline_graphics`]).
pub(super) fn keeps_inline_graphics() -> bool {
    KEEP_INLINE_GRAPHICS.get()
}

/// Sets [`keeps_inline_graphics`] on this thread.
pub(super) fn set_keeps_inline_graphics(on: bool) {
    KEEP_INLINE_GRAPHICS.set(on);
}

/// The symbols made for inline graphics so far.
pub(super) type Baked = HashMap<GraphicKey, Graphic>;

/// The art of an inline graphic, and what baking it depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct GraphicKey {
    /// The source symbol's index, which stays fixed when generated symbols are added or removed.
    source_index: usize,
    /// The art of the symbol where it is baked.
    pub(super) at: MaskKey,
    placement: [u64; 6],
}

/// Returns the placement coefficients that baking and staging can share across inline graphics.
pub fn inline_placement_key(placement: InlinePlacement, moves: bool) -> [u64; 6] {
    let mut coefficients = placement.xf.as_coeffs();
    if moves {
        coefficients[4..].fill(0.0);
    }
    coefficients.map(f64::to_bits)
}

/// The symbol made for an inline graphic.
pub(super) struct Graphic {
    /// Its place in the symbols of the document, and its name.
    symbol: (usize, String),
    /// What baking its art took from the limits.
    baked: BakedMask,
}

/// Removes inline symbols added after the document has `first` symbols.
pub(super) fn discard_since(d: &mut Document, first: usize) {
    let end = d.symbols.len();
    discard(d, first..end);
}

/// Removes generated symbols in `range` and updates the indices of surviving cache entries.
pub(super) fn discard(d: &mut Document, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    PLACING.with_borrow(|placing| {
        let Some(placing) = placing else { return };
        let Some(symbols) = d.symbols.get(range.clone()) else { return };
        let dropped: HashSet<_> = symbols.iter().map(|s| s.name.clone()).collect();
        d.drop_inline_symbols(|name| dropped.contains(name));
        placing.graphic_objects.borrow_mut().retain(|name, _| !dropped.contains(name));
        placing.graphics.borrow_mut().retain(|_, graphic| {
            let (index, name) = &mut graphic.symbol;
            if dropped.contains(name) {
                return false;
            }
            if *index >= range.end {
                *index -= range.len();
            }
            true
        });
        placing.masks.borrow_mut().clear();
    });
}

/// The names of the symbols that type `n` shows inline. None for other objects.
pub fn inline_symbols(n: &Node) -> impl Iterator<Item = &str> {
    let runs = if let NodeKind::Text(t) = &n.kind { t.runs.as_slice() } else { &[] };
    runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.as_str())
}

/// Returns the names of the document's symbols and the names its instances and inline graphics use,
/// including missing symbols and references in opacity masks.
pub fn reserved_symbol_names(d: &Document) -> HashSet<String> {
    let mut names: HashSet<_> = d.symbols.iter().map(|s| s.name.as_str()).collect();
    for root in d.art_roots() {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                names.insert(symbol.as_str());
            }
            names.extend(inline_symbols(n));
        });
    }
    names.into_iter().map(str::to_owned).collect()
}

/// Type `n` with the inline graphics that show one of [`Placing::symbols`] showing symbols of their own,
/// whose art is baked as the type places it. `None` for other objects, and when every graphic stays as it
/// is: in a clipping path that only clips, as graphics add nothing to the region, in an object that the export
/// leaves out, where the art does not fit in the limits on the art of symbol instances, and when the
/// caller keeps the graphics as they are. Type that also paints as a clipping path draws its graphics
/// with that paint, as ordinary art.
pub(super) fn bake_inline_graphics(d: &mut Document, n: &Node) -> Option<Node> {
    if KEEP_INLINE_GRAPHICS.get() {
        return None;
    }
    let placing = PLACING.with(|p| p.borrow().clone())?;
    if only_clips() || UNWRITTEN.get() || !inline_symbols(n).any(|symbol| placing.symbols.contains(symbol)) {
        return None;
    }
    with_clipping_path(false, || {
        with_own_inline_symbols(d, n, &mut |d, symbol, placement| {
            if placing.symbols.contains(symbol) { symbol_for(d, &placing, symbol, placement) } else { None }
        })
    })
}

/// Type `n` whose inline graphics show the symbols that `symbol_for` names for them, given the symbol that a
/// graphic shows and how the type places its art. A graphic that it gives `None` for stays as it is. `None`
/// for other objects, and when every graphic stays.
pub fn with_own_inline_symbols(
    d: &mut Document,
    n: &Node,
    symbol_for: &mut dyn FnMut(&mut Document, &str, InlinePlacement) -> Option<String>,
) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let laid = d.inline_resolved(t).into_owned();
    let mut shown: HashMap<usize, String> = HashMap::new();
    for graphic in &vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &laid).inlines {
        let Some(art) = laid.runs.get(graphic.run).and_then(|r| r.inline.as_ref()) else { continue };
        if shown.contains_key(&graphic.run) {
            continue;
        }
        let placement = d.inline_placement(&art.symbol, laid.xf * graphic.xf);
        if let Some(name) = symbol_for(d, &art.symbol, placement) {
            shown.insert(graphic.run, name);
        }
    }
    if shown.is_empty() {
        return None;
    }
    let mut out = n.clone();
    if let NodeKind::Text(t) = &mut out.kind {
        for (run, name) in shown {
            if let Some(art) = t.runs.get_mut(run).and_then(|r| r.inline.as_mut()) {
                art.symbol = name;
            }
        }
    }
    Some(out)
}

/// The name of the symbol with the baked art of an inline graphic of `symbol` that the type places by
/// `placement`. `None` when the art stays as it is.
pub(super) fn symbol_for(d: &mut Document, placing: &Placing, symbol: &str, placement: InlinePlacement) -> Option<String> {
    if !placement.can_take_back() {
        return None;
    }
    let (source_index, definition) = d.symbols.iter().enumerate().find(|(_, s)| s.name == symbol)?;
    let source = definition.art.clone();
    let moves = placing
        .inline_moves
        .borrow_mut()
        .entry(Arc::as_ptr(&source) as usize)
        .or_insert_with(|| (source.clone(), crate::inline_art_moves(d, &source)))
        .1;
    let key = GraphicKey { source_index, at: MaskKey::here(&source), placement: inline_placement_key(placement, moves) };
    let alone = copies::counts_alone(&source);
    if !alone
        && let Some(graphic) = placing.graphics.borrow().get(&key)
        // An evaluation that is dropped can have made it in a copy of the document.
        && d.symbols.get(graphic.symbol.0).is_some_and(|s| s.name == graphic.symbol.1)
        && placing.takes_again(&graphic.baked)
    {
        // Each graphic takes its art from the work that is left for a Repeater or live object around it.
        let fits = vectorcraft_doc::live::reserve_placement_work(|| usize::try_from(graphic.baked.placed).unwrap_or(usize::MAX));
        return fits.then(|| graphic.symbol.1.clone());
    }
    let before = Before::now();
    let symbols = d.symbols.len();
    let Some(art) = baked_art(d, placing, &source, placement) else {
        discard_since(d, symbols);
        return None;
    };
    let mut names = placing.symbol_names.borrow_mut();
    if names.is_empty() {
        *names = reserved_symbol_names(d);
    }
    let name = vectorcraft_doc::name_symbol_copy(symbol, &mut names);
    let at = d.symbols.len();
    placing.graphic_objects.borrow_mut().insert(name.clone(), PLACED_NODES.get().saturating_sub(before.placed));
    d.add_inline_symbol(symbol, &name, art);
    if !alone && let Some(baked) = before.baked(&source, None) {
        placing.graphics.borrow_mut().insert(key, Graphic { symbol: (at, name.clone()), baked });
    }
    Some(name)
}

/// The art `source` of a symbol as an inline graphic draws it by `placement`, baked, within the limits that
/// the art of placed symbol instances has ([`Placing::most_nodes`]). `None` when it does not fit, or is as
/// deep as the art of instances goes. How deep graphics draw in one another depends on the writer.
fn baked_art(d: &mut Document, placing: &Placing, source: &Arc<Node>, placement: InlinePlacement) -> Option<Node> {
    if INSTANCE_DEPTH.get() >= vectorcraft_doc::depth::MAX_DEPTH {
        return None;
    }
    let most = source.count_with_masks() as u64;
    let spent = PLACED_NODES.get();
    if spent.saturating_add(DROPPED_NODES.get()).saturating_add(most) > placing.most_nodes {
        count_left_out_instance();
        return None;
    }
    // In a Repeater or live object, each copy of the type adds the art of its graphics.
    if !vectorcraft_doc::live::reserve_placement_work(|| usize::try_from(most).unwrap_or(usize::MAX)) {
        return None;
    }
    let mut art = Node::clone(&symbol_overrides::root_shown(source));
    placement.place(&mut art);
    PLACED_NODES.set(spent.saturating_add(most));
    let (mut baked, fits, refused) = one_deeper(|| {
        let (baked, refused) = made::in_instance(|| bake_node(d, &art));
        let baked = baked.unwrap_or(art);
        let fits = if refused { None } else { placed_fits(d, &baked, spent, DROPPED_NODES.get()) };
        (baked, fits, refused)
    });
    if let Some(now) = fits
        && placement.take_back(&mut baked)
    {
        PLACED_NODES.set(now);
        return Some(baked);
    }
    PLACED_NODES.set(spent);
    let count = placing.objects_in(&baked);
    let dropped = DROPPED_NODES.get();
    if refused {
        crate::note_incomplete_effect();
        count_left_out_instance();
    } else if !placed_have_room(spent.saturating_add(count).saturating_add(dropped)) {
        // [`placed_fits`] has counted the art as left out, as it does art that draws too deep.
        count_left_out_art();
    }
    DROPPED_NODES.set(dropped.saturating_add(count));
    None
}
