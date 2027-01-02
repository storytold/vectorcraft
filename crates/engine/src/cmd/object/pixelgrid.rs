//! Transform panel › Align to Pixel Grid: an object's pixel-aligned property, and the snapping that
//! keeps the horizontal and vertical segments of a pixel-aligned object on the pixel grid
//! (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/pixel-preview-mode-for-web-graphics.html>),
//! and Symbol Options › Align to Pixel Grid, which keeps a symbol's instances on the pixel grid.

use std::collections::{HashMap, HashSet};

use vectorcraft_doc::pattern::{place_art, transform_patterns_only_with};
use vectorcraft_doc::{AppearanceItem, ChangedMasks, LiveShape, RepeaterExtent, SnappedArt, StrokeAlign, TransformedMasks, changed_nodes};
use vectorcraft_tools::addons::box3d::CustomShape;

use super::{
    Affine, Arc, Document, EngineError, Node, NodeId, NodeKind, Paint, PathData, Rect, Result, Scaling, Session, Value, Vec2, bad, json,
    selected_roots,
};
use crate::cmd::{given_objects, switch_or};

const C: &str = "object.setPixelAligned";

/// How far apart two coordinates may be and still count as one, in points: segments this close to
/// horizontal or vertical count as horizontal or vertical.
const EPS: f64 = 1e-6;

/// Whether `n` can be aligned to the pixel grid: a path that is not a guide, or a compound path.
/// Type, images, groups and other objects cannot.
pub(crate) fn can_align(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
}

/// For an object being drawn into `d`: when the document's Align New Objects to Pixel Grid is on
/// and [`can_align`] accepts `n`, turn `n`'s pixel-aligned property on. The edit that adds it snaps
/// it to the pixel grid ([`refresh`]). Pasted, duplicated, placed and imported objects do not come
/// through here.
pub(crate) fn align_new_object(d: &Document, n: &mut Node) {
    if d.setup.align_new_objects_to_pixel_grid && can_align(n) {
        n.extras_mut().pixel_aligned = true;
    }
}

/// `object.setPixelAligned`: turn the pixel-aligned property of the objects given (or the selected
/// objects) on or off. Turning it on snaps them to the pixel grid at once. Every object must be
/// one [`can_align`] accepts, else nothing changes. When every object already has the value, the
/// document and its undo history stay as they are.
pub(super) fn set_pixel_aligned(s: &mut Session, p: &Value) -> Result<Value> {
    let on = switch_or(p, "on", true, C)?;
    let ids = match given_objects(s, p, C)? {
        Some(ids) => ids,
        None => selected_roots(s)?,
    };
    let d = &s.doc()?.doc;
    let mut changed: Vec<NodeId> = vec![];
    let mut seen = HashSet::new();
    for id in &ids {
        let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
        // A path inside a compound path snaps with the compound path, whose property it takes.
        let in_compound = d.parent_of(*id).and_then(|p| d.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
        if !can_align(n) || in_compound {
            return Err(bad(C, "only paths and compound paths can be aligned to the pixel grid"));
        }
        if n.extras().pixel_aligned != on && seen.insert(*id) {
            changed.push(*id);
        }
    }
    if changed.is_empty() {
        return Ok(json!({ "ids": [] }));
    }
    s.edit("Align to Pixel Grid", |d, _| {
        let mut masks = TransformedMasks::default();
        for id in &changed {
            let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            n.extras_mut().pixel_aligned = on;
            snap_if_aligned_with(n, &mut masks);
        }
        Ok(())
    })?;
    Ok(json!({ "ids": changed.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// After a transform of `n` with `sc`: snap `n` and every object in it that is pixel-aligned to the
/// pixel grid, the art of linked opacity masks included. Objects that are not pixel-aligned stay as
/// they are. Reports whether snapping moves geometry or rounds a painted stroke.
pub(crate) fn keep_pixel_aligned(n: &mut Node, sc: Scaling) -> bool {
    keep_pixel_aligned_with(n, sc, &mut TransformedMasks::default())
}

/// [`keep_pixel_aligned`] for one object of several that an edit transforms: `masks` is for all of
/// them, and those that share an opacity mask go on sharing it.
pub(crate) fn keep_pixel_aligned_with(n: &mut Node, sc: Scaling, masks: &mut TransformedMasks) -> bool {
    keep_pixel_aligned_drawn(n, sc, Affine::IDENTITY, masks)
}

/// [`keep_pixel_aligned_with`] of art that the canvas draws through `frame` (a blend's placement of a
/// key, [`vectorcraft_doc::hit::drawn_transform`]) while it draws the pattern tiles where they are
/// stored: when `sc` transforms patterns, the tiles of each object that snaps move as the canvas
/// shows its art move.
pub(crate) fn keep_pixel_aligned_drawn(n: &mut Node, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    let found = aligned_within(n);
    snap_found(n, &found, sc, frame, masks)
}

/// Snap what [`aligned_within`] `found` in `n`. Reports whether that moves geometry or rounds a
/// painted stroke.
fn snap_found(n: &mut Node, found: &[Found], sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    let mut snapped = false;
    for f in found {
        // The source art of a Repeat and the art of a graph scale whole, so a snap in them does too.
        let sc = if in_art_scaled_whole(n, f) { sc.with_repeaters_whole() } else { sc };
        if f.mask {
            snapped |= snap_mask_at(n, &f.at, sc, frame, masks);
        } else if let Some(a) = node_at(n, &f.at) {
            snapped |= snap_object_in(a, sc, frame, masks);
        }
    }
    snapped
}

/// Snap the pixel-aligned objects in the art of the opacity mask of the object at `at` in `n`. The
/// object keeps the art it has when nothing in it changes.
fn snap_mask_at(n: &mut Node, at: &[usize], sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    let owner = at.iter().try_fold(&*n, |n, i| n.children()?.get(*i).map(Arc::as_ref));
    let snapped = owner.and_then(|owner| owner.extras().mask.as_deref()).and_then(|mask| {
        masks.snap(&mask.art, frame, &sc, |art, masks| {
            let found = aligned_within(art);
            if found.is_empty() {
                return None;
            }
            let mut copy = (**art).clone();
            let moved = snap_found(&mut copy, &found, sc, frame, masks);
            (copy != **art).then(|| SnappedArt { art: Arc::new(copy), moved })
        })
    });
    let Some(snapped) = snapped else { return false };
    if let Some(mask) = node_at(n, at).and_then(Node::extras_if_any).and_then(|e| e.mask.as_mut()) {
        mask.art = snapped.art;
    }
    snapped.moved
}

/// Whether `found` in `n` is in the source art of a Repeat, or in the art or mask of a graph.
fn in_art_scaled_whole(n: &Node, found: &Found) -> bool {
    let mut cur = n;
    for i in &found.at {
        if cur.extras().graph.is_some() || matches!(cur.kind, NodeKind::Repeat(_)) {
            return true;
        }
        let Some(next) = cur.children().and_then(|children| children.get(*i)) else { return false };
        cur = next;
    }
    found.mask && cur.extras().graph.is_some()
}

/// The move on the canvas of art that `frame` draws when its stored art moves by `m`.
fn framed(frame: Affine, m: Affine) -> Affine {
    if frame == Affine::IDENTITY { m } else { frame * m * frame.inverse() }
}

/// Transform `n` by `m` with `sc`, with its pattern tiles moved as [`framed`] says for `frame`.
fn transform_framed(n: &mut Node, m: Affine, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) {
    if frame == Affine::IDENTITY || !sc.patterns {
        n.transform_with(m, sc, masks);
    } else if sc.repeater_extent != RepeaterExtent::Whole {
        n.transform_with(m, Scaling { pattern_frame: Some(frame), ..sc }, masks);
    } else {
        n.transform_with(m, Scaling { patterns: false, ..sc }, masks);
        transform_patterns_only_with(n, framed(frame, m), masks);
    }
}

/// What a snap visits in an object.
struct Found {
    /// The child indices that lead to it from the object.
    at: Vec<usize>,
    /// The art of its linked opacity mask, instead of the pixel-aligned object itself.
    mask: bool,
}

/// The pixel-aligned objects at and under `n`, `n` first, and the linked opacity masks of `n` and
/// the objects in it, whose art is not walked. One walk visits each object once, so nothing is
/// copied that does not snap.
fn aligned_within(n: &Node) -> Vec<Found> {
    fn walk(n: &Node, at: &mut Vec<usize>, out: &mut Vec<Found>) {
        if n.extras().pixel_aligned {
            out.push(Found { at: at.clone(), mask: false });
        }
        // The paths of a pixel-aligned compound path snap with it, but their opacity masks still need a visit.
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            at.push(i);
            walk(c, at, out);
            at.pop();
        }
        if n.extras().mask.as_ref().is_some_and(|m| m.linked) {
            out.push(Found { at: at.clone(), mask: true });
        }
    }
    let mut out = vec![];
    walk(n, &mut vec![], &mut out);
    out
}

/// The object that the child indices `at` lead to from `n`, made unique for editing.
fn node_at<'a>(n: &'a mut Node, at: &[usize]) -> Option<&'a mut Node> {
    at.iter().try_fold(n, |n, i| n.children_mut()?.get_mut(*i).map(Arc::make_mut))
}

/// Snap the pixel-aligned compound path that contains `id` after transforming that part on its own.
/// Reuse `masks` across the edit so compound paths that snap by the same amount keep sharing their linked opacity mask.
pub(crate) fn keep_compound_aligned(d: &mut Document, id: NodeId, sc: Scaling, masks: &mut TransformedMasks) -> bool {
    keep_compound_aligned_drawn(d, id, sc, Affine::IDENTITY, masks)
}

/// Like [`keep_compound_aligned`], but moves pattern tiles as [`keep_pixel_aligned_drawn`] does for `frame`.
pub(crate) fn keep_compound_aligned_drawn(d: &mut Document, id: NodeId, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    d.parent_of(id)
        .and_then(|parent| d.node_mut(parent))
        .is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }) && n.extras().pixel_aligned && snap_object_in(n, sc, frame, masks))
}

