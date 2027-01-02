//! Inline graphics in text ([`crate::TextRun::inline`]): resolving each inline symbol's art bounds
//! from the document's symbols, which the text layout needs to size and place it.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock, Weak};

use craft_geom::{Affine, Rect};

use crate::dependencies::dependency_order as components;
use crate::symbols::{SharedArt, SymbolNames};
use crate::{ChangedMasks, Document, Node, NodeId, NodeKind, Scaling, Symbol, SymbolBoxes, TextObject, TextRun};

/// The document key under which the app records each symbol's natural size (`{name: [w, h]}`).
pub const SYMBOL_SIZES: &str = "symbolSizes";
/// Half the side of the square symbol art is normalised to.
pub const SYMBOL_HALF: f64 = 10.0;
/// How many nested inline graphics can draw inside one another.
pub const MAX_INLINE_DEPTH: u32 = 4;

/// The box symbol art `art` is measured by in [`Document::symbol_art_bounds`]: its visual bounds,
/// or its geometric bounds when it has no visual bounds.
fn art_extent(art: &Node, boxes: &SymbolBoxes) -> Option<Rect> {
    art.visual_bounds_with(boxes).or_else(|| art.geometric_bounds_with(boxes))
}

/// Usable art bounds: finite, non-degenerate.
fn usable(r: Option<Rect>) -> Option<Rect> {
    r.filter(|r| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) && r.width() >= 0.0 && r.height() > 1e-9)
}

/// Whether `art` holds a symbol instance, the art of its opacity masks included.
pub(crate) fn holds_instances(art: &Node) -> bool {
    matches!(art.kind, NodeKind::SymbolInstance { .. })
        || art.extras().mask.as_deref().is_some_and(|m| holds_instances(&m.art))
        || art.children().into_iter().flatten().any(|c| holds_instances(c))
}

/// Returns a fresh name for a copy of `symbol` and adds it to `taken`. `taken` includes the names of
/// existing symbols and the names that instances and inline graphics use, even for missing symbols.
pub fn name_symbol_copy(symbol: &str, taken: &mut HashSet<String>) -> String {
    let mut at = taken.len();
    loop {
        let name = format!("{symbol} {at}");
        if taken.insert(name.clone()) {
            return name;
        }
        at += 1;
    }
}

/// How an inline graphic places its symbol's art ([`Document::inline_placement`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InlinePlacement {
    /// Symbol space → where the type shows the art.
    pub xf: Affine,
    /// What the strokes and dashes in the art scale by: the mean scale the type gives the art's
    /// natural size. The stretch from symbol space to that size leaves them as they are, as it does
    /// in an instance of the symbol.
    pub stroke_scale: f64,
}

impl InlinePlacement {
    /// What scales with the art besides its geometry: strokes and dashes, by `stroke_scale`.
    pub fn scaling(self) -> Scaling {
        Scaling { strokes: true, stroke_scale: Some(self.stroke_scale), ..Scaling::default() }
    }

    /// Places `art`, a copy of the symbol's art in symbol space.
    pub fn place(self, art: &mut Node) {
        art.transform(self.xf, self.scaling());
    }

    /// Checks whether the placement can return art to symbol space.
    pub fn can_take_back(self) -> bool {
        self.reversed().is_some()
    }

    /// Takes `art`, which is where [`Self::place`] puts it, back to symbol space, so that placing it again
    /// gives `art`. Returns `false` and leaves `art` alone when the placement cannot be reversed.
    pub fn take_back(self, art: &mut Node) -> bool {
        let Some(back) = self.reversed() else { return false };
        back.place(art);
        true
    }

    /// Returns the placement that takes the geometry and strokes back to symbol space, if it exists.
    fn reversed(self) -> Option<Self> {
        let xf = self.xf.inverse();
        let stroke_scale = self.stroke_scale.recip();
        (xf.is_finite() && stroke_scale.is_finite() && stroke_scale > 0.0).then_some(Self { xf, stroke_scale })
    }
}

impl Document {
    /// How an inline graphic of the symbol named `symbol` places its art when the type maps the
    /// art at its natural size by `type_xf`: the type's transform times the graphic's in the type.
    pub fn inline_placement(&self, symbol: &str, type_xf: Affine) -> InlinePlacement {
        InlinePlacement { xf: type_xf * self.symbol_natural_xf(symbol), stroke_scale: type_xf.determinant().abs().sqrt() }
    }

