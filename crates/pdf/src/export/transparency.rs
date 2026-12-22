//! What the page's transparency group is written for: transparency and blending of the layers and
//! of the symbol art they draw.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::symbol_overrides::instance_art;

use super::exporter::address;
use super::{BlendMode, Exporter, HashSet, Node, NodeKind, SymbolBoxes};

/// Which objects the file holds.
#[derive(Clone, Copy)]
struct Written<'w> {
    non_printing: bool,
    layer_index: Option<&'w HashMap<usize, usize>>,
}

impl Written<'_> {
    /// Whether the object is written, including hidden layers with their optional content off.
    fn writes(self, n: &Node) -> bool {
        if let NodeKind::Layer { template, printable, .. } = n.kind {
            if template || !(printable || self.non_printing) {
                return false;
            }
            return n.visible || self.layer_index.is_some_and(|index| index.contains_key(&address(n)));
        }
        n.visible
    }

    /// Whether the written art shows transparency.
    fn shows_transparency(self, n: &Node) -> bool {
        if !self.writes(n) {
            return false;
        }
        let own = if n.visible {
            n.shows_own_transparency()
        } else {
            let mut layer = n.clone();
            layer.visible = true;
            layer.shows_own_transparency()
        };
        own || drawn_children(n).as_ref().iter().any(|c| self.shows_transparency(c))
    }

    /// Whether the written art blends with what is below it.
    fn blends_out(self, n: &Node) -> bool {
        self.writes(n)
            && (n.blend != BlendMode::Normal
                || (!isolates(n)
                    && if n.is_container() && !matches!(n.kind, NodeKind::Compound { .. }) {
                        drawn_children(n).as_ref().iter().any(|c| self.blends_out(c))
                    } else {
                        n.blends_through()
                    }))
    }
}

/// The children of `n` whose paint is drawn. For a clip group or clipping layer, returns the
/// clipping path's painted parts ([`Node::clip_paint`]) followed by the other children, preserving
/// their addresses. For a Repeater, returns its source before it colors its copies, without the
/// boundary.
fn drawn_children(n: &Node) -> Cow<'_, [Arc<Node>]> {
    let children = match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], Vec::as_slice),
    };
    match children.split_first() {
        Some((clip, rest)) if n.clips() => {
            let paint = clip.clip_paint();
            Cow::Owned([paint.background, paint.fill, paint.stroke].into_iter().flatten().map(Arc::new).chain(rest.iter().cloned()).collect())
        }
        _ => Cow::Borrowed(children),
    }
}

impl Exporter<'_> {
    /// Whether a layer, or symbol art drawn in it, shows transparency, which CMYK pages put in a
    /// group of its own.
    pub(super) fn shows_transparency(&mut self) -> bool {
        if let Some(shows) = self.transparent {
            return shows;
        }
        let written = Written { non_printing: self.non_printing, layer_index: self.layers.then_some(&self.layer_index) };
        let mut search = SymbolSearch::new(&self.symbols, written, Written::writes, Written::shows_transparency);
        let shows = self.doc.layers.iter().any(|l| written.shows_transparency(l)) || self.doc.layers.iter().any(|l| search.node(l, 0, 0));
        self.transparent = Some(shows);
        shows
    }

    /// Whether blending on the page, including symbol art, reaches the paper.
    pub(super) fn blends_with_paper(&mut self) -> bool {
        if let Some(blends) = self.blends {
            return blends;
        }
        let written = Written { non_printing: self.non_printing, layer_index: self.layers.then_some(&self.layer_index) };
        let mut search = SymbolSearch::new(&self.symbols, written, |w, n| w.writes(n) && !isolates(n), Written::blends_out);
        let blends = self.doc.layers.iter().any(|l| written.blends_out(l)) || self.doc.layers.iter().any(|l| search.node(l, 0, 0));
        self.blends = Some(blends);
        blends
    }
}

/// Whether the object opens an isolated group.
fn isolates(n: &Node) -> bool {
    (n.isolate && n.is_container() && !matches!(n.kind, NodeKind::Compound { .. })) || (n.opacity < 1.0 && (n.isolate || !n.blends_through()))
}

