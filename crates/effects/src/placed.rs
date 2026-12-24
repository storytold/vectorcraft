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
    crate::group::counted_in(nodes, || crate::group::members_as_drawn(Some(&host), &mut art));
    crate::group::limiting_dropped_work(|| {
        members_as_art(&host, &mut art, &drawn, nodes, shown, (0, None));
        masks_as_art(&host, &mut art, &drawn, nodes, &mut MaskOwner::any(), (0, None));
    });
    place_from_file(&mut art, file.xf, effect_scale(file.xf));
    art.children_mut()?.pop().map(Arc::unwrap_or_clone)
}

/// Applies the geometry effects of the objects in the opacity masks of `n` before replacing their
/// symbol instances by the art they draw, in the coordinates of the symbols' stored art, so that
/// placing `n` places what the masks show. Takes the objects that symbol and live art and geometry
/// effects make, opacity masks included, from `left`: those that an effect takes away again count
/// too. The symbol art limit applies to the mask of each object on its own. Copies past either limit
/// are refused before they are made, and replacements stop at the first mask that needs them, or that
/// has a live object that makes more objects than live evaluation takes.
/// → `false` then: that mask and those after it stay as they are.
/// Objects at 0% opacity, and their masks, stay as they are and take nothing from `left` where they
/// draw nothing: outside a knockout group. `parent_knockout` is whether `n` is in one. An object at 0%
/// opacity in a knockout group keeps its own mask as it is, but not the masks in it. The masks of
/// paths without paint and effects, and of clipping paths without paint, stay as they are too, and so
/// do the masks of the objects that `shown` turns down. It gets the object's place in `n`, as the
/// index of a member at each level: copies in a repeat share their ids. The 3D effects in Render
/// Settings › Rendered on the members of the groups that effects reshape give their image inside
/// [`crate::drawing_three_d_members`], and their shaded faces outside it.
pub fn draw_mask_art(doc: &Document, n: &mut Node, left: &mut u64, parent_knockout: bool, shown: &dyn Fn(&[usize]) -> bool) -> bool {
    draw_masks(doc, n, left, parent_knockout, shown, None)
}

/// [`draw_mask_art`] where the 3D effects in Render Settings › Rendered in a mask give their image, as
/// on the canvas ([`crate::drawing_three_d_members`]). They give their shaded faces where `after`, the
/// effects applied to `n` later, or those of the masked object or of an object around it in `n` reshape
/// the mask: except Transform, they leave a mask with an image as it is.
pub fn draw_rendered_mask_art(
    doc: &Document,
    n: &mut Node,
    left: &mut u64,
    parent_knockout: bool,
    after: &[Effect],
    shown: &dyn Fn(&[usize]) -> bool,
) -> bool {
    draw_masks(doc, n, left, parent_knockout, shown, Some(reshapes_masks(after)))
}

/// Does a visible effect of `effects` reshape the paths in an opacity mask and leave a mask with an
/// image as it is?
fn reshapes_masks(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id != "distort.transform" && (crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id)))
}

/// [`draw_mask_art`] with the [`MaskOwner::faces`] of `n`.
fn draw_masks(doc: &Document, n: &mut Node, left: &mut u64, parent_knockout: bool, shown: &dyn Fn(&[usize]) -> bool, faces: Option<bool>) -> bool {
    if !masks_change(n, Some(parent_knockout)) {
        return true;
    }
    let symbols = doc.symbol_boxes();
    let drawn = |n: &Node| drawn_instance(&symbols, n);
    let nodes = SymbolNodes::default();
    let mut owner = MaskOwner { place: vec![], shown, left: Some(left), fits: true, faces };
    crate::group::limiting_dropped_work(|| masks_as_art(doc, n, &drawn, &nodes, &mut owner, (0, Some(parent_knockout))));
    owner.fits
}

/// The object that [`masks_as_art`] looks at, and which objects it draws the masks of.
struct MaskOwner<'a> {
    /// The index of a member at each level from the art's root to the object.
    place: Vec<usize>,
    shown: &'a dyn Fn(&[usize]) -> bool,
    /// The objects that all the masks can still take, with a count of the symbol art for each mask
    /// from the start. With `None`, one count of the symbol art limits all of them.
    left: Option<&'a mut u64>,
    /// No mask has passed `left`, the symbol art limit or the limit of live evaluation yet.
    fits: bool,
    /// Do the effects around the object reshape its mask, so that rendered 3D effects in the mask give
    /// their shaded faces ([`draw_rendered_mask_art`])? With `None` they give what they give around the
    /// call.
    faces: Option<bool>,
}