    /// The instance of the symbol named `symbol` that shows the art of an inline graphic placed by
    /// `placement` ([`Self::inline_placement`]), with id `id`. The strokes keep the weight they have
    /// in the type. The type scales the art's own strokes and not those of the instances in it, which
    /// the instance would scale too, so art that holds instances keeps the symbol's weights.
    pub fn inline_instance(&self, id: NodeId, symbol: &str, placement: InlinePlacement) -> Node {
        let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: symbol.to_owned(), xf: placement.xf });
        if self.symbols.iter().find(|s| s.name == symbol).is_some_and(|s| !holds_instances(&s.art)) {
            instance.scale_art_strokes(placement.stroke_scale);
        }
        instance
    }

    /// Symbol space → the symbol's art at its natural size. Symbols made in the app keep their
    /// art in a 20 × 20 square around the origin and their size as drawn in the document's
    /// `symbolSizes` (an instance is placed with that scale); other symbols are as they are.
    pub fn symbol_natural_xf(&self, name: &str) -> Affine {
        let size = self.symbol_size_metadata(name).and_then(|v| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?)));
        match size {
            Some((w, h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 => {
                Affine::scale_non_uniform(w / (2.0 * SYMBOL_HALF), h / (2.0 * SYMBOL_HALF))
            }
            _ => Affine::IDENTITY,
        }
    }

    pub(crate) fn symbol_size_metadata(&self, name: &str) -> Option<&serde_json::Value> {
        self.placed_reads.symbol_sizes.get(name).or_else(|| self.unknown.get(SYMBOL_SIZES).and_then(|m| m.get(name)))
    }

    /// Visual bounds of the art of the symbol named `name` at its natural size (see
    /// [`Self::symbol_natural_xf`]), if it exists and has a usable extent. The symbol instances in
    /// the art are measured by their own symbols' art ([`Node::visual_bounds_with`]), or by the
    /// 20 × 20 square where [`crate::SymbolBoxes`] measures them by it.
    pub fn symbol_art_bounds(&self, name: &str) -> Option<Rect> {
        self.symbol_art_bounds_in(name, &self.symbol_boxes())
    }

    /// [`Self::symbol_art_bounds`], with the symbols found and the instances measured by `boxes`
    /// (new boxes of this document).
    fn symbol_art_bounds_in(&self, name: &str, boxes: &SymbolBoxes) -> Option<Rect> {
        let b = usable(art_extent(boxes.symbol_art(name)?, boxes))?;
        usable(Some(self.symbol_natural_xf(name).transform_rect_bbox(b)))
    }

    /// The art bounds an inline graphic of the symbol named `name` takes: [`Self::symbol_art_bounds`],
    /// or `None` (an empty slot) when the symbol's art shows the symbol itself inline, directly or
    /// through the inline graphics and symbol instances in other symbols' art, so that its size
    /// would depend on itself. A copy of a document prepared for output gives the bounds that the
    /// document gives ([`Self::keep_inline_sizes_of`]).
    pub fn inline_art_bounds(&self, name: &str) -> Option<Rect> {
        if let Some(kept) = self.kept_inline_sizes.get(name) {
            return kept.bounds();
        }
        self.inline_art_bounds_in(name, &self.inline_cycles())
    }

    /// [`Self::inline_art_bounds`] by the art of the symbol in this document, with what
    /// [`Self::inline_cycles`] gives.
    fn inline_art_bounds_in(&self, name: &str, (cyclic, names): &Cycles) -> Option<Rect> {
        // Each name gets the placement budget of a query of its own.
        if cyclic.contains(name) { None } else { self.symbol_art_bounds_in(name, &self.symbol_boxes().with_names(names)) }
    }

    /// Give the inline graphics of the symbols of `source` the bounds that `source` gives them, also
    /// after this document, a copy of it for output, gets other art for those symbols (images of
    /// their effects, or art without its template layers). The type then keeps the layout it has in
    /// `source`, and each graphic is drawn at the size it has there. Symbols that keep the bounds of an
    /// earlier document are left as they are. Not saved.
    pub fn keep_inline_sizes_of(&mut self, source: &Document) {
        let mut missing = source.symbols.iter().filter(|s| self.kept_inline_sizes.get(&s.name).is_none()).peekable();
        if missing.peek().is_none() {
            return;
        }
        let source = Arc::new(KeptSource { doc: source.clone(), cycles: OnceLock::new() });
        let kept: Vec<(String, Arc<KeptInlineSize>)> = missing
            .map(|s| (s.name.clone(), Arc::new(KeptInlineSize { source: source.clone(), symbol: s.name.clone(), bounds: OnceLock::new() })))
            .collect();
        Arc::make_mut(&mut self.kept_inline_sizes.0).extend(kept);
    }

    /// Give the inline graphics of symbol `to` the bounds that those of symbol `from` keep in `source`
    /// ([`Self::keep_inline_sizes_of`]), if they keep any.
    pub(crate) fn copy_kept_inline_size(&mut self, source: &Document, from: &str, to: &str) {
        if let Some(kept) = source.kept_inline_sizes.get(from) {
            Arc::make_mut(&mut self.kept_inline_sizes.0).insert(to.to_owned(), kept.clone());
        }
    }

    /// Add to this copy of a document for output a symbol named `name` with art `art` for inline graphics
    /// that show symbol `from`. They keep the size and layout that graphics of `from` have here. The new
    /// symbol has no 9-slice guides, which type does not use.
    pub fn add_inline_symbol(&mut self, from: &str, name: &str, art: Node) {
        if self.kept_inline_sizes.get(from).is_none() {
            let source = self.clone();
            self.keep_inline_sizes_of(&source);
        }
        if let Some(kept) = self.kept_inline_sizes.get(from).cloned() {
            Arc::make_mut(&mut self.kept_inline_sizes.0).insert(name.to_owned(), kept);
        }
        self.copy_own_symbol_size(from, name);
        self.symbols.push(Symbol { name: name.to_owned(), art: Arc::new(art), dynamic: false });
    }

    /// Removes the symbols that [`Self::add_inline_symbol`] added under the names `dropped`, with their sizes.
    pub fn drop_inline_symbols(&mut self, dropped: impl Fn(&str) -> bool) {
        self.symbols.retain(|s| !dropped(&s.name));
        self.drop_kept_inline_sizes(&dropped);
        self.drop_transient_symbol_sizes(&dropped);
    }

    /// Give the inline graphics of symbol `to`, whose art is a changed copy of symbol `from` of the
    /// document of `sizes`, the bounds that document gives those of `from`.
    pub(crate) fn keep_inline_size(&mut self, sizes: &InlineSizes, from: &str, to: &str) {
        Arc::make_mut(&mut self.kept_inline_sizes.0).insert(to.to_owned(), sizes.of(from));
    }

    /// Measure the inline graphics of the symbols whose names `dropped` picks as this document has them,
    /// without a size kept for them ([`Self::keep_inline_sizes_of`]).
    pub(crate) fn drop_kept_inline_sizes(&mut self, dropped: impl Fn(&str) -> bool) {
        if self.kept_inline_sizes.0.keys().any(|name| dropped(name)) {
            Arc::make_mut(&mut self.kept_inline_sizes.0).retain(|name, _| !dropped(name));
        }
    }

    /// Measure the requested inline graphics with one cycle check and a shared symbol context.
    /// Bounds are returned in the order of the names, including empty slots. A kept size
    /// ([`Self::keep_inline_sizes_of`]) is the one that [`Self::inline_art_bounds`] gives.
    pub fn inline_art_bounds_for<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Vec<Option<Rect>> {
        let current = OnceCell::new();
        let measure = |name: &'a str| {
            if let Some(kept) = self.kept_inline_sizes.get(name) {
                return kept.bounds();
            }
            let (cyclic, boxes) = current.get_or_init(|| {
                let (cyclic, symbol_names) = self.inline_cycles();
                (cyclic, self.symbol_boxes().with_names(&symbol_names))
            });
            if cyclic.contains(name) { None } else { self.symbol_art_bounds_in(name, boxes) }
        };
        names.into_iter().map(measure).collect()
    }

    /// The names of the symbols that reach themselves through the inline graphics in symbol art
    /// ([`InlineGraph`]), with each symbol name → the index of the first symbol of that name, found
    /// once while the symbols stay as they are.
    fn inline_cycles(&self) -> (Arc<HashSet<String>>, Arc<SymbolNames>) {
        #[cfg(test)]
        tests::CYCLE_CHECKS.with(|count| count.set(count.get() + 1));
        if let Some(found) = self.inline_cycles.get(&self.symbols) {
            return found;
        }
        let graph = InlineGraph::of(self);
        let found = (Arc::new(graph.cyclic), graph.names);
        self.inline_cycles.set(&self.symbols, &found);
        found
    }

    /// Resolve inline bounds repeatedly against this immutable document, sharing symbol validation
    /// and measurements across text objects.
    pub fn inline_bounds(&self) -> InlineBounds<'_> {
        InlineBounds {
            doc: self,
            cycles: OnceCell::new(),
            measured: Measured::default(),
            shared: RefCell::default(),
            kept_shared: RefCell::default(),
        }
    }

    /// `t` with its inline graphics' art bounds resolved from this document's symbols (borrowed
    /// when nothing changes). Renderers and exporters lay text out through this, so they never
    /// depend on the cached bounds being current.
    pub fn inline_resolved<'a>(&self, t: &'a TextObject) -> Cow<'a, TextObject> {
        self.inline_bounds().resolve(t)
    }

    /// Tree `art` with the inline graphics of the type in it resolved as [`Self::inline_resolved`]
    /// does. `None` when their bounds are current.
    pub fn inline_resolved_art(&self, art: &Arc<Node>) -> Option<Arc<Node>> {
        let bounds = self.inline_bounds();
        let mut art = art.clone();
        resolve_tree(&mut art, &|name| bounds.bounds(name), &mut |_| {}, &mut vec![], &mut ChangedMasks::default()).then_some(art)
    }

    /// Fill in the art bounds of `t`'s inline graphics ([`Self::inline_art_bounds`]); returns
    /// whether any changed (the text's cached layout is then cleared).
    pub fn resolve_text_inline(&self, t: &mut TextObject) -> bool {
        let bounds = self.inline_bounds();
        resolve_runs(t, &|name| bounds.bounds(name))
    }

    /// Fill in the art bounds of the inline graphics in `runs` ([`Self::inline_art_bounds`]), such
    /// as copied type read from JSON, which holds none; returns whether any changed.
    pub fn resolve_runs_inline(&self, runs: &mut [TextRun]) -> bool {
        let bounds = self.inline_bounds();
        fill_bounds(runs, &|name| bounds.bounds(name))
    }

    /// Resolve the inline graphics of every text object in the document (after opening a document
    /// or changing its symbols), without laying the type out again: see
    /// [`Self::resolve_inline_art_with`].
    pub fn resolve_inline_art(&mut self) -> Vec<NodeId> {
        self.resolve_inline_art_with(&mut |_| {})
    }

    /// Resolve the inline graphics of every text object in the document: in the layers, the art
    /// of symbols, graph designs and pattern tiles, and the opacity masks and live objects in
    /// them. Each text whose inline graphics changed has its cached layout cleared and is passed
    /// to `layout` to be laid out again. The symbols are resolved first, each after the symbols its
    /// inline graphics and symbol instances show, so a symbol's art is measured with its type, and
    /// the type in the art of the symbols its instances show, already laid out; a
    /// symbol that shows itself inline ([`Self::inline_art_bounds`]) is shown as an empty slot.
    /// Objects in the layers that share an opacity mask share the resolved one, and so do those in the
    /// other art. Returns the ids of the texts in the layers that changed, those in a shared mask once.
    pub fn resolve_inline_art_with(&mut self, layout: &mut dyn FnMut(&mut TextObject)) -> Vec<NodeId> {
        self.resolve_inline_art_since(None, layout).changed
    }

    /// [`Self::resolve_inline_art_with`], given `last`: a document an earlier pass left resolved,
    /// with the bounds that pass measured ([`InlinePass::measured`]). When this document has the
    /// same symbols, graph designs, pattern tiles and foreign data (`unknown`, which holds the
    /// symbols' natural sizes and 9-slice guides) as `last`, and each symbol name measured then
    /// still measures the same, the type in the layer trees that are the same nodes as `last`'s
    /// already has these bounds: only the other layer trees are checked, in the same order, and
    /// the document and the ids returned are those of the full pass. Otherwise, or without `last`,
    /// the full pass runs. The bounds come from the symbols as they are, and sizes kept from another
    /// document ([`Self::keep_inline_sizes_of`]) are dropped.
    pub fn resolve_inline_art_since(&mut self, last: Option<(&Document, &InlineMeasured)>, layout: &mut dyn FnMut(&mut TextObject)) -> InlinePass {
        self.kept_inline_sizes = KeptInlineSizes::default();
        if let Some((last, kept)) = last
            && self.same_inline_inputs(last, kept)
        {
            let measured = Measured(RefCell::new(kept.0.clone()));
            let mut changed = vec![];
            let bounds = |n: &str| measured.get(n, || self.inline_art_bounds(n));
            let layers = resolve_kids(Some(&last.layers), &self.layers, &bounds, layout, &mut changed, &mut ChangedMasks::default());
            for (i, layer) in layers {
                self.layers[i] = layer;
            }
            return InlinePass { changed, measured: InlineMeasured(measured.0.into_inner()), partial: true };
        }
        let mut out = vec![];
        let mut unused = vec![];
        let graph = InlineGraph::of(self);
        let measured = Measured::default();
        // Apart from those of the layers, whose texts are all listed in `out`.
        let mut masks = ChangedMasks::default();
        self.resolve_symbols_in(&graph, &measured, layout, &mut masks);
        let mut layer_masks = ChangedMasks::default();
        for i in 0..self.layers.len() {
            let mut layer = self.layers[i].clone();
            if resolve_tree(&mut layer, &|n| measured.get(n, || graph.bounds(self, n)), layout, &mut out, &mut layer_masks) {
                self.layers[i] = layer;
            }
        }
        for i in 0..self.graph_designs.len() {
            let mut art = self.graph_designs[i].art.clone();
            if resolve_tree(&mut art, &|n| measured.get(n, || graph.bounds(self, n)), layout, &mut unused, &mut masks) {
                self.graph_designs[i].art = art;
            }
        }
        for i in 0..self.patterns.len() {
            for j in 0..self.patterns[i].art.len() {
                let mut art = self.patterns[i].art[j].clone();
                if resolve_tree(&mut art, &|n| measured.get(n, || graph.bounds(self, n)), layout, &mut unused, &mut masks) {
                    self.patterns[i].art[j] = art;
                }
            }
        }
        InlinePass { changed: out, measured: InlineMeasured(measured.0.into_inner()), partial: false }
    }

    /// The first part of [`Self::resolve_inline_art_with`], for a caller that only measures symbols:
    /// resolve the inline graphics of the type in the art of the symbols alone, each symbol
    /// after the ones its art depends on. The type in the layers, graph designs and pattern tiles
    /// stays as it is.
    pub fn resolve_symbols_inline_art_with(&mut self, layout: &mut dyn FnMut(&mut TextObject)) {
        self.resolve_symbols_in(&InlineGraph::of(self), &Measured::default(), layout, &mut ChangedMasks::default());
    }

    /// Resolve the inline graphics of the type in `art`, trees that can be outside the document (their
    /// opacity masks included), against this document's symbols, each measured once for all of them.
    /// Each text whose inline graphics changed is passed to `layout`, as in
    /// [`Self::resolve_inline_art_with`].
    pub fn resolve_trees_inline_art_with(&self, art: &mut [Arc<Node>], layout: &mut dyn FnMut(&mut TextObject)) {
        let bounds = self.inline_bounds();
        let mut masks = ChangedMasks::default();
        for n in art {
            bounds.resolve_tree_with(n, layout, &mut masks);
        }
    }

    /// Resolve the type in the art of the symbols in the order of `graph`, this document's, adding
    /// the bounds measured to `measured` and the opacity masks changed to `masks`.
    fn resolve_symbols_in(&mut self, graph: &InlineGraph, measured: &Measured, layout: &mut dyn FnMut(&mut TextObject), masks: &mut ChangedMasks) {
        for &i in &graph.order {
            let mut art = self.symbols[i].art.clone();
            if resolve_tree(&mut art, &|n| measured.get(n, || graph.bounds(self, n)), layout, &mut vec![], masks) {
                self.symbols[i].art = art;
            }
        }
    }

    /// Whether the type in this document's layer trees that are the same nodes as `last`'s already
    /// has the bounds a full pass would give it (see [`Self::resolve_inline_art_since`]).
    fn same_inline_inputs(&self, last: &Document, kept: &InlineMeasured) -> bool {
        self.symbols.len() == last.symbols.len()
            && self.symbols.iter().zip(&last.symbols).all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.art, &b.art))
            && self.graph_designs.len() == last.graph_designs.len()
            && self.graph_designs.iter().zip(&last.graph_designs).all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.art, &b.art))
            && self.patterns.len() == last.patterns.len()
            && self
                .patterns
                .iter()
                .zip(&last.patterns)
                .all(|(a, b)| a.name == b.name && a.art.len() == b.art.len() && a.art.iter().zip(&b.art).all(|(x, y)| Arc::ptr_eq(x, y)))
            && crate::Shared::ptr_eq(&self.unknown, &last.unknown)
            && kept.0.iter().all(|(name, b)| self.inline_art_bounds(name) == *b)
    }
}