/// A search of the symbol art that objects draw, as instances and as inline graphics of type, for
/// art that `found` accepts. Only objects that `enters` accepts are looked into.
struct SymbolSearch<'s, 'a> {
    symbols: &'s SymbolBoxes<'a>,
    written: Written<'s>,
    enters: fn(Written<'s>, &Node) -> bool,
    found: fn(Written<'s>, &Node) -> bool,
    /// Each symbol's art, as defined, is searched once at each inline depth. Instances are kept
    /// within [`MAX_DRAWN_DEPTH`] ([`vectorcraft_doc::depth`]), so each search is complete.
    seen: HashSet<(&'a str, u32)>,
    /// How many more objects of art that an instance changes are searched.
    left: usize,
}

impl<'s, 'a> SymbolSearch<'s, 'a> {
    fn new(
        symbols: &'s SymbolBoxes<'a>,
        written: Written<'s>,
        enters: fn(Written<'s>, &Node) -> bool,
        found: fn(Written<'s>, &Node) -> bool,
    ) -> Self {
        Self { symbols, written, enters, found, seen: HashSet::new(), left: vectorcraft_doc::MAX_SYMBOL_NODES as usize }
    }

    /// Whether `n`, drawn under `depth` objects, draws symbol art that is `found`. Art that an
    /// instance changes counts as found once [`Self::left`] runs out. Type is not laid out: the
    /// inline graphics of overset runs count, as the fills of those runs do in
    /// [`Node::shows_own_transparency`].
    fn node(&mut self, n: &Node, depth: usize, inline_depth: u32) -> bool {
        if depth >= MAX_DRAWN_DEPTH || !(self.enters)(self.written, n) {
            return false;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                // A stain mixes solid paints only, which leaves the art's transparency as it is.
                let changed = !n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some();
                self.symbol(symbol, changed.then_some(n), depth, inline_depth)
            }
            NodeKind::Text(t) if inline_depth < super::MAX_INLINE_DEPTH => {
                t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|g| self.symbol(&g.symbol, None, 0, inline_depth + 1))
            }
            _ => drawn_children(n).as_ref().iter().any(|c| self.node(c, depth + 1, inline_depth)),
        }
    }

    /// [`Self::node`] for the art of the symbol `name`, as `instance` changes it, if any.
    fn symbol(&mut self, name: &str, instance: Option<&Node>, depth: usize, inline_depth: u32) -> bool {
        let Some(sym) = self.symbols.symbol(name) else { return false };
        let mut art = Arc::clone(&sym.art);
        if let Some(n) = instance {
            let Some(left) = self.left.checked_sub(sym.art.count_with_masks()) else { return true };
            self.left = left;
            art = Arc::new(instance_art(&sym.art, n));
        } else if !self.seen.insert((&sym.name, inline_depth)) {
            return false;
        }
        // The art is drawn even when the symbol's root object is hidden.
        if !art.visible {
            Arc::make_mut(&mut art).visible = true;
        }
        (self.found)(self.written, &art) || self.node(&art, depth + 1, inline_depth)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, Symbol};

    use super::super::Document;
    use super::*;

    #[test]
    fn a_symbol_that_holds_itself_is_searched_within_a_limit() {
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        for changed in [false, true] {
            let mut inside = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY });
            inside.extras_mut().repeater_color = changed.then(|| Box::new(Paint::solid(Color::BLACK)));
            let art = Node::group(NodeId(0), vec![Arc::new(square.clone()), Arc::new(inside.clone())]);
            let mut d = Document::new(100.0, 100.0);
            d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(art) });
            let boxes = d.symbol_boxes();
            let written = Written { non_printing: false, layer_index: None };
            let mut search = SymbolSearch::new(&boxes, written, Written::writes, Written::shows_transparency);
            assert!(!search.node(&inside, 0, 0), "changed {changed}: opaque art shows no transparency");
            // Changed art past the limit counts as found; art as defined is searched once.
            let mut search = SymbolSearch::new(&boxes, written, Written::writes, Written::shows_transparency);
            search.left = 7;
            assert_eq!(search.node(&inside, 0, 0), changed, "changed {changed}: limit");
        }
    }
}