impl MaskOwner<'_> {
    /// The root of art whose masks are all drawn.
    fn any() -> Self {
        Self { place: vec![], shown: &|_| true, left: None, fits: true, faces: None }
    }
}

/// The `knockout` of [`draws`] for the art of an opacity mask, whatever object it masks: mask art is
/// drawn on its own, outside the knockout groups around the object.
const IN_MASK: Option<bool> = Some(false);

/// Whether `n` can draw. `knockout` tells whether the group around it is a knockout group, where an
/// object at 0% opacity removes the art below it. A path needs paint or effects to draw. With `None`
/// only the visibility counts.
fn draws(n: &Node, knockout: Option<bool>) -> bool {
    let effects = |fx: &[Effect]| fx.iter().any(|e| e.visible);
    let paints = || {
        !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            || effects(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::paints(i) || crate::draws_effects(n, i) && effects(i.effects()))
    };
    n.visible && knockout.is_none_or(|knockout| (n.opacity > 0.0 || knockout) && paints())
}

/// Whether the opacity mask of `n`, which [`draws`] with `knockout`, can change what shows. An object
/// at 0% opacity in a knockout group removes the art below it by its shape without its mask, or, when
/// its opacity and mask define that shape ([`Node::knockout_shape`]), removes nothing.
fn shows_through_mask(n: &Node, knockout: Option<bool>) -> bool {
    knockout.is_none() || n.opacity > 0.0
}

/// The `knockout` of [`draws`] for the member of `n` at an index. It is `None` where a member at 0%
/// opacity or without paint still gives shape or paint: in a clipping path, a compound path, a live
/// object, a compound shape, and a group with effects or with a fill or stroke of its own.
fn member_knockout(n: &Node, knockout: Option<bool>) -> impl Fn(usize) -> Option<bool> + use<> {
    let effects = |fx: &[Effect]| fx.iter().any(|e| e.visible);
    let plain = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !n.is_compound_shape()
        && !effects(&n.appearance.effects)
        && !n.appearance.items.iter().any(|i| crate::paints(i) || effects(i.effects()));
    let (clips, inside) = (n.clips(), knockout.filter(|_| plain).map(|k| n.knocks_out(k)));
    move |i| inside.filter(|_| !(clips && i == 0))
}

/// [`member_knockout`] for the opacity masks on the members of `n`. A clipping path at 0% opacity
/// still gives its region, but what it paints does not show through its mask, as with an object at
/// 0% opacity in a knockout group. A geometry effect on `n`, such as a Pathfinder effect, can make
/// other art from the path, so `None` keeps its mask then.
fn mask_knockout(n: &Node, knockout: Option<bool>) -> impl Fn(usize) -> Option<bool> + use<> {
    let (clips, inside) = (n.clips(), member_knockout(n, knockout));
    let clip = knockout.filter(|_| !crate::has_geometry(&n.appearance.effects)).map(|_| true);
    move |i| if clips && i == 0 { clip } else { inside(i) }
}

