//! The art of placed documents evaluated in the coordinates of their files, in which the art of
//! their symbols is stored: its strokes, effects, pattern tiles and unlinked opacity masks take the
//! placement's scale with the rest of the art, as when the file's art is drawn under the placement.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::placed_document::FileArt;
use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};
use vectorcraft_doc::{Document, Effect, Node, NodeId, NodeKind, Scaling, SymbolBoxes, symbol_overrides};

use crate::OutlineHook;
use crate::reshape::{SymbolNodes, instance_as_art};

/// The largest absolute row sum of the placement's linear part bounds effect reach along both
/// document axes. For axis-aligned scales, reflections and quarter turns, it equals the larger axis scale.
pub fn effect_reach(xf: Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a.abs() + c.abs()).max(b.abs() + d.abs())
}

/// The largest singular value of the placement's linear part scales effect distances.
fn effect_scale(xf: Affine) -> f64 {
    vectorcraft_doc::image_quad::max_stretch(xf)
}

/// Places the geometry, strokes, pattern tiles and opacity masks of `n` by `xf` and scales its effect
/// distances by `effect_scale` so the bounds cover the effects along both document axes. The symbol
/// instances in `n` scale the strokes in their symbols' art too ([`Node::scale_art_strokes`]).
pub fn place_from_file(n: &mut Node, xf: Affine, effect_scale: f64) {
    use vectorcraft_doc::pattern::place_art;

    let scaling = Scaling { strokes: true, symbol_art_strokes: true, patterns: true, ..Default::default() };
    if effect_scale == 0.0 || !effect_scale.is_finite() || !(1.0 / effect_scale).is_finite() {
        place_art(n, xf, scaling);
        return;
    }
    let with_effects = Scaling { effects: Some(crate::scale_effect), ..scaling };
    if vectorcraft_doc::node::keeps_gradient_fit(xf) {
        place_art(n, xf, with_effects);
    } else {
        place_art(n, Affine::scale(effect_scale), with_effects);
        place_art(n, xf * Affine::scale(1.0 / effect_scale), scaling);
    }
}

/// The art of a placed document that live evaluation reshapes ([`crate::reshape`],
/// [`crate::evaluate_container`]), placed: its members' own geometry effects applied
/// ([`crate::group::members_as_drawn`]) before its symbol instances become the art they draw,
/// including in opacity masks, all at the file's size. The effects of objects around an instance
/// leave its art as the canvas draws it. `outline` supplies art, `nodes`
/// bounds expansion and `shown` names the enclosing symbols. An instance `outline` leaves alone
/// gives [`instance_as_art`]. The caller expands the remaining live art. `None` for
/// art that placing alone draws right: without symbol instances, and without effects or at the
/// file's size.
pub(crate) fn file_art(doc: &Document, file: &FileArt<'_>, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String]) -> Option<Node> {
    let resized = resized(file);
    if !(holds_instance(&file.read.art) || resized && holds_sized_effect(&file.read.art)) {
        return None;
    }
    let host = file.resources(doc);
    let symbols = host.symbol_boxes();
    let drawn = |n: &Node| outline(n).or_else(|| drawn_instance(&symbols, n));
    // The file's art can itself be an object that evaluation replaces.
    let mut art = Node::group(NodeId(0), vec![Arc::new(file.art())]);
    crate::group::members_as_drawn(Some(&host), &mut art);
    members_as_art(&host, &mut art, &drawn, nodes, shown, 0);
    masks_as_art(&host, &mut art, &drawn, nodes, 0);
    place_from_file(&mut art, file.xf, effect_scale(file.xf));
    art.children_mut()?.pop().map(Arc::unwrap_or_clone)
}

