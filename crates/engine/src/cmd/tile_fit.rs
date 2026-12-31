//! Tiles with Size Tile to Art on fit the symbols and the type that they show when those change size.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::{Document, Node, NodeKind, PatternDef};

use super::clipboard::SymbolOptions;
use super::clipboard::resources::symbols_shown;
use super::graph::tile_fits_art;
use super::typecmd::refresh_bounds;

/// What changed the size of the art that tiles show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtChange {
    /// An edit ([`follow_edit`]).
    Edit,
    /// Type measured again ([`follow_measuring`]).
    Measured,
}

/// Fit the tiles with Size Tile to Art on to the symbols they show that the edit which made `doc` of `before`
/// gave another size → whether a tile changed. The document is copied only then.
pub(crate) fn follow_edit(before: &Document, doc: &mut Arc<Document>) -> bool {
    let tiles = refitted(before, doc, ArtChange::Edit);
    let changed = !tiles.is_empty();
    if changed {
        put(Arc::make_mut(doc), tiles);
    }
    changed
}

/// [`follow_edit`] for a document that the edit already copied → whether a tile changed.
pub(crate) fn follow_edit_in(before: &Document, d: &mut Document) -> bool {
    let tiles = refitted(before, d, ArtChange::Edit);
    let changed = !tiles.is_empty();
    put(d, tiles);
    changed
}

/// Whether `doc` has a tile that [`follow_measuring`] can fit.
pub(crate) fn has_fitted_tiles(doc: &Document) -> bool {
    doc.patterns.iter().chain(original_tile(doc)).any(|p| p.size_tile_to_art)
}

/// Fit the tiles with Size Tile to Art on to the type and the graphs they show, after `d` was made of `before` by
/// measuring its type again and drawing the graphs again whose designs that changed
/// ([`refit_measured_designs`](super::graph::refit_measured_designs)). A tile that did not fit its art before, as
/// in a file made with fonts that are not here, stays as it is.
pub(crate) fn follow_measuring(before: &Document, d: &mut Document) {
    let tiles = refitted(before, d, ArtChange::Measured);
    put(d, tiles);
}

/// Whether `ours` and `theirs` have the same options and the same tile, whatever their names and art are.
pub(crate) fn same_options(ours: &PatternDef, theirs: &PatternDef) -> bool {
    let bare = |p: &PatternDef| PatternDef { name: String::new(), art: vec![], ..p.clone() };
    bare(ours) == bare(theirs)
}

/// Whether `ours`, a pattern of `d`, has the options of `theirs` and another tile that `d` fitted to art which can
/// have another size there ([`shows_measured_art`]). With the same art, the two are the same pattern.
pub(crate) fn fits_here(d: &Document, ours: &PatternDef, theirs: &PatternDef) -> bool {
    may_fit_here(d, ours, theirs) && tile_fits_art(d, ours)
}

/// [`fits_here`] without measuring the art of `ours`, which copies the document: whether that tile fits its art is
/// left to check ([`tile_fits_art`]) once the art is found to be the same.
pub(crate) fn may_fit_here(d: &Document, ours: &PatternDef, theirs: &PatternDef) -> bool {
    ours.size_tile_to_art
        && ours.tile != theirs.tile
        && same_options(&PatternDef { tile: theirs.tile, art: vec![], ..ours.clone() }, theirs)
        && shows_measured_art(d, ours)
}

/// Whether the tile of `def` shows type, whose size the fonts give, or a graph, whose size a design can give, also
/// in the symbols it shows. Other art has one size in every document.
pub(crate) fn shows_measured_art(d: &Document, def: &PatternDef) -> bool {
    let measured = |root: &Node| {
        let mut found = false;
        root.walk(&mut |n| found |= matches!(n.kind, NodeKind::Text(_)) || n.extras().graph.is_some());
        found
    };
    if def.art.iter().any(|n| measured(n)) {
        return true;
    }
    let shown = symbols_shown(d, def.art.iter().map(|n| &**n));
    d.symbols.iter().any(|s| shown.contains(s.name.as_str()) && measured(&s.art))
}