/// Inline symbol bounds for a read-only pass. The document borrow keeps the validated symbol graph
/// and each name's measurement current for the lifetime of the pass.
pub struct InlineBounds<'a> {
    doc: &'a Document,
    cycles: OnceCell<Cycles>,
    measured: Measured,
    /// What [`Self::measure_within`] has measured of the art that the inline graphics show.
    shared: RefCell<SharedArt>,
    /// The same for the documents whose sizes the inline graphics keep.
    kept_shared: RefCell<SharedOfSources>,
}

impl InlineBounds<'_> {
    /// Resolve inline graphics in one tree, sharing this pass's symbol measurements. `masks` is for all
    /// the trees resolved with these bounds and the same `layout`.
    pub fn resolve_tree_with(&self, art: &mut Arc<Node>, layout: &mut dyn FnMut(&mut TextObject), masks: &mut ChangedMasks) {
        resolve_tree(art, &|name| self.bounds(name), layout, &mut vec![], masks);
    }

    /// Measure the named symbol for inline placement using its own placement budget.
    /// Return `None` if the symbol is cyclic or has no usable bounds.
    pub fn bounds(&self, name: &str) -> Option<Rect> {
        self.measured.get(name, || {
            if let Some(kept) = self.doc.kept_inline_sizes.get(name) {
                return kept.bounds();
            }
            self.doc.inline_art_bounds_in(name, self.cycles.get_or_init(|| self.doc.inline_cycles()))
        })
    }

    /// Measures the inline graphics of `t` that [`Self::resolve`] has yet to measure, copying at most
    /// `room` objects of symbol art to do it. Returns how many objects that took, with those read to
    /// find how deep symbols nest, or `None` when it takes more. The bounds that needed more are
    /// not kept. The art that several graphics show is read, measured and counted once, except art
    /// that holds instances of symbols with 9-slice guides. The check for symbols that show
    /// themselves, which is made once while the symbols stay as they are and reads all of them, is
    /// not counted.
    pub fn measure_within(&self, t: &TextObject, room: u64) -> Option<u64> {
        let mut spent = 0;
        for name in t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|a| a.symbol.as_str()) {
            if self.measured.0.borrow().contains_key(name) {
                continue;
            }
            let left = room - spent;
            if let Some(kept) = self.doc.kept_inline_sizes.get(name) {
                spent += kept.measure_within(left, &self.kept_shared)?;
                continue;
            }
            let (cyclic, names) = self.cycles.get_or_init(|| self.doc.inline_cycles());
            if cyclic.contains(name) {
                continue;
            }
            let boxes = self.doc.symbol_boxes().with_names(names).with_shared(self.shared.take()).copying_at_most(left);
            let bounds = self.doc.symbol_art_bounds_in(name, &boxes);
            let taken = boxes.spent_of(left);
            self.shared.replace(boxes.into_shared());
            spent += taken?;
            self.measured.0.borrow_mut().insert(name.to_owned(), bounds);
        }
        Some(spent)
    }

    /// Borrow `t` if its inline bounds are current. Otherwise return a resolved copy.
    pub fn resolve<'t>(&self, t: &'t TextObject) -> Cow<'t, TextObject> {
        let bounds = |name: &str| self.bounds(name);
        if !stale_by(t, &bounds) {
            return Cow::Borrowed(t);
        }
        let mut t = t.clone();
        resolve_runs(&mut t, &bounds);
        Cow::Owned(t)
    }
}

/// What a pass of [`Document::resolve_inline_art_since`] did.
#[derive(Debug)]
pub struct InlinePass {
    /// The ids of the texts in the layers that changed, in the order the full pass finds them.
    pub changed: Vec<NodeId>,
    /// The bounds the pass gave the inline graphics of each symbol name, for the next pass.
    pub measured: InlineMeasured,
    /// Whether only the layer trees that differ from the last resolved document's were checked.
    pub partial: bool,
}

/// The art bounds a pass of [`Document::resolve_inline_art_since`] gave the inline graphics of each
/// symbol name it was asked for. A pass that checks only some layer trees keeps the names the
/// pass before it measured, so the names of all the type in the document stay listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InlineMeasured(HashMap<String, Option<Rect>>);

/// Whether `t` has inline graphics whose bounds differ from what `bounds` gives their symbols.
fn stale_by(t: &TextObject, bounds: &dyn Fn(&str) -> Option<Rect>) -> bool {
    t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|a| a.bounds != bounds(&a.symbol))
}

/// Gives `t`'s inline graphics the bounds `bounds` gives their symbols; returns whether any changed
/// (the text's cached layout is then cleared).
fn resolve_runs(t: &mut TextObject, bounds: &dyn Fn(&str) -> Option<Rect>) -> bool {
    let changed = fill_bounds(&mut t.runs, bounds);
    if changed {
        t.cached_bounds = None;
        t.cached_baselines.clear();
        t.cached_ink = None;
        t.cached_fit = None;
    }
    changed
}

/// Gives the inline graphics in `runs` the bounds `bounds` gives their symbols; returns whether any
/// changed.
fn fill_bounds(runs: &mut [TextRun], bounds: &dyn Fn(&str) -> Option<Rect>) -> bool {
    let mut changed = false;
    for a in runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
        let b = bounds(&a.symbol);
        if a.bounds != b {
            a.bounds = b;
            changed = true;
        }
    }
    changed
}

/// Resolves the inline graphics of the type in tree `n` (opacity mask art included) with
/// `bounds`, passing each text that changed to `layout` and adding its id to `changed`; returns
/// whether the tree changed. Each node is visited once, and only the nodes on the way to changed
/// type are copied. An opacity mask that objects share is resolved once in all the trees that take the
/// same `masks`, and the objects share the result.
fn resolve_tree(
    n: &mut Arc<Node>,
    bounds: &dyn Fn(&str) -> Option<Rect>,
    layout: &mut dyn FnMut(&mut TextObject),
    changed: &mut Vec<NodeId>,
    masks: &mut ChangedMasks,
) -> bool {
    resolve_since(None, n, bounds, layout, changed, masks)
}