/// [`draw_mask_art`] with the instances' art from `outline`, `depth` masks deep, for the objects that
/// [`draws`] keeps with `knockout` and `owner` shows. Once `nodes` refuses art or a mask does not fit
/// ([`MaskOwner::fits`]), the masks left stay as they are.
fn masks_as_art(
    doc: &Document,
    n: &mut Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    owner: &mut MaskOwner<'_>,
    (depth, knockout): (usize, Option<bool>),
) {
    // A symbol whose art is masked by an instance of itself gives masks in masks without end.
    if !owner.fits || nodes.spent() || depth >= vectorcraft_doc::depth::MAX_DEPTH || !masks_change(n, knockout) {
        return;
    }
    let inside = mask_knockout(n, knockout);
    let shows = shows_through_mask(n, knockout);
    let faces_around = owner.faces;
    owner.faces = faces_around.map(|faces| faces || reshapes_masks(&n.appearance.effects));
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| shows && !m.disabled && (owner.shown)(&owner.place)) {
        if let Some(left) = owner.left.as_deref() {
            nodes.restart_with(*left);
        }
        let available = nodes.left();
        let refusals = vectorcraft_doc::live::generation_refusals();
        let mut art = Node::group(NodeId(0), vec![mask.drawn_art()]);
        let mut draw = || {
            if members_as_drawn(doc, &mut art, nodes, IN_MASK) {
                members_as_art(doc, &mut art, outline, nodes, &[], (0, IN_MASK));
                masks_as_art(doc, &mut art, outline, nodes, &mut MaskOwner::any(), (depth + 1, IN_MASK));
            }
        };
        if owner.faces == Some(false) {
            crate::drawing_three_d_members(false, draw)
        } else {
            draw()
        }
        let art = art.children_mut().and_then(Vec::pop);
        if let Some(left) = owner.left.as_deref_mut() {
            // The objects the mask gains, where that is more than `nodes` took for them.
            let gained = art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(mask.art.count_with_masks()) as u64);
            let used = (available - nodes.left()).max(gained);
            owner.fits = !nodes.spent() && used <= *left && vectorcraft_doc::live::generation_refusals() == refusals;
            *left = left.saturating_sub(used);
        }
        // Refused part of the way: the mask stays whole as it is.
        if nodes.spent() || !owner.fits {
            return;
        }
        if let Some(mut art) = art {
            if !mask.art.visible {
                Arc::make_mut(&mut art).visible = false;
            }
            mask.art = art;
        }
    }
    let clips = knockout.is_some() && n.clips();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if masks_change(c, inside(i)) && !(clips && i == 0 && !paints_as_clip(c)) {
            owner.place.push(i);
            masks_as_art(doc, Arc::make_mut(c), outline, nodes, owner, (depth, inside(i)));
            owner.place.pop();
        }
    }
    owner.faces = faces_around;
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

/// Applies the geometry effects of the members of `n`
/// ([`crate::group::members_as_drawn_without_masks`]) and takes the objects they make, opacity masks
/// included, from `nodes`: `false` when `nodes` refuses them, with only some of the effects applied.
/// Objects that [`draws`] leaves out with `knockout`, that of `n`, stay as they are.
fn members_as_drawn(doc: &Document, n: &mut Node, nodes: &SymbolNodes, knockout: Option<bool>) -> bool {
    let mut undrawn = vec![];
    undrawn_members(n, knockout, &mut vec![], &mut undrawn);
    // Effects are not applied to hidden members, and the groups around these keep their members.
    let mut aside = vec![];
    for path in undrawn {
        if let Some(c) = member_at(n, &path) {
            aside.push((path, c.clone()));
            Arc::make_mut(c).visible = false;
        }
    }
    // [`masks_as_art`] draws the masks of the members that show.
    let fits = within(nodes, || (crate::group::members_as_drawn_without_masks(Some(doc), n), 0)).is_some();
    for (path, was) in aside {
        if let Some(c) = member_at(n, &path) {
            *c = was;
        }
    }
    fits
}

/// Adds to `out` the indices, from `n` down, of the visible objects in it that [`draws`] leaves out
/// with `knockout`, that of `n`. `path` leads to `n`.
fn undrawn_members(n: &Node, knockout: Option<bool>, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    let inside = member_knockout(n, knockout);
    for (i, c) in n.children().into_iter().flatten().enumerate().filter(|(_, c)| c.visible) {
        // Every visible object without one counts, and so does all it holds.
        let Some(k) = inside(i) else { continue };
        path.push(i);
        if draws(c, Some(k)) {
            undrawn_members(c, Some(k), path, out);
        } else {
            out.push(path.clone());
        }
        path.pop();
    }
}

/// The object of `n` that `path`, from [`undrawn_members`], leads to.
fn member_at<'a>(n: &'a mut Node, path: &[usize]) -> Option<&'a mut Arc<Node>> {
    let (first, rest) = path.split_first()?;
    let c = n.children_mut()?.get_mut(*first)?;
    if rest.is_empty() { Some(c) } else { member_at(Arc::make_mut(c), rest) }
}

