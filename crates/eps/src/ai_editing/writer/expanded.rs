//! The art of symbol instances written as their symbol's art. Baking makes outlines of all the type in
//! the art of an instance that it expands. Where the instance only recolors and moves its art, that type
//! is put back ([`type_back`]), so that it is written as type with its art style. Where the instance
//! doesn't place what baking left of its symbol's art as the canvas draws it, the art before baking is
//! placed and then baked ([`Writer::baked_where_placed`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Document, Effect, NineSliceMap, Node, NodeId, NodeKind, charge_symbol_art};
use vectorcraft_effects::{BakedCopies, with_copied_anchor_limit};

use super::copies::copied_anchor_limit;
use super::styles::{StyledMap, bakes_members, candidate, change_id, inline_type, is_type, members, styled_in, with_live_type, with_objects};
use super::{MAX_NEST, OBJECT_LIMIT, SYMBOL_LIMIT, SYMBOL_SLICE_EFFECTS, Writer, symbols};
use crate::ai_editing::bake_keeping_hidden;

/// The type that [`type_back`] put back that may be written with an art style, as it is before baking:
/// by the id of its instance and its own.
pub(in crate::ai_editing) type ExpandedType = HashMap<NodeId, StyledMap>;

/// Put the type of the symbols back in `baked`, what baking left of `doc`, in the art of the instances on
/// the layers that baking expands only to recolor and to move their art ([`only_moved`]): the type
/// as the instance places it, in its adjusted colors, and as baking leaves it there. It gets an id
/// of its own. Threaded type, type in perspective, type with inline graphics and clipping paths stay
/// outlines, and so does type whose Transforms' copies don't fit in the room that `copies`, those of
/// `baked`, leave.
pub(in crate::ai_editing) fn type_back(doc: &Document, baked: &mut Document, copies: BakedCopies) -> ExpandedType {
    let mut out = ExpandedType::new();
    let mut found = HashMap::new();
    doc.layers.iter().for_each(|l| find_moved(l, &mut found));
    if found.values().all(Option::is_none) {
        return out;
    }
    let threaded = doc.text_threads.iter().flatten().copied().collect();
    let mut placing = Placing { doc, threaded, room: copied_anchor_limit().saturating_sub(copies.anchors) };
    let mut layers = std::mem::take(&mut baked.layers);
    for layer in &mut layers {
        let changed = with_objects(layer, &mut |n| {
            let (instance, by) = (*found.get(&n.id)?)?;
            let (art, styled) = placing.typed_art(instance, by, n, baked)?;
            out.insert(n.id, styled);
            Some(art)
        });
        if let Some(changed) = changed {
            *layer = changed;
        }
    }
    baked.layers = layers;
    out
}

/// Add the symbol instances in `n`, art of the layers, to `found` by their ids, each with how far it moves
/// its art when it is one of [`only_moved`]; `None` for the others and for an id that several have.
/// Those in clipping paths, in graphs and in containers that baking changes itself are left out.
fn find_moved<'a>(n: &'a Arc<Node>, found: &mut HashMap<NodeId, Option<(&'a Node, Vec2)>>) {
    match &n.kind {
        NodeKind::SymbolInstance { .. } => {
            let moved = only_moved(n).map(|by| (&**n, by));
            found.entry(n.id).and_modify(|e| *e = None).or_insert(moved);
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if n.extras().graph.is_none() && !bakes_members(n) => {
            children.iter().skip(usize::from(n.clips())).for_each(|c| find_moved(c, found));
        }
        _ => {}
    }
}

/// How far instance `n` moves its symbol's art, when baking expands it for its color adjustments and for
/// Transforms that only move it and make no copies; `None` when it doesn't expand it, or for more:
/// other geometry effects, effects on its fill or stroke, perspective or scaled strokes.
fn only_moved(n: &Node) -> Option<Vec2> {
    if !vectorcraft_effects::needs_bake(n)
        || n.projection().is_some()
        || vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
        || n.appearance.items.iter().any(|i| !i.effects().is_empty())
    {
        return None;
    }
    let mut by = Vec2::ZERO;
    let mut rest = n.clone();
    rest.appearance.effects.clear();
    for e in n.appearance.effects.iter().filter(|e| !vectorcraft_effects::is_adjustment(&e.id)) {
        match vectorcraft_effects::transform_translation(e) {
            Some((v, 0)) => by += v,
            _ => rest.appearance.effects.push(e.clone()),
        }
    }
    (!vectorcraft_effects::needs_bake(&rest)).then_some(by)
}

/// Can art `n` be baked in a copy of the document and written from `doc`, the document itself? Not when
/// it places a symbol that `doc` doesn't have, holds opacity masks whose art needs baking, which is
/// baked apart from their objects, or has a color adjustment that can make new images, which only the
/// copy would have.
fn bakes_apart(n: &Node, doc: &Document) -> bool {
    let (mut known, mut pictures, mut adjusted) = (true, false, false);
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        known &= n.extras().mask.as_ref().is_none_or(|m| !vectorcraft_effects::needs_bake(&m.art));
        adjusted |= vectorcraft_effects::has_adjustment(n);
        pictures |= inline_type(n);
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                pictures = true;
                known &= doc.symbols.iter().any(|s| s.name == *symbol);
            }
            NodeKind::Image(_) | NodeKind::PlacedDocument(_) => pictures = true,
            _ => {}
        }
    });
    known && !(pictures && adjusted)
}

