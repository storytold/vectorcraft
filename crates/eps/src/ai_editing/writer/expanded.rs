//! The art of symbol instances written as their symbol's art. Baking makes outlines of all the type in
//! the art of an instance that it expands. Where the instance only recolors and moves its art, that type
//! is put back ([`type_back`]), so that it is written as type with its art style. Where the instance
//! doesn't place what baking left of its symbol's art as the canvas draws it, the art before baking is
//! placed and then baked ([`Writer::baked_where_placed`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::random_transform::number;
use vectorcraft_doc::{AppearanceItem, Document, Effect, NineSliceMap, Node, NodeId, NodeKind, Symbol, charge_symbol_art};
use vectorcraft_effects::{BakedCopies, noting_incomplete_effects_as_drawn, with_copied_anchor_limit};

use super::blends::symbols_shown;
use super::copies::copied_anchor_limit;
use super::styles::{StyledMap, bakes_members, candidate, change_id, inline_type, is_type, members, styled_in, with_live_type, with_objects};
use super::{INCOMPLETE_EFFECTS, MAX_NEST, SYMBOL_LIMIT, SYMBOL_SIZE_EFFECTS, SYMBOL_SLICE_EFFECTS, Writer, symbols, texts};
use crate::ai_editing::bake_art_keeping_hidden;

/// The type that [`type_back`] put back that may be written with an art style, as it is before baking:
/// by the id of its instance and its own.
pub(in crate::ai_editing) type ExpandedType = HashMap<NodeId, StyledMap>;

/// Put the type of the symbols back in `baked`, what baking left of `doc`, in the art of the instances on
/// the layers that baking expands only to recolor and to move their art ([`only_moved`]): the type
/// as the instance places it, in its adjusted colors, and as baking leaves it there. It gets an id
/// of its own. Threaded type, type in perspective, type with inline graphics and clipping paths stay
/// outlines, and so does type whose Transforms' copies don't fit in the room that `copies`, those of
/// `baked`, leave. Returns the type that may be written with an art style and whether baking the
/// type put back left an effect incomplete. Records the ids of type with moved strokes in `placed_strokes`.
pub(in crate::ai_editing) fn type_back(
    doc: &Document,
    baked: &mut Document,
    copies: BakedCopies,
    placed_strokes: &mut HashSet<NodeId>,
) -> (ExpandedType, bool) {
    let mut out = ExpandedType::new();
    let mut found = HashMap::new();
    doc.layers.iter().for_each(|l| find_moved(l, &mut found));
    if found.values().all(Option::is_none) {
        return (out, false);
    }
    let threaded = doc.text_threads.iter().flatten().copied().collect();
    let mut placing = Placing { doc, threaded, room: copied_anchor_limit().saturating_sub(copies.anchors), incomplete: false, placed_strokes };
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
    (out, placing.incomplete)
}

/// Does baking `doc` make outlines of type in the art of a symbol instance that it expands for the
/// instance's own effects or perspective, or for the effects of an object around it? `baked` includes the
/// type that [`type_back`] restores, and `put_back` tracks that type.
pub(in crate::ai_editing) fn outlines_instance_type(doc: &Document, baked: &Document, put_back: &ExpandedType) -> bool {
    let mut types = ShownType::new(doc);
    let mut loses_type = |before: &[Arc<Node>], after: &[Arc<Node>], put_back: Option<&ExpandedType>| {
        // Instances with one id in this tree show at least the least of their counts.
        let mut shown: HashMap<NodeId, usize> = HashMap::new();
        // The instances inside an object with a color adjustment, which each of them takes.
        let mut adjusted: HashSet<NodeId> = HashSet::new();
        // The shown instances inside a group or layer whose geometry effects reshape their art.
        let mut reshaped: HashSet<NodeId> = HashSet::new();
        for root in before {
            if root.visible {
                note_reshaped_instances(root, false, &mut reshaped);
            }
            vectorcraft_doc::swatches::walk_with_masks_once(root, &mut HashSet::new(), &mut |n| {
                if n.children().is_some() && !adjusted.contains(&n.id) && vectorcraft_effects::has_adjustment(n) {
                    n.walk(&mut |c| {
                        adjusted.insert(c.id);
                    });
                }
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                    && n.id != NodeId(0)
                    && (adjusted.contains(&n.id) || reshaped.contains(&n.id) || vectorcraft_effects::needs_bake(n))
                {
                    let count = types.in_symbol(symbol, 0);
                    shown.entry(n.id).and_modify(|c| *c = count.min(*c)).or_insert(count);
                }
            });
        }
        shown.retain(|_, count| *count > 0);
        // Other expanded symbols can contain unrelated objects with the same id, so keep the largest count per id.
        let mut retained: HashMap<NodeId, usize> = HashMap::new();
        for root in after.iter().take_while(|_| !shown.is_empty()) {
            vectorcraft_doc::swatches::walk_with_masks_once(root, &mut HashSet::new(), &mut |n| {
                if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    reshaped.remove(&n.id);
                } else if shown.contains_key(&n.id) {
                    let count = types.of(n, put_back.and_then(|types| types.get(&n.id)), 0, false);
                    retained.entry(n.id).and_modify(|c| *c = count.max(*c)).or_insert(count);
                }
            });
        }
        // The art of a reshaped instance can have ids of its own: without its id in the baked art, its type
        // is outlines.
        shown.into_iter().any(|(id, count)| retained.get(&id).map_or(reshaped.contains(&id), |&kept| kept < count))
    };
    loses_type(&doc.layers, &baked.layers, Some(put_back))
        || doc
            .symbols
            .iter()
            .zip(&baked.symbols)
            .any(|(before, after)| before.name == after.name && loses_type(std::slice::from_ref(&before.art), std::slice::from_ref(&after.art), None))
        || doc.patterns.iter().zip(&baked.patterns).any(|(before, after)| before.name == after.name && loses_type(&before.art, &after.art, None))
}

/// Add to `out` the symbol instances that `n`, a shown object, shows inside a group or layer whose geometry
/// effects reshape their art ([`vectorcraft_effects::reaches_instances`]). `inside`: `n` is in such a one.
fn note_reshaped_instances(n: &Node, inside: bool, out: &mut HashSet<NodeId>) {
    if inside && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        out.insert(n.id);
    }
    let inside = inside || vectorcraft_effects::reaches_instances(&n.appearance.effects);
    let members = n.children_over_clipping_path().skip(usize::from(n.clips())).filter(|c| c.visible);
    members.for_each(|c| note_reshaped_instances(c, inside, out));
}

/// Counts the objects of type that draw something ([`texts::draws`]) that art shows.
struct ShownType<'a> {
    /// The art of the document's symbols, by name.
    art: HashMap<&'a str, &'a Node>,
    /// How many each symbol looked at so far shows, by its name and how many symbols deep it was.
    known: HashMap<(&'a str, u32), usize>,
}

