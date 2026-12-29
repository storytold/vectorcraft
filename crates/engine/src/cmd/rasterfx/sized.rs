//! Symbols whose art has effects that become images, at the size of each instance.
//!
//! A symbol keeps its art in a small square that each instance scales, but the distances of an
//! effect in it (a shadow's offset, a blur's radius) are the document's and don't scale. An image
//! made in the symbol's own art would scale with the art. Here such an instance becomes one of a
//! symbol of its own whose art is at its real size, moved into place without scaling. Instances of
//! the same size and look share that symbol, and so its images.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::symbol_overrides::{dynamic_art, scales_art_strokes};
use vectorcraft_doc::{Document, Effect, Node, NodeKind, Symbol};
use vectorcraft_render::effects;

use super::super::brushsym::{art_symbols, placed_symbols};
use super::report::FlattenReport;
use super::{is_container, needs_shown};

/// The most objects the art made for instances holds together. Instances past it draw images made at
/// the size of the symbol's art, with a warning.
const MAX_SIZED_OBJECTS: usize = 1 << 20;
/// The most anchors that art holds together, counted apart as one path can hold most of them.
const MAX_SIZED_ANCHORS: usize = 4_000_000;

#[cfg(test)]
thread_local! {
    /// Lower limits on the objects and anchors for tests.
    pub(crate) static ROOM: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((MAX_SIZED_OBJECTS, MAX_SIZED_ANCHORS)) };
}

/// [`MAX_SIZED_OBJECTS`] and [`MAX_SIZED_ANCHORS`].
#[cfg(not(test))]
pub(super) fn room() -> (usize, usize) {
    (MAX_SIZED_OBJECTS, MAX_SIZED_ANCHORS)
}

/// [`ROOM`].
#[cfg(test)]
pub(super) fn room() -> (usize, usize) {
    ROOM.get()
}

/// `doc` with the instances of the symbols whose art has effects that become images for `report`, in
/// that art or in the art of the symbols it places, as instances of art at their size. `None` when
/// there are none. Instances in live objects and in groups that [`measures_members`], and the inline graphics
/// of type, stay as they are. `room` is how many more objects and anchors the art made may hold ([`room`]).
pub(super) fn sized_symbols(doc: &Document, room: &mut (usize, usize), report: &mut FlattenReport) -> Option<Document> {
    let imaged = symbols_with(doc, &|n| needs_shown(n, report.which));
    if imaged.is_empty() {
        return None;
    }
    let anchored = symbols_with(doc, &holds_anchored_paint);
    let holds_guides = symbols_with(doc, &|n| shows_guides(doc, n));
    let rescaled = rescaled_with_guides(doc, &holds_guides);
    let (left, anchors_left) = *room;
    // Type can still show a deleted symbol inline, which draws nothing: no new symbol takes its name.
    let placed = placed_symbols(doc, vec![]);
    let mut names: HashSet<String> = placed.iter().cloned().collect();
    names.extend(doc.symbols.iter().map(|s| s.name.clone()));
    let mut sizing = Sizing {
        out: doc.clone(),
        anchored,
        rescaled,
        measured: measured_symbols(doc, &imaged),
        imaged,
        keeps_sliced: false,
        names,
        clips: report.clips,
        made: HashMap::new(),
        within: vec![],
        left,
        anchors_left,
        cut: false,
    };
    // A turned instance is measured by the turned box of its art, art that is turned already by its own
    // outline: type that shows a symbol with such an instance inline keeps the size it had, and its layout.
    sizing.out.keep_inline_sizes_of(doc);
    let mut changed = false;
    let mut all = |sizing: &mut Sizing, nodes: &[Arc<Node>]| {
        let sized = sizing.nodes(nodes);
        changed |= sized.is_some();
        sized
    };
    if let Some(layers) = all(&mut sizing, &doc.layers) {
        sizing.out.layers = layers;
    }
    for (i, p) in doc.patterns.iter().enumerate() {
        if let Some(art) = all(&mut sizing, &p.art) {
            sizing.out.patterns[i].art = art;
        }
    }
    // What still draws these: instances at the size of the art, inline graphics and live objects.
    // They change once all others are made from the art they had. Those drawn at another scale keep their
    // instances of symbols with 9-slice guides, which apply at the size that they are drawn at.
    let drawn = placed_symbols(&sizing.out, vec![]);
    let mut definitions = vec![];
    let goes_through = |sizing: &Sizing, name: &str| (drawn.contains(name) || in_placed_document(name)) && !sizing.measured.contains(name);
    for (i, s) in doc.symbols.iter().enumerate() {
        if !goes_through(&sizing, &s.name) {
            continue;
        }
        sizing.within.push(s.name.clone());
        // An instance that there was no room for scales the art as well.
        sizing.keeps_sliced = sizing.rescaled.contains(&s.name) || (sizing.cut && holds_guides.contains(&s.name));
        if let Some(art) = all(&mut sizing, std::slice::from_ref(&s.art)).and_then(|art| art.into_iter().next()) {
            definitions.push((i, art));
        }
        sizing.within.pop();
    }
    for (i, art) in definitions {
        sizing.out.symbols[i].art = art;
    }
    // The new art of a definition no longer draws the symbols that it held at another size.
    let undrawn = sizing.undrawn(placed);
    sizing.out.symbols.retain(|s| !undrawn.contains(&s.name));
    report.unsized_symbols |= sizing.cut;
    *room = (sizing.left, sizing.anchors_left);
    for ((symbol, ..), name) in &sizing.made {
        if let Some(name) = name {
            let source = report.sized_from.get(symbol).unwrap_or(symbol).clone();
            report.sized_from.insert(name.clone(), source);
        }
    }
    // What only opacity masks show stays so at another size.
    let of_masks = sizing.made.iter().filter(|((symbol, ..), _)| report.mask_definitions.contains(symbol));
    let of_masks: Vec<String> = of_masks.filter_map(|(_, name)| name.clone()).collect();
    report.mask_definitions.extend(of_masks);
    changed.then_some(sizing.out)
}