/// Replaces the visible symbol instances in `n` by the art they draw, and the visible live objects
/// that hold instances or geometry effects by their evaluated art. Applies the geometry effects of the
/// members of each replacement before recursively replacing its instances, so effects around
/// an instance leave its art as the canvas draws it. `nodes` limits replacements and the art made of
/// instances with effects of their own ([`members_as_drawn`]), and `shown` names
/// the enclosing symbols. Objects that [`draws`] leaves out with `knockout` stay as they are.
fn members_as_art(
    doc: &Document,
    n: &mut Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    shown: &[String],
    (depth, knockout): (usize, Option<bool>),
) {
    // With nothing left, the next replacement is refused.
    if nodes.spent() || !draws(n, knockout) || depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    let inside = member_knockout(n, knockout);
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
            let mut names = shown.to_vec();
            names.push(symbol.clone());
            let fits = crate::group::in_symbols(&names, || {
                let fits = members_as_drawn(doc, &mut art, nodes, knockout);
                if fits {
                    members_as_art(doc, &mut art, outline, nodes, &names, (depth + 1, knockout));
                }
                fits
            });
            if !fits {
                return;
            }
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
        // The raster effects in the art still go through the effects it keeps.
        let later = crate::reshape::later_effects_of(&art);
        if !members_as_drawn(doc, &mut art, nodes, knockout) {
            return;
        }
        members_as_art(doc, &mut art, outline, nodes, shown, (depth + 1, knockout));
        drop(later);
        *n = art;
    } else if let Some(children) = n.children_mut() {
        for (i, c) in children.iter_mut().enumerate().filter(|(_, c)| c.visible) {
            members_as_art(doc, Arc::make_mut(c), outline, nodes, shown, (depth + 1, inside(i)));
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

/// Whether an enabled opacity mask on an object in `n` that [`draws`] with `knockout` shows a symbol
/// instance or a geometry effect, which [`draw_mask_art`] replaces by what they draw.
fn masks_change(n: &Node, knockout: Option<bool>) -> bool {
    let inside = mask_knockout(n, knockout);
    let clips = knockout.is_some() && n.clips();
    let member_changes = |(i, c): (usize, &Arc<Node>)| masks_change(c, inside(i)) && !(clips && i == 0 && !paints_as_clip(c));
    draws(n, knockout) && (own_mask_changes(n, knockout) || n.children().into_iter().flatten().enumerate().any(member_changes))
}

/// [`masks_change`] for the opacity mask of `n` alone.
fn own_mask_changes(n: &Node, knockout: Option<bool>) -> bool {
    shows_through_mask(n, knockout) && n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.drawn_art(), IN_MASK))
}

/// Whether clipping path `n` paints something, which shows through its opacity mask. Without paint
/// it gives only its region, and masks do not change that.
fn paints_as_clip(n: &Node) -> bool {
    let paint = n.clip_paint();
    paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
}

fn mask_art_changes(n: &Node, knockout: Option<bool>) -> bool {
    let inside = member_knockout(n, knockout);
    draws(n, knockout)
        && (matches!(n.kind, NodeKind::SymbolInstance { .. })
            || crate::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()))
            || own_mask_changes(n, knockout)
            || n.children().into_iter().flatten().enumerate().any(|(i, c)| mask_art_changes(c, inside(i))))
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

