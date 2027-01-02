//! The art of a document that a plot leaves out, by the reason why.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{PathData, bez::has_length};
use kurbo::PathSeg;
use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::node::ClipPaint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Symbol, split_clipping_path};

use super::{MAX_NEST, PlacedBoxes, adds_plot_art, paints, plots_nothing, top_stroke};

/// Why art of a document is not in its plot. Guides, template layers and images without line art of
/// their own are left out of these notes. Symbols, live objects and placed files each count as one
/// object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Art that would plot lies off the plotted region and off every artboard. For a plot without
    /// lines: off the plotted region.
    pub off: bool,
    /// Art is hidden, at 0% opacity or on a non-printing layer.
    pub hidden: bool,
    /// A path or type has no fill or stroke that paints.
    pub unpainted: bool,
}

impl LeftOut {
    /// What the layers of `doc`, a document as it is drawn ([`Document::with_open_fills_hidden`]),
    /// hold that no plot of it draws, wherever the plotted region lies.
    pub(super) fn in_layers(doc: &Document) -> Self {
        let (mut found, brushes) = (Self::default(), BrushLookup::default());
        for l in &doc.layers {
            found.look(doc, &brushes, l, false);
        }
        found
    }

    /// Look at `n` and the objects in it. `painted`: a group or layer around it has fills, strokes or
    /// effects of its own, which can paint it. Clipping paths and the source art of Shaper groups are
    /// not looked at.
    fn look(&mut self, doc: &Document, brushes: &BrushLookup, n: &Node, painted: bool) {
        if (self.hidden && self.unpainted) || n.is_guide() || n.is_template() {
            return;
        }
        if !n.visible || n.opacity <= 0.0 || matches!(n.kind, NodeKind::Layer { printable: false, .. }) {
            self.hidden = self.hidden || holds_art(doc, n);
            return;
        }
        match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                let painted = painted || has_own_look(doc, brushes, n);
                members(n).for_each(|c| self.look(doc, brushes, c, painted));
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) if !painted && !self.unpainted => {
                let paints = matches!(n.kind, NodeKind::Text(_)) || path_draws(doc, brushes, n);
                self.unpainted = holds_art(doc, n) && (!paints || plots_nothing(doc, brushes, n));
            }
            _ => {}
        }
    }
}

/// Whether `n` has a fill or stroke of its own that paints, or a visible effect that can draw lines.
fn has_own_look(doc: &Document, brushes: &BrushLookup, n: &Node) -> bool {
    paints(doc, brushes, n) || has_line_effect(n)
}

/// Whether `n` has a visible effect of its own other than raster effects, which draw no lines.
fn has_line_effect(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && !vectorcraft_effects::is_raster(&e.id))
}

/// Whether path or compound path `n` has something that draws its lines or adds others: a fill or stroke
/// that paints, a live-effect plug-in that paints, a colored fill that Document Setup left off, Crop Marks
/// or the dots of a Vector Halftone. Its other effects draw nothing without one of these.
fn path_draws(doc: &Document, brushes: &BrushLookup, n: &Node) -> bool {
    paints(doc, brushes, n) || vectorcraft_effects::has_painted_effects(n) || n.appearance.lost_colored_fill() || adds_plot_art(doc, n)
}

/// The members of group or layer `n` without its clipping path and without the source art of a Shaper
/// group, its first member, which draws nothing.
pub(super) fn members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let skipped = n.clipping_path_index().or_else(|| n.extras().shaper.is_some().then_some(0));
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != skipped).map(|(_, c)| c)
}

