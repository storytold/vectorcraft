//! Art that draws nothing: objects, groups and sublayers at 0% opacity, and see-through paths made into
//! guides. Flattening does not count it as transparency, so it leaves the art below it as it is.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use vectorcraft_brush::{Brush, BrushLookup};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::symbol_overrides::root_shown;

use super::analysis::{effects_mix_members, uses_hidden_members};
use super::apply::{leave_out_unseen_art, stored_items};
use super::{AppearanceItem, Arc, Document, Knockout, Node, NodeId, NodeKind, effects};

/// Whether `n` is at 0% opacity and removes no art below it. In a knockout group, or on a page that is one
/// (`in_knockout`), it removes that art at any opacity, unless its opacity and mask define its knockout
/// shape ([`Node::knockout_shape`]).
pub fn draws_nothing(n: &Node, in_knockout: bool) -> bool {
    n.opacity <= 0.0 && (!in_knockout || n.knockout_shape)
}

/// Whether art at 0% opacity in `n` can change what `n` draws: `n` is no plain group or layer, its effects
/// use the shapes or the size of its members, or its own fills or strokes paint those shapes. Those of a
/// clip group or clipping layer paint the region of its clipping path instead. With `keeps_wraps`, whether
/// type wraps around the shapes of the members counts too.
fn uses_clear_members(n: &Node, keeps_wraps: bool) -> bool {
    (keeps_wraps && n.extras().wrap.is_some())
        || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || uses_hidden_members(n)
        || n.extras().trace.is_some()
        || effects_mix_members(n)
        || (!n.clips() && n.appearance.paints_members())
}

/// Object `id` of `d` without the art in it that draws nothing, as an empty group when it draws nothing
/// itself. It stays whole where the groups, layers and live objects around it use the shapes of clear art.
/// With `keeps_wraps`, objects with text wrap options stay in it, and so does all in them.
pub(super) fn drawn_root(d: &Document, id: NodeId, keeps_wraps: bool) -> Option<Node> {
    let root = d.node(id)?;
    let mut knockout = d.in_knockout_page(id);
    for n in d.ancestry(id).into_iter().flatten().filter_map(|a| d.node(a)) {
        if draws_nothing(n, knockout) {
            return Some(Node::group(id, vec![]));
        }
        if n.id == id {
            break;
        }
        if uses_clear_members(n, keeps_wraps) {
            return Some(root.clone());
        }
        knockout = n.knocks_out(knockout);
    }
    Some(without_clear_members(root, knockout, keeps_wraps).unwrap_or_else(|| root.clone()))
}

/// `d` without the art in its layers, symbols and patterns that draws nothing, for output and for a report
/// on it. Layers at the top of the document that are hidden, templates or at 0% opacity stay as they are.
pub fn without_clear_art(d: &Document) -> Cow<'_, Document> {
    let draws = |l: &Node| l.visible && !l.is_template() && l.opacity > 0.0;
    let knocks = d.layers_in_knockout_page();
    let drawn = |l: &Arc<Node>| if draws(l) { without_clear_members(l, knocks(l.id), false) } else { None };
    let layers: Vec<Option<Node>> = d.layers.iter().map(drawn).collect();
    let definitions = DrawnDefinitions::of(d);
    if layers.iter().all(Option::is_none) && definitions.is_empty() {
        return Cow::Borrowed(d);
    }
    let mut out = d.clone();
    definitions.put(&mut out);
    for (layer, drawn) in out.layers.iter_mut().zip(layers) {
        if let Some(drawn) = drawn {
            *layer = Arc::new(drawn);
        }
    }
    Cow::Owned(out)
}

/// The art of symbols and pattern tiles of a document without the members that draw nothing, each with its
/// place in the document. Objects with text wrap options stay in it. The resources of placed files are not
/// in it. A symbol whose clear art can affect how it is drawn ([`SymbolShapes`]) stays whole.
pub(super) struct DrawnDefinitions {
    symbols: Vec<(usize, Node)>,
    patterns: Vec<(usize, Vec<Arc<Node>>)>,
}

