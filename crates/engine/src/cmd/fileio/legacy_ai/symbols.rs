//! Symbol instances whose symbols hold appearances that a legacy `.ai` can't hold (several fills or
//! strokes, effects, brushes, at any depth of its nested symbols): each becomes the symbol's art
//! with its appearances expanded at the instance's placement. The writer writes the other instances
//! as their symbols' art.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::placed_document::{MAX_DEPTH, RESOURCE_PREFIX};
use vectorcraft_doc::{Document, LayerColor, Node, NodeKind, PlacedDocument, Symbol, symbol_overrides};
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
}

/// The limits of the symbol expansions in one file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// [`MAX_PLACED_OBJECTS`].
    pub(super) placed: usize,
    /// [`MAX_MADE_OBJECTS`].
    pub(super) made: usize,
    /// [`MAX_RENDERS`].
    pub(super) renders: Renders,
}

impl Limits {
    pub(super) const FILE: Self = Self { placed: MAX_PLACED_OBJECTS, made: MAX_MADE_OBJECTS, renders: MAX_RENDERS };
}

/// The instance's art exceeds the room left or expansion has used up its work budget.
struct Full;

/// Replace the instances in the layers of `d` whose symbols hold appearances to expand with their
/// art, those appearances expanded. `symbols`: the symbols with the art that the file writes for
/// them. The image limits of `raster` are shared with the layers' own appearances, and its
/// [`RasterBudget::renders`] is what is left of `limits.renders` afterwards.
pub(super) fn place(
    d: &mut Document,
    symbols: &[Symbol],
    hidden: HiddenObjects,
    brushes: &[vectorcraft_brush::Brush],
    raster: &mut RasterBudget,
    limits: Limits,
) -> Placed {
    raster.renders = Some(limits.renders);
    let dressed = dressed_symbols(d, symbols);
    if dressed.is_empty() {
        return Placed::default();
    }
    let mut art = HashMap::new();
    for s in symbols {
        art.entry(s.name.clone()).or_insert_with(|| s.art.clone());
    }
    let mut placer = Placer {
        symbols: art,
        dressed,
        refused: HashSet::new(),
        counts: HashMap::new(),
        images: Arc::new(d.images.keys().cloned().collect()),
        room: limits.placed,
        work: limits.made,
        hidden,
        omit: false,
        brushes,
        raster,
        placed: Placed::default(),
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
    placer.placed
}

/// The members of layer or group `n` that are written as they are: not its clipping path, and none
/// for a graph, whose records are made from it as it is.
fn members(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if n.extras().graph.is_none() => {
            children.get(usize::from(n.clips())..).unwrap_or_default()
        }
        _ => &[],
    }
}

/// Visit the symbol names in art that stays inside a live object, including placed file art.
fn live_symbols(d: &Document, n: &Node, within: Option<&PlacedDocument>, depth: usize, f: &mut impl FnMut(&str)) {
    n.walk(&mut |n| match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            if let Some(p) = within {
                f(&format!("{RESOURCE_PREFIX}{}/{symbol}", p.key));
            } else {
                f(symbol);
            }
        }
        NodeKind::PlacedDocument(p) if depth < MAX_DEPTH => {
            let p = within.map_or_else(|| (**p).clone(), |outer| p.within(outer));
            if let (Some(read), _) = p.art_read(Some(d)) {
                live_symbols(d, &read.art, Some(&p), depth + 1, f);
            }
        }
        _ => {}
    });
}

/// Visit the symbol names in `n`, including those that stay inside live objects.
fn shown_symbols(d: &Document, n: &Node, f: &mut impl FnMut(&str)) {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        f(symbol);
    } else if members(n).is_empty() {
        live_symbols(d, n, None, 0, f);
    } else {
        for c in members(n) {
            shown_symbols(d, c, f);
        }
    }
}

/// The names of the symbols whose art has appearances to expand, itself or in the symbols it shows.
fn dressed_symbols(d: &Document, symbols: &[Symbol]) -> HashSet<String> {
    let mut shown_by: HashMap<String, Vec<&str>> = HashMap::new();
    let mut found = vec![];
    for s in symbols {
        if expandable(&s.art) {
            found.push(s.name.as_str());
        }
        shown_symbols(d, &s.art, &mut |inside| shown_by.entry(inside.to_owned()).or_default().push(&s.name));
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
            n.extras().mask.as_ref().is_some_and(|mask| has_seeded_frame(&mask.art))
                || children.iter().skip(usize::from(n.clips())).any(|c| keeps_seeded(c))
        }
        _ => false,
    }
}

struct Placer<'a> {
    symbols: HashMap<String, Arc<Node>>,
    dressed: HashSet<String>,
    /// The symbols whose expanded art keeps a random Transform effect when an instance changes nothing
    /// in it. That depends neither on where an instance is nor on how many others it is in: the art is
    /// checked before the instances in it expand.
    refused: HashSet<String>,
    /// The objects of a symbol's art with those of so many levels of the symbols in it.
    counts: HashMap<(String, u32), usize>,
    /// The image keys as of the last snapshot.
    images: Arc<HashSet<String>>,
    /// What is left of [`MAX_PLACED_OBJECTS`].
    room: usize,
    /// What is left of [`MAX_MADE_OBJECTS`]. Discarded art still takes from this budget.
    work: usize,
    hidden: HiddenObjects,
    /// The file leaves out the hidden objects of the layer at hand.
    omit: bool,
    brushes: &'a [vectorcraft_brush::Brush],
    raster: &'a mut RasterBudget,
    placed: Placed,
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
        let from = usize::from(n.clips());
        for c in n.children_mut().into_iter().flatten().skip(from) {
            // The writer leaves these out.
            if !super::paints(c) || (self.omit && !c.visible) {
                continue;
            }
            if let NodeKind::SymbolInstance { symbol, xf } = &c.kind {
                match self.art_of(d, c, symbol, *xf, nest) {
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
                live_symbols(d, c, None, 0, &mut |symbol| self.placed.left |= self.dressed.contains(symbol));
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
        let art = d.reid(&art);
        Ok(Some(standing_for(d, inst, art, own, wrap)))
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
            children.push(Arc::new(art));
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
        // Work takes the larger page count. Only the resulting art takes room.
        let objects = page.count_with_masks();
        self.work = self.work.saturating_sub(before.max(objects));
        self.room = self.room.checked_sub(objects - 1).ok_or(Full)?;
        if self.raster.render_refused() || has_seeded_frame(&page) {
            return Ok(None);
        }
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
            objects = objects.saturating_add(self.count(symbol, levels - 1));
        }
        self.counts.insert(key, objects);
        objects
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
    art.take_text_wrap(inst);
    art
}