impl<'a> ShownType<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut art: HashMap<&str, &Node> = HashMap::new();
        for s in &doc.symbols {
            art.entry(&s.name).or_insert(&s.art);
        }
        Self { art, known: HashMap::new() }
    }

    /// How many an instance of symbol `name` shows, `nest` symbols deep: 0 from [`MAX_NEST`] on.
    fn in_symbol(&mut self, name: &str, nest: u32) -> usize {
        let Some((&name, &art)) = self.art.get_key_value(name).filter(|_| nest < MAX_NEST) else { return 0 };
        if let Some(known) = self.known.get(&(name, nest)) {
            return *known;
        }
        let count = self.of(art, None, nest + 1, false);
        self.known.insert((name, nest), count);
        count
    }

    /// How many `n`, taken as shown, holds in its groups and live objects and in the symbols that they
    /// show, clipping paths aside. An object of `put_back`, which baking may have made art of, counts as the
    /// type it is written as.
    fn of(&mut self, n: &Node, put_back: Option<&StyledMap>, nest: u32, in_blend: bool) -> usize {
        if put_back.is_some_and(|types| types.contains_key(&n.id)) {
            return 1;
        }
        match &n.kind {
            NodeKind::Text(t) => usize::from(texts::draws(n, t)),
            NodeKind::SymbolInstance { symbol, .. } => self.in_symbol(symbol, nest),
            _ => {
                let blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
                let members = n.children_over_clipping_path().skip(usize::from(n.clips())).filter(|c| blend || c.visible);
                members.fold(0, |sum: usize, c| sum.saturating_add(self.of(c, put_back, nest, blend)))
            }
        }
    }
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
        NodeKind::Layer { .. } | NodeKind::Group { .. } if n.extras().graph.is_none() && !bakes_members(n) => {
            n.children_over_clipping_path().skip(usize::from(n.clips())).for_each(|c| find_moved(c, found));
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
/// it places a symbol that `doc` doesn't have, holds template sublayers, which the effects around them
/// don't read, or opacity masks whose art needs baking, which is baked apart from their objects, or has
/// a color adjustment that can make new images, which only the copy would have.
fn bakes_apart(n: &Node, doc: &Document) -> bool {
    let (mut known, mut pictures, mut adjusted) = (true, false, false);
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| {
        known &= !n.is_template() && n.extras().mask.as_ref().is_none_or(|m| !vectorcraft_effects::needs_bake(&m.art));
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

/// The symbols whose art has effects that change its shape, which the canvas applies after an instance
/// has placed the art, by how the instance changes what they give.
#[derive(Default)]
pub(in crate::ai_editing) struct ShapedSymbols {
    /// Those with an effect that has a length of its own, such as Offset Path, and those that show one of
    /// them at any depth, but for those only in [`Self::kept`]: only an instance that moves the art leaves
    /// its result as it is.
    pub(super) sized: HashSet<String>,
    /// Those with another one, such as a Warp, which follows the art's box but not a turn, a mirror or
    /// a stretch of it, and those that show one of these at any depth and none of [`Self::sized`].
    pub(super) upright: HashSet<String>,
    /// Those with one of either kind in an opacity mask, or whose art can't be baked on its own
    /// ([`bakes_apart`]), and those that show one of them at any depth.
    pub(super) kept: HashSet<String>,
}

impl ShapedSymbols {
    /// Those of `doc`, which isn't baked yet. Symbols where only type has such effects aren't among
    /// them: [`super::styles::unbaked_type`] tells of them.
    pub(in crate::ai_editing) fn of(doc: &Document) -> Self {
        let mut found = Self::default();
        let mut shown_by: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in &doc.symbols {
            walk_drawn(&s.art, true, false, Some(&mut HashSet::new()), &mut |n, _| {
                for symbol in symbols_shown(n) {
                    shown_by.entry(symbol).or_default().push(&s.name);
                }
            });
            let (mut shaped, mut sized, mut masked) = (false, false, false);
            let mut masks = HashSet::new();
            walk_drawn(&s.art, true, false, None, &mut |n, in_blend| {
                // The masks in a symbol's art are baked in its own space, type in them too, and an instance
                // scales the result. The effects that the definition keeps live there are read back at their
                // size, but another app can scale them with the instance.
                if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled)
                    && masks.insert(Arc::as_ptr(&m.art))
                {
                    walk_drawn(&m.art, true, false, Some(&mut masks), &mut |n, in_blend| {
                        masked |= shaping_effects(&with_drawn_rows(n, in_blend)).0;
                    });
                }
                if !is_type(n) {
                    let (any, with_lengths) = shaping_effects(&with_drawn_rows(n, in_blend));
                    (shaped, sized) = (shaped || any, sized || with_lengths);
                }
            });
            let into = match (masked || (shaped && !bakes_apart(&s.art, doc)), sized) {
                (true, _) => &mut found.kept,
                (false, true) => &mut found.sized,
                (false, false) if shaped => &mut found.upright,
                _ => continue,
            };
            into.insert(s.name.clone());
        }
        // Baking can make art of an instance in a symbol, as for a Warp or a Pathfinder effect on or around it,
        // with the lengths of its symbol's effects in it, so a symbol that shows one with lengths has them too.
        // Those that show one that is kept show the shaped art in it as well.
        let (with_lengths, shaped) = (showing(&shown_by, &found.sized), showing(&shown_by, &found.upright));
        for s in doc.symbols.iter().filter(|s| with_lengths.contains(s.name.as_str()) || shaped.contains(s.name.as_str())) {
            let known = found.sized.contains(&s.name) || found.upright.contains(&s.name);
            if found.kept.contains(&s.name) {
                continue;
            }
            if !known && !bakes_apart(&s.art, doc) {
                found.kept.insert(s.name.clone());
            } else if with_lengths.contains(s.name.as_str()) {
                found.upright.remove(&s.name);
                found.sized.insert(s.name.clone());
            } else if !known {
                found.upright.insert(s.name.clone());
            }
        }
        // An instance of a symbol that shows one of those kept as they are scales it as well.
        let holders = showing(&shown_by, &found.kept);
        found.kept.extend(holders.into_iter().map(str::to_owned));
        found
    }

    /// Does an instance that places the art of `symbol` by `xf` change what its effects give?
    pub(super) fn changed_by(&self, symbol: &str, xf: Affine) -> bool {
        (self.sized.contains(symbol) && !symbols::only_moves(xf)) || (self.upright.contains(symbol) && !scales_evenly(xf))
    }

    /// The names of all of them that can be baked where they are placed.
    pub(in crate::ai_editing) fn bakeable(&self) -> impl Iterator<Item = &String> {
        self.sized.iter().chain(&self.upright)
    }
}

/// The symbols that show one of `shown` at any depth. `shown_by` holds the symbols whose art shows each
/// symbol ([`symbols_shown`]).
fn showing<'a>(shown_by: &HashMap<&'a str, Vec<&'a str>>, shown: &HashSet<String>) -> HashSet<&'a str> {
    let holders = |name: &str| shown_by.get(name).into_iter().flatten().copied();
    let mut found: HashSet<&'a str> = shown.iter().flat_map(|name| holders(name)).collect();
    let mut todo: Vec<&'a str> = found.iter().copied().collect();
    while let Some(name) = todo.pop() {
        todo.extend(holders(name).filter(|holder| found.insert(*holder)));
    }
    found
}

/// Does `xf` scale evenly, without a turn or a mirror?
fn scales_evenly(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let near = 1e-9 * a.abs().max(1.0);
    a > 0.0 && (a - d).abs() < near && b.abs() < near && c.abs() < near
}

/// Calls `f` for `n` and what is in it as far as the canvas draws it: not for template layers and hidden
/// objects, but for those that the steps of a blend can show (`in_blend`, which `f` also gets). With `masks`,
/// the art of enabled opacity masks counts too, once where objects share it, and `masks` holds the art visited.
/// A clipping path counts, and so does `n` when it is the `root` of a symbol's or mask's art. So do objects at
/// 0% opacity, which can cut their shape out of a knockout group.
fn walk_drawn<'a>(n: &'a Node, root: bool, in_blend: bool, mut masks: Option<&mut HashSet<*const Node>>, f: &mut dyn FnMut(&'a Node, bool)) {
    let hidden = !root && !n.visible && !n.is_clipping_path();
    if (hidden && !in_blend) || n.is_template() {
        return;
    }
    f(n, in_blend);
    if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled)
        && let Some(seen) = masks.as_deref_mut()
        && seen.insert(Arc::as_ptr(&m.art))
    {
        walk_drawn(&m.art, true, false, Some(seen), f);
    }
    let in_blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
    for c in n.children().into_iter().flatten() {
        walk_drawn(c, false, in_blend, masks.as_deref_mut(), f);
    }
}

/// `n` without its fills and strokes that draw nothing: those that are hidden, and those without a paint or
/// a width, which the steps of a blend (`in_blend`) can still show. The art of a symbol instance takes the
/// effects of its rows whatever their paint.
fn with_drawn_rows(n: &Node, in_blend: bool) -> Cow<'_, Node> {
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let draws = |i: &AppearanceItem| i.visible() && (instance || in_blend || vectorcraft_effects::draws(i));
    if n.appearance.items.iter().all(|i| i.effects().is_empty() || draws(i)) {
        return Cow::Borrowed(n);
    }
    let mut n = n.clone();
    n.appearance.items.retain(draws);
    Cow::Owned(n)
}

