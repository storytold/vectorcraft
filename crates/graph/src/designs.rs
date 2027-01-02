use super::edit::regenerate_detached;
use std::collections::BTreeSet;

use super::{Arc, Document, GraphKind, GraphSpec, Node, Result};

/// The document's graph design names, in order.
pub fn design_names(d: &Document) -> Vec<String> {
    d.graph_designs.iter().map(|x| x.name.clone()).collect()
}

/// Whether graph `g` draws a series with design `name`: as the marker of a series drawn with
/// markers (every series of a scatter or radar graph, and line series) while Mark Data Points is
/// on or the legend has an entry for the series, or as the columns of a series drawn as columns or
/// bars.
pub fn draws_with(g: &GraphSpec, name: &str) -> bool {
    let count = g.series_markers.len().max(g.series_columns.len());
    let drawn = series_drawn_designs(g);
    (0..count).any(|s| {
        let (marker, column) = drawn(s);
        marker == Some(name) || column == Some(name)
    })
}

/// For each series `s` of graph `g`, the designs it draws with, as [`draws_with`] counts them: its
/// marker design and its column design, each only when the series draws it.
pub fn series_drawn_designs<'a>(g: &'a GraphSpec) -> impl Fn(usize) -> (Option<&'a str>, Option<&'a str>) + 'a {
    let scatter = g.kind == GraphKind::Scatter;
    let nser = g.rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, vectorcraft_doc::MAX_GRAPH_SERIES);
    // The legend draws entry `s` with marker design `s`, and leaves out an entry whose label is blank
    // (a scatter graph's entries are its pairs of series, labeled by the first of each pair).
    let in_legend = move |s: usize| {
        let entries = if scatter { nser.div_ceil(2) } else { nser };
        let label = g.series.get(if scatter { s * 2 } else { s }).map_or("", String::as_str);
        g.legend && !g.series.is_empty() && s < entries && !super::labels::blank_label(label)
    };
    // Point markers use the same range of designs: a scatter graph plots a pair of series for each.
    let plotted = if scatter { nser.div_ceil(2) } else { nser };
    let shown = move |s: usize| s < plotted && (g.mark_points || in_legend(s));
    let marked = move |s: usize| shown(s) && (matches!(g.kind, GraphKind::Scatter | GraphKind::Radar) || g.series_kind(s) == GraphKind::Line);
    let columnar = move |s: usize| matches!(g.series_kind(s), GraphKind::Column | GraphKind::StackedColumn | GraphKind::Bar | GraphKind::StackedBar);
    move |s: usize| {
        let marker = g.series_markers.get(s).and_then(Option::as_deref).filter(|_| marked(s));
        let column = g.series_columns.get(s).and_then(Option::as_ref).map(|c| c.design.as_str()).filter(|_| columnar(s));
        (marker, column)
    }
}

/// Whether graph `g` names design `name` for a series, as its marker or its columns, whether or
/// not the series draws with it.
pub fn names_design(g: &GraphSpec, name: &str) -> bool {
    g.series_markers.iter().flatten().any(|m| m == name) || g.series_columns.iter().flatten().any(|c| c.design == name)
}

/// [`redraw_in`] for the clipboard: graph art `n`, outside the document, drawn again with `d`'s
/// designs `names`.
pub fn redraw_detached(d: &mut Document, n: &mut Node, names: &BTreeSet<String>) {
    if holds(n, names) {
        redraw_in(d, n, names);
    }
}

/// The designs that the graphs of `n`'s subtree, the art of opacity masks included, draw a series
/// with.
pub fn drawn_designs(n: &Node) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        if let Some(g) = m.extras().graph.as_deref() {
            let drawn = series_drawn_designs(g);
            for i in 0..g.series_markers.len().max(g.series_columns.len()) {
                let (marker, column) = drawn(i);
                names.extend(marker.into_iter().chain(column).map(str::to_string));
            }
        }
    });
    names
}