/// [`resolve_tree`], given `old`: the node `n` was before an edit, in a document whose type was
/// resolved with the same `bounds`. The opacity mask art and children of `n` that are the same
/// nodes as `old`'s are skipped: their type already has these bounds. Without `old`, every node
/// of the tree is visited.
fn resolve_since(
    old: Option<&Node>,
    n: &mut Arc<Node>,
    bounds: &dyn Fn(&str) -> Option<Rect>,
    layout: &mut dyn FnMut(&mut TextObject),
    changed: &mut Vec<NodeId>,
    masks: &mut ChangedMasks,
) -> bool {
    #[cfg(test)]
    tests::VISITS.with(|v| v.set(v.get() + 1));
    let mut copied = false;
    if matches!(&n.kind, NodeKind::Text(t) if stale_by(t, bounds)) {
        let node = Arc::make_mut(n);
        if let NodeKind::Text(t) = &mut node.kind
            && resolve_runs(t, bounds)
        {
            layout(t);
            changed.push(node.id);
        }
        copied = true;
    }
    let old_mask = old.and_then(|o| o.extras().mask.as_deref()).map(|m| &m.art);
    let mask = n.extras().mask.as_deref().and_then(|m| {
        if old_mask.is_some_and(|o| Arc::ptr_eq(o, &m.art)) {
            return None;
        }
        let old_art = old_mask.filter(|o| o.id == m.art.id).map(|o| &**o);
        masks.changed(&m.art, |art, masks| {
            let mut art = art.clone();
            resolve_since(old_art, &mut art, bounds, layout, changed, masks).then_some(art)
        })
    });
    let old_kids = old.map(|o| o.children().map_or(&[][..], Vec::as_slice));
    let kids = resolve_kids(old_kids, n.children().map_or(&[][..], Vec::as_slice), bounds, layout, changed, masks);
    if mask.is_none() && kids.is_empty() {
        return copied;
    }
    let node = Arc::make_mut(n);
    if let Some(art) = mask
        && let Some(m) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut())
    {
        m.art = art;
    }
    if let Some(ch) = node.children_mut() {
        for (i, c) in kids {
            ch[i] = c;
        }
    }
    true
}

/// Resolves the trees `kids` as [`resolve_since`] does, each with the node of `old` (the same list
/// before an edit) that has its id, found at the same position or else by id, and skips those that
/// are the same nodes as theirs. Without `old`, every tree is visited. Returns the position and new
/// node of each tree that changed.
fn resolve_kids(
    old: Option<&[Arc<Node>]>,
    kids: &[Arc<Node>],
    bounds: &dyn Fn(&str) -> Option<Rect>,
    layout: &mut dyn FnMut(&mut TextObject),
    changed: &mut Vec<NodeId>,
    masks: &mut ChangedMasks,
) -> Vec<(usize, Arc<Node>)> {
    let mut out = vec![];
    for (i, c, o) in crate::changed_nodes(old.unwrap_or_default(), kids) {
        let mut c = c.clone();
        if resolve_since(o.map(|o| &**o), &mut c, bounds, layout, changed, masks) {
            out.push((i, c));
        }
    }
    out
}

/// Art bounds measured once per name. A pass that updates the document visits each symbol's
/// dependencies first ([`InlineGraph::order`]) to keep these measurements current.
#[derive(Default)]
struct Measured(RefCell<HashMap<String, Option<Rect>>>);

impl Measured {
    /// The bounds kept for `name`, or `measure`'s, kept for later.
    fn get(&self, name: &str, measure: impl FnOnce() -> Option<Rect>) -> Option<Rect> {
        if let Some(&b) = self.0.borrow().get(name) {
            return b;
        }
        let b = measure();
        self.0.borrow_mut().insert(name.to_owned(), b);
        b
    }
}

/// The names of the symbols the inline graphics in tree `n` show (opacity mask art included).
fn inline_symbols(n: &Node) -> Vec<String> {
    fn collect(n: &Node, out: &mut Vec<String>) {
        if let NodeKind::Text(t) = &n.kind {
            out.extend(t.runs.iter().filter_map(|r| r.inline.as_ref().map(|a| a.symbol.clone())));
        }
        if let Some(m) = n.extras().mask.as_deref() {
            collect(&m.art, out);
        }
        for c in n.children().into_iter().flatten() {
            collect(c, out);
        }
    }
    let mut out = vec![];
    collect(n, &mut out);
    out
}

/// The symbols of a document as their sizes depend on each other: a symbol's art depends on the
/// symbols its type shows inline, and on the symbols its instances show when those instances are
/// measured by their symbols' art ([`crate::SymbolBoxes`]).
struct InlineGraph {
    /// Every symbol index, each after the symbols its art depends on (except along a cycle).
    order: Vec<usize>,
    /// The names of the symbols that reach themselves through inline graphics. Instances alone make
    /// no cycle: an instance of a symbol that holds an instance of itself is measured by the
    /// 20 × 20 square, so every cycle passes through an inline graphic.
    cyclic: HashSet<String>,
    /// Each symbol name → the index of the first symbol of that name, which stay the same while
    /// [`Document::resolve_inline_art_with`] changes the symbols' art.
    names: Arc<SymbolNames>,
}

impl InlineGraph {
    /// The graph of `d`'s symbols: each symbol's art is walked once, and, when the art of any
    /// symbol holds an inline graphic, measured once with the art boxes of the symbols its
    /// instances show measured once in all ([`SymbolBoxes::consulted`]: an instance that does not
    /// size the art, such as one a clipping path hides, adds nothing). The order and cycles are
    /// found in time linear in the symbols and their inline references and instances (Tarjan's
    /// strongly connected components, without recursion).
    fn of(d: &Document) -> Self {
        let names = Arc::new(d.symbol_names());
        let boxes = d.symbol_boxes().quick().with_names(&names);
        let inline: Vec<Vec<String>> = d.symbols.iter().map(|s| inline_symbols(&s.art)).collect();
        // Without inline graphics in symbol art, no symbol's type depends on another symbol.
        let any_inline = inline.iter().any(|v| !v.is_empty());
        let edges: Vec<Vec<usize>> = d
            .symbols
            .iter()
            .zip(inline)
            .map(|(s, inline)| {
                let measured = if any_inline {
                    boxes.consulted(|| {
                        art_extent(&s.art, &boxes);
                    })
                } else {
                    HashSet::new()
                };
                let shows = inline.into_iter().chain(measured);
                let mut e: Vec<usize> = shows.filter_map(|n| names.get(n.as_str()).copied()).collect();
                e.sort_unstable();
                e.dedup();
                e
            })
            .collect();
        let (order, cyclic) = components(&edges);
        let cyclic = order.iter().filter(|&&i| cyclic[i]).map(|&i| d.symbols[i].name.clone()).collect();
        Self { order, cyclic, names }
    }

    /// [`Document::inline_art_bounds`] with the cycles found in this graph, for `d` with the
    /// symbols' names and order the graph was made with.
    fn bounds(&self, d: &Document, name: &str) -> Option<Rect> {
        if self.cyclic.contains(name) { None } else { d.symbol_art_bounds_in(name, &d.symbol_boxes().with_names(&self.names)) }
    }
}

/// The inline graphics of a copy of a document that keep the bounds the document gives them
/// ([`Document::keep_inline_sizes_of`]), by the name of the symbol they show in the copy.
#[derive(Clone, Default)]
pub(crate) struct KeptInlineSizes(Arc<HashMap<String, Arc<KeptInlineSize>>>);

impl KeptInlineSizes {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether both hold the same allocation.
    pub(crate) fn is_shared_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn get(&self, name: &str) -> Option<&Arc<KeptInlineSize>> {
        self.0.get(name)
    }
}

/// How output lays type out, not document content: two documents are equal whatever sizes they keep.
impl PartialEq for KeptInlineSizes {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for KeptInlineSizes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeptInlineSizes")
    }
}

/// The document that inline graphics keep their bounds from, with what [`Document::inline_cycles`]
/// gives for it, found once for all its symbols.
struct KeptSource {
    doc: Document,
    cycles: OnceLock<Cycles>,
}

/// The art measured of each [`KeptSource`], by its address, which stays the same while a document
/// that keeps sizes of it is borrowed.
type SharedOfSources = HashMap<usize, SharedArt>;

/// The bounds that inline graphics of symbol `symbol` take in the document of `source`, measured when
/// first asked for.
struct KeptInlineSize {
    source: Arc<KeptSource>,
    symbol: String,
    bounds: OnceLock<Option<Rect>>,
}

impl KeptInlineSize {
    fn bounds(&self) -> Option<Rect> {
        *self.bounds.get_or_init(|| {
            let KeptSource { doc, cycles } = &*self.source;
            match doc.kept_inline_sizes.get(&self.symbol) {
                Some(kept) => kept.bounds(),
                None => doc.inline_art_bounds_in(&self.symbol, cycles.get_or_init(|| doc.inline_cycles())),
            }
        })
    }

    /// Measure [`Self::bounds`], copying at most `room` objects of symbol art to do it. Returns how
    /// many that took, 0 once they are measured, or `None` when it takes more. The art that several
    /// sizes of a document need is measured once and kept in `shared`.
    fn measure_within(&self, room: u64, shared: &RefCell<SharedOfSources>) -> Option<u64> {
        if self.bounds.get().is_some() {
            return Some(0);
        }
        let KeptSource { doc, cycles } = &*self.source;
        if let Some(kept) = doc.kept_inline_sizes.get(&self.symbol) {
            return kept.measure_within(room, shared);
        }
        let (cyclic, names) = cycles.get_or_init(|| doc.inline_cycles());
        if cyclic.contains(&self.symbol) {
            return Some(0);
        }
        let source = Arc::as_ptr(&self.source).addr();
        let known = shared.borrow_mut().remove(&source).unwrap_or_default();
        let boxes = doc.symbol_boxes().with_names(names).with_shared(known).copying_at_most(room);
        let bounds = doc.symbol_art_bounds_in(&self.symbol, &boxes);
        let spent = boxes.spent_of(room);
        shared.borrow_mut().insert(source, boxes.into_shared());
        let spent = spent?;
        self.bounds.get_or_init(|| bounds);
        Some(spent)
    }
}

