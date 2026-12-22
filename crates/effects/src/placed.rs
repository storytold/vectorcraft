//! The art of placed documents evaluated in the coordinates of their files, in which the art of
//! their symbols is stored: its strokes, effects, pattern tiles and unlinked opacity masks take the
//! placement's scale with the rest of the art, as when the file's art is drawn under the placement.

use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_doc::placed_document::FileArt;
use vectorcraft_doc::swatches::walk_with_masks;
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
/// distances by `effect_scale` so the bounds cover the effects along both document axes.
pub fn place_from_file(n: &mut Node, xf: Affine, effect_scale: f64) {
    use vectorcraft_doc::pattern::place_art;

    let scaling = Scaling { strokes: true, patterns: true, ..Default::default() };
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
    let resized = file.xf.with_translation(Vec2::ZERO) != Affine::IDENTITY;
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

/// Applies the geometry effects of the objects in the opacity masks of `n` before replacing their
/// symbol instances by the art they draw, in the coordinates of the symbols' stored art, so that
/// placing `n` places what the masks show. Takes the objects that symbol and live art and geometry
/// effects make, opacity masks included, from `left`, up to the symbol art limit: those that an
/// effect takes away again count too. Replacements stop when the budget refuses art. It refuses
/// copies before they are made, and a mask that takes more objects than are left stays as it is.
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
    if nodes.spent() || depth >= vectorcraft_doc::depth::MAX_DEPTH || !masks_change(n) {
        return;
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| !m.disabled) {
        let mut art = Node::group(NodeId(0), vec![mask.art.clone()]);
        if !members_as_drawn(doc, &mut art, nodes) {
            return;
        }
        members_as_art(doc, &mut art, outline, nodes, &[], 0);
        masks_as_art(doc, &mut art, outline, nodes, depth + 1);
        // Refused part of the way: the mask stays whole as it is.
        if nodes.spent() {
            return;
        }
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

/// The art `make` gives, with what `nodes` has left as its placement limit
/// ([`vectorcraft_doc::live::reserve_placement_work`]). Takes the objects it reserves from `nodes`, or
/// the count it gives with the art when that is more. `None` when they do not fit: `nodes` then
/// refuses all art.
fn within<T>(nodes: &SymbolNodes, make: impl FnOnce() -> (T, usize)) -> Option<T> {
    let room = usize::try_from(nodes.left()).unwrap_or(usize::MAX);
    let mut left = room;
    let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, make);
    let fits = nodes.charge_count(if made.is_some() { (room - left) as u64 } else { u64::MAX });
    made.filter(|_| fits).map(|(art, _)| art)
}

/// Applies the geometry effects of the members of `n` ([`crate::group::members_as_drawn`]) and
/// takes the objects they make, opacity masks included, from `nodes`: `false` when `nodes` refuses
/// them, with only some of the effects applied.
fn members_as_drawn(doc: &Document, n: &mut Node, nodes: &SymbolNodes) -> bool {
    within(nodes, || (crate::group::members_as_drawn(Some(doc), n), 0)).is_some()
}

/// Replaces the visible symbol instances in `n` by the art they draw, and the visible live objects
/// that hold instances or geometry effects by their evaluated art. Applies the geometry effects of the
/// members of each replacement before recursively replacing its instances, so effects around
/// an instance leave its art as the canvas draws it. `nodes` limits replacements, and `shown` names
/// the enclosing symbols.
fn members_as_art(doc: &Document, n: &mut Node, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String], depth: usize) {
    // With nothing left, the next replacement is refused.
    if nodes.spent() || !n.visible || depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol) {
            return;
        }
        let art = within(nodes, || {
            let art = outline(n);
            let made = art.as_ref().map_or(0, Node::count_with_masks);
            (art, made)
        });
        if let Some(mut art) = art.flatten() {
            let mut inside = shown.to_vec();
            inside.push(symbol.clone());
            if !members_as_drawn(doc, &mut art, nodes) {
                return;
            }
            members_as_art(doc, &mut art, outline, nodes, &inside, depth + 1);
            art.name = n.name.clone();
            (art.visible, art.opacity, art.blend, art.isolate) = (n.visible, n.opacity, n.blend, n.isolate);
            *n = art;
        }
    } else if vectorcraft_doc::live::is_live(n) {
        if !(holds_instance(n) || holds_geometry(n)) {
            return;
        }
        // Live evaluation draws instances without the `shown` guard, so charge its art too.
        let art = within(nodes, || {
            let art = crate::reshape::reshape(Some(doc), n, None).unwrap_or_else(|| {
                let mut expanded = crate::live::expanded_live_group(Some(doc), n);
                // A distorted Repeater's boundary effects run before its own effects.
                expanded.appearance.effects.extend(n.appearance.effects.iter().cloned());
                expanded
            });
            let made = art.count_with_masks();
            (art, made)
        });
        let Some(mut art) = art.filter(|art| art.children().is_none_or(|c| !c.is_empty())) else { return };
        if !members_as_drawn(doc, &mut art, nodes) {
            return;
        }
        members_as_art(doc, &mut art, outline, nodes, shown, depth + 1);
        *n = art;
    } else if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| c.visible) {
            members_as_art(doc, Arc::make_mut(c), outline, nodes, shown, depth + 1);
        }
    }
}

/// The art symbol instance `n` draws, with its transparency, opacity mask and raster effects;
/// `None` for other objects, for an instance of a symbol the document doesn't hold and for one whose
/// art does not fit the placement limit.
fn drawn_instance(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let source = &symbols.symbol(symbol)?.art;
    // The art goes in a group for the instance.
    if !vectorcraft_doc::live::reserve_placement_work(|| source.count_with_masks().saturating_add(1)) {
        return None;
    }
    let art = symbol_overrides::instance_art(source, n);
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
