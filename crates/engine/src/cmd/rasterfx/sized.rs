//! Symbols whose art has effects that become images, at the size of each instance.
//!
//! A symbol keeps its art in a small square that each instance scales, but the distances of an
//! effect in it (a shadow's offset, a blur's radius) are the document's and don't scale. An image
//! made in the symbol's own art would scale with the art. Here such an instance becomes one of a
//! symbol of its own whose art is at its real size, moved into place without scaling. Instances of
//! the same size and look share that symbol, and so its images.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::symbol_overrides::{dynamic_art, scales_art_strokes};
use vectorcraft_doc::{Document, Node, NodeKind, Symbol};

use super::report::FlattenReport;
use super::{is_container, needs_shown};

/// The most objects the art made for instances holds together. Instances past it draw images made at
/// the size of the symbol's art, with a warning.
const MAX_SIZED_OBJECTS: usize = 1 << 20;

/// `doc` with the instances of the symbols whose art has effects that become images for `report`, in
/// that art or in the art of the symbols it places, as instances of art at their size. `None` when
/// there are none. Instances in live objects, and the inline graphics of type, stay as they are.
pub(super) fn sized_symbols(doc: &Document, report: &mut FlattenReport) -> Option<Document> {
    let imaged = symbols_with(doc, &|n| needs_shown(n, report.which));
    if imaged.is_empty() {
        return None;
    }
    let anchored = symbols_with(doc, &holds_anchored_paint);
    let names = doc.symbols.iter().map(|s| s.name.clone()).collect();
    let mut sizing = Sizing {
        out: doc.clone(),
        imaged,
        anchored,
        names,
        clips: report.clips,
        made: HashMap::new(),
        within: vec![],
        left: MAX_SIZED_OBJECTS,
        cut: false,
    };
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
    // They change once all others are made from the art they had.
    let replaced = sizing.unnamed();
    let mut definitions = vec![];
    for (i, s) in doc.symbols.iter().enumerate().filter(|(_, s)| !replaced.contains(&s.name)) {
        sizing.within.push(s.name.clone());
        if let Some(art) = all(&mut sizing, std::slice::from_ref(&s.art)).and_then(|art| art.into_iter().next()) {
            definitions.push((i, art));
        }
        sizing.within.pop();
    }
    for (i, art) in definitions {
        sizing.out.symbols[i].art = art;
    }
    // The new art of a definition names no symbol that it named at another size.
    let unnamed = sizing.unnamed();
    sizing.out.symbols.retain(|s| !unnamed.contains(&s.name));
    report.unsized_symbols |= sizing.cut;
    changed.then_some(sizing.out)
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

/// The strings in `json`, quoted as they are there, without the keys of maps: the settings of
/// symbols are kept by their names, which draws none.
fn strings(json: &str) -> HashSet<&str> {
    let bytes = json.as_bytes();
    let (mut found, mut at) = (HashSet::new(), 0);
    while let Some(start) = json.get(at..).and_then(|rest| rest.find('"')).map(|i| at + i) {
        let mut end = start + 1;
        while bytes.get(end).is_some_and(|b| *b != b'"') {
            end += if bytes[end] == b'\\' { 2 } else { 1 };
        }
        at = end + 1;
        if bytes.get(at) != Some(&b':')
            && let Some(string) = json.get(start..at)
        {
            found.insert(string);
        }
    }
    found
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

/// What tells apart the art made for two instances: the symbol, the transform it is placed by, and
/// what the instance changes in the art.
type Look = (String, [u64; 6], String);

struct Sizing {
    out: Document,
    /// The symbols with effects that become images.
    imaged: HashSet<String>,
    /// The symbols whose images are right in one place only ([`holds_anchored_paint`]).
    anchored: HashSet<String>,
    /// The names of all symbols, those made here included.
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
    /// Whether an instance stayed as it was for lack of room.
    cut: bool,
}

impl Sizing {
    /// The symbols that nothing in the document names, among those made here and those they replace:
    /// no instance, inline graphic, brush or setting. Their images would be made, and their
    /// resolution reported, for no one. Placed documents name their own symbols, which stay.
    fn unnamed(&self) -> HashSet<String> {
        let own = |(look, name): (&Look, &Option<String>)| name.clone().map(|name| [look.0.clone(), name]);
        let mut unnamed: HashMap<String, String> = self
            .made
            .iter()
            .filter_map(own)
            .flatten()
            .filter(|name| !name.starts_with(vectorcraft_doc::placed_document::RESOURCE_PREFIX))
            .filter_map(|name| Some((serde_json::to_string(&name).ok()?, name)))
            .collect();
        if unnamed.is_empty() {
            return HashSet::new();
        }
        let mut rest = self.out.clone();
        let left_out: HashSet<&String> = unnamed.values().collect();
        rest.symbols.retain(|s| !left_out.contains(&s.name));
        let mut json = serde_json::to_string(&rest);
        // Each round looks for the names in the art that the previous round kept.
        while let Ok(text) = json {
            let kept: HashSet<String> = strings(&text).into_iter().filter_map(|quoted| unnamed.remove(quoted)).collect();
            if kept.is_empty() {
                return unnamed.into_values().collect();
            }
            json = serde_json::to_string(&self.out.symbols.iter().filter(|s| kept.contains(&s.name)).map(|s| &s.art).collect::<Vec<_>>());
        }
        HashSet::new()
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
    /// nothing changes. Hidden objects, template layers and disabled masks are not drawn.
    fn node(&mut self, n: &Node) -> Option<Node> {
        if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) || vectorcraft_doc::cancel::is_cancelled() {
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
    /// instance that already draws the art at its own size, and for one whose fill or stroke passes
    /// effects to the art, which baking places.
    fn instance(&mut self, n: &Node) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let passes_effects = n.appearance.items.iter().any(|i| !i.effects().is_empty());
        if !self.imaged.contains(symbol) || self.within.contains(symbol) || passes_effects || n.extras().mounted_source_xf.is_some() {
            return None;
        }
        let e = n.extras();
        let changes = !e.symbol_overrides.is_empty() || scales_art_strokes(n);
        let [a, b, c, d, x, y] = xf.as_coeffs();
        let sliced = self.out.symbol_nine_slice(symbol).is_some();
        if !changes && !sliced && [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] {
            return None;
        }
        let (placed, moved) =
            if self.anchored.contains(symbol) || has_pattern(n) { (*xf, (0.0, 0.0)) } else { (Affine::new([a, b, c, d, 0.0, 0.0]), (x, y)) };
        let look = if changes { format!("{:?}", (&e.symbol_overrides, &e.plate_override_strokes, e.art_stroke_scale)) } else { String::new() };
        let look = (symbol.clone(), placed.as_coeffs().map(f64::to_bits), look);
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
        let placed = (art.count_with_masks() <= self.left).then(|| {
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
        let Some((art, left)) = placed.flatten().and_then(|art| self.left.checked_sub(art.count_with_masks()).map(|left| (art, left))) else {
            self.cut = true;
            return None;
        };
        self.left = left;
        self.within.push(symbol.to_owned());
        let sized = self.node(&art);
        self.within.pop();
        let name = (self.made.len() + 2..).map(|i| format!("{symbol} {i}")).find(|name| !self.names.contains(name))?;
        self.names.insert(name.clone());
        self.out.symbols.push(Symbol { name: name.clone(), art: Arc::new(sized.unwrap_or(art)), dynamic: false });
        Some(name)
    }
}