/// Whether `n` shows an instance of a symbol of `doc` with 9-slice guides.
fn shows_guides(doc: &Document, n: &Node) -> bool {
    let mut shown = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        shown = shown || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if doc.symbol_nine_slice(symbol).is_some());
    });
    shown
}

/// Those of `holds_guides`, the symbols of `doc` whose art shows 9-slice guides at any depth, that are
/// drawn at another scale than their art's by something other than an instance that gets art at its
/// size: an inline graphic, a blend, a repeat, an envelope, a graphic on a 3D object, a graph design, a
/// brush, a graphic style, a group that [`measures_members`] or an instance that [`keeps_symbol`]. The guides apply at the size that gives.
fn rescaled_with_guides(doc: &Document, holds_guides: &HashSet<String>) -> HashSet<String> {
    /// The symbols that something in `n` other than the instances [`Sizing::node`] goes through draws.
    fn drawn_otherwise(n: &Node, names: &mut Vec<String>) {
        if (!is_container(n) && !matches!(n.kind, NodeKind::SymbolInstance { .. })) || measures_members(n) {
            return art_symbols(n, names);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && keeps_symbol(n)
        {
            names.push(symbol.clone());
        }
        names.extend(effects::graphic_symbols(n));
        if let Some(m) = &n.extras().mask {
            drawn_otherwise(&m.art, names);
        }
        n.children().into_iter().flatten().for_each(|c| drawn_otherwise(c, names));
    }
    if holds_guides.is_empty() {
        return HashSet::new();
    }
    let mut names = vec![];
    let patterns = doc.patterns.iter().flat_map(|p| &p.art);
    doc.layers.iter().chain(patterns).chain(doc.symbols.iter().map(|s| &s.art)).for_each(|n| drawn_otherwise(n, &mut names));
    // Without layers and patterns, what is left draws symbols from brushes, graph designs and styles.
    let mut rest = doc.clone();
    rest.layers.clear();
    rest.patterns.clear();
    rest.pattern_edit = None;
    let drawn = placed_symbols(&rest, names);
    holds_guides.iter().filter(|name| drawn.contains(*name)).cloned().collect()
}

/// Whether instance `n` draws its symbol's own art at any size: its fill or stroke passes effects to the
/// art, which baking places, an effect of its own [`measures`] the art, or a placed document holds it.
fn keeps_symbol(n: &Node) -> bool {
    measures(n) || n.appearance.items.iter().any(|i| !i.effects().is_empty()) || n.extras().mounted_source_xf.is_some()
}

/// Whether `n` has an effect, its own or a fill's or stroke's, that takes the box of its art: a Warp, Convert
/// to Shape or Transform, for example. An instance counts in that box as the square of its symbol placed by
/// its transform, and one that is only moved into place would count as a square of another size.
fn measures(n: &Node) -> bool {
    let measures = |e: &Effect| e.visible && !effects::is_raster(&e.id) && !effects::is_adjustment(&e.id);
    n.appearance.effects.iter().any(measures) || n.appearance.items.iter().any(|i| i.effects().iter().any(measures))
}

/// Whether `n` is a group or layer that [`measures`] the instances in it, which stay as they are.
fn measures_members(n: &Node) -> bool {
    is_container(n) && measures(n)
}

/// The symbols of `doc` whose art an instance that [`measures`] it draws, at any depth, and holds instances
/// of `imaged` symbols, which stay as they are in it.
fn measured_symbols(doc: &Document, imaged: &HashSet<String>) -> HashSet<String> {
    let mut names = vec![];
    let patterns = doc.patterns.iter().flat_map(|p| &p.art);
    for n in doc.layers.iter().chain(patterns).chain(doc.symbols.iter().map(|s| &s.art)) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && measures(n)
            {
                names.push(symbol.clone());
            }
        });
    }
    let (mut seen, mut found) = (HashSet::new(), HashSet::new());
    while let Some(name) = names.pop() {
        if let Some(s) = doc.symbols.iter().find(|s| s.name == name)
            && seen.insert(name)
        {
            let mut held = vec![];
            art_symbols(&s.art, &mut held);
            if held.iter().any(|name| imaged.contains(name)) {
                found.insert(s.name.clone());
            }
            names.append(&mut held);
        }
    }
    found
}