/// Does `n` hold art that can count toward an omission?
fn holds_art(doc: &Document, n: &Node) -> bool {
    if n.is_guide() || n.is_template() {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => members(n).any(|c| holds_art(doc, c)),
        NodeKind::Path { path, .. } => path_has_length(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(path_has_length),
        NodeKind::Text(t) => !t.plain_text().trim().is_empty(),
        NodeKind::Image(_) => adds_plot_art(doc, n),
        _ => true,
    }
}

fn path_has_length(path: &PathData) -> bool {
    path.subpaths.iter().any(|s| (0..s.segment_count()).any(|i| has_length(&PathSeg::Cubic(s.segment(i)))))
}

/// Would a plot draw some of `n` if it lay on the plotted region? A placed file counts as drawn, whatever
/// it holds, except one with too many objects to be drawn, which draws nothing wherever it lies. `nest`:
/// how many symbols are around `n`. `seen`: what the search of the whole plot has found so far, and can
/// still copy.
pub(super) fn draws(doc: &Document, brushes: &BrushLookup, n: &Node, nest: u32, seen: &SeenSymbols) -> bool {
    n.visible && shown_draws(doc, brushes, n, nest, seen)
}

/// How many objects of symbol art one plot copies to see what instances with changes of their own draw.
/// An instance whose art goes past that counts as drawing nothing. It is VectorCraft's own limit.
pub(super) const MAX_INSTANCE_COPIES: usize = if cfg!(test) { 1_000 } else { 100_000 };

/// The symbol art that the search of one plot, all of one document, has looked at and can still copy.
pub(super) struct SeenSymbols {
    /// How many more objects of symbol art can be copied.
    pub(super) left: Cell<usize>,
    /// The objects in the art of each symbol counted so far, by its name.
    pub(super) sizes: RefCell<HashMap<String, usize>>,
    /// What the art of each symbol draws in an instance without changes of its own, by its name.
    plain: RefCell<HashMap<String, PlainLook>>,
    /// The symbols whose art is being looked at. In its own art, a symbol draws nothing.
    active: RefCell<HashSet<String>>,
    /// The symbols found to draw nothing while one that is still looked at counted as drawing nothing, each
    /// with what was known of it before.
    unsettled: RefCell<Vec<(String, Option<Nothing>)>>,
    /// Did the current look leave out an instance because too little was left to copy its art?
    cut: Cell<bool>,
    /// Did the current look leave out an instance because the art of its symbol is being looked at?
    inside: Cell<bool>,
    /// The placed files of the document. `None` in a search that takes them all to fit in a plot.
    files: Option<Rc<PlacedBoxes>>,
}

/// What looks at the art of one symbol found, by how many symbols were around the instance. A deeper look
/// can stop at [`MAX_NEST`] before the art that draws.
#[derive(Clone, Copy, Default)]
struct PlainLook {
    /// The most symbols around an instance that draws something.
    draws_to: Option<u32>,
    /// Where an instance draws nothing.
    nothing: Option<Nothing>,
    /// How many times the art was looked at.
    looks: u8,
}

/// The last look at the art of a symbol that found nothing it draws.
#[derive(Clone, Copy)]
struct Nothing {
    /// How many symbols were around the instance. With more of them it draws nothing either.
    nest: u32,
    /// How much was left to copy when the look left out an instance for it. With another amount left it can
    /// leave out other instances, and find some that draw. `usize::MAX` when it left out none.
    left: usize,
    /// Does this depend on a symbol that is still looked at ([`SeenSymbols::unsettled`])?
    open: bool,
}

/// How many times the art of one symbol is looked at because less is left to copy, or because of the symbols
/// it holds in a circle. After that, what the last look found counts.
const MAX_LOOKS: u8 = 8;

impl SeenSymbols {
    pub(super) fn new(left: usize) -> Self {
        Self {
            left: Cell::new(left),
            sizes: RefCell::default(),
            plain: RefCell::default(),
            active: RefCell::default(),
            unsettled: RefCell::default(),
            cut: Cell::new(false),
            inside: Cell::new(false),
            files: None,
        }
    }

    /// The same search, in which the files of `files` that have too many objects to be drawn draw nothing.
    pub(super) fn with_files(self, files: Rc<PlacedBoxes>) -> Self {
        Self { files: Some(files), ..self }
    }

    /// Does `n` show nothing but placed files with too many objects to be drawn
    /// ([`PlacedBoxes::only_oversized`])?
    fn only_oversized(&self, doc: &Document, n: &Node) -> bool {
        self.files.as_ref().is_some_and(|files| files.only_oversized(&doc.symbol_boxes().quick(), n))
    }

    /// Take a copy of the art of `s` from what is left. `false`, with nothing taken, when it is larger.
    fn take(&self, s: &Symbol) -> bool {
        let known = self.sizes.borrow().get(&s.name).copied();
        let size = known.unwrap_or_else(|| {
            let size = s.art.count_with_masks().max(1);
            self.sizes.borrow_mut().insert(s.name.clone(), size);
            size
        });
        let left = self.left.get().checked_sub(size);
        left.inspect(|left| self.left.set(*left)).is_some()
    }

    /// Does the art of `symbol` draw something as instance `n`, `nest` symbols deep, shows it? Instances
    /// with changes of their own can each draw other art, so each is looked at.
    fn instance_draws(&self, doc: &Document, brushes: &BrushLookup, n: &Node, symbol: &str, nest: u32) -> bool {
        let extras = n.extras();
        if extras.symbol_overrides.is_empty() && extras.repeater_color.is_none() && vectorcraft_brush::stain(n).is_none() {
            return self.plain_draws(doc, brushes, symbol, nest);
        }
        let Some(s) = doc.symbol(symbol) else { return false };
        if self.left.get() == 0 || !self.take(s) {
            self.cut.set(true);
            return false;
        }
        shown_draws(doc, brushes, &vectorcraft_brush::instance_art(&s.art, n), nest + 1, self)
    }

    /// [`Self::instance_draws`] of an instance without changes of its own. The art is looked at again only
    /// where the looks so far do not tell what it draws `nest` symbols deep.
    fn plain_draws(&self, doc: &Document, brushes: &BrushLookup, symbol: &str, nest: u32) -> bool {
        let known = self.plain.borrow().get(symbol).copied().unwrap_or_default();
        if known.draws_to.is_some_and(|deepest| nest <= deepest) {
            return true;
        }
        let left = self.left.get();
        let holds = |found: &Nothing| {
            found.nest <= nest && (found.left == usize::MAX || found.left == left || (known.looks >= MAX_LOOKS && left < found.left))
        };
        if let Some(found) = known.nothing.filter(holds) {
            self.cut.set(self.cut.get() || found.left != usize::MAX);
            self.inside.set(self.inside.get() || found.open);
            return false;
        }
        if !self.active.borrow_mut().insert(symbol.to_string()) {
            self.inside.set(true);
            return false;
        }
        let unsettled = self.unsettled.borrow().len();
        let inside_before = self.inside.replace(false);
        let (draws, cut) = self.watched(|| doc.symbol(symbol).is_some_and(|s| shown_draws(doc, brushes, &s.art, nest + 1, self)));
        let inside = self.inside.replace(inside_before || self.inside.get());
        self.active.borrow_mut().remove(symbol);
        let look = if draws {
            PlainLook { draws_to: Some(nest), ..known }
        } else {
            if inside {
                self.unsettled.borrow_mut().push((symbol.to_string(), known.nothing));
            }
            PlainLook { nothing: Some(Nothing { nest, left: if cut { left } else { usize::MAX }, open: inside }), ..known }
        };
        self.plain.borrow_mut().insert(symbol.to_string(), PlainLook { looks: known.looks.saturating_add(1), ..look });
        self.settle(draws, unsettled);
        draws
    }

    /// Runs `look` and tells what it found and whether it left out an instance because too little was left to
    /// copy its art.
    pub(super) fn watched(&self, look: impl FnOnce() -> bool) -> (bool, bool) {
        let before = self.cut.replace(false);
        let found = look();
        let cut = self.cut.get();
        self.cut.set(before || cut);
        (found, cut)
    }

    /// Settle [`Self::unsettled`] from place `from` on after a look at the art of a symbol. When it `draws`,
    /// the symbols in its art can draw too where it is in theirs, so what the look found of them goes. When
    /// it draws nothing and no other symbol is looked at, all that was found holds.
    fn settle(&self, draws: bool, from: usize) {
        let mut plain = self.plain.borrow_mut();
        let mut unsettled = self.unsettled.borrow_mut();
        if draws {
            for (symbol, before) in unsettled.drain(from..).rev() {
                if let Some(look) = plain.get_mut(&symbol) {
                    if look.looks < MAX_LOOKS {
                        look.nothing = before;
                    } else if let Some(found) = &mut look.nothing {
                        found.open = false;
                    }
                }
            }
        } else if self.active.borrow().is_empty() {
            for (symbol, _) in unsettled.drain(..) {
                if let Some(found) = plain.get_mut(&symbol).and_then(|look| look.nothing.as_mut()) {
                    found.open = false;
                }
            }
        }
    }
}

/// Whether symbol instance `n` has a stroke of its own that paints, or a visible effect that can draw lines.
/// Its fill and the effects of that fill do not count: a fill only stains the symbol's art.
fn instance_has_own_look(doc: &Document, brushes: &BrushLookup, n: &Node) -> bool {
    top_stroke(doc, brushes, n).is_some() || has_line_effect(n)
}

/// [`draws`] of `n` as if it were visible, as the root of a symbol's art is in every instance.
fn shown_draws(doc: &Document, brushes: &BrushLookup, n: &Node, nest: u32, seen: &SeenSymbols) -> bool {
    if n.is_guide() || n.is_template() || plots_nothing(doc, brushes, n) {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            (has_own_look(doc, brushes, n) && holds_art(doc, n) && !seen.only_oversized(doc, n)) || contents_draw(doc, brushes, n, nest, seen)
        }
        NodeKind::SymbolInstance { symbol, .. } => {
            (instance_has_own_look(doc, brushes, n) && !seen.only_oversized(doc, n))
                || (nest < MAX_NEST && seen.instance_draws(doc, brushes, n, symbol, nest))
        }
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            !seen.only_oversized(doc, n) && (has_own_look(doc, brushes, n) || live_draws(doc, brushes, n, nest, seen))
        }
        NodeKind::Image(_) => true,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => holds_art(doc, n) && path_draws(doc, brushes, n),
        NodeKind::Text(_) => holds_art(doc, n) || n.type_path_shape().is_some_and(|frame| paints(doc, brushes, &frame)),
        _ => holds_art(doc, n) && !seen.only_oversized(doc, n),
    }
}