impl DrawnDefinitions {
    pub(super) fn of(d: &Document) -> Self {
        // An instance draws the art of its symbol also when that is hidden.
        let symbol = |art: &Arc<Node>| {
            let drawn = match drawn_member(&root_shown(art), false, true) {
                Drawn::Same => return None,
                Drawn::Changed(drawn) => drawn,
                Drawn::Nothing => Node::group(art.id, vec![]),
            };
            Some(Node { visible: art.visible, ..drawn })
        };
        let symbols = d.symbols.iter().enumerate().filter(|(_, s)| !d.mounted_symbol(&s.name));
        let mut symbols: Vec<(usize, Node)> = symbols.filter_map(|(i, s)| Some((i, symbol(&s.art)?))).collect();
        if !symbols.is_empty() {
            let used = SymbolShapes::used_in(d);
            symbols.retain(|(i, _)| !used.contains(&d.symbols[*i].name));
        }
        // A tile is a picture of its own, so no knockout group around the filled object reaches its art.
        let patterns = d.patterns.iter().enumerate().filter(|(_, p)| !d.mounted_pattern(&p.name));
        let patterns = patterns.filter_map(|(i, p)| Some((i, drawn_tile(&p.art)?))).collect();
        Self { symbols, patterns }
    }

    fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.patterns.is_empty()
    }

    /// Give the symbols and patterns of `d`, a copy of the document this was made of, this art.
    pub(super) fn put(self, d: &mut Document) {
        for (i, art) in self.symbols {
            d.symbols[i].art = Arc::new(art);
        }
        for (i, art) in self.patterns {
            d.patterns[i].art = art;
        }
    }
}

/// The objects of a pattern tile without the art that draws nothing, or `None` when they have none.
fn drawn_tile(art: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
    let mut changed = false;
    let mut left = Vec::with_capacity(art.len());
    for n in art {
        match drawn_member(n, false, true) {
            Drawn::Same => {
                left.push(n.clone());
                continue;
            }
            Drawn::Changed(drawn) => left.push(Arc::new(drawn)),
            Drawn::Nothing => {}
        }
        changed = true;
    }
    changed.then_some(left)
}

/// Looks for symbols whose clear art can affect how they are drawn, including instances that use their
/// shapes, inline graphics, artwork mapped onto 3D surfaces, and the sources of symbol variants.
struct SymbolShapes<'a> {
    doc: &'a Document,
    art: HashMap<&'a str, &'a Arc<Node>>,
    brushes: BrushLookup,
    brushes_seen: HashSet<(Option<Arc<str>>, String)>,
    /// The symbols found, and those with an instance that does not use its shape.
    used: HashSet<String>,
    unused: HashSet<String>,
    pending: Vec<PendingArt>,
}

enum PendingArt {
    Symbol(String, bool),
    Brush(Arc<Brush>),
}

impl<'a> SymbolShapes<'a> {
    /// The names of those symbols of `d`.
    fn used_in(d: &'a Document) -> HashSet<String> {
        let mut art = HashMap::new();
        for s in &d.symbols {
            art.entry(s.name.as_str()).or_insert(&s.art);
        }
        let mut shapes = Self {
            doc: d,
            art,
            brushes: BrushLookup::default(),
            brushes_seen: HashSet::new(),
            used: HashSet::new(),
            unused: HashSet::new(),
            pending: vec![],
        };
        let knocks = d.layers_in_knockout_page();
        for layer in &d.layers {
            shapes.visit(layer, knocks(layer.id), false);
        }
        for tile in d.patterns.iter().flat_map(|p| &p.art) {
            shapes.visit(tile, false, false);
        }
        for art in d.graph_designs.iter().map(|g| &g.art).chain(d.mounted_art.iter().map(|(art, _)| art)) {
            shapes.visit(art, false, true);
        }
        for style in d.graphic_styles.iter() {
            for symbol in effects::appearance_graphic_symbols(&style.appearance) {
                shapes.found(&symbol, true);
            }
        }
        for (_, variant) in d.symbol_variants() {
            shapes.found(&variant.of, true);
            for swap in variant.swaps {
                shapes.found(&swap.symbol, true);
            }
        }
        while let Some(pending) = shapes.pending.pop() {
            match pending {
                PendingArt::Symbol(name, used) => {
                    // An instance draws the art of its symbol also when that is hidden.
                    if let Some(art) = shapes.art.get(name.as_str()).copied() {
                        shapes.visit_shown(art, false, used);
                    }
                }
                PendingArt::Brush(brush) => {
                    for art in brush.art() {
                        shapes.visit(art, false, true);
                    }
                }
            }
        }
        shapes.used
    }

