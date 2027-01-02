//! Symbol instances whose symbols hold appearances that a legacy `.ai` can't hold (several fills or
//! strokes, effects, brushes, at any depth of its nested symbols): each becomes the symbol's art
//! with its appearances expanded at the instance's placement. The writer writes the other instances
//! as their symbols' art.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::{Document, LayerColor, Node, NodeId, NodeKind, PlacedDocument, Symbol, SymbolIndex, symbol_overrides};
use vectorcraft_eps::HiddenObjects;
use vectorcraft_render::DrawMark;
use vectorcraft_render::effects::stroke::{note_lobe_fallback, with_lobe_fallback, without_lobe_fallback};

use super::super::super::Affine;
use super::super::super::effectcmd::{RasterBudget, Renders, expandable, has_seeded_frame};

/// The objects, opacity masks' art included, that the instances of one file become at most
/// (VectorCraft's own limit). Nested symbols can double them at each level.
const MAX_PLACED_OBJECTS: usize = 100_000;
/// The object budget for all symbol expansions in one file, including discarded art. This limits
/// repeated attempts that make art and then give back room because the result cannot be used.
const MAX_MADE_OBJECTS: usize = 10 * MAX_PLACED_OBJECTS;
/// The rendering budget for all symbol expansions in one file, including discarded art: four times
/// what the raster effects that the file keeps may take.
const MAX_RENDERS: Renders = Renders { images: 4_096, pixels: 1_024_000_000, refused: false };
/// How deep instances in the art of others become art of their own. Deeper ones stay instances.
const MAX_NEST: u32 = 8;
/// The levels of nested symbols counted for [`MAX_PLACED_OBJECTS`]: those that become art here, and
/// as many again that the writer writes for the instances left in it.
const COUNTED_LEVELS: u32 = 2 * MAX_NEST;

/// What [`place`] did with the instances of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placed {
    /// Some became the art of their symbols.
    pub(crate) any: bool,
    /// Some stay instances because of [`Limits`], [`MAX_NEST`], a random Transform effect in their art, or
    /// their placement in a blend, repeat or other live object.
    pub(crate) left: bool,
    /// The name budget leaves some symbols unchecked.
    pub(crate) unchecked: bool,
    /// Hidden objects that the file would hold are lost in art that took the place of instances
    /// ([`vectorcraft_eps::HIDDEN`]).
    pub(crate) hidden_lost: bool,
    /// So are some that the file leaves out with [`HiddenObjects::Omit`].
    pub(crate) hidden_omitted: bool,
}

impl Placed {
    pub(super) fn warnings(self, warnings: &mut Vec<String>) {
        if self.left {
            super::note(warnings, super::SYMBOLS_LEFT);
        }
        if self.unchecked {
            super::note(warnings, super::SYMBOLS_UNCHECKED);
        }
    }
}

/// The limits of the symbol expansions in one file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// [`MAX_PLACED_OBJECTS`].
    pub(super) placed: usize,
    /// [`MAX_MADE_OBJECTS`].
    pub(super) made: usize,
    /// The budget for cached placed files and symbol name visits.
    pub(super) names: usize,
    /// [`MAX_RENDERS`].
    pub(super) renders: Renders,
}

impl Limits {
    pub(super) const FILE: Self = Self { placed: MAX_PLACED_OBJECTS, made: MAX_MADE_OBJECTS, names: 100_000, renders: MAX_RENDERS };
}

/// The instance's art exceeds the room left or expansion has used up its work budget.
struct Full;

