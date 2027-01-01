//! Conservative stored placements for gradients fitted by the existing effects passes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::color::{BlendMode, GradientGeom, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeKind};

use crate::Carry;

/// Freeze one fitted gradient at the evaluated row's geometric bounds, before its live effects.
/// `carries` are the actual object and item passes, in rendering order. Only missing placement
/// fields are returned; explicit coordinates and the row's other data stay unchanged. A map or
/// model that cannot reproduce the original resolved row returns `None`, leaving it fitted.
pub fn pinned_gradient_item(item: &AppearanceItem, bounds: Rect, carries: &[&Carry]) -> Option<AppearanceItem> {
    if gradient(item)?.is_placed() {
        return Some(item.clone());
    }
    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let resolved = resolve(item, bounds, carries);
    if !finite_placement(resolved.items.first()?) {
        return None;
    }
    let mut stored = resolved.clone();
    for carry in carries.iter().rev() {
        carry.unapply_placed(&mut stored)?;
    }
    if !finite_placement(stored.items.first()?) {
        return None;
    }
    let candidate = missing_placement(item, stored.items.first()?)?;
    let replayed = resolve(&candidate, bounds, carries);
    (finite_placement(replayed.items.first()?) && replayed.approx_eq(&resolved)).then_some(candidate)
}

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
/// pieces of its fill or stroke each fit it by themselves (Divide), where nothing is drawn with it, and in an object
/// whose effects are drawn with a 3D effect or a plug-in effect. So does the paint of type, symbol instances, blends,
/// envelopes and repeats.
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
            return pinned_tree(doc, art, masks).map(Arc::new);
        }
        if let Some(known) = masks.alone.get(&Arc::as_ptr(art)) {
            return known.clone();
        }
        let pinned = pinned_tree(doc, art, masks).map(Arc::new);
        masks.alone.insert(Arc::as_ptr(art), pinned.clone());
        pinned
    })
}

/// Do effects of `n` itself make other shapes of what it or its members paint?
fn reshapes_paint(n: &Node) -> bool {
    match n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => crate::has_pathfinder(n) || crate::has_geometry(&n.appearance.effects),
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => crate::reshape::has_own_effects_art(n),
        _ => false,
    }
}