/// The art of a placed document that live evaluation gives as it is, its effects live. They follow
/// the placement: raster effects as they follow a Transform effect
/// ([`crate::raster::follow_contents`]), the moves of Transform effects with the art, and the
/// distances of the other effects by its mean scale. Symbol instances stay live, except those that
/// placing alone would draw differently ([`symbols_to_place`]): with a document, they become their
/// art. `None` for art that placing alone draws right.
pub(crate) fn live_art(doc: Option<&Document>, file: &FileArt<'_>) -> Option<Node> {
    let resized = resized(file);
    let sized = resized && holds_sized_effect(&file.read.art);
    let placed = doc.filter(|_| file.xf != Affine::IDENTITY).map(|doc| (doc, symbols_to_place(&file.read.doc, &file.read.art, resized)));
    let placed = placed.filter(|(_, symbols)| !symbols.is_empty());
    if !sized && placed.is_none() {
        return None;
    }
    let art = file.art();
    let mut art = if let Some((doc, symbols)) = placed {
        let prefix = format!("{}{}/", vectorcraft_doc::placed_document::RESOURCE_PREFIX, file.placed.key);
        let symbols = symbols.into_iter().map(|name| format!("{prefix}{name}")).collect();
        // The file's art can itself be an instance.
        let mut root = Node::group(NodeId(0), vec![Arc::new(art)]);
        let host = file.resources(doc);
        LiveInstances { doc: &host, symbols, nodes: SymbolNodes::default() }.outline_in(&mut root, &mut vec![], 0);
        root.children_mut()?.pop().map(Arc::unwrap_or_clone)?
    } else {
        art
    };
    let scaling = Scaling { strokes: true, symbol_art_strokes: true, patterns: true, effects: Some(scale_for_placement), ..Default::default() };
    vectorcraft_doc::pattern::place_art(&mut art, file.xf, scaling);
    if resized {
        follow_placement(&mut art, file.xf.with_translation(Vec2::ZERO), Affine::IDENTITY);
    }
    Some(art)
}