/// Replace the instances in the layers of `d` whose symbols hold appearances to expand with their
/// art, those appearances expanded. `symbols`: the symbols with the art that the file writes for
/// them. The image limits of `raster` are shared with the layers' own appearances, and its
/// [`RasterBudget::renders`] is what is left of `limits.renders` afterwards. Collects source ids in
/// `sources` when the file keeps type live.
pub(super) fn place(
    d: &mut Document,
    symbols: &[Symbol],
    hidden: HiddenObjects,
    brushes: &[vectorcraft_brush::Brush],
    raster: &mut RasterBudget,
    limits: Limits,
    sources: Option<&mut HashMap<NodeId, Vec<NodeId>>>,
) -> Placed {
    raster.renders = Some(limits.renders);
    let mut looked = Looked::new(limits.names);
    let dressed = dressed_symbols(d, symbols, &mut looked);
    if dressed.is_empty() {
        return Placed { unchecked: looked.full, ..Placed::default() };
    }
    let mut art = HashMap::new();
    for s in symbols {
        art.entry(s.name.clone()).or_insert_with(|| s.art.clone());
    }
    let mut placer = Placer {
        symbols: art,
        index: d.symbol_boxes().index(),
        dressed,
        refused: HashSet::new(),
        counts: HashMap::new(),
        looked,
        images: Arc::new(d.images.keys().cloned().collect()),
        room: limits.placed,
        work: limits.made,
        looks: vectorcraft_render::effects::MAX_LOOKED_AT,
        hidden,
        omit: false,
        brushes,
        raster,
        placed: Placed::default(),
        sources,
    };
    let mut layers = std::mem::take(&mut d.layers);
    d.drop_lookup_cache();
    for layer in layers.iter_mut().filter(|l| super::paints(l)) {
        // A hidden layer is written with the hidden objects in it.
        placer.omit = layer.visible && matches!(hidden, HiddenObjects::Omit);
        // At the top level a full budget leaves the one instance, and the others go on.
        let _ = placer.place_in(d, Arc::make_mut(layer), 0);
    }
    d.layers = layers;
    d.drop_lookup_cache();
    Placed { unchecked: placer.looked.full, ..placer.placed }
}

/// The members of layer or group `n` that are written as they are: not its clipping path, and none
/// for a graph, whose records are made from it as it is.
fn members(n: &Node) -> Vec<&Arc<Node>> {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if n.extras().graph.is_none() => {
            let clip = n.clipping_path_index();
            children.iter().enumerate().filter(|(i, _)| Some(*i) != clip).map(|(_, c)| c).collect()
        }
        _ => vec![],
    }
}

#[cfg(test)]
thread_local! {
    static FILES_LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static NODES_LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Looked {
    files: HashMap<(String, usize), BTreeSet<Arc<str>>>,
    left: usize,
    full: bool,
}

impl Looked {
    fn new(left: usize) -> Self {
        Self { files: HashMap::new(), left, full: false }
    }

    /// Charge entries and name visits, including visits served from the cache.
    fn take(&mut self) -> bool {
        if self.full || self.left == 0 {
            self.full = true;
            return false;
        }
        self.left -= 1;
        true
    }

    fn emit(&mut self, name: Arc<str>, f: &mut dyn FnMut(Arc<str>)) {
        if self.take() {
            f(name);
        }
    }
}

/// Visit shared symbol names in live art. A single budget bounds cache storage and repeated visits.
/// `within` is the placed file the art is from and what the names of its resources start with in `d`.
fn live_symbols(d: &Document, n: &Node, within: Option<(&PlacedDocument, &str)>, depth: usize, looked: &mut Looked, f: &mut dyn FnMut(Arc<str>)) {
    let _ = n.try_walk(&mut |n| {
        #[cfg(test)]
        NODES_LOOKED.with(|count| count.set(count.get() + 1));
        if looked.full {
            return std::ops::ControlFlow::Break(());
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let name = within.map_or_else(|| Arc::from(symbol.as_str()), |(_, prefix)| Arc::from(format!("{prefix}{symbol}")));
                looked.emit(name, f);
            }
            NodeKind::PlacedDocument(p) if depth < MAX_DEPTH => {
                let p = within.map_or_else(|| (**p).clone(), |(outer, _)| p.within(outer, Some(d)));
                let key = (p.key.clone(), depth);
                if !looked.files.contains_key(&key) {
                    if !looked.take() {
                        return std::ops::ControlFlow::Break(());
                    }
                    #[cfg(test)]
                    FILES_LOOKED.with(|count| count.set(count.get() + 1));
                    let mut names = BTreeSet::new();
                    if let (Some(read), _) = p.art_read(Some(d)) {
                        let prefix = read.resource_prefix(&p.key);
                        live_symbols(d, &read.art, Some((&p, &prefix)), depth + 1, looked, &mut |name| {
                            names.insert(name.clone());
                            f(name);
                        });
                    }
                    looked.files.insert(key.clone(), names);
                } else if let Some(names) = looked.files.remove(&key) {
                    // Move the set out while cached visits charge the shared budget.
                    for name in &names {
                        looked.emit(name.clone(), f);
                        if looked.full {
                            break;
                        }
                    }
                    looked.files.insert(key, names);
                }
            }
            _ => {}
        }
        if looked.full { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
    });
}

/// Visit the symbol names in `n`, including those that stay inside live objects.
fn shown_symbols(d: &Document, n: &Node, looked: &mut Looked, f: &mut impl FnMut(&str)) {
    if looked.full {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if looked.take() {
            f(symbol);
        }
    } else if members(n).is_empty() {
        live_symbols(d, n, None, 0, looked, &mut |name| f(&name));
    } else {
        for c in members(n) {
            shown_symbols(d, c, looked, f);
            if looked.full {
                break;
            }
        }
    }
}

/// The names of the symbols whose art has appearances to expand, itself or in the symbols it shows.
fn dressed_symbols(d: &Document, symbols: &[Symbol], looked: &mut Looked) -> HashSet<String> {
    let mut shown_by: HashMap<String, Vec<&str>> = HashMap::new();
    let mut found = vec![];
    for s in symbols {
        if expandable(&s.art) {
            found.push(s.name.as_str());
        }
        shown_symbols(d, &s.art, looked, &mut |inside| shown_by.entry(inside.to_owned()).or_default().push(&s.name));
    }
    let mut dressed = HashSet::new();
    while let Some(name) = found.pop() {
        if dressed.insert(name.to_string()) {
            found.extend(shown_by.get(name).into_iter().flatten());
        }
    }
    dressed
}

/// Does expanding `n` leave a random Transform effect in it, in an object that expansion does not
/// change? Looks into groups and layers without an appearance of their own, whose members expand one
/// by one. Expansion can leave other ones, which [`has_seeded_frame`] finds in the expanded art.
fn keeps_seeded(n: &Node) -> bool {
    if !expandable(n) {
        return has_seeded_frame(n);
    }
    let bare = n.appearance.items.is_empty() && n.appearance.effects.is_empty();
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if bare => {
            let clip = n.clipping_path_index();
            n.extras().mask.as_ref().is_some_and(|mask| has_seeded_frame(&mask.art))
                || children.iter().enumerate().any(|(i, c)| Some(i) != clip && keeps_seeded(c))
        }
        _ => false,
    }
}