/// Draw the graphs in the subtrees of `ids` again that draw a series with one of the designs
/// `names`: pasted graphs, after the paste kept the document's own designs of those names.
pub fn redraw_with_designs(d: &mut Document, ids: &[super::NodeId], names: &std::collections::BTreeSet<String>) -> Result<()> {
    for id in ids {
        let Some(mut n) = d.node(*id).filter(|n| holds(n, names)).cloned() else { continue };
        redraw_in(d, &mut n, names);
        *d.node_mut(*id).ok_or(super::EngineError::NoNode(*id))? = n;
    }
    Ok(())
}

#[cfg(feature = "test-access")]
thread_local! {
    /// Tests: how many subtrees [`holds`] walked on this thread.
    pub static DESIGN_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `n`'s subtree, the art of opacity masks included, holds a graph that draws a series
/// with one of the designs `names`. The subtree is not walked when `names` is empty.
pub fn holds(n: &Node, names: &std::collections::BTreeSet<String>) -> bool {
    if names.is_empty() {
        return false;
    }
    #[cfg(feature = "test-access")]
    DESIGN_WALKS.set(DESIGN_WALKS.get() + 1);
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        found |= m.extras().graph.as_deref().is_some_and(|g| names.iter().any(|name| draws_with(g, name)));
    });
    found
}

/// Redraw the graphs of `n`'s subtree, the art of opacity masks included, that draw a series with
/// one of the designs `names`.
pub fn redraw_in(d: &mut Document, n: &mut Node, names: &std::collections::BTreeSet<String>) {
    if let Some(mut art) = n.extras().mask.as_deref().filter(|m| holds(&m.art, names)).map(|m| (*m.art).clone()) {
        redraw_in(d, &mut art, names);
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            mask.art = Arc::new(art);
        }
    }
    if n.extras().graph.as_deref().is_some_and(|g| names.iter().any(|name| draws_with(g, name))) {
        regenerate_detached(d, n);
        return;
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| holds(c, names)) {
            redraw_in(d, Arc::make_mut(c), names);
        }
    }
}

/// The designs that no graph names for a column or marker of its series, whether it draws that one or
/// not (Select Unused): graphs in the layers, in opacity-mask art, in symbols' art and in pattern tiles
/// count, and so do those in the tile that canceling pattern editing brings back and in `brushes`, the
/// art of the stored brushes.
pub fn unused_designs<'a>(d: &Document, brushes: impl IntoIterator<Item = &'a Arc<Node>>) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    let mut note = |n: &Node| {
        if let Some(g) = n.extras().graph.as_deref() {
            used.extend(g.series_markers.iter().flatten().cloned());
            used.extend(g.series_columns.iter().flatten().map(|c| c.design.clone()));
        }
    };
    let original = d.pattern_edit.as_ref().and_then(|e| e.original.as_ref());
    let tiles = d.patterns.iter().chain(original).flat_map(|p| p.art.iter());
    for art in d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(tiles) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut note);
    }
    for art in brushes {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut note);
    }
    d.graph_designs.iter().map(|x| x.name.clone()).filter(|n| !used.contains(n)).collect()
}

/// Whether `n`'s subtree, the art of opacity masks included, holds a graph that names design
/// `name` for a series ([`names_design`]).
pub fn names_in(n: &Node, name: &str) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        found |= m.extras().graph.as_deref().is_some_and(|g| names_design(g, name));
    });
    found
}

/// Graph `g`'s series that name design `old` name `new` instead.
pub fn rename_series(g: &mut GraphSpec, old: &str, new: &str) {
    for m in g.series_markers.iter_mut().flatten().filter(|m| **m == old) {
        *m = new.to_string();
    }
    for c in g.series_columns.iter_mut().flatten().filter(|c| c.design == old) {
        c.design = new.to_string();
    }
}

/// [`rename_series`] for the graphs of `n`'s subtree, the art of opacity masks included.
pub fn rename_in(n: &mut Node, old: &str, new: &str) {
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()).filter(|m| names_in(&m.art, old)) {
        rename_in(Arc::make_mut(&mut mask.art), old, new);
    }
    if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
        rename_series(g, old, new);
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| names_in(c, old)) {
            rename_in(Arc::make_mut(c), old, new);
        }
    }
}