/// Like [`keep_compound_aligned`], but uses the child indices in `path` to find the parent compound path.
pub(crate) fn keep_compound_aligned_at(d: &mut Document, path: &[usize], sc: Scaling, masks: &mut TransformedMasks) -> bool {
    if !in_aligned_compound(d, path) {
        return false;
    }
    path.split_last().and_then(|(_, up)| d.node_mut_at(up)).is_some_and(|n| snap_object_in(n, sc, Affine::IDENTITY, masks))
}

/// Whether the object at `path` in `d`'s tree is a path of a pixel-aligned compound path, which
/// [`keep_compound_aligned_at`] snaps after a transform of the path.
pub(crate) fn in_aligned_compound(d: &Document, path: &[usize]) -> bool {
    path.split_last().is_some_and(|(_, up)| {
        !up.is_empty() && d.node_at(up).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }) && n.extras().pixel_aligned)
    })
}

/// After any edit ([`Session::edit`]): snap each pixel-aligned object that the edit changed or added
/// (its node in `doc` is not the one in `before`), with the pixel-aligned art of its linked opacity
/// mask, to the pixel grid. Objects the edit did not touch are not visited. Reports whether
/// snapping moves geometry, rounds a painted stroke or moves a symbol instance.
pub(crate) fn refresh(before: &Document, doc: &mut Document) -> bool {
    let mut ids = vec![];
    changed_aligned(&before.layers, &doc.layers, &mut ids);
    let mut snapped = false;
    let mut masks = TransformedMasks::default();
    for id in ids {
        if let Some(n) = doc.node_mut(id) {
            snapped |= keep_pixel_aligned_with(n, Scaling::default(), &mut masks);
        }
    }
    // An anchor edit that left a path as it was, or that the snap took back, is no edit of its
    // stored shape.
    let mut unedited = vec![];
    unedited_shapes(&before.layers, &doc.layers, &mut unedited);
    for id in unedited {
        if let (Some(was), Some(n)) = (before.node(id), doc.node_mut(id)) {
            CustomShape::restore_unchanged(was, n);
        }
    }
    snapped | refresh_symbols(before, doc)
}

/// How far the linear part of an instance's transform may be from its symbol's natural size, as a
/// fraction of that size, for the instance to count as placed at actual size.
const ACTUAL_SIZE_TOLERANCE: f64 = 1e-9;