struct Placer<'a> {
    symbols: HashMap<String, Arc<Node>>,
    /// The symbol names and positions in the document.
    index: SymbolIndex,
    dressed: HashSet<String>,
    /// The symbols whose expanded art keeps a random Transform effect when an instance changes nothing
    /// in it. That depends neither on where an instance is nor on how many others it is in: the art is
    /// checked before the instances in it expand.
    refused: HashSet<String>,
    /// The objects of a symbol's art with those of so many levels of the symbols in it.
    counts: HashMap<(String, u32), usize>,
    /// Symbol names in each scoped placed file at each remaining depth.
    looked: Looked,
    /// The image keys as of the last snapshot.
    images: Arc<HashSet<String>>,
    /// What is left of [`MAX_PLACED_OBJECTS`].
    room: usize,
    /// What is left of [`MAX_MADE_OBJECTS`]. Discarded art still takes from this budget.
    work: usize,
    /// What is left of [`vectorcraft_render::effects::MAX_LOOKED_AT`] for what the placed art shows
    /// ([`vectorcraft_eps::keep_hidden_in`]).
    looks: usize,
    hidden: HiddenObjects,
    /// The file leaves out the hidden objects of the layer at hand.
    omit: bool,
    brushes: &'a [vectorcraft_brush::Brush],
    raster: &'a mut RasterBudget,
    placed: Placed,
    /// Source ids by fresh id. Discarded art leaves only ids that the file never uses.
    sources: Option<&'a mut HashMap<NodeId, Vec<NodeId>>>,
}