/// The bounds that a document gives its inline graphics, for the copies of its symbols
/// ([`Document::keep_inline_size`]). The document is copied for the first symbol.
pub(crate) struct InlineSizes<'a> {
    doc: &'a Document,
    source: OnceCell<Arc<KeptSource>>,
}

impl<'a> InlineSizes<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        InlineSizes { doc, source: OnceCell::new() }
    }

    /// The bounds of the inline graphics of `symbol`.
    fn of(&self, symbol: &str) -> Arc<KeptInlineSize> {
        if let Some(kept) = self.doc.kept_inline_sizes.get(symbol) {
            return kept.clone();
        }
        let source = self.source.get_or_init(|| Arc::new(KeptSource { doc: self.doc.clone(), cycles: OnceLock::new() }));
        Arc::new(KeptInlineSize { source: source.clone(), symbol: symbol.to_owned(), bounds: OnceLock::new() })
    }
}

/// The symbols [`Document::inline_cycles`] last found, with the name of each symbol and a weak
/// pointer to its art. While a weak pointer to an art's allocation is held, nothing else can be at
/// that address, and the art can't be changed in place (`Arc::get_mut` refuses it and
/// `Arc::make_mut` moves it), so any edit inside a symbol's art, and any symbol added, removed,
/// renamed or replaced, gives symbols the cache does not match. Clones of a document share it.
#[derive(Default)]
pub(crate) struct InlineCycles(RwLock<Option<Arc<Found>>>);

/// The names of the symbols on a cycle, and each symbol name → the index of the first symbol of that
/// name.
type Cycles = (Arc<HashSet<String>>, Arc<SymbolNames>);

/// The name and art of each symbol the cycles were found in, and what was found.
type Found = (Vec<(String, Weak<Node>)>, Cycles);

impl InlineCycles {
    /// The cached names, when they were found in `symbols`.
    fn get(&self, symbols: &[Symbol]) -> Option<Cycles> {
        let g = self.0.read().ok()?;
        let (from, found) = &**g.as_ref()?;
        let same = from.len() == symbols.len()
            && from.iter().zip(symbols).all(|((name, art), s)| {
                #[cfg(any(test, feature = "symbol-read-count"))]
                crate::symbols::SYMBOLS_READ.with(|c| c.set(c.get() + 1));
                *name == s.name && std::ptr::eq(art.as_ptr(), Arc::as_ptr(&s.art))
            });
        same.then(|| found.clone())
    }

    /// Keep `found`, found in `symbols`.
    fn set(&self, symbols: &[Symbol], found: &Cycles) {
        if let Ok(mut g) = self.0.write() {
            *g = Some(Arc::new((symbols.iter().map(|s| (s.name.clone(), Arc::downgrade(&s.art))).collect(), found.clone())));
        }
    }
}

impl Clone for InlineCycles {
    fn clone(&self) -> Self {
        InlineCycles(RwLock::new(self.0.read().ok().and_then(|g| g.clone())))
    }
}