/// After any edit: Symbol Options › Align to Pixel Grid. The art of a pixel-aligned symbol snaps to
/// the pixel grid at the symbol's natural size ([`snap_symbol_art`]) when the symbol becomes
/// pixel-aligned, when its art or natural size changes, and when symbol editing mode for it ends
/// (while it is edited, the art snaps as the editing layer is written back to it). Every instance
/// of such a symbol then goes to whole points ([`snap_instance`]), and so does each instance of a
/// pixel-aligned symbol in an object the edit changed or added, the art of opacity masks included.
/// An instance in another symbol's art, the art on the symbol editing layer included, is placed by
/// that symbol's instances and is left as it is. A document without pixel-aligned symbols is not walked.
/// Reports whether a snap moved geometry or rounded a painted stroke.
fn refresh_symbols(before: &Document, doc: &mut Document) -> bool {
    let aligned = doc.pixel_aligned_symbols();
    if aligned.is_empty() {
        return false;
    }
    let was = before.pixel_aligned_symbols();
    // The symbol whose editing mode this edit ended, if any.
    let edited_before = before.symbol_edit.as_ref().map(|e| e.symbol.as_str());
    let edited_now = doc.symbol_edit.as_ref().map(|e| e.symbol.as_str());
    let edit_ended = edited_before.filter(|b| edited_now != Some(*b)).map(str::to_owned);
    let mut every = false;
    let mut snapped = false;
    for name in &aligned {
        let art_before = before.symbols.iter().find(|s| &s.name == name).map(|s| &s.art);
        let art_now = doc.symbols.iter().find(|s| &s.name == name).map(|s| &s.art);
        let art_changed = match (art_before, art_now) {
            (Some(b), Some(a)) => !Arc::ptr_eq(b, a),
            _ => true,
        };
        let size_changed = before.symbol_natural_xf(name) != doc.symbol_natural_xf(name);
        if !was.contains(name) || edit_ended.as_deref() == Some(name.as_str()) || art_changed || size_changed {
            let (_, art_snapped) = snap_symbol_art(doc, name);
            snapped |= art_snapped;
            every = true;
        }
    }
    let natural: HashMap<String, Affine> = aligned.iter().map(|name| (name.clone(), doc.symbol_natural_xf(name))).collect();
    // The symbol editing layer holds another symbol's art.
    let editing = doc.symbol_edit.as_ref().map(|e| e.layer);
    let mut masks = TransformedMasks::default();
    if every {
        for layer in doc.layers.iter_mut() {
            if Some(layer.id) != editing && holds_instance(layer, &natural) {
                snapped |= snap_instances_in(Arc::make_mut(layer), &natural, &mut masks);
            }
        }
        return snapped;
    }
    let (mut ids, mut masked) = (vec![], vec![]);
    if let Some(layer) = editing {
        let outside = |layers: &[Arc<Node>]| layers.iter().filter(|l| l.id != layer).cloned().collect::<Vec<_>>();
        changed_instances(&outside(&before.layers), &outside(&doc.layers), &natural, &mut ids, &mut masked);
    } else {
        changed_instances(&before.layers, &doc.layers, &natural, &mut ids, &mut masked);
    }
    for id in ids {
        if let Some(n) = doc.node_mut(id) {
            snapped |= snap_instance(n, &natural, &mut masks);
        }
    }
    for id in masked {
        if let Some(m) = doc.node_mut(id).and_then(|n| n.extras_if_any()).and_then(|e| e.mask.as_mut()) {
            snapped |= snap_instances_in_mask(&mut m.art, &natural, &mut masks);
        }
    }
    snapped
}

/// Among the objects of `after` that differ from their counterparts in `before` (or are new), in
/// groups too: the instances of the symbols in `natural` (`ids`), and the objects whose opacity
/// mask art holds such instances (`masked`).
fn changed_instances(before: &[Arc<Node>], after: &[Arc<Node>], natural: &HashMap<String, Affine>, ids: &mut Vec<NodeId>, masked: &mut Vec<NodeId>) {
    for (_, a, b) in changed_nodes(before, after) {
        if a.extras().mask.as_ref().is_some_and(|m| holds_instance(&m.art, natural)) {
            masked.push(a.id);
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &a.kind {
            if natural.contains_key(symbol) {
                ids.push(a.id);
            }
        } else if let Some(children) = a.children() {
            changed_instances(b.and_then(|b| b.children()).map_or(&[], Vec::as_slice), children, natural, ids, masked);
        }
    }
}

/// Whether `n`, an object in it or the art of an opacity mask in it is an instance of a symbol in
/// `natural`.
fn holds_instance(n: &Node, natural: &HashMap<String, Affine>) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| {
        found |= matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if natural.contains_key(symbol));
    });
    found
}

/// [`snap_instance`] on every instance of a symbol in `natural` in `n`, the art of its opacity
/// masks included. Only what holds such an instance is copied for editing. `masks` is for all the
/// objects of one pass, which go on sharing their masks, and for nothing but snaps of instances.
fn snap_instances_in(n: &mut Node, natural: &HashMap<String, Affine>, masks: &mut TransformedMasks) -> bool {
    let mut snapped = snap_instance(n, natural, masks);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && holds_instance(&m.art, natural)
    {
        snapped |= snap_instances_in_mask(&mut m.art, natural, masks);
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            if holds_instance(c, natural) {
                snapped |= snap_instances_in(Arc::make_mut(c), natural, masks);
            }
        }
    }
    snapped
}

/// [`snap_instances_in`] for `art`, the art of an opacity mask, which stays when no instance in it moves.
fn snap_instances_in_mask(art: &mut Arc<Node>, natural: &HashMap<String, Affine>, masks: &mut TransformedMasks) -> bool {
    let snapped = masks.snap(art, Affine::IDENTITY, &Scaling::default(), |art, masks| {
        let mut copy = (**art).clone();
        let moved = snap_instances_in(&mut copy, natural, masks);
        moved.then(|| SnappedArt { art: Arc::new(copy), moved })
    });
    let Some(snapped) = snapped else { return false };
    *art = snapped.art;
    snapped.moved
}

/// Snap the art of pixel-aligned symbol `name` to the pixel grid as it is drawn at the symbol's
/// natural size: each path and compound path in it snaps as a pixel-aligned object does
/// ([`snap_object_in`]), measured from the symbol's origin. Returns whether the stored art changed
/// and whether snapping moved geometry or rounded a painted stroke.
pub(crate) fn snap_symbol_art(doc: &mut Document, name: &str) -> (bool, bool) {
    let natural = doc.symbol_natural_xf(name);
    let det = natural.determinant();
    if !det.is_finite() || det.abs() < 1e-18 {
        return (false, false);
    }
    let Some(sym) = doc.symbols.iter_mut().find(|s| s.name == name) else { return (false, false) };
    // Instances draw the art's strokes at their stored width, and the art of unlinked opacity
    // masks, which `Node::transform` leaves alone, at the natural size too.
    let mut art = (*sym.art).clone();
    place_art(&mut art, natural, false);
    let mut snapped = false;
    if !snap_art(&mut art, &mut snapped, &mut ChangedMasks::default(), &mut TransformedMasks::default()) {
        return (false, false);
    }
    place_art(&mut art, natural.inverse(), false);
    sym.art = Arc::new(art);
    (true, snapped)
}