/// The symbols of `doc` that `art` shows, in the art of other symbols too, whose art depends on
/// more of a placement than its instances carry: their art or that of symbols within them has
/// pattern paints, unlinked opacity masks, or, when `resized`, effects that have distances.
fn symbols_to_place<'d>(doc: &'d Document, art: &'d Node, resized: bool) -> HashSet<&'d str> {
    fn shown<'d>(n: &'d Node, out: &mut Vec<&'d str>) {
        walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                out.push(symbol);
            }
        });
    }
    let mut left = vec![];
    shown(art, &mut left);
    if left.is_empty() {
        return HashSet::new();
    }
    let symbols: HashMap<&str, &Node> = doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)).collect();
    let mut found = HashSet::new();
    let mut shows: HashMap<&str, Vec<&str>> = HashMap::new();
    while let Some(name) = left.pop() {
        let Some(art) = symbols.get(name).filter(|_| !shows.contains_key(name)) else { continue };
        let mut depends = resized && holds_sized_effect(art);
        walk_with_masks(art, &mut |n| {
            depends |= n.extras().mask.as_ref().is_some_and(|m| !m.linked && !m.disabled)
                || node_paints(n).chain(override_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }));
        });
        if depends {
            found.insert(name);
        }
        let mut inside = vec![];
        shown(art, &mut inside);
        left.extend(&inside);
        shows.insert(name, inside);
    }
    // A symbol that shows one of them depends on the placement too.
    loop {
        let before = found.len();
        for (name, inside) in &shows {
            if inside.iter().any(|s| found.contains(s)) {
                found.insert(*name);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Gives the instances of `symbols` as the art of `doc`'s symbols, up to `nodes`.
struct LiveInstances<'a> {
    doc: &'a Document,
    symbols: HashSet<String>,
    nodes: SymbolNodes,
}

impl LiveInstances<'_> {
    /// Replaces the instances in `n`, its opacity masks included, by their art with their look and
    /// live effects. Live objects keep the instances in them, clip groups those that clip, and an
    /// instance in perspective or with paint or effects on fills and strokes of its own stays too.
    /// `shown` names the enclosing symbols.
    fn outline_in(&self, n: &mut Node, shown: &mut Vec<String>, depth: usize) {
        if depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !holds_instance(n) {
            return;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && self.symbols.contains(symbol)
            && shown.len() < vectorcraft_doc::depth::MAX_DEPTH
            && !shown.contains(symbol)
            && self.nodes.left() > 0
            && n.projection().is_none()
            && !n.appearance.items.iter().any(|i| !i.effects().is_empty() || !i.is_fill() && crate::paints(i))
            && let Some(mut art) = crate::live::outline_object(Some(self.doc), n).filter(|art| self.nodes.charge_with_masks(art))
        {
            shown.push(symbol.clone());
            self.outline_in(&mut art, shown, depth + 1);
            shown.pop();
            art = crate::reshape::dressed(art, n);
            art.appearance.effects = n.appearance.effects.clone();
            *n = art;
        } else if !vectorcraft_doc::live::is_live(n) {
            let clip = usize::from(n.clips());
            for c in n.children_mut().into_iter().flatten().skip(clip) {
                if holds_instance(c) {
                    self.outline_in(Arc::make_mut(c), shown, depth + 1);
                }
            }
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| holds_instance(&m.art)) {
            self.outline_in(Arc::make_mut(&mut mask.art), shown, depth + 1);
        }
    }
}

/// Scales the distances of the effects that [`follow_placement`] leaves alone.
fn scale_for_placement(e: &mut Effect, s: f64) {
    if e.id != "distort.transform" {
        crate::reshape::scale_unfollowed(e, s);
    }
}

/// Maps the move of each Transform effect in `effects` by `a`, accounting for the later effects
/// in the list and the enclosing transforms in `outer` as in [`crate::raster::follow_contents`].
fn follow_moves(effects: &mut [Effect], a: Affine, outer: Affine) {
    let mut after = Some(Affine::IDENTITY);
    for e in effects.iter_mut().rev().filter(|e| e.id == "distort.transform") {
        let b = outer * after.unwrap_or(Affine::IDENTITY);
        after = after.and_then(|b| crate::raster::transform_step(e).map(|s| b * s));
        let det = b.determinant();
        let c = if b == Affine::IDENTITY || !(det.is_finite() && det.abs() > 1e-12) { a } else { b.inverse() * a * b };
        if !c.is_finite() {
            continue;
        }
        let p = crate::merged_params(&e.id, &e.params);
        let moved = |key| crate::util::num(&p, key, 0.0);
        let offset = c * Point::new(moved("moveH"), moved("moveV"));
        if offset.x.is_finite() && offset.y.is_finite() {
            if !e.params.is_object() {
                e.params = serde_json::json!({});
            }
            e.params["moveH"] = serde_json::json!(offset.x);
            e.params["moveV"] = serde_json::json!(offset.y);
        }
    }
}

/// Makes the raster effects and the moves of the Transform effects in `n`, its opacity masks
/// included, follow `a`, the linear part of the placement. `up` is what the Transform effects of
/// the objects around `n` do to its effects.
fn follow_placement(n: &mut Node, a: Affine, up: Affine) {
    if !holds_sized_effect(n) {
        return;
    }
    let below = crate::raster::contents_step(&n.appearance.effects).map_or(up, |s| up * s);
    // The appearance is shared until it changes.
    if !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty()) {
        let look = &mut *n.appearance;
        crate::raster::follow_contents(&mut look.effects, a, up);
        follow_moves(&mut look.effects, a, up);
        for item in &mut look.items {
            crate::raster::follow_contents(item.effects_mut(), a, below);
            follow_moves(item.effects_mut(), a, below);
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        follow_placement(Arc::make_mut(&mut mask.art), a, Affine::IDENTITY);
    }
    for c in n.children_mut().into_iter().flatten() {
        follow_placement(Arc::make_mut(c), a, below);
    }
}

/// Whether the placement does more than move the file's art.
fn resized(file: &FileArt<'_>) -> bool {
    file.xf.with_translation(Vec2::ZERO) != Affine::IDENTITY
}

/// Applies the geometry effects of the objects in the opacity masks of `n` before replacing their
/// symbol instances by the art they draw, in the coordinates of the symbols' stored art, so that
/// placing `n` places what the masks show. Takes the objects of symbol and live art it adds,
/// opacity masks included, from `left`, up to the symbol art limit. Replacements stop when the
/// budget runs out or refuses art.
pub fn draw_mask_art(doc: &Document, n: &mut Node, left: &mut u64) {
    if *left == 0 || !masks_change(n) {
        return;
    }
    let symbols = doc.symbol_boxes();
    let nodes = SymbolNodes::with_left(*left);
    let available = nodes.left();
    let drawn = |n: &Node| drawn_instance(&symbols, n);
    masks_as_art(doc, n, &drawn, &nodes, 0);
    *left -= available - nodes.left();
}

/// [`draw_mask_art`] with the instances' art from `outline`, `depth` masks deep.
fn masks_as_art(doc: &Document, n: &mut Node, outline: OutlineHook, nodes: &SymbolNodes, depth: usize) {
    // A symbol whose art is masked by an instance of itself gives masks in masks without end.
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !masks_change(n) {
        return;
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| !m.disabled) {
        let mut art = Node::group(NodeId(0), vec![mask.art.clone()]);
        crate::group::members_as_drawn(Some(doc), &mut art);
        members_as_art(doc, &mut art, outline, nodes, &[], 0);
        masks_as_art(doc, &mut art, outline, nodes, depth + 1);
        if let Some(art) = art.children_mut().and_then(Vec::pop) {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        if masks_change(c) {
            masks_as_art(doc, Arc::make_mut(c), outline, nodes, depth);
        }
    }
}

/// Replaces the visible symbol instances in `n` by the art they draw, and the visible live objects
/// that hold instances or geometry effects by their evaluated art. Applies the geometry effects of the
/// members of each replacement before recursively replacing its instances, so effects around
/// an instance leave its art as the canvas draws it. `nodes` limits replacements, and `shown` names
/// the enclosing symbols.
fn members_as_art(doc: &Document, n: &mut Node, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String], depth: usize) {
    if nodes.left() == 0 || !n.visible || depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol) {
            return;
        }
        if let Some(mut art) = outline(n).filter(|art| nodes.charge_with_masks(art)) {
            let mut inside = shown.to_vec();
            inside.push(symbol.clone());
            crate::group::members_as_drawn(Some(doc), &mut art);
            members_as_art(doc, &mut art, outline, nodes, &inside, depth + 1);
            art.name = n.name.clone();
            (art.visible, art.opacity, art.blend, art.isolate) = (n.visible, n.opacity, n.blend, n.isolate);
            *n = art;
        }
    } else if vectorcraft_doc::live::is_live(n) {
        if !(holds_instance(n) || holds_geometry(n)) {
            return;
        }
        let mut art = if let Some(art) = crate::reshape::reshape(Some(doc), n, None) {
            art
        } else {
            let mut expanded = crate::live::expanded_live_group(Some(doc), n);
            // A distorted Repeater's boundary effects run before its own effects.
            expanded.appearance.effects.extend(n.appearance.effects.iter().cloned());
            expanded
        };
        // Live evaluation draws instances without the `shown` guard, so charge its art too.
        if art.children().is_some_and(Vec::is_empty) || !nodes.charge_with_masks(&art) {
            return;
        }
        crate::group::members_as_drawn(Some(doc), &mut art);
        members_as_art(doc, &mut art, outline, nodes, shown, depth + 1);
        *n = art;
    } else if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| c.visible) {
            members_as_art(doc, Arc::make_mut(c), outline, nodes, shown, depth + 1);
        }
    }
}