/// Has `n` itself an effect that changes its shape, on a fill or stroke too, and has one of them a
/// length of its own? A plug-in's can have lengths that nothing tells of.
fn shaping_effects(n: &Node) -> (bool, bool) {
    let effects = || n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).filter(|e| e.visible);
    let own_size = vectorcraft_effects::has_crop_marks(n)
        || vectorcraft_effects::has_vector_bevel(n)
        || vectorcraft_effects::addons::halftone::has_halftone(n)
        || vectorcraft_effects::has_plugin_effect(n);
    let solid = vectorcraft_effects::has_revolve(n) || vectorcraft_effects::has_solid(n);
    // Glyph outlines and the open or closed parts of a path are the same at any size and direction.
    let same = |e: &Effect| e.id == "path.outlineObject" || vectorcraft_doc::open_fills::is_part_effect(&e.id);
    let geometry = |e: &&Effect| vectorcraft_effects::is_geometry(&e.id) && !same(e);
    // A Transform's bounds take in what a shadow or another raster effect before it paints.
    let moves = |e: &Effect| e.id == "distort.transform";
    let past_art = effects().any(moves) && effects().any(|e| vectorcraft_effects::is_raster(&e.id) || !e.params["_rasterEffects"].is_null());
    // Trap adds strips of its own thickness to the members of a group or layer. The other Pathfinder effects
    // give the same shapes at any size and direction, but for their precision.
    let traps = vectorcraft_effects::has_pathfinder(n) && n.appearance.effects.iter().any(|e| e.visible && e.id == vectorcraft_effects::TRAP);
    let sized = own_size || solid || past_art || traps || effects().filter(geometry).any(has_length);
    (sized || effects().any(|e| geometry(&e)), sized)
}

/// Has `e` a length other than 0 among the parameters it works with? Roughen has its points per inch,
/// Outline Stroke the stroke's weight, and a Warp or Twist can measure the art with its strokes.
fn has_length(e: &Effect) -> bool {
    if matches!(e.id.as_str(), "distort.roughen" | "path.outlineStroke") {
        return true;
    }
    let params = vectorcraft_effects::merged_params(&e.id, &e.params);
    let mut scaled = Effect { params: params.clone(), ..e.clone() };
    vectorcraft_effects::scale_effect(&mut scaled, 2.0);
    vectorcraft_effects::flag(&params, vectorcraft_effects::STROKE_BOUNDS, false)
        || scaled.params.as_object().is_some_and(|all| all.keys().any(|key| number(&scaled.params, key) != number(&params, key)))
}

/// Note in `kept`, by id, whether baking keeps the shape of each object of `n`, the art of its opacity
/// masks included: no effect of the object, or of one around it (`reshaped`), changes its geometry.
/// Objects with one id keep theirs only when all of them do. `seen`: the art of the masks looked at, by its
/// address, with the `reshaped` it was looked at with.
fn note_kept_shapes(n: &Node, reshaped: bool, seen: &mut HashSet<(*const Node, bool)>, kept: &mut HashMap<NodeId, bool>) {
    let reshaped = reshaped
        || if members(n).is_some() {
            // What the container has itself, whatever its members hold.
            let mut own = n.clone();
            if let Some(children) = own.children_mut() {
                children.clear();
            }
            vectorcraft_effects::needs_reshaping(&own)
        } else {
            vectorcraft_effects::needs_reshaping(n)
        };
    kept.entry(n.id).and_modify(|k| *k &= !reshaped).or_insert(!reshaped);
    n.children().into_iter().flatten().for_each(|c| note_kept_shapes(c, reshaped, seen, kept));
    if let Some(m) = n.extras().mask.as_ref()
        && seen.insert((Arc::as_ptr(&m.art), reshaped))
    {
        note_kept_shapes(&m.art, reshaped, seen, kept);
    }
}