/// Snap every path and compound path in `n` ([`can_align`]) with [`snap_object_in`], the art of
/// opacity masks included (those of a compound path's paths too). Returns whether anything
/// changed and accumulates geometry and painted stroke changes in `snapped`. The objects in one art
/// go on sharing their `masks`.
fn snap_art(n: &mut Node, snapped: &mut bool, masks: &mut ChangedMasks, transformed: &mut TransformedMasks) -> bool {
    let mut moved = false;
    if can_align(n) {
        let was = n.clone();
        *snapped |= snap_object_in(n, Scaling::default(), Affine::IDENTITY, transformed);
        moved = *n != was;
        if let Some(children) = n.children_mut() {
            for c in children.iter_mut() {
                if c.extras().mask.is_some() {
                    moved |= snap_mask(Arc::make_mut(c), snapped, masks, transformed);
                }
            }
        }
    } else if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            moved |= snap_art(Arc::make_mut(c), snapped, masks, transformed);
        }
    }
    // After the object itself, which a linked mask follows.
    snap_mask(n, snapped, masks, transformed) || moved
}

/// [`snap_art`] on the art of `n`'s opacity mask. Returns whether anything changed.
fn snap_mask(n: &mut Node, snapped: &mut bool, masks: &mut ChangedMasks, transformed: &mut TransformedMasks) -> bool {
    let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) else { return false };
    let changed = masks.changed(&m.art, |art, masks| {
        let mut art = (**art).clone();
        snap_art(&mut art, snapped, masks, transformed).then(|| Arc::new(art))
    });
    let Some(art) = changed else { return false };
    m.art = art;
    true
}

/// Move symbol instance `n` to whole points when its transform places its symbol's art at the
/// symbol's natural size (`natural`, by symbol name), reflected across one axis or not. A scaled,
/// rotated (a half turn included) or sheared instance stays where it is. The instance moves as any
/// move moves it ([`Node::transform_with`] `masks`), so the art of a linked opacity mask moves with it.
fn snap_instance(n: &mut Node, natural: &HashMap<String, Affine>, masks: &mut TransformedMasks) -> bool {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return false };
    if !natural.get(symbol.as_str()).is_some_and(|nat| at_actual_size(*xf, *nat)) {
        return false;
    }
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let (x, y) = (e.round(), f.round());
    if x == e && y == f {
        return false;
    }
    n.transform_with(Affine::translate((x - e, y - f)), Scaling::default(), masks);
    // Whole points exactly, which adding the offset to the old position need not give.
    if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
        *xf = Affine::new([a, b, c, d, x, y]);
    }
    true
}

/// Whether `xf` places the art of a symbol of natural size `nat` at that size, reflected across one axis or not.
fn at_actual_size(xf: Affine, nat: Affine) -> bool {
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let [na, _, _, nd, _, _] = nat.as_coeffs();
    let near = |v: f64, to: f64| (v.abs() - to.abs()).abs() <= ACTUAL_SIZE_TOLERANCE * to.abs().max(1.0);
    let actual =
        near(a, na) && near(d, nd) && b.abs() <= ACTUAL_SIZE_TOLERANCE * na.abs().max(1.0) && c.abs() <= ACTUAL_SIZE_TOLERANCE * nd.abs().max(1.0);
    // Flipped along both axes is a half turn, which counts as rotated.
    let half_turn = a * na < 0.0 && d * nd < 0.0;
    actual && !half_turn && e.is_finite() && f.is_finite()
}

/// After a pass that moved what objects `ids` hold (Objects on Path placing its members): snap the
/// pixel-aligned objects and the instances of pixel-aligned symbols in them to the pixel grid
/// again. Reports whether snapping moves geometry, rounds a painted stroke or moves an instance.
pub(crate) fn keep_aligned_in(doc: &mut Document, ids: &[NodeId]) -> bool {
    if ids.is_empty() {
        return false;
    }
    let natural = aligned_symbol_transforms(doc);
    keep_aligned_in_with(doc, ids, &natural)
}

/// [`keep_aligned_in`] with the symbols' natural-size transforms from [`aligned_symbol_transforms`].
pub(crate) fn keep_aligned_in_with(doc: &mut Document, ids: &[NodeId], natural: &HashMap<String, Affine>) -> bool {
    let mut snapped = false;
    let mut moved = TransformedMasks::default();
    for id in ids {
        if doc.node(*id).is_some_and(holds_aligned)
            && let Some(n) = doc.node_mut(*id)
        {
            snapped |= keep_pixel_aligned_with(n, Scaling::default(), &mut moved);
        }
    }
    if natural.is_empty() {
        return snapped;
    }
    let mut masks = TransformedMasks::default();
    for id in ids {
        if doc.node(*id).is_some_and(|n| holds_instance(n, natural))
            && let Some(n) = doc.node_mut(*id)
        {
            snapped |= snap_instances_in(n, natural, &mut masks);
        }
    }
    snapped
}

/// The natural-size transform of each symbol aligned to the pixel grid, by name.
pub(crate) fn aligned_symbol_transforms(doc: &Document) -> HashMap<String, Affine> {
    doc.pixel_aligned_symbols()
        .into_iter()
        .map(|name| {
            let xf = doc.symbol_natural_xf(&name);
            (name, xf)
        })
        .collect()
}

/// Snap the natural-size instances of the symbols in `natural` that object `id` holds to the pixel
/// grid again, except in a symbol's editing layer, whose instances the outer symbol places.
/// `masks` is for all the objects of the edit, and for nothing but these snaps.
pub(crate) fn keep_symbol_instances_aligned(doc: &mut Document, id: NodeId, natural: &HashMap<String, Affine>, masks: &mut TransformedMasks) {
    if natural.is_empty() || doc.symbol_edit.as_ref().is_some_and(|e| doc.layer_of(id) == Some(e.layer)) {
        return;
    }
    if doc.node(id).is_some_and(|n| holds_instance(n, natural))
        && let Some(n) = doc.node_mut(id)
    {
        snap_instances_in(n, natural, masks);
    }
}

