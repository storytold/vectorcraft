//! Art with the gradients that its effects fit to other shapes than its own pinned where the effects draw them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::color::{BlendMode, GradientGeom, GradientKind, Paint};
use vectorcraft_doc::kept_results::KeptResults;
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeKind};

use crate::PieceBoxes;
use crate::placement::{finite_placement, gradient, missing_placement};

/// `art` with the gradients that its effects fit to other shapes than its own pinned where they draw them.
///
/// A gradient without a placement fits the box of what it paints after the geometry and Pathfinder effects on
/// its object and on the groups around it. [`Node::pin_gradients`] pins it to the box of the object itself, so
/// art that a map is to turn or stretch goes through this first. Each gradient gets the placement that the
/// effects of `art` carry to where it is drawn now. Effects around `art` are left out. `None` when nothing
/// changes.
///
/// A gradient stays fitted where the box of its object gives it the same place. In a group with Merge, which joins
/// the shapes of equal fills, it is pinned there too when an equal one is. A gradient also stays fitted where the
/// pieces of its fill or stroke show it at different places, where nothing is drawn with it, and in an object whose
/// effects are drawn with a 3D effect or a plug-in effect. So does the paint of type, symbol instances, blends,
/// envelopes and repeats, and all paint of an object with effects in which objects share opacity masks with too many
/// objects ([`MAX_REPEATED_MASK_OBJECTS`]).
///
/// The effects of an object in `art` are not drawn again while the object stays the same one.
pub fn pinned_as_drawn(doc: &Document, art: &Node) -> Option<Node> {
    pinned_tree(doc, art, &mut MaskArt::default())
}

/// The art that [`pinned_as_drawn`] has made for opacity masks, by the address of the art that they had: the objects
/// that share a mask go on sharing it.
#[derive(Default)]
struct MaskArt {
    /// What [`pinned_tree`] gives for the art, `None` where it stays as it is.
    alone: HashMap<*const Node, Option<Arc<Node>>>,
    /// The last art that [`with_items`] made, which the next object takes when its own is equal.
    last: LastArt,
}

type LastArt = HashMap<*const Node, Arc<Node>>;

fn pinned_tree(doc: &Document, n: &Node, masks: &mut MaskArt) -> Option<Node> {
    if reshapes_paint(n) {
        return pinned_by_probes(doc, n, &mut masks.last);
    }
    let look = if is_container(n) { crate::pinned_container_appearance(doc, n) } else { None };
    let out =
        look.and_then(|look| with_own_items(n, &mut |i, item, own| look.items.get(i).filter(|pinned| lies_elsewhere(pinned, item, own)).cloned()));
    with_parts(n, out, &mut |art, is_mask| {
        if !is_mask {
            return pinned_member(doc, art, masks);
        }
        if let Some(known) = masks.alone.get(&Arc::as_ptr(art)) {
            return known.clone();
        }
        let pinned = pinned_tree(doc, art, masks).map(Arc::new);
        masks.alone.insert(Arc::as_ptr(art), pinned.clone());
        pinned
    })
}

/// The most bytes that [`KEPT`] holds. The results used least recently make room for new ones.
const BUDGET: usize = 16 << 20;

/// What [`pinned_tree`] gives for the objects that [`depends_on_itself_alone`] is true for, by their address. An edit
/// of symbol art asks again for every object in it, and most of them are the ones of the edit before. The weak
/// reference keeps the address from being given to another object, and an object that it points to is moved to a new
/// address before it changes ([`Arc::make_mut`]).
static KEPT: KeptResults<Weak<Node>, Option<Arc<Node>>> = KeptResults::new(BUDGET);

/// [`pinned_tree`] for `art`, an object in another one. What its effects draw is taken from [`KEPT`] when it is there.
fn pinned_member(doc: &Document, art: &Arc<Node>, masks: &mut MaskArt) -> Option<Arc<Node>> {
    let draws_effects = reshapes_paint(art) || (is_container(art) && art.appearance.items.iter().any(is_fitted));
    if !draws_effects || !depends_on_itself_alone(art) {
        return pinned_tree(doc, art, masks).map(Arc::new);
    }
    let make = || {
        let refusals = vectorcraft_doc::live::generation_refusals();
        let pinned = pinned_tree(doc, art, masks).map(Arc::new);
        // A result that a cancellation or a limit on the work cut short is not kept.
        let whole = !vectorcraft_doc::cancel::is_cancelled()
            && vectorcraft_doc::live::reserve_placement_work(|| 0)
            && vectorcraft_doc::live::generation_refusals() == refusals
            && vectorcraft_three_d::spend_geometry_work(0);
        // The weak reference keeps the memory of the object itself.
        let bytes = if whole { size_of::<Node>() + pinned.as_deref().map_or(0, Node::held_bytes) } else { usize::MAX };
        (pinned, bytes)
    };
    KEPT.get_or_make(Arc::as_ptr(art) as usize as u64, |of| of.as_ptr() == Arc::as_ptr(art), make, || Arc::downgrade(art))
}