/// The anchors of the paths in `n`, those in its opacity masks included, and the points of its meshes.
fn anchors(n: &Node) -> usize {
    let mut count = 0;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        count += n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>());
        if let NodeKind::Mesh(m) = &n.kind {
            count += m.points.len();
        }
    });
    count
}

/// Whether `n` holds a pattern paint or an opacity mask that doesn't move with its object. Moving the
/// art leaves them in place, so an image of it is right in one place only.
fn holds_anchored_paint(n: &Node) -> bool {
    has_pattern(n)
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && (!m.linked || holds_anchored_paint(&m.art)))
        || n.children().into_iter().flatten().any(|c| holds_anchored_paint(c))
}

/// Whether `n` itself is painted with a pattern, or paints an object of its symbol's art with one.
fn has_pattern(n: &Node) -> bool {
    node_paints(n).chain(override_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }))
}

/// Whether the symbol named `name` is a placed document's, which that document's own art draws.
fn in_placed_document(name: &str) -> bool {
    name.starts_with(vectorcraft_doc::placed_document::RESOURCE_PREFIX)
}

/// The names of the symbols of `doc` whose art `has` something, and of those that place such a
/// symbol.
fn symbols_with(doc: &Document, has: &dyn Fn(&Node) -> bool) -> HashSet<String> {
    fn placed<'a>(n: &'a Node, names: &mut Vec<&'a str>) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            names.push(symbol);
        }
        if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            placed(&m.art, names);
        }
        if is_container(n) {
            n.children().into_iter().flatten().for_each(|c| placed(c, names));
        }
    }
    let mut found: HashSet<String> = doc.symbols.iter().filter(|s| has(&s.art)).map(|s| s.name.clone()).collect();
    if found.is_empty() {
        return found;
    }
    let uses: Vec<(&str, Vec<&str>)> = doc
        .symbols
        .iter()
        .map(|s| {
            let mut names = vec![];
            placed(&s.art, &mut names);
            (s.name.as_str(), names)
        })
        .collect();
    loop {
        let before = found.len();
        for (name, names) in &uses {
            if !found.contains(*name) && names.iter().any(|n| found.contains(*n)) {
                found.insert((*name).to_owned());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// What tells apart the art made for two instances: the symbol, the transform it is placed by,
/// what the instance changes in the art, and [`Sizing::keeps_sliced`].
type Look = (String, [u64; 6], String, bool);

struct Sizing {
    out: Document,
    /// The symbols with effects that become images.
    imaged: HashSet<String>,
    /// The symbols whose images are right in one place only ([`holds_anchored_paint`]).
    anchored: HashSet<String>,
    /// The symbols that [`rescaled_with_guides`] finds.
    rescaled: HashSet<String>,
    /// The symbols that [`measured_symbols`] finds. Their own art stays as it is.
    measured: HashSet<String>,
    /// Whether the art being looked through is drawn at another scale, so that instances of symbols with
    /// 9-slice guides in it stay as they are.
    keeps_sliced: bool,
    /// The names of all symbols, those made here included, and the names of deleted ones that something
    /// still refers to.
    names: HashSet<String>,
    /// Whether the writer clips the cells of 9-slice art ([`FlattenReport::clips`]).
    clips: bool,
    /// The symbols made here, by what their instances look like. `None` when there was no room.
    made: HashMap<Look, Option<String>>,
    /// The symbols whose art is being looked through. An instance of one of them, in art that
    /// holds itself, stays as it is.
    within: Vec<String>,
    /// How many more objects the art made here may hold.
    left: usize,
    /// How many more anchors it may hold.
    anchors_left: usize,
    /// Whether an instance stayed as it was for lack of room.
    cut: bool,
}

impl Sizing {
    /// The symbols that nothing in the document draws ([`placed_symbols`]), among those made here and
    /// those `placed` before: the ones they replace, the base symbol of a replaced variant and what
    /// only the art of these held. Their images would be made, and their resolution reported, for no one.
    /// The symbols of placed documents stay ([`in_placed_document`]).
    fn undrawn(&self, placed: BTreeSet<String>) -> HashSet<String> {
        let drawn = placed_symbols(&self.out, vec![]);
        let names = self.made.values().flatten().cloned().chain(placed);
        names.filter(|name| !drawn.contains(name) && !in_placed_document(name)).collect()
    }

    /// `nodes` with [`Self::node`] applied, `None` when none changes.
    fn nodes(&mut self, nodes: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
        let mut out: Option<Vec<Arc<Node>>> = None;
        for (i, n) in nodes.iter().enumerate() {
            if let Some(sized) = self.node(n) {
                out.get_or_insert_with(|| nodes.to_vec())[i] = Arc::new(sized);
            }
        }
        out
    }

    /// `n` with the instances it is or holds, in its opacity mask too, at their size. `None` when
    /// nothing changes. Hidden objects, template layers and disabled masks are not drawn, and what is in a
    /// group that [`measures_members`] stays as it is.
    fn node(&mut self, n: &Node) -> Option<Node> {
        let hidden = !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. });
        if hidden || measures_members(n) || vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
        let mut out = self.instance(n);
        if is_container(n)
            && let Some(children) = self.nodes(n.children()?)
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut()
        {
            *slot = children;
        }
        if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled)
            && let Some(art) = self.node(&m.art)
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).extras_mut().mask.as_mut()
        {
            slot.art = Arc::new(art);
        }
        out
    }

    /// Instance `n` as an instance of art at its size, with its changes to a dynamic symbol. The
    /// instance keeps its stain, which print plates mix ink by ink. `None` for other objects, for an
    /// instance that already draws the art at its own size, for one whose fill or stroke passes effects
    /// to the art, which baking places, or that has an effect that [`measures`] it, and for one with 9-slice
    /// guides in art drawn at another scale ([`Self::keeps_sliced`]). An instance at its own size of a
    /// symbol that is also drawn at another scale, or [`Self::measured`], gets art of its own, with the instances in it at their size.
    fn instance(&mut self, n: &Node) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if !self.imaged.contains(symbol) || self.within.contains(symbol) || keeps_symbol(n) {
            return None;
        }
        let e = n.extras();
        let changes = !e.symbol_overrides.is_empty() || scales_art_strokes(n);
        let [a, b, c, d, x, y] = xf.as_coeffs();
        let sliced = self.out.symbol_nine_slice(symbol).is_some();
        let own_art = !self.keeps_sliced && (self.rescaled.contains(symbol) || self.measured.contains(symbol));
        if (sliced && self.keeps_sliced) || (!changes && !sliced && !own_art && [a, b, c, d] == [1.0, 0.0, 0.0, 1.0]) {
            return None;
        }
        let (placed, moved) =
            if self.anchored.contains(symbol) || has_pattern(n) { (*xf, (0.0, 0.0)) } else { (Affine::new([a, b, c, d, 0.0, 0.0]), (x, y)) };
        let look = if changes { format!("{:?}", (&e.symbol_overrides, &e.plate_override_strokes, e.art_stroke_scale)) } else { String::new() };
        let look = (symbol.clone(), placed.as_coeffs().map(f64::to_bits), look, self.keeps_sliced);
        let name = match self.made.get(&look) {
            Some(name) => name.clone(),
            None => {
                let name = self.make(symbol, placed, changes.then_some(n));
                self.made.insert(look, name.clone());
                name
            }
        }?;
        let mut out = n.clone();
        out.kind = NodeKind::SymbolInstance { symbol: name, xf: Affine::translate(moved) };
        // The new symbol's art has them.
        if let Some(e) = out.extras_if_any() {
            (e.symbol_overrides, e.plate_override_strokes, e.art_stroke_scale) = (vec![], None, None);
        }
        Some(out)
    }

    /// A new symbol with the art of `symbol` placed by `xf`, through its 9-slice guides when it has
    /// them, as `look` changes it → its name. `None` when there is no room for it.
    fn make(&mut self, symbol: &str, xf: Affine, look: Option<&Node>) -> Option<String> {
        let art = self.out.symbols.iter().find(|s| s.name == symbol)?.art.clone();
        // An object that the guides cross is drawn in up to nine cells.
        let cells = if self.out.symbol_nine_slice(symbol).is_some() { 9 } else { 1 };
        let fits = art.count_with_masks() <= self.left && anchors(&art).saturating_mul(cells) <= self.anchors_left;
        let placed = fits.then(|| {
            let changed = look.map(|n| dynamic_art(&art, n));
            let mut art = changed.unwrap_or_else(|| Node::clone(&art));
            if self.out.symbol_nine_slice(symbol).is_none() {
                art.transform(xf, false);
                return Some(art);
            }
            let art = &art;
            if self.clips {
                self.out.place_symbol_art_reserving(symbol, art, xf, |most| most <= self.left as u64)
            } else {
                let most = self.out.symbol_slice_map(symbol, xf).map_or(0, |map| map.most_placed_unclipped(art, &self.out));
                (most <= self.left as u64).then(|| self.out.place_symbol_art_unclipped(symbol, art, xf)).flatten()
            }
        });
        let left = |art: &Node| Some((self.left.checked_sub(art.count_with_masks())?, self.anchors_left.checked_sub(anchors(art))?));
        let Some((art, left)) = placed.flatten().and_then(|art| left(&art).map(|left| (art, left))) else {
            self.cut = true;
            return None;
        };
        (self.left, self.anchors_left) = left;
        self.within.push(symbol.to_owned());
        let sized = self.node(&art);
        self.within.pop();
        let name = (self.made.len() + 2..).map(|i| format!("{symbol} {i}")).find(|name| !self.names.contains(name))?;
        self.names.insert(name.clone());
        self.out.symbols.push(Symbol { name: name.clone(), art: Arc::new(sized.unwrap_or(art)), dynamic: false });
        Some(name)
    }
}