/// The objects of `after` that differ from their counterparts in `before` (or are new) and are
/// pixel-aligned or hold pixel-aligned art in a linked opacity mask. Inside such an object the
/// walk stops: [`keep_pixel_aligned`] visits what it holds.
fn changed_aligned(before: &[Arc<Node>], after: &[Arc<Node>], out: &mut Vec<NodeId>) {
    for (_, a, b) in changed_nodes(before, after) {
        if a.extras().pixel_aligned || a.extras().mask.as_ref().is_some_and(|m| m.linked && holds_aligned(&m.art)) {
            out.push(a.id);
        } else if let Some(children) = a.children() {
            changed_aligned(b.and_then(|b| b.children()).map_or(&[], Vec::as_slice), children, out);
        }
    }
}

/// The paths of `after` noted as edited whose outline is the one of their counterparts in `before`
/// ([`CustomShape::left_unchanged`]).
fn unedited_shapes(before: &[Arc<Node>], after: &[Arc<Node>], out: &mut Vec<NodeId>) {
    // Only a node with a counterpart can be one, so a new object is not walked.
    for (a, b) in changed_nodes(before, after).filter_map(|(_, a, b)| Some((a, b?))) {
        if CustomShape::left_unchanged(b, a) {
            out.push(a.id);
        } else if let (Some(was), Some(children)) = (b.children(), a.children()) {
            unedited_shapes(was, children, out);
        }
    }
}

/// After an edit that replaces object `id`'s geometry: snap it, or the pixel-aligned compound path
/// that holds it, to the pixel grid again when it is pixel-aligned.
pub(crate) fn resnap(d: &mut Document, id: NodeId) {
    resnap_with(d, id, Scaling::default(), &mut TransformedMasks::default());
}

/// Like [`resnap`], with pattern tiles following the snap when `sc.patterns` is set.
/// Reuse `masks` for all objects in the edit to preserve mask sharing.
pub(crate) fn resnap_with(d: &mut Document, id: NodeId, sc: Scaling, masks: &mut TransformedMasks) {
    if let Some(n) = d.node_mut(id)
        && n.extras().pixel_aligned
    {
        snap_object_in(n, sc, Affine::IDENTITY, masks);
    }
    keep_compound_aligned(d, id, sc, masks);
}

/// After an edit of `n`'s strokes: when `n` is pixel-aligned, round its stroke weights and snap it to
/// the pixel grid again, since a new weight or alignment can move where the stroke's edges fall.
pub(crate) fn snap_if_aligned(n: &mut Node) -> bool {
    snap_if_aligned_with(n, &mut TransformedMasks::default())
}

/// [`snap_if_aligned`] for one object of several in an edit: `masks` is for all of them, and those
/// that share an opacity mask go on sharing it.
pub(crate) fn snap_if_aligned_with(n: &mut Node, masks: &mut TransformedMasks) -> bool {
    n.extras().pixel_aligned && snap_object_in(n, Scaling::default(), Affine::IDENTITY, masks)
}

/// Whether `n` holds pixel-aligned art or an instance of a pixel-aligned symbol. Size fitting uses
/// this to decide whether to measure snapped bounds for candidate transforms.
pub(crate) fn snaps_after_edit(n: &Node, symbols: &HashMap<String, Affine>) -> bool {
    holds_aligned(n) || !symbols.is_empty() && holds_instance(n, symbols)
}

/// The pixel-aligned symbols of `d`, keyed by name, for [`snaps_after_edit`].
pub(crate) fn aligned_symbols(d: &Document) -> HashMap<String, Affine> {
    d.pixel_aligned_symbols().into_iter().map(|name| (name, Affine::IDENTITY)).collect()
}

/// Tells whether the pixel grid can move art of the object at a path in `d`'s tree after an edit of it: one that
/// [`snaps_after_edit`], and a path of a pixel-aligned compound path. On the layer that holds the art of a symbol being
/// edited, the grid leaves instances where they are. When that symbol is pixel-aligned, the paths and compound paths there
/// snap as they are written back to the symbol, those in opacity masks too. Type and images stay where they are.
pub(crate) fn snaps_in(d: &Document) -> impl Fn(&[usize]) -> bool + '_ {
    let symbols = aligned_symbols(d);
    let editing = edited_symbol_layer(d);
    move |path| {
        let Some(n) = d.node_at(path) else { return false };
        let snaps = match &editing {
            Some((layer, aligned)) if path.starts_with(layer) => holds_aligned(n) || *aligned && holds_outline(n),
            _ => snaps_after_edit(n, &symbols),
        };
        snaps || in_aligned_compound(d, path)
    }
}

/// The path in `d`'s tree of the layer that holds the art of the symbol being edited, and whether that symbol is
/// pixel-aligned.
fn edited_symbol_layer(d: &Document) -> Option<(Vec<usize>, bool)> {
    let edit = d.symbol_edit.as_ref()?;
    Some((d.index_path(edit.layer)?, d.symbol_pixel_aligned(&edit.symbol)))
}

/// Whether `n` is or holds a path or compound path ([`can_align`]), in the art of an opacity mask too: what
/// [`snap_symbol_art`] snaps.
fn holds_outline(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| found = found || can_align(n));
    found
}

/// How much of some objects the pixel grid moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GridMoves {
    Nothing,
    Part,
    All,
}

impl GridMoves {
    /// The answer for objects made of `parts`.
    fn of(parts: impl Iterator<Item = Self>) -> Self {
        parts.reduce(|a, b| if a == b { a } else { Self::Part }).unwrap_or(Self::Nothing)
    }
}

/// How much of the objects `ids` of `d` the pixel grid moves at the end of an edit, every member of a group or layer
/// included, where [`snaps_in`] looks for art that can move. An instance that is not at the actual size of its symbol stays
/// where it is. The art of opacity masks doesn't count, as an object has the same bounds without it.
pub(crate) fn grid_moves(d: &Document, ids: &[NodeId]) -> GridMoves {
    let natural = aligned_symbol_transforms(d);
    let (no_symbols, editing) = (HashMap::new(), edited_symbol_layer(d));
    let paths = d.index_paths(ids.iter().copied());
    GridMoves::of(ids.iter().map(|id| {
        let Some((path, n)) = paths.get(id).and_then(|path| Some((path, d.node_at(path)?))) else { return GridMoves::Nothing };
        if in_aligned_compound(d, path) {
            return GridMoves::All;
        }
        match &editing {
            Some((layer, aligned)) if path.starts_with(layer) => moves_of(n, &no_symbols, *aligned),
            _ => moves_of(n, &natural, false),
        }
    }))
}