/// Does [`pinned_tree`] give the same for `n` in every document, whatever else changes? Type, symbol instances, images
/// and live objects can depend on other parts of the document, and so can brush art, color adjustments, and
/// 3D and plug-in effects. Objects with Crop Marks, Vector Halftone or Vector Bevel are left out too, and so are those
/// with an opacity mask, because they share its art with others ([`MaskArt`]).
fn depends_on_itself_alone(n: &Node) -> bool {
    fn steady(e: &Effect) -> bool {
        let geometry = crate::is_geometry(&e.id) && vectorcraft_plugins::effect::plugin_id(&e.id).is_none();
        !e.visible || geometry || crate::is_pathfinder(&e.id) || crate::is_raster(&e.id)
    }
    let brushed = |item: &AppearanceItem| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some());
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.extras().mask.is_none()
        && n.extras().measured_as.is_none()
        && n.appearance.effects.iter().all(steady)
        && n.appearance.items.iter().all(|item| !brushed(item) && item.effects().iter().all(steady))
        && n.children().into_iter().flatten().all(|c| depends_on_itself_alone(c))
}

/// Do effects of `n` itself make other shapes of what it or its members paint?
fn reshapes_paint(n: &Node) -> bool {
    match n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => crate::has_pathfinder(n) || crate::has_geometry(&n.appearance.effects),
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => crate::reshape::has_own_effects_art(n),
        _ => false,
    }
}

/// The most objects that [`pinned_by_probes`] goes through again because objects share the art of an opacity mask
/// ([`repeated_mask_objects`]). Each object with the mask has its own probes in that art.
const MAX_REPEATED_MASK_OBJECTS: usize = 250_000;

/// How many more objects a walk of `n` and its opacity masks meets than `n` has, because it goes through the art of a
/// mask once for each object that shares it. This walk goes through each mask once.
fn repeated_mask_objects(n: &Node) -> usize {
    let mut held = 0usize;
    walk_with_masks_once(n, &mut HashSet::new(), &mut |c| held += usize::from(!c.is_ruler_guide()));
    n.count_with_masks().saturating_sub(held)
}

/// [`pinned_as_drawn`] of `n`, which [`reshapes_paint`]. Its effects run on `n` and on a copy that has a probe in place
/// of each fitted gradient. The map that took the probe to its place is the one that the effects take a placed gradient
/// through, so its inverse gives the placement to store. `None` also when the probes can't be numbered
/// ([`first_probe_angle`]), and when the objects in `n` share opacity masks with too many objects in them
/// ([`MAX_REPEATED_MASK_OBJECTS`]).
fn pinned_by_probes(doc: &Document, n: &Node, masks: &mut LastArt) -> Option<Node> {
    // The effects draw `n` and the art of a mask also when they are hidden, but not a hidden member of a group.
    fn has_unsupported_effects(n: &Node) -> bool {
        crate::has_plugin_effect(n)
            || crate::has_solid(n)
            || crate::has_revolve(n)
            || n.extras().mask.as_deref().is_some_and(|mask| has_unsupported_effects(&mask.art))
            || n.children().into_iter().flatten().filter(|c| c.visible).any(|c| has_unsupported_effects(c))
    }

    if repeated_mask_objects(n) > MAX_REPEATED_MASK_OBJECTS {
        return None;
    }
    let sources = fitted_items(n);
    if sources.is_empty() || has_unsupported_effects(n) {
        return None;
    }
    let drawn = drawn_rows(doc, n.clone());
    let first_angle = first_probe_angle(&drawn, sources.len())?;
    let probes = drawn_rows(doc, with_probes(n, first_angle));
    if !same_shapes(&drawn, &probes) {
        return pinned_before_merge(doc, n, masks, &sources, [&drawn, &probes], first_angle);
    }
    let mut found: Vec<Vec<Option<AppearanceItem>>> = vec![vec![]; sources.len()];
    for (row, probe) in drawn.iter().zip(&probes) {
        if let Some((number, map)) = probe_at(&probe.item, first_angle)
            && let (Some(source), Some(placements)) = (sources.get(number), found.get_mut(number))
        {
            placements.push(placement_before(&source.item, row, map));
        }
    }
    let mut placements = found.into_iter().map(agreed);
    with_items(n, masks, &mut |_, item, own| placements.next()?.filter(|pinned| lies_elsewhere(pinned, item, own)))
}