#[cfg(test)]
mod mask_tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, MAX_SYMBOL_NODES, OpacityMask, Symbol};

    fn square(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    /// Three squares, each with an unlinked opacity mask that shows `art`.
    fn masked(art: &Node) -> Node {
        let member = |id| {
            let mut n = square(id);
            n.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(art.clone(), true) }));
            Arc::new(n)
        };
        Node::group(NodeId(1), vec![member(2), member(3), member(4)])
    }

    /// Masks that each fit the symbol art limit are drawn when together they are past it, as long as
    /// `left` has room for all of them.
    #[test]
    fn the_symbol_art_limit_applies_to_each_mask() {
        let each = crate::SYMBOL_ART_MAX_NODES / 3 + 1;
        let mut doc = Document::new(100.0, 100.0);
        let member = Arc::new(square(11));
        let many = Node::group(NodeId(10), vec![member; each as usize]);
        doc.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let instance = Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Many".into(), xf: Affine::IDENTITY });
        let mut art = masked(&instance);
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        assert!(!holds_instance(&art), "every mask holds the art of the symbol");
        assert!(MAX_SYMBOL_NODES - left >= 3 * each, "all of it counts: {left} left");
    }

    /// The art of an instance with an effect of its own counts toward the symbol art limit wherever it
    /// is in the art of other instances, so the symbols that hold it cannot multiply it past the limit.
    #[test]
    fn the_art_of_instances_with_effects_in_symbols_counts() {
        let mut doc = Document::new(100.0, 100.0);
        let instance = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut offset = instance(12, "Ten");
        offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        let ten = Node::group(NodeId(10), (21..31).map(|id| Arc::new(square(id))).collect());
        let outer = Node::group(NodeId(11), vec![Arc::new(offset)]);
        for (name, art) in [("Ten", ten), ("Outer", outer)] {
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let symbols = doc.symbol_boxes();
        let drawn = |n: &Node| drawn_instance(&symbols, n);
        let nodes = SymbolNodes::default();
        let used = |room: u64| {
            nodes.restart_with(room);
            let mut art = Node::group(NodeId(1), vec![Arc::new(instance(2, "Outer")), Arc::new(instance(3, "Outer"))]);
            members_as_art(&doc, &mut art, &drawn, &nodes, &[], (0, None));
            (holds_instance(&art), room - nodes.left())
        };

        let (left, all) = used(crate::SYMBOL_ART_MAX_NODES);
        assert!(!left && all >= 22, "{all} objects");
        assert_eq!(used(all), (false, all));
        assert!(!nodes.spent());
        assert!(used(all - 1).0, "the instance past the limit stays");
        assert!(nodes.spent());
    }

    /// An image with a geometry effect of its own in a mask becomes a clip group of its frame and the
    /// image. The objects that this adds count, and the mask that passes the limit stays as it is.
    #[test]
    fn the_objects_that_effects_make_of_images_in_masks_count() {
        let doc = Document::new(100.0, 100.0);
        let image = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut cut = Node::new(NodeId(11), NodeKind::Image(Box::new(image)));
        cut.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": -2}), visible: true });
        let source = masked(&Node::group(NodeId(10), vec![Arc::new(cut)]));
        let objects = |n: &Node| n.count_with_masks() as u64;
        let mut art = source.clone();
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        let made = objects(&art) - objects(&source);
        let used = MAX_SYMBOL_NODES - left;
        assert!(made >= 6, "{made} objects");
        assert!(used >= made, "{used} of {made} objects count");

        let (mut exact, mut left) = (source.clone(), used);
        assert!(draw_mask_art(&doc, &mut exact, &mut left, false, &|_| true));
        assert_eq!((objects(&exact), left), (objects(&art), 0));

        let (mut short, mut left) = (source.clone(), used - 1);
        assert!(!draw_mask_art(&doc, &mut short, &mut left, false, &|_| true));
        assert_eq!(objects(&short), objects(&source) + made / 3 * 2, "the last mask stays as it is");
    }

    /// A geometry effect on a path gives a group that holds the reshaped path. The objects that
    /// effects add to the masks count, and the mask that passes the limit stays as it is.
    #[test]
    fn the_objects_that_effects_make_in_masks_count() {
        let doc = Document::new(100.0, 100.0);
        let moved = |id| {
            let mut n = square(id);
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
            Arc::new(n)
        };
        let source = masked(&Node::group(NodeId(10), (11..21).map(moved).collect()));
        let objects = |n: &Node| n.count_with_masks() as u64;
        let mut art = source.clone();
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        let made = objects(&art) - objects(&source);
        assert!(made >= 30, "{made} objects");
        assert_eq!(MAX_SYMBOL_NODES - left, made);

        let (mut exact, mut left) = (source.clone(), made);
        assert!(draw_mask_art(&doc, &mut exact, &mut left, false, &|_| true));
        assert_eq!((objects(&exact), left), (objects(&art), 0));

        let (mut short, mut left) = (source.clone(), made - 1);
        assert!(!draw_mask_art(&doc, &mut short, &mut left, false, &|_| true));
        assert_eq!((objects(&short), left), (objects(&source) + made / 3 * 2, 0), "the last mask stays as it is");
    }
}