    fn visit(&mut self, n: &Node, in_knockout: bool, used: bool) {
        // A blend draws steps from hidden keys.
        if n.visible || used {
            self.visit_shown(n, in_knockout, used);
        } else {
            // Hidden artwork still stores its surface mappings.
            walk_with_masks(n, &mut |art| self.visit_effect_symbols(art));
        }
    }

    fn visit_shown(&mut self, n: &Node, in_knockout: bool, used: bool) {
        if let Some(mask) = &n.extras().mask {
            self.visit(&mask.art, false, true);
        }
        // A Repeat measures the instances in this object by the art of their symbols.
        if let Some(laid_out) = &n.extras().laid_out_as {
            self.visit(laid_out, false, true);
        }
        self.visit_effect_symbols(n);
        self.queue_brushes(n);
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let used = used || in_knockout || uses_symbol_shape(self.doc, n, symbol);
                self.found(symbol, used);
            }
            // A line of type makes room for the bounds of the art.
            NodeKind::Text(t) => t.runs.iter().filter_map(|run| run.inline.as_ref()).for_each(|inline| self.found(&inline.symbol, true)),
            _ => {
                let used = used || uses_clear_members(n, true);
                let knockout = n.knocks_out(in_knockout);
                for c in n.children().into_iter().flatten() {
                    self.visit(c, knockout, used);
                }
            }
        }
    }

    /// Artwork mapped onto a 3D surface is placed by its bounds, including clear pieces.
    fn visit_effect_symbols(&mut self, n: &Node) {
        let type_path = match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref(),
            _ => None,
        };
        for symbol in std::iter::once(&*n.appearance).chain(type_path).flat_map(effects::appearance_graphic_symbols) {
            self.found(&symbol, true);
        }
    }

    /// The art of a brush is placed by its bounds.
    fn queue_brushes(&mut self, n: &Node) {
        for item in stored_items(n) {
            let AppearanceItem::Stroke(s) = item else { continue };
            let Some(name) = &s.brush else { continue };
            if !self.brushes_seen.insert((s.brush_placement.clone(), name.clone())) {
                continue;
            }
            if let Some(brush) = self.brushes.stroke(self.doc, s) {
                self.pending.push(PendingArt::Brush(brush));
            }
        }
    }

    fn found(&mut self, symbol: &str, used: bool) {
        if self.used.contains(symbol) {
            return;
        }
        let names = if used { &mut self.used } else { &mut self.unused };
        if names.insert(symbol.to_owned()) {
            self.pending.push(PendingArt::Symbol(symbol.to_owned(), used));
        }
    }
}

/// Whether instance `n` of `symbol` has settings that use the shape or the size of the symbol's art, or that
/// change objects in it.
fn uses_symbol_shape(d: &Document, n: &Node, symbol: &str) -> bool {
    let extras = n.extras();
    n.knockout == Knockout::On
        || extras.wrap.is_some()
        || !extras.symbol_overrides.is_empty()
        || d.symbol_nine_slice(symbol).is_some()
        || !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|i| i.visible() && (!i.paint().is_none() || !i.effects().is_empty()))
}

/// `n` without the members at any depth that draw nothing, or `None` when it has none of them or they can
/// change what it draws ([`uses_clear_members`]). Clipping paths stay, since they clip at any opacity.
/// Sublayers stay without their art, and a group that this empties goes too.
fn without_clear_members(n: &Node, in_knockout: bool, keeps_wraps: bool) -> Option<Node> {
    if !n.visible || uses_clear_members(n, keeps_wraps) {
        return None;
    }
    let (clip_at, knockout) = (n.clipping_path_index(), n.knocks_out(in_knockout));
    let children = n.children()?;
    // The members that are left, from the first one that changes.
    let mut left: Option<Vec<Arc<Node>>> = None;
    for (i, c) in children.iter().enumerate() {
        let member = if clip_at == Some(i) { Drawn::Same } else { drawn_member(c, knockout, keeps_wraps) };
        if matches!(member, Drawn::Same) {
            left.iter_mut().for_each(|left| left.push(c.clone()));
            continue;
        }
        let left = left.get_or_insert_with(|| children[..i].to_vec());
        if let Drawn::Changed(drawn) = member {
            left.push(Arc::new(drawn));
        }
    }
    let left = left?;
    let mut out = n.clone();
    *out.children_mut()? = left;
    Some(out)
}

