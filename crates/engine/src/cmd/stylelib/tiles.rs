//! The patterns that the tiles of a graphic style library's patterns are painted with: their names in the
//! tile art, and the tiles of a document that stand for them.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::style_libs::node_patterns;
use vectorcraft_doc::swatches::{graph_paints_mut, node_paints_mut, walk_with_masks};
use vectorcraft_doc::{AppearanceItem, ChangedMasks, Document, Node, PatternDef, StyleLibrary};

use super::clipping_paths_on_top;

/// The names of the patterns that tile `art` is painted with, one for each paint, those in opacity masks included.
pub(super) fn tile_patterns(art: &[Arc<Node>]) -> Vec<&str> {
    let mut names = vec![];
    for n in art {
        walk_with_masks(n, &mut |n| names.extend(node_patterns(n)));
    }
    names
}

/// The tile `p` of `d` with the tiles of `d` that stand for the patterns of `lib` that library tile `def` is painted
/// with, and for those that the tiles of these are painted with and so on, each pair once. The paints of two tiles are
/// compared in order, wherever each clip keeps its clipping path. `None` when `d` has no such tile, when `same` is
/// false for one and the library pattern it stands for, or when a pattern that `lib` does not have has another name in
/// `p`. `same` is not called for `p` and `def`.
pub(super) fn paired_tiles<'a>(
    d: &'a Document,
    lib: &'a StyleLibrary,
    p: &'a PatternDef,
    def: &'a PatternDef,
    same: &dyn Fn(&PatternDef, &PatternDef) -> bool,
) -> Option<Vec<&'a PatternDef>> {
    let mut seen = HashSet::from([(p.name.as_str(), def.name.as_str())]);
    let mut pairs = vec![(p, def)];
    let mut at = 0;
    while let Some(&(p, def)) = pairs.get(at) {
        at += 1;
        let (have, wanted) = (clipping_paths_on_top(&p.art), clipping_paths_on_top(&def.art));
        let (have, wanted) = (tile_patterns(&have), tile_patterns(&wanted));
        if have.len() != wanted.len() {
            return None;
        }
        let named: BTreeSet<(&str, &str)> = have.into_iter().zip(wanted).collect();
        for (kept, name) in named {
            let Some(def) = lib.pattern(name) else {
                if kept == name {
                    continue;
                }
                return None;
            };
            let p = d.pattern(kept)?;
            if seen.insert((p.name.as_str(), def.name.as_str())) {
                if !same(p, def) {
                    return None;
                }
                pairs.push((p, def));
            }
        }
    }
    Some(pairs.into_iter().map(|(p, _)| p).collect())
}

/// Give each pattern that tile `art` is painted with the name that `to` has for it, if any, opacity masks included.
/// Only the objects with a new name, and those that hold them, are copied, and objects that share a mask go on
/// sharing it.
pub(super) fn rename_patterns(art: &mut [Arc<Node>], to: &dyn Fn(&str) -> Option<String>) {
    let mut masks = ChangedMasks::default();
    for n in art {
        if let Some(renamed) = rename_in(n, to, &mut masks) {
            *n = renamed;
        }
    }
}

/// `n` with the names that `to` gives ([`rename_patterns`]), or `None` when it gives none.
fn rename_in(n: &Arc<Node>, to: &dyn Fn(&str) -> Option<String>, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mut out = rewrite_members(n, masks, &|member, masks| rename_in(member, to, masks));
    if !node_patterns(n).any(|name| to(name).is_some()) {
        return out;
    }
    let rename = |paint: &mut Paint| {
        if let Paint::Pattern { pattern, .. } = paint
            && let Some(new) = to(pattern)
        {
            *pattern = new;
        }
    };
    let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
    node_paints_mut(copy).for_each(rename);
    if let Some(extras) = copy.extras_if_any() {
        extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten().for_each(rename);
        if let Some(graph) = extras.graph.as_deref_mut() {
            graph_paints_mut(graph).for_each(rename);
        }
        if let Some(shaper) = extras.shaper.as_deref_mut() {
            shaper.looks_mut().flat_map(|look| look.items.iter_mut()).map(AppearanceItem::paint_mut).for_each(rename);
        }
    }
    out
}

/// What a pass makes of one tree, `None` when that is nothing new. It is given the masks that the pass has changed.
type Rewrite<'a> = &'a dyn Fn(&Arc<Node>, &mut ChangedMasks) -> Option<Arc<Node>>;

/// `n` with what `rewrite` makes of the art of its opacity mask and of its children, or `None` when that is nothing
/// new. `masks` is for all the trees that one pass rewrites.
pub(super) fn rewrite_members(n: &Arc<Node>, masks: &mut ChangedMasks, rewrite: Rewrite<'_>) -> Option<Arc<Node>> {
    let mut out = None;
    if let Some(mask) = n.extras().mask.as_deref()
        && let Some(art) = masks.changed(&mask.art, rewrite)
    {
        let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
        if let Some(mask) = copy.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            mask.art = art;
        }
    }
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(child) = rewrite(child, masks) {
            let copy = Arc::make_mut(out.get_or_insert_with(|| Arc::clone(n)));
            if let Some(slot) = copy.children_mut().and_then(|children| children.get_mut(i)) {
                *slot = child;
            }
        }
    }
    out
}