/// A cache, not document content: two documents are equal whatever their caches hold.
impl PartialEq for InlineCycles {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for InlineCycles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InlineCycles")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many nodes [`resolve_since`] has visited on this thread.
        pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static CYCLE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn batch_inline_bounds_check_cycles_once() {
        let mut doc = Document::new(100.0, 100.0);
        let art = crate::Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)), crate::Appearance::default_art());
        doc.symbols.push(Symbol { name: "Inline".into(), dynamic: false, art: Arc::new(art) });
        let expected = doc.inline_art_bounds("Inline");
        assert!(expected.is_some());
        CYCLE_CHECKS.set(0);
        assert_eq!(doc.inline_art_bounds_for(["Inline", "Missing", "Inline"]), [expected, None, expected]);
        assert_eq!(CYCLE_CHECKS.get(), 1);
    }

    /// Art that an inline graphic places goes back to symbol space with the box and stroke weight it had,
    /// and a graphic that the type flattens leaves the art where it is.
    #[test]
    fn placed_inline_art_goes_back_to_symbol_space() {
        let doc = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0));
        let art = crate::Node::path(NodeId(900), square, crate::Appearance::default_art());
        let weight = |n: &Node| n.appearance.stroke().unwrap().width;
        let xf = Affine::translate((5.0, 7.0)) * craft_geom::rotate_deg(90.0) * Affine::scale(3.0);
        for (xf, back) in [(xf, true), (Affine::scale_non_uniform(1.0, 0.0), false)] {
            let placement = doc.inline_placement("S", xf);
            assert_eq!(placement.can_take_back(), back);
            let mut placed = art.clone();
            placement.place(&mut placed);
            let there = placed.clone();
            assert_eq!(placement.take_back(&mut placed), back);
            let want = if back { &art } else { &there };
            let (got, expected) = (placed.geometric_bounds().unwrap(), want.geometric_bounds().unwrap());
            assert!((got.x0 - expected.x0).abs() < 1e-9 && (got.y1 - expected.y1).abs() < 1e-9, "{got:?} for {expected:?}");
            assert!((weight(&placed) - weight(want)).abs() < 1e-9);
        }
        let bad_weight = InlinePlacement { xf, stroke_scale: 0.0 };
        assert!(!bad_weight.can_take_back());
        assert!(!bad_weight.take_back(&mut art.clone()));
    }

    /// A symbol added for inline graphics gives them the room of the symbol they showed, whatever the size of
    /// its own art, and its name is new.
    #[test]
    fn a_symbol_added_for_inline_graphics_keeps_their_size() {
        let mut doc = Document::new(100.0, 100.0);
        let square = |id, side| {
            crate::Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), crate::Appearance::default_art())
        };
        for (name, side) in [("S", 10.0), ("S 2", 30.0)] {
            doc.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(square(900, side)) });
        }
        let mut taken = doc.symbols.iter().map(|s| s.name.clone()).collect();
        let name = name_symbol_copy("S", &mut taken);
        assert_eq!((doc.symbols.iter().filter(|s| s.name == name).count(), taken.len()), (0, 3));

        let before = doc.inline_art_bounds("S");
        doc.add_inline_symbol("S", &name, square(901, 50.0));
        assert_eq!(doc.inline_art_bounds(&name), before);
        assert_ne!(doc.symbol_art_bounds(&name), before);
    }

    /// The check for symbols that show themselves reads every symbol, so type without inline graphics
    /// is measured without it, and type with them runs it once for all the type that is measured.
    #[test]
    fn measuring_type_without_inline_graphics_does_not_check_cycles() {
        let mut doc = Document::new(100.0, 100.0);
        let art = crate::Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)), crate::Appearance::default_art());
        doc.symbols.push(Symbol { name: "Inline".into(), dynamic: false, art: Arc::new(art) });
        let plain = TextObject::point(craft_geom::Point::ZERO, "Type", crate::CharStyle::default());
        let mut showing = plain.clone();
        showing.runs.push(TextRun::inline(crate::InlineArt::new("Inline"), crate::CharStyle::default()));
        let bounds = doc.inline_bounds();
        CYCLE_CHECKS.set(0);
        assert_eq!(bounds.measure_within(&plain, 0), Some(0));
        assert_eq!(CYCLE_CHECKS.get(), 0, "no inline graphic to measure");
        assert_eq!(bounds.measure_within(&showing, 100_000), Some(0));
        assert_eq!(bounds.measure_within(&showing, 100_000), Some(0));
        assert_eq!(CYCLE_CHECKS.get(), 1);
        let resolved = bounds.resolve(&showing).runs[1].inline.as_ref().and_then(|a| a.bounds);
        assert!(resolved.is_some());
        assert_eq!(resolved, doc.inline_art_bounds("Inline"));
    }

    /// The art that inline graphics copy to be measured is counted before it is copied: through
    /// instances that scale it, 9-slice guides, and type in the graphic's own art. It is counted once
    /// for each symbol, and nothing is counted for an instance that only moves its art or for a
    /// symbol that shows itself.
    #[test]
    fn measuring_inline_graphics_stops_at_the_room_for_copies() {
        let showing = |symbols: &[&str]| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "Type", crate::CharStyle::default());
            t.runs.extend(symbols.iter().map(|s| TextRun::inline(crate::InlineArt::new(*s), crate::CharStyle::default())));
            t
        };
        let mut doc = Document::new(100.0, 100.0);
        let add = |doc: &mut Document, name: &str, kind: NodeKind| {
            let art = Node::new(doc.alloc_id(), kind);
            doc.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        };
        // 9-slice guides cut a gradient into cells.
        let gradient = crate::color::Paint::Gradient(Box::new(crate::color::GradientPaint::new(crate::color::Gradient::default())));
        let shaded = crate::Appearance::basic(gradient, crate::color::Paint::None, 0.0);
        let square = Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)), shaded));
        let guide = Arc::new(Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 0.0, angle: 0.0, artboard: None }));
        add(&mut doc, "Bulk", NodeKind::Group { children: vec![square.clone(); 100], clip: false });
        add(&mut doc, "Guides", NodeKind::Group { children: [vec![guide; 99], vec![square]].concat(), clip: false });
        add(&mut doc, "Scaled guides", NodeKind::SymbolInstance { symbol: "Guides".into(), xf: Affine::scale(2.0) });
        let bulk = |xf| NodeKind::SymbolInstance { symbol: "Bulk".into(), xf };
        add(&mut doc, "Scaled strokes", bulk(Affine::IDENTITY));
        for s in doc.symbols.iter_mut().filter(|s| s.name == "Scaled strokes") {
            Arc::make_mut(&mut s.art).scale_art_strokes(2.0);
        }
        add(&mut doc, "Moved", bulk(Affine::translate((5.0, 0.0))));
        add(&mut doc, "Moved again", bulk(Affine::translate((0.0, 5.0))));
        add(&mut doc, "Scaled", bulk(Affine::scale(2.0)));
        add(&mut doc, "Nested", NodeKind::Text(Box::new(showing(&["Scaled"]))));
        add(&mut doc, "Nested strokes", NodeKind::Text(Box::new(showing(&["Scaled strokes"]))));
        add(&mut doc, "Painted", bulk(Affine::scale(2.0)));
        for s in doc.symbols.iter_mut().filter(|s| s.name == "Painted") {
            let fill = crate::color::Paint::solid(crate::color::Color::BLACK);
            Arc::make_mut(&mut s.art).extras_mut().symbol_overrides =
                vec![crate::SymbolOverride { path: vec![3], fill: Some(fill), ..Default::default() }];
        }
        add(&mut doc, "Nested paint", NodeKind::Text(Box::new(showing(&["Painted"]))));
        add(&mut doc, "Loop", NodeKind::Text(Box::new(showing(&["Loop"]))));
        doc.resolve_inline_art();
        let spent = |doc: &Document, symbols: &[&str]| doc.inline_bounds().measure_within(&showing(symbols), 100_000).unwrap();
        assert_eq!(spent(&doc, &["Bulk"]), 0);
        assert_eq!(spent(&doc, &["Loop", "Missing"]), 0);
        let (moved, scaled) = (spent(&doc, &["Moved"]), spent(&doc, &["Scaled"]));
        // Each symbol's group holds 100 objects, and ruler guides count as the others do.
        for name in ["Scaled", "Scaled strokes", "Scaled guides"] {
            let copied = spent(&doc, &[name]);
            assert!(copied >= moved + 101, "{name}: {copied} when moving the art takes {moved}");
        }
        let strokes = spent(&doc, &["Scaled strokes"]);
        assert!(strokes >= moved + 202, "the art is copied to scale its strokes and again to place it: {strokes}");
        assert_eq!(spent(&doc, &["Scaled", "Scaled"]), scaled);
        assert_eq!(spent(&doc, &["Moved", "Moved again"]), moved, "the art that both show is counted once");
        // A kept size stays measured, so each check takes a copy that has measured none.
        let keeping = || {
            let mut kept = doc.clone();
            kept.keep_inline_sizes_of(&doc);
            kept
        };
        assert_eq!(spent(&keeping(), &["Moved", "Moved again"]), moved, "also for the sizes that a copy keeps");
        // A graphic that needs more than the room leaves the art measured before it to the next ones, and its
        // own art is measured again.
        assert!(moved > 0, "the art of an instance that moves it is read");
        for (what, d) in [("the document", &doc), ("a copy that keeps the sizes", &keeping())] {
            let bounds = d.inline_bounds();
            assert_eq!(bounds.measure_within(&showing(&["Moved"]), 100_000), Some(moved), "{what}");
            assert_eq!(bounds.measure_within(&showing(&["Scaled"]), 1), None, "{what}");
            assert_eq!(bounds.measure_within(&showing(&["Moved again"]), 0), Some(0), "{what}");
            let scaled = showing(&["Scaled"]);
            assert!(bounds.measure_within(&scaled, 100_000).is_some_and(|spent| spent >= 101), "{what}");
            assert_eq!(bounds.resolve(&scaled).runs[1].inline.as_ref().and_then(|a| a.bounds), doc.inline_art_bounds("Scaled"), "{what}");
        }
        let boxes_for = |symbols: &[&str]| {
            let before = crate::art_boxes_measured();
            spent(&doc, symbols);
            crate::art_boxes_measured() - before
        };
        assert_eq!(boxes_for(&["Moved", "Moved again"]), boxes_for(&["Moved"]), "and measured once");
        // The instance and the 101 objects it shows are read once and copied once, and the root of
        // the art it shows once more.
        let nested = spent(&doc, &["Nested"]);
        assert!(nested >= 205, "the graphic in the graphic's type is copied: {nested}");
        let nested_strokes = spent(&doc, &["Nested strokes"]);
        assert!(nested_strokes >= nested + 100, "all of its art is copied to scale its strokes: {nested_strokes}");
        let nested_paint = spent(&doc, &["Nested paint"]);
        assert!(nested_paint > nested && nested_paint < nested + 100, "only the painted object is copied again: {nested_paint}");
        let bounds = doc.inline_bounds();
        assert_eq!(bounds.measure_within(&showing(&["Scaled"]), scaled - 1), None);
        assert_eq!(bounds.measure_within(&showing(&["Scaled"]), scaled), Some(scaled));
        assert_eq!(bounds.measure_within(&showing(&["Scaled"]), 0), Some(0), "the bounds are kept");
        let resolved = bounds.resolve(&showing(&["Scaled"])).runs[1].inline.as_ref().and_then(|a| a.bounds);
        assert_eq!(resolved, doc.inline_art_bounds("Scaled"));
        doc.set_symbol_nine_slice("Bulk", Some(crate::SymbolNineSlice::default()));
        let most = doc.symbol_slice_map("Bulk", Affine::scale(2.0)).unwrap().most_placed(&doc.symbols[0].art, &doc);
        assert!(most > 101, "the guides cut the art into more pieces: {most}");
        let sliced = spent(&doc, &["Scaled"]);
        assert!(sliced >= moved + most, "{sliced} for {most} pieces");
        // Past the room, the instances still to be measured do not go through the art they show.
        let instance = Arc::new(Node::new(doc.alloc_id(), bulk(Affine::scale(2.0))));
        add(&mut doc, "Many", NodeKind::Group { children: vec![instance; 100], clip: false });
        let room = 3 * most;
        let boxes = doc.symbol_boxes().copying_at_most(room);
        doc.symbol_art_bounds_in("Many", &boxes);
        assert_eq!(boxes.spent_of(room), None);
        assert!(boxes.art_measured() < 20, "{} measures of symbol art", boxes.art_measured());
    }

    /// The kept sizes of all the symbols of a document take one cycle check, also when the sizes are
    /// kept through a copy that keeps them itself.
    #[test]
    fn kept_inline_sizes_check_cycles_once() {
        let mut doc = Document::new(100.0, 100.0);
        for name in ["A", "B"] {
            let art = stroked(&mut doc, Rect::new(0.0, 0.0, 10.0, 20.0));
            symbol(&mut doc, name, vec![art]);
        }
        let mut source = doc.clone();
        source.keep_inline_sizes_of(&doc);
        let mut out = Document::new(100.0, 100.0);
        out.keep_inline_sizes_of(&source);

        CYCLE_CHECKS.set(0);
        let bounds = Some(Rect::new(-1.0, -1.0, 11.0, 21.0));
        assert_eq!(out.inline_art_bounds_for(["A", "B"]), [bounds, bounds]);
        assert_eq!(out.inline_art_bounds("A"), bounds);
        assert_eq!(CYCLE_CHECKS.get(), 1);
    }

    /// The nodes visited since the last call.
    fn visits() -> usize {
        VISITS.with(|v| v.replace(0))
    }

    /// A copy of `d` resolved by the full pass, and the ids that pass returns.
    fn fully_resolved(d: &Document) -> (Document, Vec<NodeId>) {
        let mut full = d.clone();
        let ids = full.resolve_inline_art_with(&mut |_| {});
        (full, ids)
    }

    /// The children of the layer at `i`, for an edit.
    fn layer_kids(d: &mut Document, i: usize) -> &mut Vec<Arc<Node>> {
        match Arc::make_mut(&mut d.layers[i]).children_mut() {
            Some(kids) => kids,
            None => panic!("layer {i} is a group"),
        }
    }

    /// 50 groups of 20 squares, symbol `S`, type showing `S` in the first group, and type showing
    /// `S` in the opacity mask of the second.
    fn many_groups() -> Document {
        let mut d = Document::new(500.0, 500.0);
        let square = stroked(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
        symbol(&mut d, "S", vec![square]);
        for _ in 0..50 {
            let kids = (0..20).map(|_| stroked(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0))).collect();
            let group = Node::group(d.alloc_id(), kids);
            d.layers.push(Arc::new(group));
        }
        let t = showing(&mut d, "S");
        layer_kids(&mut d, 0).push(t);
        let masked = showing(&mut d, "S");
        Arc::make_mut(&mut d.layers[1]).extras_mut().mask = Some(Box::new(crate::OpacityMask::new((*masked).clone(), true)));
        d
    }

    #[test]
    fn a_pass_after_an_edit_checks_only_the_trees_the_edit_changed() {
        let mut d = many_groups();
        let first = d.resolve_inline_art_since(None, &mut |_| {});
        assert!(!first.partial);
        assert_eq!(first.changed.len(), 2);
        let last = d.clone();
        visits();
        let _ = fully_resolved(&d);
        let full_visits = visits();
        // The edit moves a square in the 31st group, adds type showing S to the 41st, and gives the
        // second group's opacity mask new type: its 20 squares stay the same nodes.
        let moved = stroked(&mut d, Rect::new(1.0, 1.0, 6.0, 6.0));
        layer_kids(&mut d, 30)[5] = moved;
        let added = showing(&mut d, "S");
        layer_kids(&mut d, 40).push(added.clone());
        let mask_type = showing(&mut d, "S");
        if let Some(m) = Arc::make_mut(&mut d.layers[1]).extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            m.art = mask_type.clone();
        }
        let (want, ids) = fully_resolved(&d);
        assert_eq!(ids, [mask_type.id, added.id]);
        visits();
        let pass = d.resolve_inline_art_since(Some((&last, &first.measured)), &mut |_| {});
        let partial_visits = visits();
        assert!(pass.partial);
        assert_eq!(pass.changed, ids);
        assert_eq!(d, want);
        // The three changed groups, the mask's new type, the moved square and the added type.
        assert_eq!(partial_visits, 6);
        assert!(full_visits > 1000, "{full_visits}");
        assert_eq!(pass.measured, first.measured);
    }

    #[test]
    fn changed_symbols_or_symbol_sizes_take_the_full_pass() {
        let mut d = many_groups();
        let mut pass = d.resolve_inline_art_since(None, &mut |_| {});
        // A natural size for S, its art unchanged.
        let last = d.clone();
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "S": [40.0, 20.0] }));
        let (want, ids) = fully_resolved(&d);
        assert_eq!(ids.len(), 2);
        pass = d.resolve_inline_art_since(Some((&last, &pass.measured)), &mut |_| {});
        assert!(!pass.partial);
        assert_eq!((&d, &pass.changed), (&want, &ids));
        // New art for S.
        let last = d.clone();
        let bigger = stroked(&mut d, Rect::new(0.0, 0.0, 30.0, 30.0));
        d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), vec![bigger]));
        let (want, ids) = fully_resolved(&d);
        assert_eq!(ids.len(), 2);
        pass = d.resolve_inline_art_since(Some((&last, &pass.measured)), &mut |_| {});
        assert!(!pass.partial);
        assert_eq!((&d, &pass.changed), (&want, &ids));
        // A measurement that no longer holds, with the same symbols and foreign data.
        let last = d.clone();
        let stale = InlineMeasured(HashMap::from([("S".to_owned(), Some(Rect::new(0.0, 0.0, 1.0, 1.0)))]));
        pass = d.resolve_inline_art_since(Some((&last, &stale)), &mut |_| {});
        assert!(!pass.partial);
        assert!(pass.changed.is_empty());
    }

    /// The position of each node in `order`.
    fn positions(order: &[usize]) -> Vec<usize> {
        let mut at = vec![0; order.len()];
        for (p, &i) in order.iter().enumerate() {
            at[i] = p;
        }
        at
    }

    #[test]
    fn components_put_dependencies_first_and_find_every_cycle_member() {
        // 0 → 1 → 2 → 0 is a cycle, and 3, reached from 1, joins it through 2.
        // 4 depends on 0 and is on no cycle; 5 shows itself.
        let edges = vec![vec![1], vec![2, 3], vec![0], vec![2], vec![0], vec![5]];
        let (order, cyclic) = components(&edges);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [0, 1, 2, 3, 4, 5]);
        assert_eq!(cyclic, [true, true, true, true, false, true]);
        let at = positions(&order);
        assert!(at[4] > at[0], "{order:?}");
        // A chain: each node after the one it depends on.
        let (order, cyclic) = components(&[vec![], vec![0], vec![1]]);
        assert_eq!(order, [0, 1, 2]);
        assert!(cyclic.iter().all(|c| !c));
    }

    /// Type at the bottom of 2,000 nested groups is checked once, not once for each group above it,
    /// and only the groups on the way to it are copied.
    #[test]
    fn resolving_deeply_nested_type_visits_each_node_once() {
        use craft_geom::Point;
        use std::cell::Cell;

        let mut t = TextObject::point(Point::ZERO, "Type", crate::CharStyle::default());
        t.runs.push(crate::TextRun::new("", crate::CharStyle::default()));
        t.runs[1].inline = Some(crate::InlineArt { symbol: "S".into(), scale: 1.0, baseline_shift: 0.0, bounds: None });
        let depth = 2_000;
        let mut tree = Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        for i in 1..=depth {
            let side = Arc::new(Node::group(NodeId(depth + i), vec![]));
            tree = Arc::new(Node::group(NodeId(i), vec![side, tree]));
        }
        let before = tree.clone();
        let asked = Cell::new(0);
        let r = Rect::new(0.0, 0.0, 10.0, 20.0);
        let bounds = |_: &str| {
            asked.set(asked.get() + 1);
            Some(r)
        };
        let (mut laid_out, mut changed) = (0, vec![]);
        assert!(resolve_tree(&mut tree, &bounds, &mut |_| laid_out += 1, &mut changed, &mut ChangedMasks::default()));
        assert!(asked.get() <= 2, "bounds asked {} times for one inline graphic", asked.get());
        assert_eq!(laid_out, 1);
        assert_eq!(changed, [NodeId(0)]);
        // The bottom of the new tree holds the resolved type; the side groups are shared.
        let (mut new, mut old) = (&tree, &before);
        while let (Some(n), Some(o)) = (new.children(), old.children()) {
            assert!(Arc::ptr_eq(&n[0], &o[0]));
            (new, old) = (&n[1], &o[1]);
        }
        let NodeKind::Text(t) = &new.kind else { panic!("the type is at the bottom") };
        assert_eq!(t.runs[1].inline.as_ref().and_then(|a| a.bounds), Some(r));
        // Nothing left to change: the tree is kept and the type is checked once.
        asked.set(0);
        let kept = tree.clone();
        assert!(!resolve_tree(&mut tree, &bounds, &mut |_| laid_out += 1, &mut changed, &mut ChangedMasks::default()));
        assert!(Arc::ptr_eq(&tree, &kept));
        assert_eq!(asked.get(), 1);
    }

    /// Type in an opacity mask that objects share is laid out once for the layers and once for the other
    /// art, the objects share the result, and its id is listed once.
    #[test]
    fn a_shared_opacity_mask_is_resolved_once_for_the_objects_that_share_it() {
        let mut d = Document::new(100.0, 100.0);
        let art = stroked(&mut d, Rect::new(0.0, 0.0, 10.0, 20.0));
        symbol(&mut d, "S", vec![art]);
        let text = showing(&mut d, "S");
        let nested = crate::OpacityMask::new(Node::clone(&text), true);
        let holders = (0..2).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(nested.clone()))))).collect();
        let mask = crate::OpacityMask::new(Node::group(d.alloc_id(), holders), true);
        let mut masked = |n: usize| -> Vec<Arc<Node>> {
            (0..n).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))))).collect()
        };
        let (in_layer, in_tile) = (masked(3), masked(2));
        *layer_kids(&mut d, 0) = in_layer;
        d.patterns.push(crate::PatternDef::new("Marks", in_tile));
        let last = d.clone();

        let mut laid_out = 0;
        let pass = d.resolve_inline_art_since(None, &mut |_| laid_out += 1);
        assert_eq!((laid_out, pass.changed), (2, vec![text.id]));
        let art_of = |n: &Arc<Node>| n.extras().mask.as_deref().unwrap().art.clone();
        let size = d.symbol_art_bounds("S");
        assert!(size.is_some());
        for (objects, count) in [(d.layers[0].children().unwrap(), 3), (&d.patterns[0].art, 2)] {
            assert_eq!(objects.len(), count);
            let first = art_of(&objects[0]);
            assert!(!Arc::ptr_eq(&first, &mask.art));
            assert_eq!(objects.iter().filter(|n| Arc::ptr_eq(&art_of(n), &first)).count(), count);
            let inner: Vec<_> = first.children().unwrap().iter().map(art_of).collect();
            assert!(Arc::ptr_eq(&inner[0], &inner[1]), "the mask inside it stays shared");
            let NodeKind::Text(t) = &inner[0].kind else { panic!("the type is the art of the mask inside") };
            assert_eq!(t.runs[1].inline.as_ref().unwrap().bounds, size);
        }

        // A pass that checks only the trees an edit changed.
        let mut edited = d.clone();
        edited.layers.clone_from(&last.layers);
        let partial = edited.resolve_inline_art_since(Some((&d, &pass.measured)), &mut |_| {});
        assert_eq!((partial.partial, partial.changed), (true, vec![text.id]));
        let objects = edited.layers[0].children().unwrap();
        assert_eq!(objects.iter().filter(|n| Arc::ptr_eq(&art_of(n), &art_of(&objects[0]))).count(), 3);
    }

    #[test]
    fn a_symbol_is_measured_once_in_a_pass() {
        let measured = Measured::default();
        let count = std::cell::Cell::new(0);
        let measure = |b: Option<Rect>| {
            count.set(count.get() + 1);
            b
        };
        let r = Some(Rect::new(0.0, 0.0, 1.0, 1.0));
        for _ in 0..3 {
            assert_eq!(measured.get("A", || measure(r)), r);
            assert_eq!(measured.get("Missing", || measure(None)), None);
        }
        assert_eq!(count.get(), 2);
    }

    /// A rectangle `r` filled black, with a 2 pt black stroke.
    fn stroked(d: &mut Document, r: Rect) -> Arc<Node> {
        use vectorcraft_color::{Color, Paint};
        let look = crate::Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0);
        Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), look))
    }

    fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Arc<Node> {
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
    }

    /// Symbol `name` holding `art` in a group.
    fn symbol(d: &mut Document, name: &str, art: Vec<Arc<Node>>) {
        let group = Node::group(d.alloc_id(), art);
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(group) });
    }

    #[test]
    fn a_symbol_nested_in_symbol_art_is_measured_by_its_own_art() {
        // `Far` is a rectangle from (200, 100) to (240, 130) with a 2 pt stroke, far from the
        // 20 × 20 square around the origin.
        let mut d = Document::new(500.0, 500.0);
        let far = stroked(&mut d, Rect::new(200.0, 100.0, 240.0, 130.0));
        symbol(&mut d, "Far", vec![far]);
        let moved = instance(&mut d, "Far", Affine::translate((-100.0, 0.0)));
        symbol(&mut d, "Moved", vec![moved.clone()]);
        let scaled = instance(&mut d, "Far", Affine::scale(2.0));
        symbol(&mut d, "Scaled", vec![scaled]);
        symbol(&mut d, "Sized", vec![moved]);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Sized": [40.0, 20.0] }));
        assert_eq!(d.symbol_art_bounds("Far"), Some(Rect::new(199.0, 99.0, 241.0, 131.0)));
        // The stroke paints 1 pt around the moved rectangle.
        assert_eq!(d.symbol_art_bounds("Moved"), Some(Rect::new(99.0, 99.0, 141.0, 131.0)));
        // Scaled 2 times, the stroke keeps its weight.
        assert_eq!(d.symbol_art_bounds("Scaled"), Some(Rect::new(399.0, 199.0, 481.0, 261.0)));
        // At its natural size, 40 × 20 for the 20 × 20 square: 2 times across.
        assert_eq!(d.symbol_art_bounds("Sized"), Some(Rect::new(198.0, 99.0, 282.0, 131.0)));
        assert_eq!(d.inline_art_bounds("Moved"), d.symbol_art_bounds("Moved"));
    }

    #[test]
    fn nested_instances_without_art_of_their_own_are_measured_by_the_square() {
        let mut d = Document::new(500.0, 500.0);
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        // An instance of a missing symbol and one of a symbol with no art, beside a rectangle.
        symbol(&mut d, "Empty", vec![]);
        let pieces = vec![stroked(&mut d, r), instance(&mut d, "Nowhere", Affine::translate((100.0, 0.0)))];
        symbol(&mut d, "Missing", pieces);
        let pieces = vec![stroked(&mut d, r), instance(&mut d, "Empty", Affine::translate((100.0, 0.0)))];
        symbol(&mut d, "Holds empty", pieces);
        let with_square = Some(Rect::new(-1.0, -10.0, 110.0, 11.0));
        assert_eq!(d.symbol_art_bounds("Empty"), None);
        assert_eq!(d.symbol_art_bounds("Missing"), with_square);
        assert_eq!(d.symbol_art_bounds("Holds empty"), with_square);
        // A symbol that holds an instance of itself: the instance is measured by the square, and
        // an inline graphic of it is not an empty slot.
        let pieces = vec![stroked(&mut d, r), instance(&mut d, "Loop", Affine::translate((100.0, 0.0)))];
        symbol(&mut d, "Loop", pieces);
        assert_eq!(d.symbol_art_bounds("Loop"), with_square);
        assert_eq!(d.inline_art_bounds("Loop"), with_square);
        // A chain of 40 symbols, each holding a rectangle and an instance of the next one 1 pt to
        // the right: symbols nest 39 deep in Link 0's art, past the limit of 32, so its instance of
        // Link 1 is measured by the square.
        for i in 0..40 {
            let unit = stroked(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0));
            let next = instance(&mut d, &format!("Link {}", i + 1), Affine::translate((1.0, 0.0)));
            symbol(&mut d, &format!("Link {i}"), if i < 39 { vec![unit, next] } else { vec![unit] });
        }
        assert_eq!(d.symbol_art_bounds("Link 0"), Some(Rect::new(-9.0, -10.0, 11.0, 10.0)));
        // Link 8's art nests 31 deep: measured by the art of the links after it.
        assert_eq!(d.symbol_art_bounds("Link 8"), Some(Rect::new(-1.0, -1.0, 33.0, 2.0)));
    }

    /// Type showing the symbol named `symbol` inline.
    fn showing(d: &mut Document, symbol: &str) -> Arc<Node> {
        let style = crate::CharStyle::default();
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Type", style.clone());
        t.runs.push(crate::TextRun::new("", style));
        t.runs[1].inline = Some(crate::InlineArt { symbol: symbol.into(), scale: 1.0, baseline_shift: 0.0, bounds: None });
        Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))
    }

    /// A copy for output keeps the size of each inline graphic when its symbols get other art, and so
    /// does a symbol copied under another name. Resolving the type measures the symbols as they are.
    #[test]
    fn output_copies_keep_the_sizes_of_inline_graphics() {
        let mut doc = Document::new(100.0, 100.0);
        let art = stroked(&mut doc, Rect::new(0.0, 0.0, 10.0, 20.0));
        symbol(&mut doc, "S", vec![art]);
        let text = showing(&mut doc, "S");
        let id = text.id;
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, (*text).clone()).unwrap();
        doc.resolve_inline_art();
        let room = Some(Rect::new(-1.0, -1.0, 11.0, 21.0));

        let mut out = doc.clone();
        out.keep_inline_sizes_of(&doc);
        out.symbols[0].art = stroked(&mut out, Rect::new(-50.0, 0.0, 50.0, 20.0));
        let source = out.clone();
        out.copy_symbol_placement(&source, "S", "S copy");
        out.symbols.push(Symbol { name: "S copy".into(), ..source.symbols[0].clone() });
        let wide = Some(Rect::new(-51.0, -1.0, 51.0, 21.0));
        assert_eq!(out.symbol_art_bounds("S"), wide);
        assert_eq!(out.inline_art_bounds_for(["S", "S copy", "Missing"]), [room, room, None]);
        assert_eq!(out.inline_art_bounds("S copy"), room);
        let NodeKind::Text(t) = &out.node(id).unwrap().kind else { panic!("the type is in the copy") };
        assert!(matches!(out.inline_resolved(t), Cow::Borrowed(_)), "the type keeps its layout");

        assert_eq!(out.resolve_inline_art(), [id]);
        assert_eq!(out.inline_art_bounds_for(["S", "S copy"]), [wide, wide]);
    }

    /// Measuring the inline graphics of type within a limit gives them the sizes they keep, in a copy
    /// of a copy too, counts the art of the document whose sizes they are, and counts it once.
    #[test]
    fn measuring_within_a_limit_gives_inline_graphics_the_sizes_they_keep() {
        let mut doc = Document::new(100.0, 100.0);
        let art = stroked(&mut doc, Rect::new(0.0, 0.0, 10.0, 20.0));
        symbol(&mut doc, "Mark", vec![art]);
        let scaled = instance(&mut doc, "Mark", Affine::scale(2.0));
        symbol(&mut doc, "S", vec![scaled]);
        let text = showing(&mut doc, "S");
        let NodeKind::Text(t) = &text.kind else { panic!("type") };
        let own = doc.inline_art_bounds("S").unwrap();
        let taken = doc.inline_bounds().measure_within(t, 100_000).unwrap();
        assert!(taken > 0, "a scaled instance copies its art");

        for copied_again in [false, true] {
            let mut out = doc.clone();
            out.keep_inline_sizes_of(&doc);
            out.symbols[1].art = stroked(&mut out, Rect::new(-50.0, 0.0, 50.0, 20.0));
            if copied_again {
                let mut again = Document::new(100.0, 100.0);
                again.keep_inline_sizes_of(&out);
                again.symbols = out.symbols.clone();
                out = again;
            }
            let bounds = out.inline_bounds();
            assert_eq!(bounds.measure_within(t, taken - 1), None);
            assert_eq!(bounds.measure_within(t, taken), Some(taken));
            assert_eq!(bounds.measure_within(t, 0), Some(0));
            assert_eq!(bounds.resolve(t).runs.iter().find_map(|r| r.inline.as_ref()).unwrap().bounds, Some(own));
            assert_ne!(out.symbol_art_bounds("S"), Some(own));
        }
    }

    #[test]
    fn only_instances_that_size_a_symbols_art_make_it_depend_on_their_symbol() {
        // B's type shows A inline. A's art is a clip group: a clipping rectangle, then an instance
        // of B that the rectangle clips, so A's size does not depend on B's.
        let mut d = Document::new(500.0, 500.0);
        let text = showing(&mut d, "A");
        symbol(&mut d, "B", vec![text]);
        let clip = stroked(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
        let inner = instance(&mut d, "B", Affine::IDENTITY);
        let group = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, inner.clone()], clip: true }));
        symbol(&mut d, "A", vec![group]);
        assert_eq!(d.inline_art_bounds("A"), Some(Rect::new(-1.0, -1.0, 11.0, 11.0)));
        // Without the clip, A's size depends on B's and B's on A's: both are empty slots.
        let art = Arc::new(Node::group(d.alloc_id(), vec![inner]));
        if let Some(a) = d.symbols.iter_mut().find(|s| s.name == "A") {
            a.art = art;
        }
        assert_eq!(d.inline_art_bounds("A"), None);
        assert_eq!(d.inline_art_bounds("B"), None);
    }

    #[test]
    fn components_handle_a_long_chain_without_recursion() {
        let n = 200_000;
        let edges: Vec<Vec<usize>> = (0..n).map(|i| if i + 1 < n { vec![i + 1] } else { vec![] }).collect();
        let (order, cyclic) = components(&edges);
        assert_eq!(order.first(), Some(&(n - 1)));
        assert_eq!(order.last(), Some(&0));
        assert!(cyclic.iter().all(|c| !c));
    }
}