impl Placer<'_> {
    fn image_keys(&mut self, d: &Document) -> Arc<HashSet<String>> {
        if self.images.len() != d.images.len() {
            self.images = Arc::new(d.images.keys().cloned().collect());
        }
        self.images.clone()
    }

    /// Replace the instances among the [`members`] of `n`, at any depth. `nest`: how many instances
    /// `n` is in. An instance in the art of another that has no room leaves none for the outer one.
    fn place_in(&mut self, d: &mut Document, n: &mut Node, nest: u32) -> Result<(), Full> {
        if members(n).is_empty() {
            return Ok(());
        }
        let clip = n.clipping_path_index();
        for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
            // The writer leaves these out.
            if Some(i) == clip || !super::paints(c) || (self.omit && !c.visible) {
                continue;
            }
            if let NodeKind::SymbolInstance { symbol, xf } = &c.kind {
                let room = self.room;
                // Nested instances already take one object in their containing art.
                self.room += usize::from(nest > 0);
                let art = self.art_of(d, c, symbol, *xf, nest);
                if !matches!(art, Ok(Some(_))) {
                    self.room = room;
                }
                match art {
                    Ok(Some(art)) => {
                        *c = Arc::new(art);
                        self.placed.any = true;
                    }
                    Ok(None) => {}
                    Err(Full) if nest > 0 => return Err(Full),
                    Err(Full) => self.placed.left = true,
                }
            } else if !members(c).is_empty() {
                self.place_in(d, Arc::make_mut(c), nest)?;
            } else if !self.placed.left {
                live_symbols(d, c, None, 0, &mut self.looked, &mut |symbol| self.placed.left |= self.dressed.contains(symbol.as_ref()));
            }
        }
        Ok(())
    }

    /// The art that stands for instance `inst` of `symbol` placed by `xf`, with ids of its own.
    /// `None` when `inst` stays an instance.
    fn art_of(&mut self, d: &mut Document, inst: &Node, symbol: &str, xf: Affine, nest: u32) -> Result<Option<Node>, Full> {
        if !self.dressed.contains(symbol) {
            return Ok(None);
        }
        if self.work == 0 {
            return Err(Full);
        }
        if nest >= MAX_NEST || (inst.extras().symbol_overrides.is_empty() && self.refused.contains(symbol)) {
            self.placed.left = true;
            return Ok(None);
        }
        // Counted before any of it is made.
        if self.count(symbol, COUNTED_LEVELS) > self.room {
            return Err(Full);
        }
        let (room, raster, placed) = (self.room, self.raster.clone(), self.placed);
        let images = self.image_keys(d);
        let drawn = DrawMark::now();
        let (art, fallback) = without_lobe_fallback(|| with_lobe_fallback(|| self.expanded(d, inst, symbol, xf, nest)));
        let own = !inst.has_default_transparency();
        let wrap = own && matches!(&art, Ok(Some(art)) if !art.has_default_transparency());
        let art = art.and_then(|art| {
            if wrap {
                self.room = self.room.checked_sub(1).ok_or(Full)?;
            }
            Ok(art)
        });
        if !matches!(art, Ok(Some(_))) {
            drawn.restore();
            self.room = room;
            self.raster.discard_to(raster);
            self.placed = placed;
            if images.len() != d.images.len() {
                d.images.retain(|key, _| images.contains(key));
            }
            self.images = images;
        }
        let Some(art) = art? else {
            self.placed.left = true;
            return Ok(None);
        };
        if fallback {
            note_lobe_fallback();
        }
        Ok(Some(self.copy_art(d, inst, &art, (own, wrap), nest)))
    }

    /// Copies the expanded art into the instance's place and records its source ids for live type.
    fn copy_art(&mut self, d: &mut Document, inst: &Node, art: &Node, (own, wrap): (bool, bool), nest: u32) -> Node {
        let copy = d.reid(art);
        let Some(sources) = self.sources.as_deref_mut() else { return standing_for(d, inst, copy, own, wrap) };
        record_sources(art, &copy, sources);
        let fresh = copy.id;
        let mut placed = standing_for(d, inst, copy, own, wrap);
        if nest > 0 {
            // A nested root can be copied again or discarded. Its id belongs to this expansion.
            placed.id = if wrap { d.alloc_id() } else { fresh };
            sources.entry(placed.id).or_default().push(inst.id);
        } else if !wrap && let Some(ids) = sources.remove(&fresh) {
            sources.insert(placed.id, ids);
        }
        placed
    }

    /// The art of `symbol` as instance `inst` places it by `xf`, with its appearances and the
    /// instances in it expanded, and the ids that the symbol's art has. `None` when a random
    /// Transform effect stays in it (the ids give those their look) or no rendering is left for it.
    fn expanded(&mut self, d: &mut Document, inst: &Node, symbol: &str, xf: Affine, nest: u32) -> Result<Option<Node>, Full> {
        let Some(art) = self.symbols.get(symbol).cloned() else { return Ok(None) };
        let art = symbol_overrides::instance_art(&art, inst);
        if keeps_seeded(&art) {
            self.work = self.work.saturating_sub(art.count_with_masks());
            self.refuse(inst, symbol);
            return Ok(None);
        }
        let room = self.room as u64;
        let Some(mut art) = d.place_symbol_art_reserving(symbol, &art, xf, |most| most <= room) else {
            self.work = self.work.saturating_sub(art.count_with_masks());
            return Err(Full);
        };
        // The writer treats the placed root as visible, even when it is a nested instance.
        art.visible = true;
        let mut art = Arc::new(art);
        let lost = vectorcraft_eps::keep_hidden_in(d, &mut art, self.omit, &mut self.looks, &self.index);
        let report = if self.omit { &mut self.placed.hidden_omitted } else { &mut self.placed.hidden_lost };
        *report |= lost;
        let id = art.id;
        let mut templates = HashSet::new();
        art.walk(&mut |n| {
            if n.is_template() {
                templates.insert(n.id);
            }
        });
        // Expansion finds an object by its place in the layers, so the art takes theirs meanwhile.
        let mut page = Node::layer(d.alloc_id(), "", LayerColor::Preset(0));
        if let Some(children) = page.children_mut() {
            children.push(art);
        }
        let before = page.count_with_masks();
        let layers = std::mem::replace(&mut d.layers, vec![Arc::new(page)]);
        d.drop_lookup_cache();
        if let Some(renders) = &mut self.raster.renders {
            renders.refused = false;
        }
        super::expand_around_templates(d, &[id], self.hidden, self.brushes, self.raster);
        let page = std::mem::replace(&mut d.layers, layers).pop();
        d.drop_lookup_cache();
        let Some(mut page) = page else { return Ok(None) };
        super::empty_guide_templates(&mut page, &templates);
        // Work takes the larger page count. Only the resulting art takes room: an instance that stays takes
        // none, whatever size the art has that is discarded for it.
        let objects = page.count_with_masks();
        self.work = self.work.saturating_sub(before.max(objects));
        if self.raster.render_refused() || has_seeded_frame(&page) {
            return Ok(None);
        }
        self.room = self.room.checked_sub(objects - 1).ok_or(Full)?;
        let page = Arc::make_mut(&mut page);
        self.place_in(d, page, nest + 1)?;
        let mut children = page.children_mut().map(std::mem::take).unwrap_or_default();
        Ok(match (children.pop(), children.is_empty()) {
            (Some(only), true) => Some(Arc::unwrap_or_clone(only)),
            (Some(last), false) => {
                self.room = self.room.checked_sub(1).ok_or(Full)?;
                children.push(last);
                Some(Node::group(d.alloc_id(), children))
            }
            (None, _) => None,
        })
    }

    /// Remember that a random Transform effect stays in the art of `symbol`, unless `inst` changes that
    /// art.
    fn refuse(&mut self, inst: &Node, symbol: &str) {
        if inst.extras().symbol_overrides.is_empty() {
            self.refused.insert(symbol.to_string());
        }
    }

    /// The objects of the art of `symbol` with `levels` levels of symbols in one another, each
    /// instance with its own. Every instance counts, those in live objects and masks too.
    fn count(&mut self, symbol: &str, levels: u32) -> usize {
        if levels == 0 {
            return 0;
        }
        let key = (symbol.to_string(), levels);
        if let Some(objects) = self.counts.get(&key) {
            return *objects;
        }
        let Some(art) = self.symbols.get(symbol).cloned() else { return 0 };
        let mut objects = 0usize;
        let mut inside = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| {
            objects += 1;
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                inside.push(symbol.clone());
            }
        });
        for symbol in &inside {
            objects = objects.saturating_add(self.count(symbol, levels - 1).saturating_sub(1));
        }
        self.counts.insert(key, objects);
        objects
    }
}