/// Whether placement cuts an object of `art` or of its linked masks that baking has reshaped: one that
/// `kept` ([`note_kept_shapes`]) doesn't tell keeps its shape. Type that still has its geometry effects
/// is baked after placement ([`Writer::placed_type`]). `seen`: the art of the masks looked at for the same
/// placement, by its address.
fn cut_by_guides(art: &Node, map: NineSliceMap, doc: &Document, kept: &HashMap<NodeId, bool>, seen: &mut HashSet<*const Node>) -> bool {
    if map.one_cell(art, doc).is_some() || (is_type(art) && vectorcraft_effects::needs_reshaping(art)) {
        return false;
    }
    let reshaped = kept.get(&art.id) != Some(&true);
    let plain = || art.appearance.items.iter().all(|i| matches!(i.paint(), Paint::None | Paint::Solid { .. }));
    let children: &[Arc<Node>] = match &art.kind {
        NodeKind::Path { .. } if plain() => {
            if reshaped {
                return true;
            }
            &[]
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children,
        NodeKind::Compound { children, .. } if plain() => children,
        _ => {
            if map.most_placed(art, doc) <= art.count_with_masks() as u64 {
                return false;
            }
            if reshaped {
                return true;
            }
            &[]
        }
    };
    children.iter().filter(|c| !c.is_ruler_guide()).any(|c| cut_by_guides(c, map, doc, kept, seen))
        || (art.extras().mask.as_ref()).is_some_and(|m| m.linked && seen.insert(Arc::as_ptr(&m.art)) && cut_by_guides(&m.art, map, doc, kept, seen))
}

impl<'a> Writer<'a> {
    /// Write an instance as the art it places when it fits in the symbol budget. `xf` and `source`: the
    /// transform and the symbol's art that [`Self::symbol_placement`] gives.
    pub(super) fn expanded_instance(&mut self, n: &Node, symbol: &str, xf: Affine, source: &Arc<Node>) {
        let on_layers = self.on_live_layers();
        let full = self.places_at_full_size(symbol);
        let Some((art, lent)) = self.place_expanded_instance(n, symbol, xf, source, on_layers) else {
            self.symbols_left_out += 1;
            self.warn(SYMBOL_LIMIT);
            return;
        };
        self.nest += 1;
        self.drawn += 1;
        self.warn_symbol_copy(symbol);
        self.placed_symbol_art(art, lent, full, on_layers);
        self.drawn -= 1;
        self.nest -= 1;
    }

    /// Place the stained art through the live symbol's guide box. The placed objects are charged before
    /// any of them is baked, and stay charged when baking leaves fewer or the art is left out. The
    /// objects that baking adds to unbaked art are charged after it, those of type baked in place among
    /// them. If that charge fails, later instances of the same symbol that need baking in place are
    /// skipped before placement or charging. Other art is charged for its type as if each 9-slice cell
    /// had a piece of it, and that charge falls to what baking made of the pieces that there are.
    /// Art placed at the document's own size ([`Self::places_at_full_size`]) is looked through with its
    /// opacity masks ([`Self::node_on_canvas`]), which count then too.
    #[inline(never)]
    fn place_expanded_instance(&mut self, n: &Node, symbol: &str, xf: Affine, source: &Arc<Node>, on_layers: bool) -> Option<(Arc<Node>, StyledMap)> {
        let live = self.placing_doc(symbol);
        let full = self.places_at_full_size(symbol);
        let map = live.symbol_slice_map(symbol, xf);
        let (stained, type_objects, unbaked) = self.instance_source(n, symbol, source, xf, map.is_some());
        if unbaked && self.over_budget_baked_symbols.contains(symbol) {
            return None;
        }
        let count = |art: &Node| if map.is_some() || full { art.count_with_masks() as u64 } else { art.count() as u64 };
        let most = map.map_or_else(|| count(&stained), |m| m.most_placed(&stained, live)).saturating_add(type_objects);
        let (placed, charged) = charge_symbol_art(&mut self.symbol_nodes, most, || {
            let art = if let Some(map) = map {
                map.place(&stained, live)
            } else {
                let mut art = stained.clone();
                art.transform(xf, false);
                art
            };
            let charged = count(&art).saturating_add(type_objects);
            ((art, charged), charged)
        })?;
        let mut art = if unbaked {
            self.baked_where_placed(placed, on_layers)
        } else {
            self.warn_sliced_effects(symbol, &stained, map, live);
            placed
        };
        art.visible = true;
        art.locked = false;
        art.name = None;
        let (art, lent) = self.placed_type(art, on_layers);
        if unbaked {
            let added = count(&art).saturating_sub(charged);
            if charge_symbol_art(&mut self.symbol_nodes, added, || ((), added)).is_none() {
                self.over_budget_baked_symbols.insert(symbol.to_owned());
                return None;
            }
        } else if type_objects > 0 {
            let least = charged.saturating_sub(type_objects);
            self.symbol_nodes = self.symbol_nodes.saturating_sub(charged.saturating_sub(count(&art).max(least)));
        }
        Some((art, lent))
    }

    /// The art of an inline graphic of `symbol`, put in place by `place`. `source` is the symbol's art, and
    /// whether it is the art before baking ([`Self::live_shaped_art`]), which is baked in place then. It is
    /// charged as an instance's is ([`Self::place_expanded_instance`]): the objects of `source`, with those
    /// of its masks when it is placed at the document's own size (`full`), and then those that baking adds.
    /// `None`, with a warning, when it doesn't fit.
    pub(super) fn placed_inline_art(
        &mut self,
        symbol: &str,
        (source, unbaked): (&Arc<Node>, bool),
        full: bool,
        place: impl FnOnce(&mut Node),
    ) -> Option<Node> {
        if unbaked && self.over_budget_baked_symbols.contains(symbol) {
            return self.over_symbol_limit(symbol);
        }
        if !self.take_symbol(source, full) {
            return None;
        }
        let mut art = (*self.art_to_copy(source)).clone();
        #[cfg(test)]
        super::NAMES_COPIED.with(|c| c.set(c.get() + super::copies::long_names(&art)));
        place(&mut art);
        if unbaked {
            let count = |art: &Node| if full { art.count_with_masks() as u64 } else { art.count() as u64 };
            let placed = count(&art);
            art = self.baked_where_placed(art, false);
            let added = count(&art).saturating_sub(placed);
            if charge_symbol_art(&mut self.symbol_nodes, added, || ((), added)).is_none() {
                return self.over_symbol_limit(symbol);
            }
        }
        Some(art)
    }

    /// Leave out an inline graphic of `symbol` whose effects make more art than fits, and those of it that
    /// come after.
    fn over_symbol_limit(&mut self, symbol: &str) -> Option<Node> {
        self.over_budget_baked_symbols.insert(symbol.to_owned());
        self.symbols_left_out += 1;
        self.warn(SYMBOL_LIMIT);
        None
    }

    /// Warn when the live guides cut reshaped art whose effects are applied before placement.
    fn warn_sliced_effects(&mut self, symbol: &str, art: &Node, map: Option<NineSliceMap>, live: &Document) {
        let Some(map) = map else { return };
        let Some(source) = self.live.symbols.iter().find(|s| s.name == symbol) else { return };
        let mut kept = HashMap::new();
        note_kept_shapes(&source.art, false, &mut HashSet::new(), &mut kept);
        if kept.values().any(|k| !k) && cut_by_guides(art, map, live, &kept, &mut HashSet::new()) {
            self.warn(SYMBOL_SLICE_EFFECTS);
        }
    }

    /// The art of symbol `symbol` before baking, with the changes and the stain of instance `n`, when the
    /// instance can't place `art`, the symbol's art as [`Self::instance_source`] has it, as the canvas
    /// draws it: when its changes reach a part that baking made other art of
    /// ([`symbols::names_same_parts`]), when 9-slice guides cut it (`sliced`) and effects reshape its
    /// objects, which can reach over the guides then, or when `xf`, which places it, changes what its effects
    /// give ([`ShapedSymbols::changed_by`]). `None` for other instances and for art that can't be baked on
    /// its own ([`bakes_apart`]). On a large canvas it is given only for the last reason
    /// ([`Self::live_shaped_art`]). It has short names for the long ones ([`Self::art_to_copy`]).
    pub(super) fn unbaked_instance_art(&mut self, n: &Node, symbol: &str, art: &Node, xf: Affine, sliced: bool) -> Option<Node> {
        if let Some(live) = self.live_shaped_art(symbol, xf) {
            return Some(vectorcraft_brush::instance_art(&self.art_to_copy(live), n));
        }
        if !self.symbols_live {
            return None;
        }
        let doc = self.live;
        let live = &doc.symbols.iter().find(|s| s.name == symbol)?.art;
        if !(sliced && bakes_more_than_type(live)) && symbols::names_same_parts(live, art, &n.extras().symbol_overrides) {
            return None;
        }
        bakes_apart(live, self.doc).then(|| vectorcraft_brush::instance_art(&self.art_to_copy(live), n))
    }

    /// The art before baking of `symbol`, to bake where `xf` places it, when that changes what its effects
    /// give ([`ShapedSymbols::changed_by`]). On a large canvas it is placed at the document's own size
    /// ([`Self::places_at_full_size`]), but in a pattern's tiles and a symbol's definition, which take the
    /// baked art with a warning.
    pub(super) fn live_shaped_art(&mut self, symbol: &str, xf: Affine) -> Option<&'a Arc<Node>> {
        // On a large canvas `xf` has the scale of the canvas in it, but for art placed at full size.
        let reduced = self.writes_reduced_art() && !self.places_at_full_size(symbol);
        self.warn_kept_effects(symbol, if reduced { Affine::scale(self.canvas_scale) * xf } else { xf });
        if !self.shaped_symbols.changed_by(symbol, xf) {
            return None;
        }
        if !self.symbols_live && !self.places_at_full_size(symbol) {
            self.warn(SYMBOL_SIZE_EFFECTS);
            return None;
        }
        let doc = self.live;
        doc.symbols.iter().find(|s| s.name == symbol).map(|s| &s.art)
    }

    /// Warn when `xf` does more than move the art of `symbol`, whose effects can't be applied there.
    pub(super) fn warn_kept_effects(&mut self, symbol: &str, xf: Affine) {
        if self.shaped_symbols.kept.contains(symbol) && !symbols::only_moves(xf) {
            self.warn(SYMBOL_SIZE_EFFECTS);
        }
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

    /// The symbols of the live document and its placed files before baking.
    fn symbols_for_baking(&self) -> Vec<Symbol> {
        match self.live.with_placed_art() {
            Cow::Borrowed(doc) => doc.symbols.clone(),
            Cow::Owned(doc) => doc.symbols,
        }
    }

    /// `art` baked with live and mounted symbols, keeping hidden members. The containers whose hidden members
    /// are without the effects of the others then are added to [`Self::hidden_moved`].
    /// Returns `None` when baking doesn't change the art. If baking leaves out copies at the anchor
    /// limit, the whole room counts as made and the writer warns. Blend steps that were made and then
    /// dropped for the copies in their keys count as made too ([`BakedCopies::steps_refused`]). It warns too
    /// when an effect could not be applied in full.
    fn baked_with_symbols(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        let room = self.copied_anchor_room().min(self.made_room());
        let mut live_symbols = self.live_symbols.take().unwrap_or_else(|| self.symbols_for_baking());
        let doc = self.scratch_doc();
        let group = Arc::new(Node::group(NodeId(0), vec![art.clone()]));
        std::mem::swap(&mut doc.symbols, &mut live_symbols);
        let bake = || {
            let mut moved = HashSet::new();
            let art = with_copied_anchor_limit(room, || bake_art_keeping_hidden(doc, &group, MAX_NEST, &mut moved));
            (art, moved)
        };
        let (((baked, copies), moved), incomplete) = noting_incomplete_effects_as_drawn(bake);
        std::mem::swap(&mut doc.symbols, &mut live_symbols);
        self.live_symbols = Some(live_symbols);
        self.hidden_moved.extend(moved);
        if incomplete {
            self.warn(INCOMPLETE_EFFECTS);
        }
        let made = if copies.left_out { room.max(copies.anchors) } else { copies.anchors };
        self.made_anchors = self.made_anchors.saturating_add(made).saturating_add(copies.steps_refused);
        if copies.left_out {
            self.warn_of_limit();
        }
        baked?.children()?.first().cloned()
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
    /// Whether baking the type put back left an effect incomplete.
    incomplete: bool,
    /// The fresh ids of type whose character stroke moves to the object.
    placed_strokes: &'a mut HashSet<NodeId>,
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
        let moved = texts::with_own_stroke(&own);
        let has_moved = moved.is_some();
        let own = Arc::new(moved.unwrap_or(own));
        let as_baked = if vectorcraft_effects::needs_bake(&own) {
            // Random effects draw by the id that the type has in the symbol.
            let first_id = baked.peek_next_id();
            let ((made, copies), incomplete) = noting_incomplete_effects_as_drawn(|| {
                baked.take_back_ids(first_id);
                with_copied_anchor_limit(self.room, || vectorcraft_effects::bake_art(baked, &own))
            });
            let used = if copies.left_out { self.room.max(copies.anchors) } else { copies.anchors };
            self.room = self.room.saturating_sub(used);
            let made = made.filter(|_| !copies.left_out)?;
            self.incomplete |= incomplete;
            made
        } else {
            (*own).clone()
        };
        let id = baked.alloc_id();
        if has_moved {
            self.placed_strokes.insert(id);
        }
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

#[cfg(test)]
mod tests {
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{
        Appearance, CharStyle, InlineArt, LayerColor, MAX_SYMBOL_NODES, OpacityMask, SymbolNineSlice, SymbolOverride, TextObject, TextRun,
    };

    use super::*;

    fn fx(id: &str, params: serde_json::Value) -> Effect {
        vectorcraft_effects::new_effect(id, &params).unwrap()
    }

    fn square(doc: &mut Document, r: Rect) -> Node {
        Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    }

    /// Baking changes the shape of an object with a geometry effect, in an opacity mask too, and with an effect on
    /// the object around the masks that of all of them.
    #[test]
    fn shapes_that_baking_keeps_are_noted_in_shared_masks() {
        let mut doc = Document::new(100.0, 100.0);
        let plain = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        let twist = fx("distort.twist", serde_json::json!({ "angle": 30.0 }));
        let mut twisted = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        twisted.appearance.effects = vec![twist.clone()];
        for (object, keeps) in [(&plain, true), (&twisted, false)] {
            for mut row in vectorcraft_doc::shared_mask_art::rows(&mut doc, object) {
                let mut kept = HashMap::new();
                note_kept_shapes(&row.art, false, &mut HashSet::new(), &mut kept);
                let changed: Vec<NodeId> = kept.iter().filter(|(_, keeps)| !**keeps).map(|(id, _)| *id).collect();
                assert_eq!(kept.get(&object.id), Some(&keeps), "{}", row.name);
                assert_eq!(changed, if keeps { vec![] } else { vec![object.id] }, "{}", row.name);

                row.art.appearance.effects = vec![twist.clone()];
                let objects = kept.len();
                kept.clear();
                note_kept_shapes(&row.art, false, &mut HashSet::new(), &mut kept);
                assert_eq!(kept.values().filter(|keeps| !**keeps).count(), objects, "{}, in a twisted group", row.name);
            }
        }
    }

    /// A document with the symbol `Badge`, of default 9-slice guides, whose art is a group of paths over
    /// `boxes` with `effect`.
    fn badge(boxes: &[Rect], effect: Effect) -> Document {
        let mut doc = Document::new(300.0, 300.0);
        let members = boxes.iter().map(|b| Arc::new(square(&mut doc, *b))).collect();
        let mut art = Node::group(doc.alloc_id(), members);
        art.appearance.effects = vec![effect];
        doc.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(art) });
        doc.set_symbol_nine_slice("Badge", Some(SymbolNineSlice::default()));
        doc
    }

    /// An instance of `Badge` at twice its width, and its transform.
    fn wide_instance(doc: &mut Document) -> (Node, Affine) {
        let xf = Affine::scale_non_uniform(2.0, 1.0);
        (Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf }), xf)
    }

    /// Baking placed instances reuses the live symbol buffer. Each bake restores the scratch symbols and
    /// leaves the scratch document without layers.
    #[test]
    fn baking_placed_instances_reuses_live_symbols_and_restores_scratch_symbols() {
        let boxes = [Rect::new(0.0, 0.0, 60.0, 60.0), Rect::new(40.0, 40.0, 100.0, 100.0)];
        let live = badge(&boxes, fx("pathfinder.add", serde_json::json!({})));
        let mut doc = live.clone();
        doc.symbols[0].art = Arc::new((*live.symbols[0].art).clone());
        let (one, xf) = wide_instance(&mut doc);
        let (two, _) = wide_instance(&mut doc);
        let source = &doc.symbols[0].art;
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.live = &live;

        w.place_expanded_instance(&one, "Badge", xf, source, true).expect("room for the first instance");
        let kept = w.live_symbols.as_ref().expect("symbols used for baking");
        assert_eq!(kept.len(), 1);
        assert!(Arc::ptr_eq(&kept[0].art, &live.symbols[0].art));
        let buffer = kept.as_ptr();
        assert!(Arc::ptr_eq(&w.scratch.as_ref().unwrap().symbols[0].art, source));
        assert!(w.scratch.as_ref().unwrap().layers.is_empty());

        w.place_expanded_instance(&two, "Badge", xf, source, true).expect("room for the second instance");
        assert!(Arc::ptr_eq(&w.scratch.as_ref().unwrap().symbols[0].art, source));
        assert!(w.scratch.as_ref().unwrap().layers.is_empty());
        assert_eq!(w.live_symbols.as_ref().unwrap().as_ptr(), buffer);
    }

    /// Art and type that are baked where an instance places them give one warning when an effect in them
    /// could not be applied in full, and none when it could.
    #[test]
    fn placed_art_warns_of_an_effect_left_incomplete() {
        use vectorcraft_doc::{CharStyle, TextObject};

        let absent = || Effect { id: "plugin.test.eps.absent".into(), params: serde_json::json!({}), visible: true };
        let offset = || fx("path.offsetPath", serde_json::json!({"offset": 1.0}));
        for (effect, count) in [(absent(), 1), (offset(), 0)] {
            let mut doc = Document::new(300.0, 300.0);
            let mut path = square(&mut doc, Rect::new(0.0, 0.0, 60.0, 60.0));
            path.appearance.effects = vec![effect.clone()];
            let style = CharStyle { size: 8.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
            let text = TextObject::point(craft_geom::Point::new(4.0, 15.0), "Il", style);
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            text.appearance.effects = vec![effect];
            let warned = |w: &Writer| w.warnings.iter().filter(|w| *w == INCOMPLETE_EFFECTS).count();

            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            for _ in 0..2 {
                w.baked_where_placed(path.clone(), false);
            }
            assert_eq!(warned(&w), count, "a path: {:?}", w.warnings);
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            for _ in 0..2 {
                w.baked_type(&text);
            }
            assert_eq!(warned(&w), count, "type: {:?}", w.warnings);
        }
    }

    /// Each instance whose art a Pathfinder effect joins into fewer objects counts as all the objects that
    /// were placed.
    #[test]
    fn placed_art_that_effects_shrink_stays_charged() {
        let boxes: Vec<Rect> = (0..40).map(f64::from).map(|i| Rect::new(i, i, 100.0 - i, 100.0 - i)).collect();
        let mut doc = badge(&boxes, fx("pathfinder.add", serde_json::json!({})));
        let (one, xf) = wide_instance(&mut doc);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        for times in 1..=3 {
            let (art, _) = w.place_expanded_instance(&one, "Badge", xf, &doc.symbols[0].art, true).expect("room for the instance");
            assert!(art.count_with_masks() < 41, "{art:?}");
            // The group and its 40 squares.
            assert_eq!(w.symbol_nodes, times * 41);
        }
    }

    /// A symbol is baked where it is placed for the shaped art it shows, also through one that is kept as it
    /// is for an effect in its mask.
    #[test]
    fn a_symbol_shows_shaped_art_through_one_with_an_effect_in_its_mask() {
        let mut doc = Document::new(300.0, 300.0);
        let offset = || fx("path.offsetPath", serde_json::json!({"offset": 3}));
        let small = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut shaped = square(&mut doc, small);
        shaped.appearance.effects = vec![offset()];
        let mut mask = square(&mut doc, small);
        mask.appearance.effects = vec![offset()];
        let shows =
            |doc: &mut Document, symbol: &str| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut masked = shows(&mut doc, "Shaped");
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let outer = shows(&mut doc, "Masked");
        for (name, art) in [("Shaped", shaped), ("Masked", masked), ("Outer", outer)] {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let found = ShapedSymbols::of(&doc);
        assert_eq!(["Shaped", "Masked", "Outer"].map(|s| found.sized.contains(s)), [true, false, true]);
        assert_eq!(["Shaped", "Masked", "Outer"].map(|s| found.kept.contains(s)), [false, true, true]);
        assert!(found.upright.is_empty());
    }

    /// Opacity masks inside each other, each of which two objects share, are looked at once each. The effect in the
    /// innermost one is still found.
    #[test]
    fn a_shared_mask_of_a_symbol_is_looked_at_once() {
        let mut doc = Document::new(300.0, 300.0);
        let mut art = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        art.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 3}))];
        let levels = 24;
        for _ in 0..levels {
            let mask = OpacityMask::new(art, true);
            let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
            let pair = vec![masked(), masked()];
            art = Node::group(doc.alloc_id(), pair);
        }

        let mut visited = vec![];
        walk_drawn(&art, true, false, Some(&mut HashSet::new()), &mut |n, _| visited.push(n.id));
        // Each level has a group and its two members, and the innermost mask has the square.
        assert_eq!(visited.len(), 3 * levels + 1);
        assert_eq!(visited.iter().collect::<HashSet<_>>().len(), visited.len());

        doc.symbols.push(Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(art) });
        let found = ShapedSymbols::of(&doc);
        assert!(found.kept.contains("Masked") && found.sized.is_empty() && found.upright.is_empty());
    }

    /// A symbol that shows another one, in an instance or as an inline graphic, is of the same kind, at any
    /// depth: with lengths under a Warp of its own too, and without when what it shows has none.
    #[test]
    fn a_symbol_has_lengths_when_one_it_shows_has() {
        let mut doc = Document::new(300.0, 300.0);
        let warp = || fx("warp.arc", serde_json::json!({"bend": 50}));
        let mut grown = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        grown.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 3}))];
        let mut bent = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        bent.appearance.effects = vec![warp()];
        let shows =
            |doc: &mut Document, symbol: &str| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut bends_grown = shows(&mut doc, "Grown");
        bends_grown.appearance.effects = vec![warp()];
        let mut text = TextObject::point(Point::new(10.0, 70.0), "A", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new("Grown"), CharStyle::default()));
        let line = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let (holds_line, holds_bent) = (shows(&mut doc, "Line"), shows(&mut doc, "Bent"));
        let holds_that = shows(&mut doc, "Holds bent");
        for (name, art) in [
            ("Holds line", holds_line),
            ("Line", line),
            ("Bends grown", bends_grown),
            ("Grown", grown),
            ("Holds that", holds_that),
            ("Holds bent", holds_bent),
            ("Bent", bent),
        ] {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let found = ShapedSymbols::of(&doc);
        let names = |all: &[&str]| all.iter().map(|s| (*s).to_string()).collect::<HashSet<_>>();
        assert_eq!(found.sized, names(&["Holds line", "Line", "Bends grown", "Grown"]));
        assert_eq!(found.upright, names(&["Holds that", "Holds bent", "Bent"]));
        assert_eq!(found.kept, HashSet::new());
    }

    /// Trap has a length where it draws: not when it is hidden, on a clipping group or on a path.
    #[test]
    fn a_trap_that_does_not_draw_has_no_length() {
        let mut doc = Document::new(100.0, 100.0);
        let members = [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(10.0, 0.0, 20.0, 10.0)].map(|r| Arc::new(square(&mut doc, r)));
        let trap = |mut n: Node, visible: bool| {
            n.appearance.effects = vec![Effect { visible, ..fx("pathfinder.trap", serde_json::json!({})) }];
            shaping_effects(&n)
        };
        let group = Node::group(doc.alloc_id(), members.to_vec());
        let clips = Node::new(doc.alloc_id(), NodeKind::Group { children: members.to_vec(), clip: true });
        assert_eq!(trap(group.clone(), true), (true, true));
        assert_eq!(trap(group, false), (false, false), "hidden");
        assert_eq!(trap(clips, true), (false, false), "a clipping group");
        assert_eq!(trap((*members[0]).clone(), true), (false, false), "a path");
    }

    /// A vector effect of the catalog with a length is known to have one, whatever kind it is of. The
    /// Pathfinder effects have only the precision they fit their shapes with.
    #[test]
    fn vector_effects_with_a_length_are_known_to_have_one() {
        let mut doc = Document::new(100.0, 100.0);
        let members = [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(10.0, 0.0, 20.0, 10.0)].map(|r| Arc::new(square(&mut doc, r)));
        let mut on = Node::group(doc.alloc_id(), members.to_vec());
        let mut with_lengths = vec![];
        for info in vectorcraft_effects::effect_catalog() {
            let effect = Effect { id: info.id.into(), params: info.defaults, visible: true };
            if vectorcraft_effects::is_raster(info.id) || vectorcraft_effects::takes_pathfinder_options(info.id) || !has_length(&effect) {
                continue;
            }
            on.appearance.effects = vec![effect];
            with_lengths.push((info.id, shaping_effects(&on).1));
        }
        assert!(with_lengths.iter().any(|(id, _)| *id == vectorcraft_effects::TRAP), "{with_lengths:?}");
        let missed: Vec<&str> = with_lengths.iter().filter(|(_, known)| !known).map(|(id, _)| *id).collect();
        assert_eq!(missed, Vec::<&str>::new());
    }

    /// Stroke Bounds stored as a number and a length stored as text count as they are drawn: a Warp has a
    /// length only with its stroke in its bounds.
    #[test]
    fn a_length_and_stroke_bounds_are_known_however_they_are_stored() {
        use serde_json::json;
        for (id, params, length) in [
            ("warp.arc", json!({"strokeBounds": 1}), true),
            ("warp.arc", json!({"strokeBounds": 0}), false),
            ("path.offsetPath", json!({"offset": "6 pt"}), true),
            ("path.offsetPath", json!({"offset": "0 pt"}), false),
        ] {
            let effect = Effect { id: id.into(), params, visible: true };
            assert_eq!(has_length(&effect), length, "{effect:?}");
        }
    }

    /// When a Pathfinder effect joins placed objects, the instance fits with room for exactly the
    /// objects it placed.
    #[test]
    fn placed_art_that_effects_shrink_fits_with_room_for_exactly_the_placed_objects() {
        let boxes: Vec<Rect> = (0..40).map(f64::from).map(|i| Rect::new(i, i, 100.0 - i, 100.0 - i)).collect();
        let mut doc = badge(&boxes, fx("pathfinder.add", serde_json::json!({})));
        let (one, xf) = wide_instance(&mut doc);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.symbol_nodes = MAX_SYMBOL_NODES - 41;
        w.place_expanded_instance(&one, "Badge", xf, &doc.symbols[0].art, true).expect("room for the group and its 40 squares");
        assert_eq!(w.symbol_nodes, MAX_SYMBOL_NODES);
    }

    /// Art that has room as it is placed, and not with the pieces that a Pathfinder effect cuts it into, is
    /// left out, and what was placed stays charged. A second attempt leaves the budget unchanged.
    #[test]
    fn art_that_effects_grow_past_the_symbol_limit_is_left_out_and_charged() {
        let bars = (0..12).map(|i| f64::from(i) * 10.0);
        let boxes: Vec<Rect> = bars.flat_map(|at| [Rect::new(at, 0.0, at + 5.0, 120.0), Rect::new(0.0, at, 120.0, at + 5.0)]).collect();
        let mut doc = badge(&boxes, fx("pathfinder.divide", serde_json::json!({})));
        let (one, xf) = wide_instance(&mut doc);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        // Placement needs room for 25 objects. The pieces from baking exceed the remaining budget.
        let start = MAX_SYMBOL_NODES - 300;
        w.symbol_nodes = start;
        assert!(w.place_expanded_instance(&one, "Badge", xf, &doc.symbols[0].art, true).is_none());
        assert_eq!(w.symbol_nodes, start + 25);
        assert!(w.place_expanded_instance(&one, "Badge", xf, &doc.symbols[0].art, true).is_none());
        assert_eq!(w.symbol_nodes, start + 25);
    }

    /// The copies that a Transform effect makes in an inline graphic count once: it fits with room for
    /// exactly the objects it is written as. With less room it is left out, and so are later ones, uncharged.
    #[test]
    fn the_copies_in_an_inline_graphic_are_charged_once() {
        let mut live = badge(&[Rect::new(0.0, 0.0, 10.0, 10.0)], fx("distort.transform", serde_json::json!({"moveH": 5, "copies": 40})));
        live.set_symbol_nine_slice("Badge", None);
        let mut doc = live.clone();
        doc.symbols[0].art = Arc::new(vectorcraft_effects::bake_art(&mut live.clone(), &live.symbols[0].art).unwrap());
        let source = (&live.symbols[0].art, true);
        let place = |art: &mut Node| art.transform(Affine::scale(2.0), false);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.live = &live;
        let objects = w.placed_inline_art("Badge", source, false, place).expect("room for the graphic").count() as u64;
        assert!(objects > 40, "{objects}");
        assert_eq!(w.symbol_nodes, objects);
        w.symbol_nodes = MAX_SYMBOL_NODES - objects;
        assert!(w.placed_inline_art("Badge", source, false, place).is_some());
        assert_eq!(w.symbol_nodes, MAX_SYMBOL_NODES);
        let start = MAX_SYMBOL_NODES - objects + 1;
        w.symbol_nodes = start;
        assert!(w.placed_inline_art("Badge", source, false, place).is_none());
        let charged = w.symbol_nodes;
        assert!(charged > start && charged < MAX_SYMBOL_NODES);
        assert!(w.placed_inline_art("Badge", source, false, place).is_none());
        assert_eq!(w.symbol_nodes, charged);
    }

    /// Type that lies in one 9-slice cell counts as the objects that baking makes of its one piece, not as
    /// those of a piece in each of the nine cells.
    #[test]
    fn type_in_one_cell_is_charged_as_one_piece() {
        use vectorcraft_doc::{AppearanceItem, CharStyle, FillLayer, TextObject};

        let mut live = Document::new(300.0, 300.0);
        let frame = square(&mut live, Rect::new(0.0, 0.0, 100.0, 100.0));
        let style = CharStyle { size: 8.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let text = TextObject::point(craft_geom::Point::new(4.0, 15.0), "Il", style);
        let mut text = Node::new(live.alloc_id(), NodeKind::Text(Box::new(text)));
        let effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 1.0}))];
        let fill = FillLayer { effects, ..FillLayer::new(Paint::solid(Color::BLACK)) };
        text.appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], effects: vec![], contents_index: Some(1) }.into();
        let outlines = vectorcraft_effects::bake_art(&mut live.clone(), &text).expect("the Offset Path is baked");
        let (id, frame) = (live.alloc_id(), Arc::new(frame));
        let art = Arc::new(Node::group(id, vec![frame.clone(), Arc::new(text)]));
        live.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art });
        live.set_symbol_nine_slice("Badge", Some(SymbolNineSlice::default()));
        let mut doc = live.clone();
        doc.symbols[0].art = Arc::new(Node::group(id, vec![frame, Arc::new(outlines)]));

        let (one, xf) = wide_instance(&mut doc);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.live = &live;
        w.unbaked_type = super::super::styles::unbaked_type(&live);
        assert!(w.unbaked_type.contains_key("Badge"), "the type is baked where the instance puts it");
        for times in 1..=2 {
            let (art, lent) = w.place_expanded_instance(&one, "Badge", xf, &doc.symbols[0].art, true).expect("room for the instance");
            assert_eq!(lent.len(), 1, "one piece of type");
            assert_eq!(w.symbol_nodes, times * art.count_with_masks() as u64);
        }
    }

    /// An override that causes an unsliced instance to bake in place charges for placed and added
    /// objects outside opacity masks.
    #[test]
    fn unsliced_instance_with_an_override_leaves_mask_art_out_of_the_symbol_budget() {
        let mut doc = Document::new(300.0, 300.0);
        let boxes = [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(5.0, 0.0, 15.0, 10.0)];
        let members = boxes.iter().map(|b| Arc::new(square(&mut doc, *b))).collect();
        let mut divided = Node::group(doc.alloc_id(), members);
        divided.appearance.effects = vec![fx("pathfinder.divide", serde_json::json!({}))];

        let bounds = Rect::new(20.0, 0.0, 30.0, 10.0);
        let mut masked = square(&mut doc, bounds);
        let mut mask = square(&mut doc, bounds);
        mask.appearance.set_fill(Paint::solid(Color::WHITE));
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let masked = Arc::new(masked);

        // The baked stand-in has three pieces where the override's path crosses the two-member group.
        let pieces = (0..3).map(|i| f64::from(i) * 5.0).map(|x| Arc::new(square(&mut doc, Rect::new(x, 0.0, x + 5.0, 10.0)))).collect();
        let baked_divided = Arc::new(Node::group(divided.id, pieces));
        let live = Node::group(doc.alloc_id(), vec![Arc::new(divided), masked.clone()]);
        let source = Arc::new(Node::group(live.id, vec![baked_divided, masked]));
        doc.symbols.push(Symbol { dynamic: true, name: "Badge".into(), art: Arc::new(live) });
        let (mut one, xf) = wide_instance(&mut doc);
        one.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0, 0], fill: Some(Paint::solid(Color::WHITE)), ..Default::default() }];
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        assert!(doc.symbol_slice_map("Badge", xf).is_none());
        let mut placed = w.unbaked_instance_art(&one, "Badge", &source, Affine::IDENTITY, false).expect("the override targets the art before baking");
        placed.transform(xf, false);
        let (art, _) = w.place_expanded_instance(&one, "Badge", xf, &source, true).expect("room for the instance");
        assert!(art.count() > placed.count());
        assert_eq!(art.count_with_masks(), art.count() + 1);
        assert_eq!(w.symbol_nodes, placed.count().max(art.count()) as u64);
    }

    /// Blend steps that are made and then dropped for the copy in a key count as made, so art placed over
    /// and over makes them a bounded number of times. The limit is twice the copy, and four times the
    /// limit may be made. Each blend takes the copy and the room its steps had, three times the copy, so
    /// the first three keep theirs.
    #[test]
    fn dropped_blend_steps_in_placed_art_count_as_made() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let mut doc = Document::new(400.0, 400.0);
        let mut copied = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0));
        copied.appearance.effects = vec![fx("distort.transform", serde_json::json!({"moveV": 60, "copies": 1}))];
        let copy = vectorcraft_doc::live::own_anchors(&copied);
        let other = square(&mut doc, Rect::new(250.0, 10.0, 270.0, 30.0));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let children = vec![Arc::new(copied), Arc::new(other)];
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        w.max_copied_anchors = 2 * copy;
        let kept: Vec<bool> = (0..6)
            .map(|_| {
                let baked = w.baked_where_placed(blend.clone(), false);
                baked.children().unwrap()[0].geometric_bounds().unwrap().height() > 60.0
            })
            .collect();
        assert_eq!(kept, [true, true, true, false, false, false]);
    }

    /// The hidden member that a Pathfinder or 3D effect or a Vector Halftone leaves out of the art it makes is
    /// kept beside it in an instance's art baked where it is placed. Its group is noted for the warning when the
    /// effect reshapes the other members.
    #[test]
    fn a_hidden_member_of_a_group_drawn_as_other_art_stays_in_an_instances_baked_art() {
        use vectorcraft_effects::addons::halftone;
        halftone::set_art(vectorcraft_render::addons::halftone::art);
        for (effect, params) in [
            ("pathfinder.add", serde_json::json!({})),
            ("threeD.extrude", serde_json::json!({})),
            (halftone::HALFTONE, serde_json::json!({"frequency": 10.0})),
        ] {
            let boxes = [Rect::new(0.0, 0.0, 60.0, 60.0), Rect::new(40.0, 40.0, 100.0, 100.0)];
            let mut doc = badge(&boxes, fx(effect, params));
            let mut hidden = square(&mut doc, Rect::new(5.0, 5.0, 10.0, 10.0));
            hidden.name = Some("Unseen".into());
            hidden.visible = false;
            Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().push(Arc::new(hidden));
            let art = (*doc.symbols[0].art).clone();
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            let baked = w.baked_where_placed(art, true);
            assert_eq!(w.hidden_moved.contains(&doc.symbols[0].art.id), effect != "pathfinder.add", "{effect}");
            assert!(!vectorcraft_effects::needs_bake(&baked), "{effect}: {baked:?}");
            let mut unseen = vec![];
            baked.walk(&mut |n| {
                if n.name.as_deref() == Some("Unseen") {
                    unseen.push(n.visible);
                }
            });
            assert_eq!(unseen, [false], "{effect}: {baked:?}");
        }
    }

    /// Baking a Pathfinder group in placed art keeps its hidden group and the hidden member of that
    /// group once each, with both Pathfinder effects baked.
    #[test]
    fn nested_hidden_members_of_pathfinder_groups_stay_in_an_instances_baked_art() {
        let boxes = [Rect::new(0.0, 0.0, 60.0, 60.0), Rect::new(40.0, 40.0, 100.0, 100.0)];
        let mut doc = badge(&boxes, fx("pathfinder.add", serde_json::json!({})));
        let mut deeper = square(&mut doc, Rect::new(5.0, 5.0, 10.0, 10.0));
        deeper.name = Some("Deeper".into());
        deeper.visible = false;
        let mut members: Vec<_> = boxes.iter().map(|b| Arc::new(square(&mut doc, *b))).collect();
        members.push(Arc::new(deeper));
        let mut hidden = Node::group(doc.alloc_id(), members);
        hidden.name = Some("Unseen".into());
        hidden.visible = false;
        hidden.appearance.effects = vec![fx("pathfinder.add", serde_json::json!({}))];
        Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().push(Arc::new(hidden));

        let art = (*doc.symbols[0].art).clone();
        let baked = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0)).baked_where_placed(art, true);
        assert!(!vectorcraft_effects::needs_bake(&baked), "{baked:?}");
        let mut unseen = vec![];
        let mut deeper = vec![];
        baked.walk(&mut |n| match n.name.as_deref() {
            Some("Unseen") => {
                unseen.push(n.visible);
                assert!(n.children().unwrap().iter().any(|c| c.name.as_deref() == Some("Deeper")), "{n:?}");
            }
            Some("Deeper") => deeper.push(n.visible),
            _ => {}
        });
        assert_eq!(unseen, [false], "{baked:?}");
        assert_eq!(deeper, [false], "{baked:?}");
    }

    /// Art with a template sublayer isn't baked by itself: the effect around the sublayer would take in
    /// its art, which the file's pages leave out.
    #[test]
    fn art_with_a_template_sublayer_is_not_baked_apart() {
        for is_template in [false, true] {
            let mut doc = Document::new(300.0, 300.0);
            let (shown, traced) = (square(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0)), square(&mut doc, Rect::new(0.0, 0.0, 100.0, 100.0)));
            let mut sublayer = Node::layer(doc.alloc_id(), "Traced", LayerColor::Preset(1));
            if let NodeKind::Layer { template, children, .. } = &mut sublayer.kind {
                *template = is_template;
                children.push(Arc::new(traced));
            }
            let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
            art.appearance.effects = vec![fx("path.offsetPath", serde_json::json!({"offset": 3.0}))];
            art.children_mut().unwrap().extend([Arc::new(shown), Arc::new(sublayer)]);
            assert_eq!(bakes_apart(&art, &doc), !is_template);
        }
    }

    /// An instance only moves its art with a Transform that makes no copies.
    #[test]
    fn a_transform_with_copies_does_more_than_move_an_instance() {
        let mut doc = Document::new(300.0, 300.0);
        for (copies, moved) in [(0, Some(Vec2::new(10.0, 20.0))), (2, None)] {
            let (mut one, _) = wide_instance(&mut doc);
            one.appearance.effects = vec![fx("distort.transform", serde_json::json!({"copies": copies, "moveH": 10.0, "moveV": 20.0}))];
            assert_eq!(only_moved(&one), moved, "{copies} copies");
        }
    }
}