/// Would a plot draw some of the members of layer or group `n`? A clipping path counts by the parts of it
/// that paint ([`Node::clip_paint`]).
fn contents_draw(doc: &Document, brushes: &BrushLookup, n: &Node, nest: u32, seen: &SeenSymbols) -> bool {
    let Some(children) = n.children() else { return false };
    let drawn = |c: &Node| draws(doc, brushes, c, nest, seen);
    let Some((clip, mut rest)) = n.clips().then(|| split_clipping_path(children)).flatten() else {
        return children.iter().any(|c| drawn(c));
    };
    if rest.any(|c| drawn(c)) {
        return true;
    }
    let ClipPaint { background, fill, stroke } = clip.clip_paint();
    [background, fill, stroke].iter().flatten().any(drawn)
}

/// Would a plot draw some of the art that live object `n` makes from the objects in it? The boundary of
/// a Repeater draws nothing. `nest` does not count `n`: an envelope makes the art of the envelopes in it
/// together with its own.
fn live_draws(doc: &Document, brushes: &BrushLookup, n: &Node, nest: u32, seen: &SeenSymbols) -> bool {
    let drawn = |sources: &[Arc<Node>]| sources.iter().any(|c| draws(doc, brushes, c, nest, seen));
    match &n.kind {
        NodeKind::Repeat(r) => {
            let sources = r.drawn_art(Some(doc));
            drawn(&sources) || (r.samples_colors() && sources.iter().any(|c| hidden_paint_can_show(c)))
        }
        NodeKind::Blend { children, .. } => drawn(children) || children.iter().any(|c| hidden_paint_can_show(c)),
        _ => n.children().is_some_and(|c| drawn(c)),
    }
}