/// The art symbol instance `n` draws, with its transparency, opacity mask and raster effects;
/// `None` for other objects and for an instance of a symbol the document doesn't hold.
fn drawn_instance(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let art = symbol_overrides::instance_art(&symbols.symbol(symbol)?.art, n);
    instance_as_art(Some(symbols.document()), n, Some(&art))
}

/// Whether `n` shows a symbol instance, in its opacity masks included.
fn holds_instance(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= matches!(n.kind, NodeKind::SymbolInstance { .. }));
    found
}

/// Whether an enabled opacity mask on a visible object in `n` shows a symbol instance or a geometry
/// effect, which [`draw_mask_art`] replaces by what they draw.
fn masks_change(n: &Node) -> bool {
    n.visible
        && (n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.art))
            || n.children().into_iter().flatten().any(|c| masks_change(c)))
}

fn mask_art_changes(n: &Node) -> bool {
    n.visible
        && (matches!(n.kind, NodeKind::SymbolInstance { .. })
            || crate::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()))
            || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.art))
            || n.children().into_iter().flatten().any(|c| mask_art_changes(c)))
}

/// Whether `n` holds a visible geometry effect, on an object or on a fill or stroke, in its opacity
/// masks included.
fn holds_geometry(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| {
        found |= crate::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()));
    });
    found
}

/// Whether `n` holds a visible effect whose distances take the scale of a placement: any but
/// Pathfinder operations and color adjustments.
fn holds_sized_effect(n: &Node) -> bool {
    let sized = |fx: &[Effect]| fx.iter().any(|e| e.visible && !crate::is_pathfinder(&e.id) && !crate::is_adjustment(&e.id));
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= sized(&n.appearance.effects) || n.appearance.items.iter().any(|i| sized(i.effects())));
    found
}
