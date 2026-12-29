//! Overprinting pattern fills and strokes on PostScript plates.
//!
//! The finished tiling of such a pattern overprints what is below it, while the objects of its tiles
//! cover each other. A PDF plate draws the whole pattern with Darken. PostScript has no blending
//! modes: there the art of the tiles that has none of the plate's ink is marked
//! ([`super::plates::Separator`]), and the writer cuts it out of the tile instead of painting it
//! white. The same pattern without overprint knocks out, so overprinting uses get their own copy.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, PatternDef};

/// The most objects drawn for the symbol instances in the tiles. An instance past it keeps knocking
/// out the art below.
const MAX_INSTANCE_ART: usize = 100_000;

/// `doc` with copies of the patterns that overprinting fills and strokes paint with, and the names of
/// the copies; `None` when no fill or stroke overprints with a pattern.
pub(super) fn overprinting_tiles(doc: &Document) -> Option<(Document, BTreeSet<String>)> {
    let roots = || doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    if !roots().any(uses_overprinting_pattern) {
        return None;
    }
    let mut symbols = BTreeMap::new();
    for s in &doc.symbols {
        symbols.entry(s.name.as_str()).or_insert_with(|| (&*s.art, s.art.count()));
    }
    // A copy doesn't take the name of a missing pattern that some art uses.
    let mut taken: BTreeSet<String> = doc.patterns.iter().map(|p| p.name.clone()).collect();
    for root in roots() {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| super::plates::reserve_node_names(n, &mut taken));
    }
    let mut copies = Copies { doc, symbols, names: BTreeMap::new(), taken, pending: vec![], left: MAX_INSTANCE_ART };
    let mut d = doc.clone();
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    for n in d.layers.iter_mut().chain(symbols).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut())) {
        if uses_overprinting_pattern(n) {
            copies.node(Arc::make_mut(n), false, 0);
        }
    }
    while let Some(mut tile) = copies.pending.pop() {
        for n in &mut tile.art {
            copies.node(Arc::make_mut(n), true, 0);
        }
        d.patterns.push(tile);
    }
    Some((d, copies.names.into_values().collect()))
}

/// The rows of `n` and, for type on a path, those of its path.
fn rows(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let frame = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items))
}

fn uses_overprinting_pattern(n: &Arc<Node>) -> bool {
    let pattern = |overprint: bool, p: &Paint| overprint && matches!(p, Paint::Pattern { .. });
    let characters = match &n.kind {
        NodeKind::Text(t) => {
            t.runs.iter().any(|r| pattern(r.style.overprint_fill, &r.style.fill) || pattern(r.style.overprint_stroke, &r.style.stroke))
        }
        _ => false,
    };
    characters || rows(n).any(|i| pattern(i.overprint(), i.paint())) || n.children().is_some_and(|c| c.iter().any(uses_overprinting_pattern))
}

struct Copies<'a> {
    doc: &'a Document,
    /// The art of each symbol and how many objects it has.
    symbols: BTreeMap<&'a str, (&'a Node, usize)>,
    /// The copy of each pattern used so far.
    names: BTreeMap<String, String>,
    /// The names of all patterns.
    taken: BTreeSet<String>,
    /// Copies whose art hasn't been looked at yet.
    pending: Vec<PatternDef>,
    /// Objects that the symbol instances in the tiles may still draw.
    left: usize,
}

impl Copies<'_> {
    /// Give the overprinting patterns of `n`'s subtree their copies. `all`: `n` is in one of those,
    /// so all the patterns it paints with overprint.
    fn node(&mut self, n: &mut Node, all: bool, depth: usize) {
        if all && let Some(art) = self.symbol(n, depth) {
            n.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
            // The symbol's other instances knock out: this one is drawn as its art.
            n.kind = NodeKind::Group { children: vec![Arc::new(Node { visible: true, ..art })], clip: false };
            n.appearance.items.clear();
            if let Some(e) = n.extras_if_any() {
                e.symbol_overrides.clear();
                e.repeater_color = None;
            }
            return self.members(n, all, depth + 1);
        }
        let frame = match &mut n.kind {
            NodeKind::Text(t) => {
                for r in &mut t.runs {
                    self.paint(&mut r.style.fill, r.style.overprint_fill || all);
                    self.paint(&mut r.style.stroke, r.style.overprint_stroke || all);
                }
                t.type_path_paint.as_deref_mut()
            }
            _ => None,
        };
        for i in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
            let overprint = i.overprint() || all;
            self.paint(i.paint_mut(), overprint);
        }
        self.members(n, all, depth);
    }

    fn members(&mut self, n: &mut Node, all: bool, depth: usize) {
        for c in n.children_mut().into_iter().flatten() {
            self.node(Arc::make_mut(c), all, depth);
        }
    }

    fn paint(&mut self, p: &mut Paint, overprint: bool) {
        if overprint && let Paint::Pattern { pattern, .. } = p {
            self.copy(pattern);
        }
    }

    /// Point `name` at the copy of that pattern. A missing pattern stays missing.
    fn copy(&mut self, name: &mut String) {
        if let Some(copy) = self.names.get(name) {
            name.clone_from(copy);
            return;
        }
        let Some(def) = self.doc.pattern(name) else { return };
        let base = format!("{name}.overprint");
        let copy = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base}.{i}"))).find(|n| !self.taken.contains(n)).unwrap_or(base);
        self.taken.insert(copy.clone());
        self.names.insert(std::mem::replace(name, copy.clone()), copy.clone());
        self.pending.push(PatternDef { name: copy, ..def.clone() });
    }

    /// The art that instance `n` of a symbol draws, `None` for other objects and past the limits on
    /// what instances draw.
    fn symbol(&mut self, n: &Node, depth: usize) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            return None;
        }
        // The count comes off before the art is copied, so that nothing is copied past the limit.
        let (art, count) = *self.symbols.get(symbol.as_str())?;
        self.left = self.left.checked_sub(count)?;
        let art = vectorcraft_doc::symbol_overrides::instance_art(art, n);
        let mut room = Some(self.left);
        let placed = self.doc.place_symbol_art_reserving(symbol, &art, *xf, |pieces| {
            room = usize::try_from(pieces).ok().and_then(|pieces| self.left.checked_sub(pieces));
            room.is_some()
        });
        self.left = room?;
        placed
    }
}