/// [`pinned_by_probes`] for an `n` in which Merge joins the shapes of equal fills. `drawn` has the joined shapes, and
/// `parts` has the shapes that the effects make with the probes, which are all different. Each part shows its gradient
/// where the shape that it is joined to does ([`joined_shapes`]). Equal fills are pinned together when one has to be.
/// `None` also when looking the shapes up takes too many steps, and when the art would draw otherwise with the pinned
/// gradients.
fn pinned_before_merge(
    doc: &Document,
    n: &Node,
    masks: &mut LastArt,
    sources: &[Fitted],
    [drawn, parts]: [&[Row]; 2],
    first_angle: f64,
) -> Option<Node> {
    let probes: Vec<Option<(usize, Affine)>> =
        parts.iter().map(|part| probe_at(&part.item, first_angle).filter(|(number, _)| *number < sources.len())).collect();
    let joined = joined_shapes(drawn, parts, sources, &probes)?;
    let mut found: Vec<Vec<Option<AppearanceItem>>> = vec![vec![]; sources.len()];
    for (row, probe) in joined.into_iter().zip(probes) {
        if let (Some(row), Some((number, map))) = (row, probe) {
            found[number].push(placement_before(&sources[number].item, row, map));
        }
    }
    let placements: Vec<Option<AppearanceItem>> = found.into_iter().map(agreed).collect();
    let equal = equal_sources(sources);
    // The first one of each kind of equal fills in which one has to be pinned.
    let mut needed: HashSet<usize> = HashSet::new();
    for ((pinned, source), first) in placements.iter().zip(sources).zip(&equal) {
        if pinned.as_ref().is_some_and(|pinned| lies_elsewhere(pinned, &source.item, source.own)) {
            needed.insert(*first);
        }
    }
    let mut placements = placements.into_iter().zip(&equal);
    let pinned = with_items(n, masks, &mut |_, _, _| {
        let (pinned, first) = placements.next()?;
        pinned.filter(|_| needed.contains(first))
    })?;
    draw_alike(drawn, &drawn_rows(doc, pinned.clone())).then_some(pinned)
}

/// For each of `parts`, the shape in `drawn` that Merge joined it to: the smallest one around it that has the same look
/// and the gradient of its source, the first one of equal size. `probes` has the number of the source that each part
/// is drawn with. `None` when there are too many shapes over each other to look them up.
fn joined_shapes<'a>(drawn: &'a [Row], parts: &[Row], sources: &[Fitted], probes: &[Option<(usize, Affine)>]) -> Option<Vec<Option<&'a Row>>> {
    // A lookup gives the boxes past an index, so the parts come after an entry without a box.
    let boxes = PieceBoxes::new(std::iter::once(None).chain(parts.iter().map(|part| part.fit)), 0.0);
    let mut largest_first: Vec<(f64, Rect, &Row)> = drawn.iter().rev().filter_map(|row| Some((row.fit?.area(), row.reach()?, row))).collect();
    largest_first.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut joined = vec![None; parts.len()];
    for (_, reach, row) in largest_first {
        for at in boxes.above(0, Some(reach))?.into_iter().map(|i| i - 1) {
            if let Some((number, _)) = probes[at]
                && row.can_hold(&parts[at])
                && same_gradient(&row.item, &sources[number].item)
            {
                joined[at] = Some(row);
            }
        }
    }
    Some(joined)
}

/// Are `a` and `b` both fills or both strokes, with one gradient that can have a place of its own in either? The stops of
/// a freeform gradient follow its points, which are a part of its place.
fn same_gradient(a: &AppearanceItem, b: &AppearanceItem) -> bool {
    let (Some(left), Some(right)) = (gradient(a), gradient(b)) else { return false };
    let freeform = left.gradient.kind == GradientKind::Freeform && right.gradient.kind == GradientKind::Freeform;
    a.is_fill() == b.is_fill() && left.angle == right.angle && left.swatch == right.swatch && (freeform || left.gradient == right.gradient)
}