/// [`grid_moves`] for object `n`. `natural` has the natural size of each symbol whose instances the grid moves, by name.
/// With `outlines`, it moves every path and compound path, pixel-aligned or not.
fn moves_of(n: &Node, natural: &HashMap<String, Affine>, outlines: bool) -> GridMoves {
    let whole = match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => natural.get(symbol.as_str()).is_some_and(|nat| at_actual_size(*xf, *nat)),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => n.extras().pixel_aligned || outlines && can_align(n),
        _ => false,
    };
    if whole {
        return GridMoves::All;
    }
    let parts = GridMoves::of(n.children().into_iter().flatten().map(|c| moves_of(c, natural, outlines)));
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => parts,
        // A blend, an envelope or a Repeat draws more than the objects in it.
        _ if parts == GridMoves::All => GridMoves::Part,
        _ => parts,
    }
}

/// Whether `n` or an object in it, or in the art of a linked opacity mask in it, is pixel-aligned.
/// It goes only where a transform of `n` goes: not into unlinked masks.
fn holds_aligned(n: &Node) -> bool {
    n.extras().pixel_aligned
        || n.extras().mask.as_ref().is_some_and(|m| m.linked && holds_aligned(&m.art))
        || n.children().is_some_and(|ch| ch.iter().any(|c| holds_aligned(c)))
}

/// Snap pixel-aligned object `n` to the pixel grid: its stroke weights of 1 point or more become
/// whole points ([`round_strokes`]), and its horizontal and vertical straight segments move to whole points, or to half
/// points when a centered stroke has an odd weight, so that the edges of a whole-point stroke fall on the grid. A weight
/// below 1 point is kept, and its painted edges fall between grid lines. Its segments snap to half points when another
/// visible, painted, centered stroke on the object has an odd weight, and to whole points otherwise.
/// A compound path snaps each of its paths. Placed gradients and linked opacity masks of an object
/// whose anchors moved follow it ([`follow_snap`]). Reports whether geometry or a painted stroke changed.
///
/// The pattern tiles move as [`keep_pixel_aligned_drawn`] moves them for `frame`. `masks` is for all the
/// objects of the edit, which go on sharing their opacity masks.
fn snap_object_in(n: &mut Node, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    let (half, rounded) = round_strokes(n);
    let before = n.geometric_bounds();
    let mut moved = false;
    if let NodeKind::Compound { children, .. } = &mut n.kind {
        // Skip copying paths with no segments to snap.
        for c in children.iter_mut() {
            if has_segment_snap(c, half) {
                let was = c.geometric_bounds();
                let anchors = snaps_anchors(c);
                let snapped = Arc::make_mut(c);
                if snap_path_node(snapped, half, sc, frame, masks) {
                    if anchors {
                        follow_snap(snapped, was, sc, frame, masks);
                    }
                    moved = true;
                }
            }
        }
    } else if snaps_anchors(n) {
        moved = snap_path_node(n, half, sc, frame, masks);
    } else {
        // A live shape is moved with `Node::transform`, which carries its gradients and mask along.
        return snap_path_node(n, half, sc, frame, masks) || rounded;
    }
    if moved {
        follow_snap(n, before, sc, frame, masks);
    }
    moved || rounded
}

/// Whether a snap moves the anchors of path `n` itself (a plain path, or one with Live Corners)
/// rather than transforming it as a whole (another live shape).
fn snaps_anchors(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Path { live, .. } if live.as_deref().is_none_or(|l| matches!(l, LiveShape::Path { .. })))
}

/// After the anchors of `n` moved in a snap, from bounds `before`: its placed gradients are fitted
/// to its new bounds, its patterns move and scale with those bounds when `sc` transforms patterns,
/// and the art of its linked opacity mask moves and scales with them (and snaps when it is
/// pixel-aligned itself). The patterns move as [`keep_pixel_aligned_drawn`] moves them for `frame`.
fn follow_snap(n: &mut Node, before: Option<Rect>, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) {
    let (Some(f), Some(t)) = (before, n.geometric_bounds()) else { return };
    if f == t {
        return;
    }
    n.appearance.rebase_gradients(f, t);
    if sc.patterns {
        vectorcraft_doc::pattern::transform_pattern_paints(n, framed(frame, rect_to_rect(f, t)));
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && m.linked
    {
        let by = rect_to_rect(f, t);
        masks.follow_snap(&mut m.art, by, frame, &sc, |art, masks| {
            transform_framed(art, by, sc, frame, masks);
            keep_pixel_aligned_drawn(art, sc, frame, masks);
        });
    }
}

/// Round the stroke weights of `n` of 1 point or more to whole points. A weight below 1 point
/// keeps its value, and a stroke without weight stays without. Reports whether a visible, painted
/// centered stroke has an odd weight and whether any visible, painted stroke was rounded.
fn round_strokes(n: &mut Node) -> (bool, bool) {
    let rounds = |w: f64| if w >= 1.0 { w.round() } else { w };
    let mut rounded = false;
    let needs = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if rounds(st.width) != st.width));
    if needs {
        for item in &mut n.appearance.items {
            if let AppearanceItem::Stroke(st) = item {
                let width = rounds(st.width);
                rounded |= st.visible && !st.paint.is_none() && width != st.width;
                st.width = width;
            }
        }
    }
    let half = n.appearance.items.iter().any(|i| {
        matches!(i, AppearanceItem::Stroke(st) if st.visible
            && !matches!(st.paint, Paint::None)
            && st.width > 0.0
            && st.width % 2.0 == 1.0
            && st.align == StrokeAlign::Center)
    });
    (half, rounded)
}