/// Records the source of each fresh id in `copy`, following ids from earlier nested expansions.
fn record_sources(art: &Node, copy: &Node, sources: &mut HashMap<NodeId, Vec<NodeId>>) {
    let ids = sources.get(&art.id).cloned().unwrap_or_else(|| vec![art.id]);
    sources.insert(copy.id, ids);
    if let (Some(old), Some(new)) = (&art.extras().mask, &copy.extras().mask) {
        record_sources(&old.art, &new.art, sources);
    }
    for (old, new) in art.children().into_iter().flatten().zip(copy.children().into_iter().flatten()) {
        record_sources(old, new, sources);
    }
}

/// `art` in the place of instance `inst`: with its id, name, visibility, lock, transparency and
/// text wrap options, in a group when the art has transparency of its own.
fn standing_for(d: &mut Document, inst: &Node, art: Node, own: bool, wrap: bool) -> Node {
    let mut art = if wrap { Node::group(d.alloc_id(), vec![Arc::new(art)]) } else { art };
    if own {
        (art.opacity, art.blend, art.isolate) = (inst.opacity, inst.blend, inst.isolate);
        (art.knockout, art.knockout_shape) = (inst.knockout, inst.knockout_shape);
        art.extras_mut().mask = inst.extras().mask.clone();
    }
    art.id = inst.id;
    art.visible = inst.visible;
    art.locked |= inst.locked;
    if inst.name.is_some() {
        art.name.clone_from(&inst.name);
    }
    // The copy is written to a file and measured, so no command warns about its text wrap.
    let _ = art.take_text_wrap(inst);
    art
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::LinkInfo;
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;

    /// A refused symbol expansion discards its report of hidden objects lost from a repeat.
    #[test]
    fn refused_symbol_expansion_discards_hidden_object_reports() {
        let mut d = Document::new(100.0, 100.0);
        let mut square = |x| {
            Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0)),
                vectorcraft_doc::Appearance::default_art(),
            )
        };
        let shown = [Arc::new(square(0.0)), Arc::new(square(5.0))];
        let mut off = square(20.0);
        off.visible = false;
        let mut copies = square(0.0);
        copies.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 5, "copies": 20}),
            visible: true,
        });
        let mut source = Node::group(d.alloc_id(), shown.into_iter().chain([Arc::new(off)]).collect());
        source.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0)));
        let art = Node::group(d.alloc_id(), vec![Arc::new(repeat), Arc::new(copies)]);
        let limited = Limits { placed: art.count_with_masks(), ..Limits::FILE };
        d.symbols.push(Symbol { name: "Panel".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let id = d.insert(d.default_layer(), 0, instance).unwrap();
        let symbols = d.symbols.clone();

        for (hidden, lost, omitted) in [(HiddenObjects::Layer, true, false), (HiddenObjects::Omit, false, true)] {
            let mut expanded = d.clone();
            let result = place(&mut expanded, &symbols, hidden, &[], &mut RasterBudget::new(), Limits::FILE, None);
            assert_eq!(result, Placed { any: true, hidden_lost: lost, hidden_omitted: omitted, ..Placed::default() }, "{hidden:?}");

            let mut refused = d.clone();
            let result = place(&mut refused, &symbols, hidden, &[], &mut RasterBudget::new(), limited, None);
            assert_eq!(result, Placed { left: true, ..Placed::default() }, "{hidden:?}");
            assert!(matches!(refused.node(id).unwrap().kind, NodeKind::SymbolInstance { .. }), "{hidden:?}");
        }
    }

    fn placed(key: &str) -> PlacedDocument {
        PlacedDocument {
            key: key.into(),
            link: LinkInfo::new("/placed.vectorcraft"),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }

    #[test]
    fn cache_miss_delivers_names_before_the_scan_limit() {
        let mut d = Document::new(100.0, 100.0);
        let file = placed("many");
        let children =
            (0..5).map(|i| Arc::new(Node::new(NodeId(i), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY }))).collect();
        let art = Node::group(NodeId(10), children);
        let frame = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        d.keep_placed_read(&file, Arc::new(vec![]), (Document::new(100.0, 100.0), art, frame));
        let _scope = d.use_prepared_placed_reads();
        let node = Node::new(NodeId(11), NodeKind::PlacedDocument(Box::new(file)));
        let mut looked = Looked::new(3);
        let mut names = vec![];
        live_symbols(&d, &node, None, 0, &mut looked, &mut |name| names.push(name.to_string()));
        assert_eq!(names, [format!("{RESOURCE_PREFIX}many/S0"), format!("{RESOURCE_PREFIX}many/S1")]);
        assert!(looked.full);
        assert_eq!(looked.left, 0);
        live_symbols(&d, &node, None, 0, &mut looked, &mut |name| names.push(name.to_string()));
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn live_walk_stops_when_the_name_budget_is_full() {
        let d = Document::new(100.0, 100.0);
        let children =
            (0..20).map(|i| Arc::new(Node::new(NodeId(i), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY }))).collect();
        let art = Node::group(NodeId(30), children);
        let mut looked = Looked::new(1);
        NODES_LOOKED.with(|count| count.set(0));
        let mut names = vec![];
        live_symbols(&d, &art, None, 0, &mut looked, &mut |name| names.push(name.to_string()));
        assert_eq!(names, ["S0"]);
        assert!(looked.full);
        // The root, the delivered name and the refused name are the only visits.
        assert_eq!(NODES_LOOKED.with(std::cell::Cell::get), 3);
    }

    #[test]
    fn nested_placements_are_looked_into_once_per_scoped_key_and_depth() {
        let mut d = Document::new(100.0, 100.0);
        let outer = placed("outer");
        let inner = placed("inner");
        let frame = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let leaf = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        d.keep_placed_read(&inner.within(&outer, None), Arc::new(vec![]), (Document::new(100.0, 100.0), leaf, frame));
        let child = Arc::new(Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(inner.clone()))));
        let art = Node::group(NodeId(3), vec![child; 20]);
        d.keep_placed_read(&outer, Arc::new(vec![]), (Document::new(100.0, 100.0), art, frame));
        let _scope = d.use_prepared_placed_reads();
        let node = Node::new(NodeId(4), NodeKind::PlacedDocument(Box::new(outer.clone())));
        let mut looked = Looked::new(Limits::FILE.names);
        FILES_LOOKED.with(|count| count.set(0));
        for _ in 0..20 {
            let mut names = HashSet::new();
            live_symbols(&d, &node, None, 0, &mut looked, &mut |name| {
                names.insert(name.to_string());
            });
            assert_eq!(names, HashSet::from([format!("{RESOURCE_PREFIX}{}/S", inner.within(&outer, None).key)]));
        }
        assert_eq!(FILES_LOOKED.with(std::cell::Cell::get), 2);
        let outer_names = &looked.files[&(outer.key.clone(), 0)];
        let inner_names = &looked.files[&(inner.within(&outer, None).key, 1)];
        assert!(Arc::ptr_eq(outer_names.iter().next().unwrap(), inner_names.iter().next().unwrap()));
    }

    #[test]
    fn cached_names_use_stable_order_at_the_name_limit() {
        let mut d = Document::new(100.0, 100.0);
        let file = placed("many");
        let children = (0..20)
            .rev()
            .map(|i| Arc::new(Node::new(NodeId(i), NodeKind::SymbolInstance { symbol: format!("S{i:02}"), xf: Affine::IDENTITY })))
            .collect();
        let art = Node::group(NodeId(30), children);
        let frame = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        d.keep_placed_read(&file, Arc::new(vec![]), (Document::new(100.0, 100.0), art, frame));
        let _scope = d.use_prepared_placed_reads();
        let node = Node::new(NodeId(31), NodeKind::PlacedDocument(Box::new(file)));
        let mut looked = Looked::new(100);
        live_symbols(&d, &node, None, 0, &mut looked, &mut |_| {});
        assert!(!looked.full);
        looked.left = 3;
        let mut names = vec![];
        live_symbols(&d, &node, None, 0, &mut looked, &mut |name| names.push(name.to_string()));
        assert_eq!(names, (0..3).map(|i| format!("{RESOURCE_PREFIX}many/S{i:02}")).collect::<Vec<_>>());
        assert_eq!(looked.left, 0);
        assert!(looked.full);
    }

    #[test]
    fn plain_symbols_past_the_scan_limit_warn_only_about_unchecked_art() {
        let mut d = Document::new(100.0, 100.0);
        let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Plain".into(), xf: Affine::IDENTITY });
        let symbols = vec![Symbol { name: "Plain".into(), art: Arc::new(art), dynamic: false }];
        let result = place(&mut d, &symbols, HiddenObjects::Layer, &[], &mut RasterBudget::new(), Limits { names: 0, ..Limits::FILE }, None);
        assert!(!result.any);
        assert!(!result.left);
        assert!(result.unchecked);
        let mut warnings = vec![];
        result.warnings(&mut warnings);
        result.warnings(&mut warnings);
        assert_eq!(warnings, [super::super::SYMBOLS_UNCHECKED]);
        let loss = Placed { left: true, ..result };
        loss.warnings(&mut warnings);
        loss.warnings(&mut warnings);
        assert_eq!(warnings, [super::super::SYMBOLS_UNCHECKED, super::super::SYMBOLS_LEFT]);
    }

    #[test]
    fn direct_symbol_visits_stop_at_the_name_limit() {
        let d = Document::new(100.0, 100.0);
        let children =
            (0..20).map(|i| Arc::new(Node::new(NodeId(i), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY }))).collect();
        let art = Node::group(NodeId(30), children);
        let mut looked = Looked::new(3);
        let mut names = vec![];
        shown_symbols(&d, &art, &mut looked, &mut |name| names.push(name.to_owned()));
        assert_eq!(names, ["S0", "S1", "S2"]);
        assert_eq!(looked.left, 0);
        assert!(looked.full);
        shown_symbols(&d, &art, &mut looked, &mut |name| names.push(name.to_owned()));
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn name_limit_keeps_plain_instances_and_room_for_confirmed_appearances() {
        let mut d = Document::new(100.0, 100.0);
        let plain = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
            vectorcraft_doc::Appearance::default(),
        );
        let mut dressed = plain.clone();
        dressed.id = d.alloc_id();
        dressed.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 5}),
            visible: true,
        });
        let unknown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Plain".into(), xf: Affine::IDENTITY });
        let symbols = vec![
            Symbol { name: "Unknown".into(), art: Arc::new(unknown), dynamic: false },
            Symbol { name: "Plain".into(), art: Arc::new(plain), dynamic: false },
            Symbol { name: "Dressed".into(), art: Arc::new(dressed), dynamic: false },
        ];
        let mut looked = Looked::new(0);
        assert_eq!(dressed_symbols(&d, &symbols, &mut looked), HashSet::from(["Dressed".to_owned()]));
        let children = ["Plain", "Unknown", "Dressed"]
            .map(|symbol| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })));
        d.layers = vec![Arc::new(Node::group(d.alloc_id(), children.into()))];
        let result =
            place(&mut d, &symbols, HiddenObjects::Layer, &[], &mut RasterBudget::new(), Limits { names: 0, placed: 1, ..Limits::FILE }, None);
        assert!(result.any);
        assert!(!result.left);
        assert!(result.unchecked);
        let mut warnings = vec![];
        result.warnings(&mut warnings);
        result.warnings(&mut warnings);
        assert_eq!(warnings, [super::super::SYMBOLS_UNCHECKED]);
        let children = members(&d.layers[0]);
        assert!(matches!(children[0].kind, NodeKind::SymbolInstance { .. }));
        assert!(matches!(children[1].kind, NodeKind::SymbolInstance { .. }));
        assert!(!matches!(children[2].kind, NodeKind::SymbolInstance { .. }));
        assert!(children[2].appearance.effects.is_empty());
    }

    #[test]
    fn name_limit_bounds_retained_names_and_visits_and_keeps_the_warning() {
        let mut d = Document::new(100.0, 100.0);
        let file = placed("many");
        let children =
            (0..20).map(|i| Arc::new(Node::new(NodeId(i), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY }))).collect();
        let art = Node::group(NodeId(30), children);
        let frame = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        d.keep_placed_read(&file, Arc::new(vec![]), (Document::new(100.0, 100.0), art, frame));
        let _scope = d.use_prepared_placed_reads();
        let node = Node::new(NodeId(31), NodeKind::PlacedDocument(Box::new(file)));
        let mut looked = Looked::new(3);
        FILES_LOOKED.with(|count| count.set(0));
        let mut visits = 0;
        for _ in 0..20 {
            live_symbols(&d, &node, None, 0, &mut looked, &mut |_| visits += 1);
        }
        assert!(looked.full);
        assert_eq!(looked.left, 0);
        assert!(looked.files.values().map(BTreeSet::len).sum::<usize>() <= 3);
        assert!(visits <= 3);
        assert_eq!(FILES_LOOKED.with(std::cell::Cell::get), 1);

        let mut outer = Node::group(NodeId(33), vec![Arc::new(node.clone())]);
        outer.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 5}),
            visible: true,
        });
        let symbols = vec![Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false }];
        let mut looked = Looked::new(3);
        assert!(dressed_symbols(&d, &symbols, &mut looked).contains("Outer"));
        d.layers = vec![Arc::new(Node::group(NodeId(32), vec![Arc::new(node)]))];
        let result = place(&mut d, &symbols, HiddenObjects::Layer, &[], &mut RasterBudget::new(), Limits { names: 3, ..Limits::FILE }, None);
        assert!(!result.left);
        assert!(result.unchecked);
    }
}