/// Does baking change anything in `n` but type, which an instance on the layers bakes where it puts it
/// ([`Writer::placed_type`])?
fn bakes_more_than_type(n: &Node) -> bool {
    match members(n) {
        Some(members) if !bakes_members(n) => members.iter().any(|c| bakes_more_than_type(c)),
        _ => !is_type(n) && vectorcraft_effects::needs_bake(n),
    }
}

/// Whether placement cuts the art (`check_art`) or the art of a linked mask in `reshaped_masks`.
fn cut_by_guides(art: &Node, map: NineSliceMap, doc: &Document, check_art: bool, reshaped_masks: &HashSet<NodeId>) -> bool {
    if map.one_cell(art, doc).is_some() {
        return false;
    }
    let plain = || art.appearance.items.iter().all(|i| matches!(i.paint(), Paint::None | Paint::Solid { .. }));
    let children: &[Arc<Node>] = match &art.kind {
        NodeKind::Path { .. } if plain() => {
            if check_art {
                return true;
            }
            &[]
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children,
        NodeKind::Compound { children, .. } if plain() => children,
        _ => return check_art && map.most_placed(art, doc) > art.count_with_masks() as u64,
    };
    children.iter().filter(|c| !c.is_ruler_guide()).any(|c| cut_by_guides(c, map, doc, check_art, reshaped_masks))
        || art
            .extras()
            .mask
            .as_ref()
            .is_some_and(|m| m.linked && cut_by_guides(&m.art, map, doc, reshaped_masks.contains(&m.art.id), reshaped_masks))
}

impl Writer<'_> {
    /// Write an instance as the art it places when it fits in the symbol budget.
    pub(super) fn expanded_instance(&mut self, n: &Node, symbol: &str, xf: Affine, source: &Arc<Node>) {
        let on_layers = self.on_live_layers();
        let Some((art, lent)) = self.place_expanded_instance(n, symbol, xf, source, on_layers) else {
            self.warn(SYMBOL_LIMIT);
            return;
        };
        self.nest += 1;
        self.drawn += 1;
        self.copied += 1;
        let expanded_mask_art = std::mem::replace(&mut self.expanded_mask_art, true);
        let copy = self.copy_start();
        self.instance_art(&art, lent, on_layers);
        self.copy_whole(copy);
        self.expanded_mask_art = expanded_mask_art;
        self.copied -= 1;
        self.drawn -= 1;
        self.nest -= 1;
    }

    /// Place the stained art through the live symbol's guide box. For unbaked art, check the estimate
    /// before placement and charge for the final art, including type baked in place.
    fn place_expanded_instance(&mut self, n: &Node, symbol: &str, xf: Affine, source: &Arc<Node>, on_layers: bool) -> Option<(Arc<Node>, StyledMap)> {
        let live = self.placing_doc(symbol);
        let map = live.symbol_slice_map(symbol, xf);
        let (stained, type_objects, unbaked) = self.instance_source(n, symbol, source, map.is_some());
        let count = |art: &Node| if map.is_some() { art.count_with_masks() as u64 } else { art.count() as u64 };
        let most = map.map_or_else(|| count(&stained), |m| m.most_placed(&stained, live)).saturating_add(type_objects);
        let mut used = self.symbol_nodes;
        let placed = charge_symbol_art(&mut used, most, || {
            let art = if let Some(map) = map {
                map.place(&stained, live)
            } else {
                let mut art = stained.clone();
                art.transform(xf, false);
                art
            };
            let charged = count(&art).saturating_add(if unbaked { 0 } else { type_objects });
            (art, charged)
        })?;
        let mut art = if unbaked {
            self.baked_where_placed(placed, on_layers)
        } else {
            self.symbol_nodes = used;
            self.warn_sliced_effects(symbol, &stained, map, live);
            placed
        };
        art.visible = true;
        art.locked = false;
        art.name = None;
        let (art, lent) = self.placed_type(art, on_layers);
        if unbaked {
            let actual = art.count_with_masks() as u64;
            charge_symbol_art(&mut self.symbol_nodes, actual, || ((), actual))?;
        }
        Some((art, lent))
    }

    /// Warn when the live guides cut reshaped art whose effects are applied before placement.
    fn warn_sliced_effects(&mut self, symbol: &str, art: &Node, map: Option<NineSliceMap>, live: &Document) {
        let Some(map) = map else { return };
        let Some(source) = self.live.symbols.iter().find(|s| s.name == symbol) else { return };
        let check_art = bakes_more_than_type(&source.art);
        let mut reshaped_masks = HashSet::new();
        vectorcraft_doc::swatches::walk_with_masks(&source.art, &mut |n| {
            if let Some(m) = n.extras().mask.as_ref().filter(|m| m.linked && vectorcraft_effects::needs_reshaping(&m.art)) {
                reshaped_masks.insert(m.art.id);
            }
        });
        if (check_art || !reshaped_masks.is_empty()) && cut_by_guides(art, map, live, check_art, &reshaped_masks) {
            self.warn(SYMBOL_SLICE_EFFECTS);
        }
    }

    /// The art of symbol `symbol` before baking, with the changes and the stain of instance `n`, when the
    /// instance can't place `art`, the symbol's art as [`Self::instance_source`] has it, as the canvas
    /// draws it: when its changes reach a part that baking made other art of
    /// ([`symbols::names_same_parts`]), or when 9-slice guides cut it (`sliced`) and effects reshape its
    /// objects, which can reach over the guides then. `None` for other instances, on a large canvas and
    /// for art that can't be baked on its own ([`bakes_apart`]).
    pub(super) fn unbaked_instance_art(&self, n: &Node, symbol: &str, art: &Node, sliced: bool) -> Option<Node> {
        if !self.symbols_live {
            return None;
        }
        let live = &self.live.symbols.iter().find(|s| s.name == symbol)?.art;
        if !(sliced && bakes_more_than_type(live)) && symbols::names_same_parts(live, art, &n.extras().symbol_overrides) {
            return None;
        }
        bakes_apart(live, self.doc).then(|| vectorcraft_brush::instance_art(live, n))
    }

    /// `art` from [`Self::unbaked_instance_art`] as an instance places it and baking leaves it there.
    /// When the instance is `on_layers`, the type that may be written with an art style is as it is
    /// before baking, for [`Self::placed_type`]. The copies that effects make in it count as made;
    /// when they don't fit in the room for copies, the art is baked without them, with a warning.
    pub(super) fn baked_where_placed(&mut self, art: Node, on_layers: bool) -> Node {
        let art = Arc::new(art);
        let Some(baked) = self.baked_with_symbols(&art) else { return Arc::unwrap_or_clone(art) };
        if !on_layers {
            return Arc::unwrap_or_clone(baked);
        }
        let typed = with_live_type(&art, &baked, &mut vec![], &mut |_, n, made| {
            let kept = !is_type(made) && candidate(n, false) && !(inline_type(n) && vectorcraft_effects::has_adjustment(n));
            kept.then(|| n.clone())
        });
        Arc::unwrap_or_clone(typed.unwrap_or(baked))
    }

    /// `art` baked in a document of the symbols before baking, as [`bake_keeping_hidden`] bakes the layers.
    /// Returns `None` when baking doesn't change the art. If baking leaves out copies at the anchor
    /// limit, the whole room counts as made and the writer warns.
    fn baked_with_symbols(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        let room = self.copied_anchor_room().min(self.made_room());
        let mut doc = self.scratch_doc().clone();
        doc.symbols.clone_from(&self.live.symbols);
        doc.layers = vec![Arc::new(Node::group(NodeId(0), vec![art.clone()]))];
        let (baked, copies) = with_copied_anchor_limit(room, || bake_keeping_hidden(&doc, &[], MAX_NEST));
        let made = if copies.left_out { room.max(copies.anchors) } else { copies.anchors };
        self.made_anchors = self.made_anchors.saturating_add(made);
        if copies.left_out {
            self.warn(OBJECT_LIMIT);
        }
        let mut baked = baked?;
        let art = baked.layers.first().and_then(|l| l.children()?.first().cloned());
        // The ids that baking gave are used up.
        baked.layers.clear();
        baked.symbols.clone_from(&self.doc.symbols);
        self.scratch = Some(baked);
        art
    }
}