/// Snap path object `n`'s horizontal and vertical straight segments ([`snap_segments`]). A path
/// with Live Corners snaps the outline its corners are cut from. Another live shape is moved and
/// scaled as a whole instead, from its path's bounds to the bounds of the snapped path, so that it
/// stays a live shape. Relative radii of corners the snap straightens or bends are converted as an
/// anchor edit converts them ([`vectorcraft_doc::rebase_relative_radii`]). A shape with stored
/// settings keeps them ([`CustomShape::outline_snapped`]). Its patterns move as
/// [`keep_pixel_aligned_drawn`] moves them for `frame`. Returns whether it changed.
fn snap_path_node(n: &mut Node, half: bool, sc: Scaling, frame: Affine, masks: &mut TransformedMasks) -> bool {
    let NodeKind::Path { path, live, .. } = &mut n.kind else { return false };
    let Some(shape) = live.as_deref_mut() else {
        let changed = snap_segments(path, half);
        if changed {
            CustomShape::outline_snapped(n);
        }
        return changed;
    };
    if let LiveShape::Path { base, radii, radii_relative, .. } = shape {
        let before = radii_relative.then(|| base.clone());
        if !snap_segments(base, half) {
            return false;
        }
        if let Some(before) = before {
            vectorcraft_doc::rebase_relative_radii(&before, base, radii);
        }
        *path = shape.to_path();
        CustomShape::outline_snapped(n);
        return true;
    }
    let mut snapped = path.clone();
    if !snap_segments(&mut snapped, half) {
        return false;
    }
    let (Some(from), Some(to)) = (path.bounds(), snapped.bounds()) else { return false };
    // An interior edge can snap in the trial path without changing the live shape's bounds.
    if from == to {
        return false;
    }
    let xf = rect_to_rect(from, to);
    if xf == Affine::IDENTITY {
        return false;
    }
    let snap = Scaling {
        keep_corners: true,
        patterns: sc.patterns,
        repeater_extent: sc.repeater_extent,
        repeater_choice: sc.repeater_choice,
        ..Scaling::default()
    };
    transform_framed(n, xf, snap, frame, masks);
    true
}

/// Whether a segment would snap in the outline that [`snap_path_node`] works from.
fn has_segment_snap(n: &Node, half: bool) -> bool {
    let NodeKind::Path { path, live, .. } = &n.kind else { return false };
    match live.as_deref() {
        Some(LiveShape::Path { base, .. }) => segment_moves(base, half).is_some(),
        _ => segment_moves(path, half).is_some(),
    }
}

/// The move and scale that takes `from` onto `to` (a side without size is only moved).
fn rect_to_rect(from: Rect, to: Rect) -> Affine {
    let sx = if from.width() > EPS { to.width() / from.width() } else { 1.0 };
    let sy = if from.height() > EPS { to.height() / from.height() } else { 1.0 };
    Affine::translate((to.x0, to.y0)) * Affine::scale_non_uniform(sx, sy) * Affine::translate((-from.x0, -from.y0))
}

/// Move the anchors of `path`'s horizontal straight segments to whole points vertically and the
/// anchors of its vertical ones to whole points horizontally (`half`: to half points), each anchor
/// with its handles, so curves and diagonal segments keep their shape apart from the anchors they
/// share with those segments. Coordinates that differ stay at least 1 point apart within a subpath,
/// so no side collapses. Returns whether an anchor moved.
pub(crate) fn snap_segments(path: &mut PathData, half: bool) -> bool {
    let Some(moves) = segment_moves(path, half) else { return false };
    for (sp, m) in path.subpaths.iter_mut().zip(moves) {
        for (a, d) in sp.anchors.iter_mut().zip(m) {
            if d.x != 0.0 || d.y != 0.0 {
                a.translate(d);
            }
        }
    }
    true
}

/// How far [`snap_segments`] moves each anchor of each subpath of `path`, or `None` when it moves
/// no anchor.
fn segment_moves(path: &PathData, half: bool) -> Option<Vec<Vec<Vec2>>> {
    let mut changed = false;
    let mut moves = Vec::with_capacity(path.subpaths.len());
    for sp in &path.subpaths {
        let n = sp.anchors.len();
        let (mut snap_x, mut snap_y) = (vec![false; n], vec![false; n]);
        for i in 0..sp.segment_count() {
            if !sp.segment_is_line(i) {
                continue;
            }
            let (a, b) = (i % n, (i + 1) % n);
            let (p, q) = (sp.anchors[a].p, sp.anchors[b].p);
            let (dx, dy) = ((q.x - p.x).abs(), (q.y - p.y).abs());
            if dy <= EPS && dx > EPS {
                (snap_y[a], snap_y[b]) = (true, true);
            } else if dx <= EPS && dy > EPS {
                (snap_x[a], snap_x[b]) = (true, true);
            }
        }
        let xs = snapped_values(sp.anchors.iter().zip(&snap_x).filter(|(_, s)| **s).map(|(a, _)| a.p.x), half);
        let ys = snapped_values(sp.anchors.iter().zip(&snap_y).filter(|(_, s)| **s).map(|(a, _)| a.p.y), half);
        let mut m = Vec::with_capacity(n);
        for (i, a) in sp.anchors.iter().enumerate() {
            let dx = if snap_x[i] { snapped(&xs, a.p.x) - a.p.x } else { 0.0 };
            let dy = if snap_y[i] { snapped(&ys, a.p.y) - a.p.y } else { 0.0 };
            changed |= dx != 0.0 || dy != 0.0;
            m.push(Vec2::new(dx, dy));
        }
        moves.push(m);
    }
    changed.then_some(moves)
}

/// The coordinates `values` and where each snaps to, in increasing order: the nearest whole point
/// (`half`: half point), and at least 1 point past where the coordinate before it snaps when the
/// two differ.
fn snapped_values(values: impl Iterator<Item = f64>, half: bool) -> Vec<(f64, f64)> {
    let mut sorted: Vec<f64> = values.filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    let mut out: Vec<(f64, f64)> = vec![];
    for v in sorted {
        match out.last() {
            Some(&(last, _)) if v - last <= EPS => {}
            Some(&(_, at)) => out.push((v, nearest(v, half).max(at + 1.0))),
            None => out.push((v, nearest(v, half))),
        }
    }
    out
}

/// The whole point (`half`: half point) nearest `v`. A whole point halfway between two half points
/// goes to the half point above it, and a half point halfway between two whole points goes to the
/// whole point below it, so that switching between the two returns a coordinate to where it was.
fn nearest(v: f64, half: bool) -> f64 {
    if half { (v + EPS).floor() + 0.5 } else { (v - 0.5 - EPS).ceil() }
}