/// [`pinned_as_drawn`] of `n`, which [`reshapes_paint`]. Its effects run on `n` and on a copy that has a probe
/// in place of each fitted gradient. The map that took the probe to its place is the one that the effects take a
/// placed gradient through, so its inverse gives the placement to store. Probe angles are exact integers above
/// the angles of the drawn gradients. Returns `None` if any drawn angle is nonfinite or the probe angles cannot
/// be numbered exactly.
fn pinned_by_probes(doc: &Document, n: &Node, masks: &mut LastArt) -> Option<Node> {
    // The root and mask art are evaluated directly. Hidden children do not take part in their group's effects.
    fn has_unsupported_effects(n: &Node) -> bool {
        crate::has_plugin_effect(n)
            || crate::has_solid(n)
            || crate::has_revolve(n)
            || n.extras().mask.as_deref().is_some_and(|mask| has_unsupported_effects(&mask.art))
            || n.children().into_iter().flatten().filter(|c| c.visible).any(|c| has_unsupported_effects(c))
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

/// Places gradients on operands that Merge joins by equal fill. `drawn` has the joined shapes, and `parts` has the
/// shapes drawn with a distinct probe for each source. Each part uses its own probe's map and the fit of the smallest
/// drawn shape that contains it and has the same paint. Equal fills are pinned together when any needs placement.
/// Returns `None` if the placed gradients change what the art draws.
fn pinned_before_merge(
    doc: &Document,
    n: &Node,
    masks: &mut LastArt,
    sources: &[Fitted],
    [drawn, parts]: [&[Row]; 2],
    first_angle: f64,
) -> Option<Node> {
    let mut found: Vec<Vec<Option<AppearanceItem>>> = vec![vec![]; sources.len()];
    for part in parts {
        if let Some((number, map)) = probe_at(&part.item, first_angle)
            && let (Some(source), Some(placements)) = (sources.get(number), found.get_mut(number))
        {
            let contains = |row: &&Row| row.item.is_fill() == source.item.is_fill() && row.item.paint() == source.item.paint() && row.can_hold(part);
            let size = |row: &Row| row.fit.map_or(0.0, |fit| fit.area());
            let smallest = drawn.iter().filter(contains).min_by(|a, b| size(a).total_cmp(&size(b)));
            placements.extend(smallest.map(|row| placement_before(&source.item, row, map)));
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

    /// Can Merge have joined `part` to this shape? That one looks the same and is in the box of this one, but for the
    /// precision of the effect.
    fn can_hold(&self, part: &Row) -> bool {
        let (Some(whole), Some(inner)) = (self.fit, part.fit) else { return false };
        let slack = 0.01 * (whole.width() + whole.height());
        self.look == part.look && whole.inflate(slack, slack).contains_rect(inner)
    }
}

/// Do the gradients of `a` and `b` fit the same boxes, in the same order?
fn same_shapes(a: &[Row], b: &[Row]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.fit == b.fit)
}

/// Do `a` and `b` show the same shapes with the same gradients? They may be in another order: that of the shapes that
/// Merge makes, which do not overlap, follows from which fills are equal.
fn draw_alike(a: &[Row], b: &[Row]) -> bool {
    let mut others: Vec<&Row> = b.iter().collect();
    a.len() == b.len()
        && a.iter().all(|row| {
            let same = |other: &&Row| row.fit == other.fit && row.look == other.look && row.shown().approx_eq(&other.shown());
            others.iter().position(same).map(|at| others.remove(at)).is_some()
        })
}

/// The fills and strokes with a gradient in what `art` draws, also when it is hidden.
fn drawn_rows(doc: &Document, art: Node) -> Vec<Row> {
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

/// The first positive integer angle above all drawn gradient angles, if the full range fits in consecutive exact f64 integers.
fn first_probe_angle(drawn: &[Row], count: usize) -> Option<f64> {
    const MAX_CONSECUTIVE_INTEGER: f64 = 9_007_199_254_740_992.0;
    let largest =
        drawn.iter().filter_map(|row| gradient(&row.item)).try_fold(0.0_f64, |largest, g| g.angle.is_finite().then_some(largest.max(g.angle)))?;
    if largest >= MAX_CONSECUTIVE_INTEGER {
        return None;
    }
    let first = largest.floor() + 1.0;
    // Compare before adding the last index so rounding cannot hide an angle outside the exact range.
    let last = count.checked_sub(1)? as f64;
    (last <= MAX_CONSECUTIVE_INTEGER - first).then_some(first)
}

/// `n` with a distinct probe in place of each fitted gradient, numbered in the order of [`with_items`].
/// Each probe stores its number as an offset from `first_angle`.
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

/// The probe number encoded as an offset from `first_angle` and the map that took the probe to its place.
/// Returns `None` for other gradients, whose angles are below `first_angle`.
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
    let drawn = missing_placement(source, placed.items.first()?).filter(|item| !is_fitted(item) && finite_placement(item))?;
    if vectorcraft_doc::node::flattens(map) {
        return None;
    }
    placed.transform_gradients(map.inverse());
    let stored = missing_placement(source, placed.items.first()?).filter(finite_placement)?;
    let mut again = alone(&stored);
    again.transform_gradients(map);
    again.approx_eq(&alone(&drawn)).then_some(stored)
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

fn gradient(item: &AppearanceItem) -> Option<&GradientPaint> {
    match item.paint() {
        Paint::Gradient(g) => Some(g),
        _ => None,
    }
}

/// Does `item` have a gradient that fits the box of what it paints? One along or across a stroke follows the
/// path, and a contour gradient the shape.
fn is_fitted(item: &AppearanceItem) -> bool {
    let along_path = matches!(item, AppearanceItem::Stroke(stroke) if stroke.path_gradient().is_some());
    !along_path && gradient(item).is_some_and(|g| !g.is_positioned() && g.gradient.kind != GradientKind::Contour)
}

fn resolve(item: &AppearanceItem, bounds: Rect, carries: &[&Carry]) -> Appearance {
    let mut ap = alone(item);
    for carry in carries {
        carry.apply(&mut ap);
    }
    ap.pin_gradients(bounds);
    ap
}

/// `item` with the placement that its gradient lacks taken from `placed`. A freeform gradient colors the points
/// along its own stops, and its stops follow the points, as [`GradientPaint::pin`] leaves them.
fn missing_placement(item: &AppearanceItem, placed: &AppearanceItem) -> Option<AppearanceItem> {
    let original = gradient(item)?;
    let placed = gradient(placed)?;
    let mut out = item.clone();
    let Paint::Gradient(g) = out.paint_mut() else { return None };
    if original.geom.is_none() && placed.geom.is_some() {
        (g.geom, g.shape) = (placed.geom, None);
    }
    if original.gradient.kind == GradientKind::Freeform && !original.has_freeform_points() {
        let mut freeform = g.freeform.clone().unwrap_or_default();
        freeform.points.clone_from(&placed.freeform.as_ref()?.points);
        freeform.recolor(&original.gradient);
        g.set_freeform(freeform);
    }
    Some(out)
}

fn finite_placement(item: &AppearanceItem) -> bool {
    let Some(g) = gradient(item) else { return false };
    g.geom.is_none_or(|v| v.start.is_finite() && v.end.is_finite() && v.aspect.is_finite() && v.focal.is_none_or(|p| p.is_finite()))
        && g.freeform.as_ref().is_none_or(|f| f.points.iter().all(|p| p.at.is_finite()))
}

#[cfg(test)]
mod tests;