/// What [`type_back`] puts type back with.
struct Placing<'a> {
    /// The document before baking.
    doc: &'a Document,
    /// The frames of its threads.
    threaded: HashSet<NodeId>,
    /// How many anchors the copies that the type's Transforms make may still hold.
    room: usize,
}

impl Placing<'_> {
    /// `art`, what baking made of `instance`, which moves its symbol's art by `by`, with that art's type
    /// put back, and the type among it that may be written with an art style. `None` when no type is.
    /// `baked`: the document that `art` is in.
    fn typed_art(&mut self, instance: &Node, by: Vec2, art: &Arc<Node>, baked: &mut Document) -> Option<(Arc<Node>, StyledMap)> {
        let NodeKind::SymbolInstance { symbol, xf } = &instance.kind else { return None };
        let [outlined] = art.children()?.as_slice() else { return None };
        let source = &self.doc.symbols.iter().find(|s| s.name == *symbol)?.art;
        if !super::holds_text(source) {
            return None;
        }
        let mut live = self.doc.place_symbol_art(symbol, &vectorcraft_doc::symbol_overrides::instance_art(source, instance), *xf)?;
        live.transform(Affine::translate(by), false);
        let own = &instance.appearance.effects;
        let adjustments: Vec<Effect> = own.iter().filter(|e| vectorcraft_effects::is_adjustment(&e.id)).cloned().collect();
        let mut styled = StyledMap::new();
        let typed = with_live_type(&Arc::new(live), outlined, &mut vec![], &mut |_, n, outlines| {
            self.typed(n, outlines, &adjustments, baked, &mut styled).map(Arc::new)
        })?;
        let mut out = (**art).clone();
        *out.children_mut()?.first_mut()? = typed;
        Some((Arc::new(out), styled))
    }

    /// Type `n`, as an instance with the color adjustments `adjustments` places it, as baking leaves it, in
    /// place of `outlines`, which baking made of it. It is added to `styled` as it is before baking when
    /// it may be written with an art style. Returns `None` when it stays outlines. If baking leaves out
    /// copies at the anchor limit, the type stays outlined and the remaining room drops to zero.
    fn typed(&mut self, n: &Arc<Node>, outlines: &Node, adjustments: &[Effect], baked: &mut Document, styled: &mut StyledMap) -> Option<Node> {
        if is_type(outlines) || self.threaded.contains(&n.id) || n.projection().is_some() || inline_type(n) {
            return None;
        }
        let mut around = Node::group(NodeId(0), vec![n.clone()]);
        around.appearance.effects = adjustments.to_vec();
        let adjusted = vectorcraft_effects::adjust_in_document(baked, &around, None).unwrap_or(around);
        let mut own = (**adjusted.children()?.first()?).clone();
        // Baking has made the art of its opacity mask what it draws.
        own.extras_mut().mask.clone_from(&outlines.extras().mask);
        let own = Arc::new(own);
        let as_baked = if vectorcraft_effects::needs_bake(&own) {
            // Random effects draw by the id that the type has in the symbol.
            let (made, copies) = with_copied_anchor_limit(self.room, || vectorcraft_effects::bake_art(baked, &own));
            let used = if copies.left_out { self.room.max(copies.anchors) } else { copies.anchors };
            self.room = self.room.saturating_sub(used);
            made.filter(|_| !copies.left_out)?
        } else {
            (*own).clone()
        };
        let id = baked.alloc_id();
        let with_id = |mut n: Node| {
            change_id(&mut n, own.id, id);
            n
        };
        for n in styled_in(std::slice::from_ref(&own), is_type, false).into_values() {
            styled.insert(id, Arc::new(with_id((*n).clone())));
        }
        Some(with_id(as_baked))
    }
}