/// Does `pinned`, which is `item` with its gradient at a place, have it at another one than the fit to `own`, the box of
/// the object, gives it?
fn lies_elsewhere(pinned: &AppearanceItem, item: &AppearanceItem, own: Option<Rect>) -> bool {
    let mut fitted = alone(item);
    if let Some(own) = own {
        fitted.pin_gradients(own);
    }
    !is_fitted(pinned) && !fitted.approx_eq(&alone(pinned))
}

/// A fill or stroke with a gradient, as effects draw it.
struct Row {
    item: AppearanceItem,
    /// The box that the gradient fits when it has no placement. `None` where effects are left that reshape the
    /// object further.
    fit: Option<Rect>,
    /// The opacity and blend mode of the object. Merge joins shapes that have the same ones.
    look: (f32, BlendMode),
}

impl Row {
    /// The fill or stroke with its gradient at the place where it shows.
    fn shown(&self) -> Appearance {
        let mut shown = alone(&self.item);
        if let Some(fit) = self.fit {
            shown.pin_gradients(fit);
        }
        shown
    }

    /// The box of the shape with room for the precision of Merge.
    fn reach(&self) -> Option<Rect> {
        let whole = self.fit?;
        let slack = 0.01 * (whole.width() + whole.height());
        Some(whole.inflate(slack, slack))
    }

    /// Can Merge have joined `part` to this shape? That one has the same look and is in the box of this one.
    fn can_hold(&self, part: &Row) -> bool {
        self.look == part.look && self.reach().zip(part.fit).is_some_and(|(reach, inner)| reach.contains_rect(inner))
    }
}

/// Do the gradients of `a` and `b` fit the same boxes, in the same order?
fn same_shapes(a: &[Row], b: &[Row]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.fit == b.fit)
}