/// Give the patterns of `d` the tiles that [`refitted`] found. The art of the pattern that canceling its editing brings
/// back stays as it is: canceling lays its type out around the symbols it shows inline and wraps the type beside it.
fn put(d: &mut Document, tiles: Vec<(Option<usize>, Rect)>) {
    for (at, tile) in tiles {
        let def = match at {
            Some(i) => d.patterns.get_mut(i),
            None => d.pattern_edit.as_mut().and_then(|e| e.original.as_mut()),
        };
        if let Some(def) = def {
            def.tile = tile;
        }
    }
}

/// The places in the document of the patterns whose tiles fit their art no more since `change` made `d` of `before`
/// (`None`: the pattern as canceling its editing brings it back), each with the tile that fits it now. Only patterns
/// that `before` has too count. The tile of the pattern being edited fits the art in the layers when the editing
/// ends. A tile is measured only when a symbol it shows changed, or after measuring type when its own art did.
fn refitted(before: &Document, d: &Document, change: ArtChange) -> Vec<(Option<usize>, Rect)> {
    let edited = d.pattern_edit.as_ref().map(|e| e.pattern.as_str());
    let stored = d.patterns.iter().enumerate().filter(|(_, p)| p.size_tile_to_art && edited != Some(p.name.as_str()));
    let stored = stored.filter_map(|(i, p)| Some((Some(i), p, before.pattern(&p.name)?)));
    let original = original_tile(d).zip(original_tile(before)).filter(|(now, was)| now.size_tile_to_art && now.name == was.name);
    let mut tiles: Vec<_> = stored.chain(original.map(|(now, was)| (None, now, was))).collect();
    tiles.retain(|(_, _, was)| was.size_tile_to_art);
    if tiles.is_empty() {
        return vec![];
    }
    let same_options = before.unknown == d.unknown;
    let same_symbols = same_options
        && before.symbols.len() == d.symbols.len()
        && before.symbols.iter().zip(&d.symbols).all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.art, &b.art));
    if same_symbols && change == ArtChange::Edit {
        return vec![];
    }
    let (arts_before, arts) = (symbol_arts(before), symbol_arts(d));
    let same_symbol = |name: &str| match (arts_before.get(name), arts.get(name)) {
        (Some(a), Some(b)) => a == b && (same_options || SymbolOptions::of(before, name) == SymbolOptions::of(d, name)),
        (was, now) => was.is_none() && now.is_none(),
    };
    let mut fitted = vec![];
    for (at, now, was) in tiles {
        let same_art = change == ArtChange::Edit || (now.art.len() == was.art.len() && now.art.iter().zip(&was.art).all(|(a, b)| Arc::ptr_eq(a, b)));
        let shows_same = || {
            same_symbols
                || (symbols_shown(d, now.art.iter().map(|n| &**n)).into_iter().all(same_symbol)
                    && symbols_shown(before, was.art.iter().map(|n| &**n)).into_iter().all(same_symbol))
        };
        if same_art && shows_same() {
            continue;
        }
        let tile = fitted_tile(d, now);
        if tile == now.tile {
            continue;
        }
        let tile_before = fitted_tile(before, was);
        let follows = match change {
            ArtChange::Edit => tile_before != tile,
            ArtChange::Measured => tile_before == was.tile,
        };
        if follows {
            fitted.push((at, tile));
        }
    }
    fitted
}

/// The pattern as canceling its editing brings it back.
pub(crate) fn original_tile(d: &Document) -> Option<&PatternDef> {
    d.pattern_edit.as_ref()?.original.as_ref()
}

/// The art of the symbols of `d` by name, the first of each name.
fn symbol_arts(d: &Document) -> HashMap<&str, &Arc<Node>> {
    d.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect()
}

/// The tile that fits the art of `def` in `d`. The type of a pattern that canceling brings back is laid out around the
/// symbols it shows inline first.
fn fitted_tile(d: &Document, def: &PatternDef) -> Rect {
    let mut def = def.clone();
    d.resolve_trees_inline_art_with(&mut def.art, &mut refresh_bounds);
    def.fit_tile_to_art(d);
    def.tile
}