/// What is left of a member without the art in it that draws nothing.
enum Drawn {
    Same,
    Changed(Node),
    Nothing,
}

/// What [`without_clear_members`] leaves of member `c`, in a knockout group when `in_knockout`.
fn drawn_member(c: &Node, in_knockout: bool, keeps_wraps: bool) -> Drawn {
    if !c.visible {
        return Drawn::Same;
    }
    let guide = c.is_guide() && !c.is_ruler_guide() && c.shows_own_transparency();
    if guide || draws_nothing(c, in_knockout) {
        if keeps_wraps && c.holds_text_wrap() {
            return Drawn::Same;
        }
        if !c.is_layer() {
            return Drawn::Nothing;
        }
        let mut layer = c.clone();
        leave_out_unseen_art(&mut layer);
        return Drawn::Changed(layer);
    }
    match without_clear_members(c, in_knockout, keeps_wraps) {
        None => Drawn::Same,
        Some(drawn) if !drawn.is_layer() && drawn.children().is_none_or(Vec::is_empty) => Drawn::Nothing,
        Some(drawn) => Drawn::Changed(drawn),
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Rect;
    use vectorcraft_brush::{ArtBrush, BrushKind};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, OpacityMask, PatternDef, Symbol};

    use super::*;

    fn square(d: &mut Document, x: f64, opacity: f32) -> Arc<Node> {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
        n.opacity = opacity;
        Arc::new(n)
    }

    fn instance(d: &mut Document, symbol: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() })
    }

    /// A document with symbol "Pair", an opaque square and one at 0% opacity, and symbol "Outer", an instance
    /// of it.
    fn with_symbols() -> Document {
        let mut d = Document::new(100.0, 100.0);
        let members = vec![square(&mut d, 0.0, 1.0), square(&mut d, 20.0, 0.0)];
        let pair = Node::group(d.alloc_id(), members);
        let inner = instance(&mut d, "Pair");
        let outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        for (name, art) in [("Pair", pair), ("Outer", outer)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        d
    }

    /// The clear member of a symbol goes where an instance of it draws the same without it. It stays when one
    /// instance uses its shape: in a knockout group or on such a page, in an opacity mask, or with a fill of
    /// its own, directly or in the art of another symbol.
    #[test]
    fn a_symbol_keeps_the_clear_art_whose_shape_an_instance_uses() {
        for (case, symbol, left) in [
            ("plain", "Pair", 1),
            ("plain", "Outer", 1),
            ("knockout group", "Pair", 2),
            ("knockout group", "Outer", 2),
            ("knockout page", "Pair", 2),
            ("mask", "Pair", 2),
            ("filled", "Pair", 2),
            ("filled", "Outer", 2),
        ] {
            let mut d = with_symbols();
            let mut placed = instance(&mut d, symbol);
            if case == "filled" {
                placed.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            }
            let mut holder = if case == "mask" {
                let mut masked = Arc::unwrap_or_clone(square(&mut d, 0.0, 1.0));
                masked.extras_mut().mask = Some(Box::new(OpacityMask::new(placed, true)));
                Node::group(d.alloc_id(), vec![Arc::new(masked)])
            } else {
                Node::group(d.alloc_id(), vec![Arc::new(placed)])
            };
            if case == "knockout group" {
                holder.knockout = Knockout::On;
            }
            d.page_knockout = case == "knockout page";
            let plain = instance(&mut d, "Pair");
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(plain), Arc::new(holder)];
            let drawn = without_clear_art(&d);
            assert_eq!(drawn.symbols[0].art.children().map(Vec::len), Some(left), "{case}, {symbol}");
        }
    }

    /// A Repeat lays out its copies by the art of the symbols whose instances print replaced in its source, so
    /// that art stays whole, also when no instance of the symbol is left in the document.
    #[test]
    fn a_symbol_keeps_the_clear_art_that_a_repeat_measures_in_place_of_its_source() {
        for (symbol, kept, left) in [("Pair", true, 2), ("Outer", true, 2), ("Pair", false, 1)] {
            let mut d = with_symbols();
            let mut drawn = Arc::unwrap_or_clone(square(&mut d, 0.0, 1.0));
            if kept {
                drawn.extras_mut().laid_out_as = Some(Arc::new(instance(&mut d, symbol)));
            }
            let repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(drawn)], 5.0, 5.0);
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(repeat));
            let output = without_clear_art(&d);
            assert_eq!(output.symbols[0].art.children().map(Vec::len), Some(left), "{symbol}, kept: {kept}");
        }
    }

    #[test]
    fn a_long_brush_chain_keeps_the_symbols_clear_art() {
        const CHAIN_LEN: usize = 4096;
        let mut d = with_symbols();
        let brushed = |d: &mut Document, next: usize| {
            let mut art = Arc::unwrap_or_clone(square(d, 0.0, 1.0));
            art.appearance.set_stroke(Paint::solid(Color::BLACK));
            let stroke = art.appearance.stroke_mut().unwrap();
            stroke.width = 1.0;
            stroke.brush = Some(format!("Brush {next}"));
            art
        };
        let mut brushes = Vec::with_capacity(CHAIN_LEN + 1);
        for i in 0..CHAIN_LEN {
            brushes.push(Brush { name: format!("Brush {i}"), kind: BrushKind::Art(ArtBrush { art: brushed(&mut d, i + 1), ..ArtBrush::default() }) });
        }
        brushes.push(Brush {
            name: format!("Brush {CHAIN_LEN}"),
            kind: BrushKind::Art(ArtBrush { art: instance(&mut d, "Pair"), ..ArtBrush::default() }),
        });
        vectorcraft_brush::store(&mut d, &brushes);
        let root = brushed(&mut d, 0);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(root));

        let drawn = without_clear_art(&d);
        assert_eq!(drawn.symbols[0].art.children().map(Vec::len), Some(2));
    }

    #[test]
    fn mapped_symbols_keep_clear_art_used_for_their_bounds() {
        for (slot, object_visible, effect_visible) in [(None, true, true), (Some(0), true, false), (Some(1), false, true)] {
            let mut d = with_symbols();
            let mut object = Arc::unwrap_or_clone(square(&mut d, 0.0, 1.0));
            object.visible = object_visible;
            object.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
            object.appearance.effects_mut(slot).unwrap().push(vectorcraft_doc::Effect {
                id: effects::EXTRUDE.into(),
                params: serde_json::json!({ "graphics": [{ "symbol": "Outer" }] }),
                visible: effect_visible,
            });
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(object));

            let drawn = without_clear_art(&d);
            assert_eq!(drawn.symbols[0].art.children().map(Vec::len), Some(2), "{slot:?}");
        }
    }

    /// An instance draws the art of a symbol that is hidden, so the clear member goes from that art too. The
    /// art stays hidden.
    #[test]
    fn a_symbol_whose_art_is_hidden_loses_its_clear_art() {
        let mut d = with_symbols();
        Arc::make_mut(&mut d.symbols[0].art).visible = false;
        let plain = instance(&mut d, "Pair");
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(plain)];
        let drawn = without_clear_art(&d);
        let art = &drawn.symbols[0].art;
        assert_eq!((art.children().map(Vec::len), art.visible), (Some(1), false));
    }

    /// The clear objects of a pattern tile go, also when the document's own pattern has a name like those of a
    /// placed file. The tile keeps its size.
    #[test]
    fn a_pattern_tile_loses_its_clear_art() {
        let mut d = Document::new(100.0, 100.0);
        let tile = vec![square(&mut d, 0.0, 1.0), square(&mut d, 20.0, 0.0)];
        d.patterns = ["Tile", "placed:a/Tile"].map(|name| PatternDef::new(name, tile.clone())).to_vec();
        let drawn = without_clear_art(&d);
        for (after, before) in drawn.patterns.iter().zip(&d.patterns) {
            assert_eq!((&after.art[..], after.tile), (&tile[..1], before.tile), "{}", before.name);
        }
    }
}