/// Could `n` show paint in a blend step or in a copy that takes a sampled color? Count hidden or
/// transparent art and assume a symbol instance has paint without checking its art.
/// A painted key counts even if the blend's steps draw nothing. Compound path members share one look.
fn hidden_paint_can_show(n: &Node) -> bool {
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    !n.visible
        || n.opacity <= 0.0
        || matches!(n.kind, NodeKind::SymbolInstance { .. })
        || holds_paint(n)
        || (!compound && n.children().into_iter().flatten().any(|c| hidden_paint_can_show(c)))
}

/// Has a fill or stroke of `n`, or of its characters or type path, a paint? A gradient mesh has one at each
/// point.
fn holds_paint(n: &Node) -> bool {
    let painted = |a: &Appearance| a.items.iter().any(|i| !i.paint().is_none());
    painted(&n.appearance)
        || match &n.kind {
            NodeKind::Text(t) => {
                t.runs.iter().any(|r| !r.style.fill.is_none() || !r.style.stroke.is_none()) || t.type_path_appearance().is_some_and(painted)
            }
            NodeKind::Mesh(_) => true,
            _ => false,
        }
}

/// `nodes` with the envelopes in them that distort appearance bending each stroked path along its own
/// line, as they do with [`vectorcraft_doc::live::EnvelopeOptions::keep_stroke_weight`], instead of
/// the outline of its stroke: a plot draws strokes as their center lines. `None` when nothing changes.
pub(super) fn with_center_lines(nodes: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, n) in nodes.iter().enumerate() {
        let outlines = matches!(&n.kind, NodeKind::Envelope { options, .. } if options.distort_appearance && !options.keep_stroke_weight);
        let members = n.children().and_then(|c| with_center_lines(c));
        if !outlines && members.is_none() {
            continue;
        }
        let mut new = (**n).clone();
        if let NodeKind::Envelope { options, .. } = &mut new.kind {
            options.keep_stroke_weight |= outlines;
        }
        if let (Some(members), Some(held)) = (members, new.children_mut()) {
            *held = members;
        }
        if let Some(slot) = out.get_or_insert_with(|| nodes.to_vec()).get_mut(i) {
            *slot = Arc::new(new);
        }
    }
    out
}