/// The coordinate where [`nearest`] changes at the given half-point index. Even indices are
/// crossings for half-point snapping and odd indices are crossings for whole-point snapping.
pub(super) fn snap_crossing(half: f64) -> f64 {
    half / 2.0 + if half % 2.0 == 0.0 { -EPS } else { EPS }
}

/// Where coordinate `v` snaps to, from [`snapped_values`] (`v` itself when it is not listed). A
/// coordinate merged into one listed is at most [`EPS`] past it.
fn snapped(values: &[(f64, f64)], v: f64) -> f64 {
    let i = values.partition_point(|(x, _)| *x < v - EPS);
    values.get(i).filter(|(x, _)| (x - v).abs() <= EPS).map_or(v, |(_, to)| *to)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::OpacityMask;

    use super::*;

    fn made(s: &mut Session, command: &str, params: &Value) -> NodeId {
        let reply = s.execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
        NodeId(reply["id"].as_u64().unwrap())
    }

    fn square(s: &mut Session) -> NodeId {
        made(s, "shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10}))
    }

    /// The searches for symbol instances and paths look once at each of the opacity masks that objects share at 40 levels.
    #[test]
    fn instances_and_paths_are_found_below_deeply_shared_masks() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let art = square(&mut s);
        let instance = made(&mut s, "symbol.new", &json!({"name": "Dot", "ids": [art.0]}));
        let path = square(&mut s);
        let mut d = (*s.doc().unwrap().doc).clone();
        let natural = HashMap::from([("Dot".to_owned(), Affine::IDENTITY)]);
        let bottoms = [Node::group(d.alloc_id(), vec![]), d.node(instance).unwrap().clone(), d.node(path).unwrap().clone()];
        let found = bottoms.map(|bottom| {
            let art = (0..40).fold(bottom, |art, _| {
                let mask = OpacityMask::new(art, true);
                let masked = [(); 2].map(|()| Arc::new(Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone())))));
                Node::group(d.alloc_id(), masked.into())
            });
            (holds_instance(&art, &natural), holds_outline(&art))
        });
        assert_eq!(found, [(false, false), (true, false), (false, true)]);
    }

    /// What [`grid_moves`] and [`snaps_in`] tell of a copy of `node` in `doc`, on the layer with the art of the symbol being
    /// edited, or else on the first one.
    fn moves_in(doc: &Document, node: &Node) -> (GridMoves, bool) {
        let mut d = doc.clone();
        let layer = d.symbol_edit.as_ref().map_or(d.layers[0].id, |edit| edit.layer);
        let copy = d.reid(node);
        let id = d.insert(Some(layer), usize::MAX, copy).unwrap();
        let path = d.index_path(id).unwrap();
        (grid_moves(&d, &[id]), snaps_in(&d)(&path))
    }

    /// The pixel grid moves pixel-aligned paths and, at actual size, instances of pixel-aligned symbols. In the art of a
    /// symbol being edited it moves no instance, and every path when that symbol is pixel-aligned. It never moves type.
    #[test]
    fn the_pixel_grid_moves_paths_and_instances_at_actual_size_but_no_type() {
        use GridMoves::{All, Nothing, Part};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let [dot, ..] = [("Dot", true), ("Px", true), ("Plain", false)].map(|(name, aligned)| {
            let art = square(&mut s);
            made(&mut s, "symbol.new", &json!({"name": name, "ids": [art.0], "alignToPixelGrid": aligned}))
        });
        let (plain, aligned) = (square(&mut s), square(&mut s));
        s.execute("object.setPixelAligned", &json!({"ids": [aligned.0], "on": true})).unwrap();
        let text = made(&mut s, "text.create", &json!({"x": 50, "y": 50, "text": "word", "size": 12}));
        let on_layer = s.doc().unwrap().doc.clone();
        let [in_aligned_symbol, in_other_symbol] = ["Px", "Plain"].map(|name| {
            s.execute("symbol.edit", &json!({"name": name})).unwrap();
            s.doc().unwrap().doc.clone()
        });

        let [dot, plain, aligned, text] = [dot, plain, aligned, text].map(|id| on_layer.node(id).unwrap().clone());
        let mut large = dot.clone();
        large.transform(Affine::scale(2.0), false);
        let mut masked = text.clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(plain.clone(), true)));
        let group = Node::group(NodeId(0), vec![Arc::new(plain.clone()), Arc::new(aligned.clone())]);
        let keys = vec![Arc::new(aligned.clone()), Arc::new(aligned.clone())];
        let blend = Node::new(NodeId(0), NodeKind::Blend { children: keys, spec: Default::default() });
        // How much of each object moves, and whether any art of it can: on a layer, in the art of a pixel-aligned symbol and
        // in that of another symbol.
        for (name, node, expected) in [
            ("square", &plain, [(Nothing, false), (All, true), (Nothing, false)]),
            ("pixel-aligned square", &aligned, [(All, true); 3]),
            ("group of the two squares", &group, [(Part, true), (All, true), (Part, true)]),
            ("blend of pixel-aligned squares", &blend, [(Part, true); 3]),
            ("instance", &dot, [(All, true), (Nothing, false), (Nothing, false)]),
            ("instance at twice its size", &large, [(Nothing, true), (Nothing, false), (Nothing, false)]),
            ("type", &text, [(Nothing, false); 3]),
            ("type masked by a square", &masked, [(Nothing, false), (Nothing, true), (Nothing, false)]),
        ] {
            assert_eq!([&on_layer, &in_aligned_symbol, &in_other_symbol].map(|doc| moves_in(doc, node)), expected, "{name}");
        }
    }

    /// The paths of a pixel-aligned compound path are not pixel-aligned themselves, and move with it.
    #[test]
    fn the_pixel_grid_moves_the_paths_of_a_pixel_aligned_compound_path() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids = [square(&mut s).0, square(&mut s).0];
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let compound = made(&mut s, "object.compoundPath.make", &json!({}));
        for (on, expected) in [(false, GridMoves::Nothing), (true, GridMoves::All)] {
            s.execute("object.setPixelAligned", &json!({"ids": [compound.0], "on": on})).unwrap();
            let d = &s.doc().unwrap().doc;
            let members: Vec<NodeId> = d.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
            assert_eq!(members.len(), 2);
            let found: Vec<_> = members.iter().map(|id| (d.node(*id).unwrap().extras().pixel_aligned, grid_moves(d, &[*id]))).collect();
            assert_eq!(found, [(false, expected); 2], "pixel-aligned: {on}");
        }
    }
}
