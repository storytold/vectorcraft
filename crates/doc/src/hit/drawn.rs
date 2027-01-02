//! Where blends draw the objects inside their keys: the objects as the canvas shows them, and the
//! placement an edit of a key keeps.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Vec2};

use super::{PlacedBlend, placed_chain, placed_key_transform, placed_keys};
use crate::{Document, IdMap, IdSet, Node, NodeId, NodeKind, Selection};

/// Whether `n` is a blend that can draw its keys away from where they are stored: one with a stored
/// spine, or with Align to Path.
pub(super) fn places_keys(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Blend { spec, .. }
        if (spec.spine.is_some() && !spec.no_spine) || spec.orientation == crate::live::BlendOrientation::AlignToPath)
}

/// Object `id` of `doc` and the containers that hold it, the layer first.
pub(super) fn lineage(doc: &Document, id: NodeId) -> Option<Vec<&Node>> {
    lineage_at(doc, &doc.index_path(id)?)
}

/// [`lineage`] of the object at the index path `path` of `doc`.
pub(super) fn lineage_at<'a>(doc: &'a Document, path: &[usize]) -> Option<Vec<&'a Node>> {
    let (first, rest) = path.split_first()?;
    let mut nodes: Vec<&Node> = vec![doc.layers.get(*first)?];
    for &i in rest {
        let next = nodes.last()?.children()?.get(i)?;
        nodes.push(next);
    }
    Some(nodes)
}

/// Whether blends that can draw their keys away from where they are stored hold the objects of one
/// document. Each container's answer is worked out once, for all the objects in it.
struct Placing<'a> {
    doc: &'a Document,
    known: IdMap<bool>,
}