/// `doc` with [`with_center_lines`] in its layers and in the art of its symbols. `None` when nothing
/// changes.
pub(super) fn document_with_center_lines(doc: &Document) -> Option<Document> {
    let layers = with_center_lines(&doc.layers);
    let symbols: Vec<(usize, Arc<Node>)> =
        doc.symbols.iter().enumerate().filter_map(|(i, s)| Some((i, with_center_lines(std::slice::from_ref(&s.art))?.pop()?))).collect();
    if layers.is_none() && symbols.is_empty() {
        return None;
    }
    let mut d = doc.clone();
    if let Some(layers) = layers {
        d.layers = layers;
    }
    for (i, art) in symbols {
        if let Some(s) = d.symbols.get_mut(i) {
            // test-lint: allow lost-symbol-size an envelope that keeps its stroke weight has the same box
            s.art = art;
        }
    }
    Some(d)
}

/// `doc` with an empty mask that hides nothing in place of each opacity mask, in its layers and in the art
/// of its symbols, whose art baking or placing makes ([`makes_art`]). A plot draws no masks, so none of
/// that art counts toward the limits on what its effects make. The objects stay masked, for the warning.
/// `None` when no mask changes.
pub(super) fn document_without_made_masks(doc: &Document) -> Option<Document> {
    let mut makes = HashMap::new();
    let layers = without_made_masks(&doc.layers, &mut makes);
    let symbols: Vec<(usize, Arc<Node>)> =
        doc.symbols.iter().enumerate().filter_map(|(i, s)| Some((i, without_made_masks(std::slice::from_ref(&s.art), &mut makes)?.pop()?))).collect();
    if layers.is_none() && symbols.is_empty() {
        return None;
    }
    let mut d = doc.clone();
    d.keep_inline_sizes_of(doc);
    if let Some(layers) = layers {
        d.layers = layers;
    }
    for (i, art) in symbols {
        if let Some(s) = d.symbols.get_mut(i) {
            s.art = art;
        }
    }
    Some(d)
}

/// [`document_without_made_masks`] for `nodes` and what is in them. `makes` has the answers of
/// [`makes_art`] so far, by the address of the mask's art, which objects can share.
fn without_made_masks(nodes: &[Arc<Node>], makes: &mut HashMap<*const Node, bool>) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, n) in nodes.iter().enumerate() {
        let mask = n.extras().mask.as_deref();
        let made = mask.is_some_and(|m| *makes.entry(Arc::as_ptr(&m.art)).or_insert_with(|| makes_art(&m.art)));
        let members = n.children().and_then(|c| without_made_masks(c, makes));
        if !made && members.is_none() {
            continue;
        }
        let mut new = (**n).clone();
        if made && let Some(mask) = new.extras_if_any().and_then(|e| e.mask.as_mut()) {
            mask.art = Arc::new(Node::group(NodeId(0), vec![]));
            (mask.clip, mask.invert) = (false, false);
        }
        if let (Some(members), Some(held)) = (members, new.children_mut()) {
            *held = members;
        }
        if let Some(slot) = out.get_or_insert_with(|| nodes.to_vec()).get_mut(i) {
            *slot = Arc::new(new);
        }
    }
    out
}

/// Does `art`, the art of an opacity mask, hold live objects, symbol instances, placed files or geometry
/// effects, of an object or of one of its fills and strokes, also in the masks in it?
fn makes_art(art: &Node) -> bool {
    let mut makes = false;
    vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
        let live = matches!(
            n.kind,
            NodeKind::SymbolInstance { .. }
                | NodeKind::Blend { .. }
                | NodeKind::Envelope { .. }
                | NodeKind::Repeat(_)
                | NodeKind::PlacedDocument(_)
                | NodeKind::Intertwine { .. }
        );
        makes = makes
            || live
            || vectorcraft_effects::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|item| vectorcraft_effects::has_geometry(item.effects()));
    });
    makes
}