/// Do `a` and `b` show the same shapes with the same gradients? They may be in another order: that of the shapes that
/// Merge makes, which do not overlap, follows from which fills are equal.
fn draw_alike(a: &[Row], b: &[Row]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let sides = |row: &Row| row.fit.map(|fit| [fit.x0, fit.y0, fit.x1, fit.y1].map(|v| (v + 0.0).to_bits()));
    let mut by_box: HashMap<Option<[u64; 4]>, Vec<&Row>> = HashMap::new();
    for row in b {
        by_box.entry(sides(row)).or_default().push(row);
    }
    a.iter().all(|row| {
        let Some(others) = by_box.get_mut(&sides(row)) else { return false };
        let shown = row.shown();
        let same = |other: &&Row| row.look == other.look && shown.approx_eq(&other.shown());
        others.iter().position(same).map(|at| others.remove(at)).is_some()
    })
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has drawn the effects of some art ([`drawn_rows`]).
    static EFFECTS_DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fills and strokes with a gradient in what `art` draws, also when it is hidden.
fn drawn_rows(doc: &Document, art: Node) -> Vec<Row> {
    #[cfg(test)]
    EFFECTS_DRAWN.set(EFFECTS_DRAWN.get() + 1);
    fn collect(doc: &Document, n: &Node, settled: bool, rows: &mut Vec<Row>) {
        let settled = settled && !crate::has_geometry(&n.appearance.effects) && !crate::has_pathfinder(n);
        if draws_rows(n) && n.appearance.items.iter().any(|item| gradient(item).is_some()) {
            let fit = if settled { crate::reshape::clip_bounds(Some(doc), n) } else { None };
            // The gradient of a group's own fill or stroke fits the group, before the effects on that fill or stroke.
            let fit_of = |item: &AppearanceItem| fit.filter(|_| is_container(n) || !crate::has_geometry(item.effects()));
            let items = n.appearance.items.iter().filter(|item| gradient(item).is_some());
            rows.extend(items.map(|item| Row { item: item.clone(), fit: fit_of(item), look: (n.opacity, n.blend) }));
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|mask| mask.linked) {
            collect(doc, &mask.art, settled, rows);
        }
        for member in members(n) {
            collect(doc, member, settled, rows);
        }
    }
    let mut drawn = Node::group(art.id, vec![Arc::new(Node { visible: true, ..art })]);
    crate::group::members_as_drawn(Some(doc), &mut drawn);
    let mut rows = vec![];
    collect(doc, &drawn, true, &mut rows);
    rows
}

/// A fill or stroke with a fitted gradient, and the box of the object that has it.
struct Fitted {
    item: AppearanceItem,
    own: Option<Rect>,
}

/// The fills and strokes of `n` and of what it holds that have a fitted gradient, in the order of [`with_items`].
fn fitted_items(n: &Node) -> Vec<Fitted> {
    let mut items = vec![];
    with_items(n, &mut LastArt::new(), &mut |_, item, own| {
        items.push(Fitted { item: item.clone(), own });
        None
    });
    items
}

/// For each of `sources`, the index of the first one that is a fill or a stroke as it is and has the same paint.
fn equal_sources(sources: &[Fitted]) -> Vec<usize> {
    let mut first: HashMap<(bool, String), usize> = HashMap::new();
    let index = |(at, source): (usize, &Fitted)| match serde_json::to_string(source.item.paint()) {
        Ok(paint) => *first.entry((source.item.is_fill(), paint)).or_insert(at),
        Err(_) => at,
    };
    sources.iter().enumerate().map(index).collect()
}

/// The placement of a probe, a conic gradient: a map takes the three points of that kind exactly where it takes
/// any point, so the points tell which map took them.
const PROBE: GradientGeom = GradientGeom { start: Point::ORIGIN, end: Point::new(1.0, 0.0), aspect: 1.0, focal: Some(Point::new(0.0, 1.0)) };

/// The angle of the first one of `count` probes: the next whole number above the angles of the gradients in `drawn`.
/// Each probe after it is one more. `None` when an angle is not finite, and when an f64 can't hold each number exactly.
fn first_probe_angle(drawn: &[Row], count: usize) -> Option<f64> {
    // 2^53: an f64 holds each whole number up to here.
    const LARGEST: f64 = 9_007_199_254_740_992.0;
    let gradients = drawn.iter().filter_map(|row| gradient(&row.item));
    let largest = gradients.map(|g| g.angle).try_fold(0.0_f64, |largest, angle| angle.is_finite().then_some(largest.max(angle)))?;
    if largest >= LARGEST {
        return None;
    }
    let first = largest.floor() + 1.0;
    (count as f64 <= LARGEST - first).then_some(first)
}

/// `n` with a probe in place of each fitted gradient. The probes are numbered in the order of [`with_items`]: the angle
/// of each is its number more than `first_angle`.
fn with_probes(n: &Node, first_angle: f64) -> Node {
    let mut numbers = 0usize..;
    let art = with_items(n, &mut LastArt::new(), &mut |_, item, _| {
        let number = numbers.next()?;
        let mut probe = item.clone();
        if let Paint::Gradient(g) = probe.paint_mut() {
            g.gradient.kind = GradientKind::Conic;
            (g.geom, g.angle) = (Some(PROBE), first_angle + number as f64);
            (g.freeform, g.contour, g.shape) = (None, None, None);
        }
        Some(probe)
    });
    art.unwrap_or_else(|| n.clone())
}

/// The number of the probe that `item` has and the map that took it to its place. `None` for another gradient: its
/// angle is less than `first_angle`.
fn probe_at(item: &AppearanceItem, first_angle: f64) -> Option<(usize, Affine)> {
    let g = gradient(item).filter(|g| g.angle >= first_angle)?;
    let at = g.geom?;
    let (x, y) = (at.end - at.start, at.focal? - at.start);
    Some(((g.angle - first_angle) as usize, Affine::new([x.x, x.y, y.x, y.y, at.start.x, at.start.y])))
}

/// `source` with the placement that `map` takes to where `row` has its gradient. `None` when that place is not
/// known, and when `map` flattens it.
fn placement_before(source: &AppearanceItem, row: &Row, map: Affine) -> Option<AppearanceItem> {
    let mut placed = row.shown();
    let drawn = at_place_of(source, placed.items.first()?).filter(|item| !is_fitted(item) && finite_placement(item))?;
    if vectorcraft_doc::node::flattens(map) {
        return None;
    }
    placed.transform_gradients(map.inverse());
    let stored = at_place_of(source, placed.items.first()?).filter(finite_placement)?;
    let mut again = alone(&stored);
    again.transform_gradients(map);
    again.approx_eq(&alone(&drawn)).then_some(stored)
}

/// `item` with the placement that its gradient lacks taken from `placed`. A freeform gradient colors the points that it
/// gets along its own stops: an effect can have changed the colors in `placed`.
fn at_place_of(item: &AppearanceItem, placed: &AppearanceItem) -> Option<AppearanceItem> {
    let mut out = missing_placement(item, placed)?;
    let original = gradient(item)?;
    if let Paint::Gradient(g) = out.paint_mut()
        && original.gradient.kind == GradientKind::Freeform
        && !original.has_freeform_points()
        && let Some(mut freeform) = g.freeform.take()
    {
        freeform.recolor(&original.gradient);
        g.set_freeform(freeform);
    }
    Some(out)
}

/// The placement that every piece drawn with one fill or stroke gives for it, if they all give the same.
fn agreed(mut pieces: Vec<Option<AppearanceItem>>) -> Option<AppearanceItem> {
    let one = pieces.pop()??;
    let placed = alone(&one);
    pieces.iter().all(|piece| piece.as_ref().is_some_and(|piece| alone(piece).approx_eq(&placed))).then_some(one)
}

/// Gives what takes the place of a fill or stroke, from its index in the appearance of its object, the fill or stroke
/// itself and the box of that object. `None` leaves it as it is.
type ChangeItem<'a> = dyn FnMut(usize, &AppearanceItem, Option<Rect>) -> Option<AppearanceItem> + 'a;

/// Gives what takes the place of an object in another one, or with `true` of the art of its opacity mask. `None` leaves
/// it as it is.
type ChangePart<'a> = dyn FnMut(&Arc<Node>, bool) -> Option<Arc<Node>> + 'a;

/// `n` with the fills and strokes changed that have a fitted gradient, those of the objects in it and of their linked
/// opacity masks too. `change` gets them in the same order each time. `None` when it changes none. `masks` lets the
/// objects that share a mask go on sharing it.
fn with_items(n: &Node, masks: &mut LastArt, change: &mut ChangeItem<'_>) -> Option<Node> {
    let out = with_own_items(n, change);
    with_parts(n, out, &mut |art, is_mask| {
        let made = Arc::new(with_items(art, masks, change)?);
        if !is_mask {
            return Some(made);
        }
        let last = masks.entry(Arc::as_ptr(art)).or_insert_with(|| made.clone());
        if *last != made {
            *last = made;
        }
        Some(last.clone())
    })
}

/// [`with_items`] for the fills and strokes of `n` itself alone.
fn with_own_items(n: &Node, change: &mut ChangeItem<'_>) -> Option<Node> {
    if !draws_rows(n) || !n.appearance.items.iter().any(is_fitted) {
        return None;
    }
    let own = n.geometric_bounds();
    let mut out: Option<Node> = None;
    for (i, item) in n.appearance.items.iter().enumerate().filter(|(_, item)| is_fitted(item)) {
        if let Some(item) = change(i, item, own) {
            out.get_or_insert_with(|| n.clone()).appearance.items[i] = item;
        }
    }
    out
}

/// `out`, which is `n` with changes of its own, or else `n`, with the objects in it and the art of its linked opacity
/// mask changed. `None` when `out` is `None` and `change` changes none of them.
fn with_parts(n: &Node, mut out: Option<Node>, change: &mut ChangePart<'_>) -> Option<Node> {
    if let Some(mask) = n.extras().mask.as_deref().filter(|mask| mask.linked)
        && let Some(art) = change(&mask.art, true)
        && let Some(mask) = out.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|x| x.mask.as_mut())
    {
        mask.art = art;
    }
    for (i, member) in members(n).iter().enumerate() {
        if let Some(art) = change(member, false)
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = art;
        }
    }
    out
}

fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// Can `n` paint shapes with fills and strokes of its own?
fn draws_rows(n: &Node) -> bool {
    is_container(n) || matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Image(_))
}

/// The objects in `n` that paint for themselves: not the paths of a compound path, nor the art of a live object.
fn members(n: &Node) -> &[Arc<Node>] {
    let holds = is_container(n) || matches!(n.kind, NodeKind::Intertwine { .. });
    n.children().filter(|_| holds).map(Vec::as_slice).unwrap_or_default()
}

fn alone(item: &AppearanceItem) -> Appearance {
    Appearance { items: vec![item.clone()], ..Default::default() }
}

/// Does `item` have a gradient that fits the box of what it paints? One along or across a stroke follows the
/// path, and a contour gradient the shape.
fn is_fitted(item: &AppearanceItem) -> bool {
    let along_path = matches!(item, AppearanceItem::Stroke(stroke) if stroke.path_gradient().is_some());
    !along_path && gradient(item).is_some_and(|g| !g.is_positioned() && g.gradient.kind != GradientKind::Contour)
}

#[cfg(test)]
mod tests;