impl<'a> Placing<'a> {
    fn new(doc: &'a Document) -> Self {
        Self { doc, known: IdMap::default() }
    }
    /// Whether such a blend holds object `id`, at any depth. False for an id the document does not hold.
    fn holds(&mut self, id: NodeId) -> bool {
        let doc = self.doc;
        doc.parent_of(id).is_some_and(|up| {
            *self.known.entry(up).or_insert_with(|| {
                #[cfg(test)]
                PLACING_READS.with(|c| c.set(c.get() + 1));
                lineage(doc, up).is_some_and(|nodes| nodes.iter().any(|n| places_keys(n)))
            })
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many containers [`Placing`] worked an answer out for on this thread.
    pub(crate) static PLACING_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The objects of `ids`, in their order, that a blend which can draw its keys away from where they are stored
/// holds at any depth. No blend moves the objects left out.
pub fn held_by_placing_blends(doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> Vec<NodeId> {
    let mut placing = Placing::new(doc);
    ids.into_iter().filter(|id| placing.holds(*id)).collect()
}

/// `n` with the keys of every blend in it, itself included, where the blends draw them: `None` when
/// no key moves. A blend's generated steps and an envelope's contents are not part of it. `n` itself
/// is taken to stand where it is drawn ([`drawn_object`] places it by the blends that hold it).
pub fn placed_within(n: &Node) -> Option<Node> {
    if matches!(n.kind, NodeKind::Envelope { .. }) {
        return None;
    }
    let own = placed_keys(n);
    let here = own.as_deref().unwrap_or(n);
    let moved: Vec<(usize, Node)> = here.children()?.iter().enumerate().filter_map(|(i, c)| Some((i, placed_within(c)?))).collect();
    if moved.is_empty() {
        return own.map(|placed| (*placed).clone());
    }
    let mut out = here.clone();
    // Steps are made from the keys as stored, also when the blend moves none of its own keys.
    if let NodeKind::Blend { children, spec } = &mut out.kind
        && spec.turns_steps()
        && spec.stored_keys.is_empty()
    {
        spec.stored_keys.clone_from(children);
    }
    let children = out.children_mut()?;
    for (i, c) in moved {
        if let Some(slot) = children.get_mut(i) {
            *slot = Arc::new(c);
        }
    }
    Some(out)
}

/// Object `id` of `doc` as the canvas shows it: where the blends that hold it draw it
/// ([`super::drawn_transform`]), with the keys of the blends inside it where those draw them. The
/// ids stay. `None` for an id `doc` does not hold.
pub fn drawn_object(doc: &Document, id: NodeId) -> Option<Cow<'_, Node>> {
    let nodes = lineage(doc, id)?;
    let (node, holders) = nodes.split_last()?;
    let here = if holders.iter().any(|n| places_keys(n)) { placed_chain(&nodes).pop()?.0 } else { Cow::Borrowed(*node) };
    Some(placed_within(&here).map_or(here, Cow::Owned))
}

/// The objects of `ids` that the blends that hold them draw away from where they are stored, each
/// with its [`super::drawn_transform`]. Looks all of `ids` up in at most one walk of the tree, also
/// those that `doc` does not hold.
pub fn drawn_transforms(doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> Vec<(NodeId, Affine)> {
    let mut paths = doc.index_paths(ids);
    // No blend moves the objects of a container that no such blend is or holds: read each container once.
    let mut known: HashMap<Vec<usize>, bool> = HashMap::new();
    paths.retain(|_, path| {
        let Some((_, up)) = path.split_last() else { return false };
        if let Some(places) = known.get(up) {
            return *places;
        }
        let places = lineage_at(doc, up).is_some_and(|nodes| nodes.iter().any(|n| places_keys(n)));
        known.insert(up.to_vec(), places);
        places
    });
    let moved = |(id, path): (NodeId, Vec<usize>)| Some((id, super::lineage_transform(&lineage_at(doc, &path)?)));
    paths.into_iter().filter_map(moved).filter(|(_, m)| *m != Affine::IDENTITY).collect()
}

/// Whether the canvas draws object `id` of `doc` where it is stored, but for rounding: no blend moves or
/// turns it. A single point of a turned object can still be drawn where it is stored.
pub fn drawn_as_stored(doc: &Document, id: NodeId) -> bool {
    let m = super::drawn_transform(doc, id).as_coeffs();
    m.into_iter().zip(Affine::IDENTITY.as_coeffs()).all(|(c, i)| (c - i).abs() < 1e-9)
}

/// `doc` with the objects `ids` where the blends that hold them draw them ([`super::drawn_transform`]),
/// for what measures a selection as the canvas shows it. `doc` itself when no blend moves one. An
/// object inside another of `ids` goes with that one, and the keys of a blend in `ids` stay as
/// stored ([`placed_within`] places them). The result is for measuring: the blends in it would turn
/// a placed key again.
pub fn drawn_document(doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> Cow<'_, Document> {
    let ids: IdSet = ids.into_iter().collect();
    let mut moved = drawn_transforms(doc, ids.iter().copied());
    moved.retain(|(id, _)| doc.ancestry(*id).is_some_and(|up| !up.iter().any(|a| a != id && ids.contains(a))));
    if moved.is_empty() {
        return Cow::Borrowed(doc);
    }
    let mut out = doc.clone();
    for (id, m) in moved {
        if let Some(n) = out.node_mut(id) {
            n.transform(m, false);
        }
    }
    Cow::Owned(out)
}

/// `ids` in the order given, less those inside another of them: the objects to measure together in
/// their [`drawn_document`]. A key of a blend in `ids` stays as stored there, and the blend's bounds
/// hold it where it is drawn.
pub fn outermost(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    if ids.len() < 2 {
        return ids.to_vec();
    }
    let listed: IdSet = ids.iter().copied().collect();
    let paths = doc.index_paths(ids.iter().copied());
    let inside_another = |id: &NodeId| {
        let ancestors = paths.get(id).and_then(|path| doc.ancestry_at(path)).unwrap_or_default();
        ancestors.iter().take_while(|ancestor| *ancestor != id).any(|ancestor| listed.contains(ancestor))
    };
    ids.iter().copied().filter(|id| !inside_another(id)).collect()
}

/// The key object that Transform Each measures a drag of `selection` by, when each selected object can
/// transform about a center of its own: two or more whole objects are selected, with no anchors, no type
/// paths or other parts of an object ([`Selection::is_part_selected`]) and no ruler guides, and the key object is one of them and not inside another. A key object without bounds,
/// such as an empty group, has no box to drag and counts as no key object.
pub fn transform_each_key(doc: &Document, selection: &Selection) -> Option<NodeId> {
    selection.key.filter(|key| can_transform_each_by(doc, selection, *key))
}

/// Whether Transform Each can measure a drag of `selection` by `key` ([`transform_each_key`]) when `key` is its key
/// object.
pub fn can_transform_each_by(doc: &Document, selection: &Selection, key: NodeId) -> bool {
    if !selection.anchors.is_empty() || !selection.guides.is_empty() || selection.objects.len() < 2 {
        return false;
    }
    if selection.objects.iter().any(|id| selection.is_part_selected(*id)) {
        return false;
    }
    let roots = outermost(doc, &selection.objects);
    roots.len() > 1 && roots.contains(&key) && doc.oriented_bounds(&[key], false).is_some()
}

/// A blend's key as the blend drew it before an edit of what the key holds.
struct HeldKey {
    id: NodeId,
    /// How many containers hold the key.
    depth: usize,
    /// From where the key is stored to where the blends around its own blend draw it.
    outer: Affine,
    /// How its own blend turns it.
    turn: Affine,
    /// The center the blend turned it about, as `outer` draws it.
    center: Point,
}

/// The turned keys that hold some objects, with the turns their blends gave them. A blend turns a
/// key about the key's center, so an edit that moves that center also moves every other point of
/// the key as drawn. [`HeldKeys::hold`] takes that move back, so the edited art stays where the
/// turns from before the edit draw it.
pub struct HeldKeys(Vec<HeldKey>);

impl HeldKeys {
    /// The turned keys of `doc` that hold the objects `ids`, or are them.
    pub fn of(doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> Self {
        let mut seen = IdSet::default();
        let mut keys = vec![];
        let mut placing = Placing::new(doc);
        for id in ids {
            if !placing.holds(id) {
                continue;
            }
            let Some(nodes) = lineage(doc, id) else { continue };
            let mut outer = Affine::IDENTITY;
            for (at, pair) in placed_chain(&nodes).windows(2).enumerate() {
                let [(blend, placement), (key, _)] = pair else { continue };
                let Some(t) = placement.as_deref().and_then(|p: &PlacedBlend| placed_key_transform(blend, p, key.id)) else { continue };
                let turn = linear(t);
                if turn != Affine::IDENTITY
                    && seen.insert(key.id)
                    && let Some(center) = blend.children().and_then(|c| c.iter().find(|c| c.id == key.id)).and_then(|stored| center(stored))
                {
                    keys.push(HeldKey { id: key.id, depth: at + 1, outer, turn, center });
                }
                outer = t * outer;
            }
        }
        // A key inside another one settles first: it moves the bounds of the key around it.
        keys.sort_by_key(|k| std::cmp::Reverse(k.depth));
        Self(keys)
    }

    /// The keys among these that `copies` (each an object and its copy) were made of, as the copies:
    /// a copy beside its key moves as the key itself would.
    pub fn of_copies(self, copies: &[(NodeId, NodeId)]) -> Self {
        let copy_of = |id: NodeId| copies.iter().find(|(from, _)| *from == id).map(|(_, to)| *to);
        Self(self.0.into_iter().filter_map(|key| Some(HeldKey { id: copy_of(key.id)?, ..key })).collect())
    }

    /// Whether no key is turned, so [`HeldKeys::hold`] changes nothing.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Moves each key in `doc`, whose art an edit changed, so that the turn the blend gave it
    /// before the edit draws every point of it where that turn drew it about the center from before.
    /// Returns the ids of the keys and of every object inside the ones that moved.
    pub fn hold(&self, doc: &mut Document) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self.0.iter().map(|key| key.id).collect();
        for key in &self.0 {
            let Some(now) = doc.node(key.id).and_then(|n| {
                if key.outer == Affine::IDENTITY {
                    return center(n);
                }
                let mut n = n.clone();
                n.transform(key.outer, false);
                center(&n)
            }) else {
                continue;
            };
            let moved = (now - key.center).to_point();
            let by = linear(key.outer).inverse() * (key.turn * moved - moved).to_point();
            if by.is_finite()
                && by.to_vec2().hypot() > 1e-9
                && let Some(n) = doc.node_mut(key.id)
            {
                n.transform(Affine::translate(by.to_vec2()), false);
                n.walk(&mut |inside| ids.push(inside.id));
            }
        }
        ids
    }
}

/// The turn and scale of `m`, without its move.
fn linear(m: Affine) -> Affine {
    m.with_translation(Vec2::ZERO)
}

/// The point a blend places `n` by and turns it about.
fn center(n: &Node) -> Option<Point> {
    n.geometric_bounds().map(|b| b.center())
}
