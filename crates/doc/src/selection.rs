//! Selection state (objects and, for direct selection, anchors and segments; ruler guides).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, PathData, SubPath};
use serde::{Deserialize, Serialize};

use crate::{Document, NodeId, NodeKind};

/// (subpath index, anchor index) inside a path.
pub type AnchorRef = (usize, usize);
/// (subpath index, segment index) inside a path.
pub type SegmentRef = (usize, usize);

/// The endpoint the Pen picked automatically while drawing.
#[derive(Clone, Copy, Debug, Default)]
pub struct PenEndpoint(pub Option<(NodeId, AnchorRef)>);

/// Endpoint provenance leaves selection equality based on the picks.
impl PartialEq for PenEndpoint {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// The most objects [`Selection::add_all`] adds by looking for each one in the selected objects.
const FEW_TO_ADD: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    /// Selected objects in selection order.
    pub objects: Vec<NodeId>,
    /// Direct-selected anchors, or a selected segment's endpoints used for movement. A path in
    /// `objects` with no entry here is fully selected; `segments` distinguishes segment picks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    /// Whether Direction Handles selected these anchors and made their handles visible regardless
    /// of the multiple-anchor handle preference.
    #[serde(skip)]
    pub direction_handles: bool,
    /// The endpoint selected by the Pen when it appended an anchor.
    #[serde(skip)]
    pub pen_endpoint: PenEndpoint,
    /// Explicitly selected segments. Their endpoints in `anchors` move with them (the arrow keys
    /// bend a curved one instead), but are not selected anchor points: Delete cuts connections and
    /// their anchor squares stay hollow.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub segments: BTreeMap<NodeId, BTreeSet<SegmentRef>>,
    /// Key object for Align, one object of a selection of two or more. [`Selection::prune`] clears
    /// it when every selected object is the key or lies inside it, as when one object is left
    /// selected or when the key is a group selected with only its own members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<NodeId>,
    /// The object, group or layer targeted through its target circle in the Layers panel, which
    /// appearance, transparency and opacity-mask commands then act on. Targeting a layer normally
    /// selects its art. A restored target can coexist with a separately restored selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NodeId>,
    /// Slices selected with the Slice Selection tool: user slice ids and the ids of objects whose
    /// object slice is selected (see [`crate::slices`]). Any change to the object selection
    /// clears them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slices: Vec<NodeId>,
    /// Ruler guides selected with a selection tool, by node id ([`Document::ruler_guides`]). A new
    /// selection ([`Self::set`]) clears them; Shift-adding or -removing objects keeps them, so
    /// guides and objects can be selected together, in either order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<NodeId>,
    /// A selected ruler guide that is the key object for Align instead of [`Self::key`] (one of
    /// [`Self::guides`]): the objects line up on it. Never set with `key`; [`Self::prune`] clears
    /// it when no object is selected to align to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_guide: Option<NodeId>,
    /// The key anchor for Align: one of two or more anchor points selected with Direct Selection,
    /// designated by clicking an already-selected anchor point without modifiers (path, anchor in
    /// [`Self::anchors`]). Align and Distribute move the other selected points relative to it, and
    /// it stays in place. Never set with `key` or `key_guide`; [`Self::prune`] clears it when the
    /// point is no longer a selected anchor, or fewer than two points are selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_anchor: Option<(NodeId, AnchorRef)>,
    /// The new art on a locked artboard that this selection keeps editable
    /// ([`Document::new_art`]). Undo, Redo and a failed batch restore it with the selection, and
    /// the engine then sets the document's from it. Editing state, never saved.
    #[serde(skip)]
    pub new_art: Arc<HashSet<NodeId>>,
    /// An object of a dynamic symbol instance's art, selected with Direct Selection: the instance
    /// is the one selected object, and solid fill and stroke changes go to its own appearance for
    /// that object ([`crate::symbol_overrides`]). Any other selection change clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_part: Option<SymbolPart>,
    /// An object of an Objects on Path group, chosen with its Select/Move widget: the group is the
    /// one selected object, and the object is one of its objects on the path
    /// ([`crate::objects_on_path::ObjectsOnPath::members`]). Any other selection change clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_path_member: Option<NodeId>,
    /// Area type and type on a path whose type path is selected with Direct Selection or Group
    /// Selection ([`Self::set_type_paths`]): they are all the selected objects, and the fill and
    /// stroke commands paint their type paths ([`crate::TextObject::type_path_paint`]) instead of
    /// their characters. Removing selected type paths keeps the remaining type paths selected in
    /// this mode; selecting ordinary objects ends it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub type_paths: BTreeSet<NodeId>,
}

/// See [`Selection::symbol_part`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SymbolPart {
    /// The symbol instance.
    pub instance: NodeId,
    /// The object in the symbol's art, as [`crate::symbol_overrides::part`] names it.
    pub path: Vec<u32>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
    /// Is anything selected that Delete and the arrow keys act on: objects or ruler guides?
    pub fn has_objects_or_guides(&self) -> bool {
        !self.objects.is_empty() || !self.guides.is_empty()
    }
    pub fn len(&self) -> usize {
        self.objects.len()
    }
    pub fn contains(&self, id: NodeId) -> bool {
        self.objects.contains(&id)
    }
    /// Whether `id` is selected directly in [`Self::objects`] or inside a selected ancestor object.
    pub fn contains_object(&self, doc: &Document, id: NodeId) -> bool {
        !self.objects.is_empty() && (self.contains(id) || doc.ancestry(id).is_some_and(|a| a.iter().any(|x| self.contains(*x))))
    }
    /// Keep the selected objects and guides while clearing individual point and segment picks.
    pub fn clear_path_picks(&mut self) {
        self.anchors.clear();
        self.direction_handles = false;
        self.segments.clear();
        self.key_anchor = None;
        self.pen_endpoint.0 = None;
    }
    pub fn clear(&mut self) {
        self.objects.clear();
        self.clear_path_picks();
        self.key = None;
        self.target = None;
        self.slices.clear();
        self.guides.clear();
        self.key_guide = None;
        self.symbol_part = None;
        self.on_path_member = None;
        self.type_paths.clear();
    }
    /// Select only the type paths of `ids` (see [`Selection::type_paths`]): area type and type on a
    /// path, each selected as its type path.
    pub fn set_type_paths(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        let ids: Vec<NodeId> = ids.into_iter().collect();
        self.set(ids.iter().copied());
        self.type_paths.extend(ids);
    }
    /// Select the type paths of `ids` too (see [`Selection::type_paths`]). Selected type paths, the
    /// ruler guides and the key guide stay, and so does the key object while it is still selected.
    /// Other objects can't be selected with type paths: they leave the selection, with their picked
    /// anchors and segments, the key anchor and a key object that is not one of `ids`.
    pub fn add_type_paths(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.each_type_path(ids, false);
    }
    /// [`Self::add_type_paths`] for those of `ids` that are not selected type paths; the ones that
    /// are leave the selection, and a key object among them stops being the key. An id listed twice
    /// changes twice.
    pub fn toggle_type_paths(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.each_type_path(ids, true);
    }
    fn each_type_path(&mut self, ids: impl IntoIterator<Item = NodeId>, toggle: bool) {
        let ids: Vec<NodeId> = ids.into_iter().collect();
        if ids.is_empty() {
            return;
        }
        let mut type_paths = BTreeSet::new();
        if self.is_type_paths() {
            type_paths = std::mem::take(&mut self.type_paths);
        } else {
            self.objects.clear();
            self.clear_path_picks();
        }
        self.each(ids.iter().copied(), toggle);
        type_paths.extend(ids);
        if toggle {
            let selected: HashSet<NodeId> = self.objects.iter().copied().collect();
            type_paths.retain(|id| selected.contains(id));
        }
        self.type_paths = type_paths;
        if self.key.is_some_and(|key| !self.contains(key)) {
            self.key = None;
        }
    }
    /// Is [`Selection::type_paths`] nonempty, with every selected object id in it?
    /// Other selection kinds, such as guides, are not checked.
    pub fn is_type_paths(&self) -> bool {
        !self.type_paths.is_empty() && self.objects.iter().all(|id| self.type_paths.contains(id))
    }
    /// Select only the Objects on Path group `group`, with its object `member` (see
    /// [`Selection::on_path_member`]).
    pub fn set_on_path_member(&mut self, group: NodeId, member: NodeId) {
        self.set([group]);
        self.on_path_member = Some(member);
    }
    /// Select only instance `instance`, with the object at `path` of its symbol's art (see
    /// [`Selection::symbol_part`]).
    pub fn set_symbol_part(&mut self, instance: NodeId, path: Vec<u32>) {
        self.set([instance]);
        self.symbol_part = Some(SymbolPart { instance, path });
    }
    /// Is there a key for Align: an object, a guide or an anchor point?
    pub fn has_key(&self) -> bool {
        self.key.is_some() || self.key_guide.is_some() || self.key_anchor.is_some()
    }
    /// Where the key anchor ([`Self::key_anchor`]) is. `None` without one, or when the point is
    /// gone from its path.
    pub fn key_anchor_point(&self, doc: &Document) -> Option<craft_geom::Point> {
        let (id, (si, ai)) = self.key_anchor?;
        Some(doc.node(id)?.path_data()?.subpaths.get(si)?.anchors.get(ai)?.p)
    }
    pub fn set(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.clear();
        // What `add` per id does after a clear, without its linear duplicate check per id.
        let mut seen = std::collections::HashSet::new();
        self.objects.extend(ids.into_iter().filter(|id| seen.insert(*id)));
    }
    pub fn add(&mut self, id: NodeId) {
        self.direction_handles = false;
        self.target = None;
        self.slices.clear();
        self.symbol_part = None;
        self.on_path_member = None;
        self.type_paths.clear();
        if !self.objects.contains(&id) {
            self.objects.push(id);
        }
    }
    pub fn remove(&mut self, id: NodeId) {
        self.direction_handles = false;
        self.target = None;
        self.slices.clear();
        self.symbol_part = None;
        self.on_path_member = None;
        self.type_paths.remove(&id);
        self.objects.retain(|x| *x != id);
        self.anchors.remove(&id);
        self.segments.remove(&id);
        if self.key == Some(id) {
            self.key = None;
        }
        if self.key_anchor.is_some_and(|(k, _)| k == id) {
            self.key_anchor = None;
        }
    }
    /// [`Self::set`] after an edit made document `before` into `after`, keeping the direct-selected
    /// anchors and segments of each of `ids` that was selected before and is a path whose anchors
    /// still have their numbers ([`keeps_numbers`]). In place of a compound path that was not
    /// selected itself, its selected members stay selected when any of them has such picks, unless a
    /// member was added, removed or numbered anew: the others may then hold another's subpaths. Any
    /// other object is selected whole.
    pub fn set_keeping_picks(&mut self, ids: impl IntoIterator<Item = NodeId>, before: &Document, after: &Document) {
        let marked = self.direction_handles.then(|| self.clone());
        let mut anchors = std::mem::take(&mut self.anchors);
        let mut segments = std::mem::take(&mut self.segments);
        let was: HashSet<NodeId> = self.objects.iter().copied().collect();
        // Do the anchors of paths `ids`, taken together, keep their numbers?
        let keep = |ids: &[NodeId]| {
            let (mut old, mut new) = (Vec::new(), Vec::new());
            for id in ids {
                let paths = before.node(*id).and_then(|n| n.path_data()).zip(after.node(*id).and_then(|n| n.path_data()));
                let Some((b, a)) = paths.filter(|(b, a)| b.subpaths.len() == a.subpaths.len()) else { return false };
                old.extend(&b.subpaths);
                new.extend(&a.subpaths);
            }
            keeps_numbers(&old, &new)
        };
        anchors.retain(|id, _| was.contains(id) && keep(&[*id]));
        segments.retain(|id, _| anchors.contains_key(id));
        let mut objects = Vec::new();
        for id in ids {
            let members: Vec<NodeId> = match (before.node(id).map(|n| &n.kind), after.node(id).map(|n| &n.kind)) {
                (Some(NodeKind::Compound { children: old, .. }), Some(NodeKind::Compound { children: new, .. })) if !was.contains(&id) => {
                    let members: Vec<NodeId> = new.iter().map(|c| c.id).collect();
                    let same = old.iter().map(|c| c.id).eq(members.iter().copied()) && keep(&members);
                    let picked = same && members.iter().any(|c| anchors.contains_key(c));
                    members.into_iter().filter(|c| picked && was.contains(c)).collect()
                }
                _ => Vec::new(),
            };
            if members.is_empty() { objects.push(id) } else { objects.extend(members) }
        }
        self.set(objects);
        let selected: HashSet<NodeId> = self.objects.iter().copied().collect();
        anchors.retain(|id, _| selected.contains(id));
        segments.retain(|id, _| anchors.contains_key(id));
        (self.anchors, self.segments) = (anchors, segments);
        if let Some(marked) = marked {
            self.keep_direction_handles(&marked);
        }
    }
    /// Turn [`Self::direction_handles`] back on when it was on in `before` and the same objects, anchors, segments
    /// and guides are selected now.
    pub fn keep_direction_handles(&mut self, before: &Selection) {
        if before.direction_handles
            && self.objects == before.objects
            && self.anchors == before.anchors
            && self.segments == before.segments
            && self.guides == before.guides
        {
            self.direction_handles = true;
        }
    }
    /// Clear path `id`'s direct-selected anchors and segments and any key anchor on it after an
    /// edit renumbered its anchors. If the path was selected, it stays selected whole.
    pub fn select_path_whole(&mut self, id: NodeId) {
        if self.anchors.contains_key(&id) {
            self.direction_handles = false;
        }
        self.anchors.remove(&id);
        self.segments.remove(&id);
        if self.pen_endpoint.0.is_some_and(|(path, _)| path == id) {
            self.pen_endpoint.0 = None;
        }
        self.renumber_key_anchor(id, |_| None);
    }
    /// Point a key anchor on path `id` at `to` of its (subpath, anchor): where the same point is
    /// after an edit numbered the path's anchors again, or `None` to clear it when the point is
    /// gone.
    pub fn renumber_key_anchor(&mut self, id: NodeId, to: impl FnOnce(AnchorRef) -> Option<AnchorRef>) {
        if let Some((key, r)) = self.key_anchor
            && key == id
        {
            self.key_anchor = to(r).map(|r| (id, r));
        }
    }
    /// Follow the points of path `id` through an edit that made it `path`: `to` lists, for each
    /// anchor of each subpath it had, where the same point is in that subpath now, or `None` for
    /// one that is gone. The direct-selected anchors and the key anchor move with their points, and
    /// a selected segment goes, with its ends, unless it still joins two of them. With none of its
    /// anchors left selected, the path is selected whole.
    pub fn renumber_anchors(&mut self, id: NodeId, to: &[Vec<Option<usize>>], path: &PathData) {
        let at = |(si, ai): AnchorRef| to.get(si)?.get(ai).copied().flatten().map(|ai| (si, ai));
        self.renumber_key_anchor(id, at);
        // Segment `k` runs from anchor `k` to the one after it, or from the last to the first.
        let ends = |(si, k): SegmentRef| [(si, k), (si, if to.get(si).is_some_and(|t| k + 1 < t.len()) { k + 1 } else { 0 })];
        let reversed: Vec<bool> = to
            .iter()
            .map(|t| {
                let mapped: Vec<_> = t.iter().flatten().copied().collect();
                // Descending cyclic order has one rise at the wrap; two points leave direction ambiguous.
                mapped.len() > 2 && mapped.iter().zip(mapped.iter().cycle().skip(1)).filter(|(a, b)| a <= b).count() == 1
            })
            .collect();
        let joined = |(si, k): SegmentRef| {
            let ([Some(a), Some(b)], Some(sp)) = (ends((si, k)).map(at), path.subpaths.get(si)) else { return None };
            let adjacent = |a: AnchorRef, b: AnchorRef| b.1 == a.1 + 1 || (sp.closed && b.1 == 0 && a.1 > 0 && a.1 + 1 == sp.anchors.len());
            if adjacent(a, b) {
                Some(a)
            } else if reversed[si] && adjacent(b, a) {
                Some(b)
            } else {
                None
            }
        };
        let segments = self.segments.remove(&id).unwrap_or_default();
        let kept: BTreeSet<SegmentRef> = segments.iter().filter_map(|s| joined(*s)).collect();
        if let Some(mut anchors) = self.anchors.remove(&id) {
            for s in &segments {
                for end in ends(*s) {
                    anchors.remove(&end);
                }
            }
            let mut now: BTreeSet<AnchorRef> = anchors.into_iter().filter_map(at).collect();
            now.extend(segments.iter().filter(|s| joined(**s).is_some()).flat_map(|s| ends(*s)).filter_map(at));
            if !now.is_empty() {
                self.anchors.insert(id, now);
            }
        }
        if !kept.is_empty() {
            self.segments.insert(id, kept);
        }
    }
    /// [`Self::remove`] for each of `ids`, going through the selected objects once.
    pub fn remove_all(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        let ids: HashSet<NodeId> = ids.into_iter().collect();
        if ids.is_empty() {
            return;
        }
        self.direction_handles = false;
        self.target = None;
        self.slices.clear();
        self.symbol_part = None;
        self.on_path_member = None;
        self.type_paths.retain(|x| !ids.contains(x));
        self.objects.retain(|x| !ids.contains(x));
        for id in &ids {
            self.anchors.remove(id);
            self.segments.remove(id);
        }
        if self.key.is_some_and(|k| ids.contains(&k)) {
            self.key = None;
        }
        if self.key_anchor.is_some_and(|(k, _)| ids.contains(&k)) {
            self.key_anchor = None;
        }
    }
    /// Select `id` itself in place of the selected object around it, keeping the rest of that
    /// object selected. The outermost selected object that holds `id` (a group, or a compound path
    /// selected whole) and every selected object between it and `id` leave the selection. In their
    /// place go, at the outermost one's position, the objects inside them on the way down to `id`,
    /// level by level: at each level the objects beside the one that holds `id`, and at the last
    /// level `id` and the objects beside it, each level in stacking order. A Shaper Group's
    /// original shapes, and objects that are hidden, locked or on a locked artboard
    /// ([`Document::is_editable`]), are not taken in.
    ///
    /// When `id` is also selected itself, it keeps its place in the selection.
    ///
    /// Returns whether the selection changed. It does not change when `id` is not inside a selected
    /// object, is inside one that is partly selected (anchors or segments), is one of a selected
    /// Shaper Group's original shapes, or is hidden, locked or on a locked artboard itself.
    pub fn expand_to(&mut self, doc: &Document, id: NodeId) -> bool {
        self.expand_to_each(doc, [id])
    }
    /// [`Self::expand_to`] for all of `ids` at once, going through the selected objects once: the
    /// objects around every one of them leave the selection, and the objects inside those take
    /// their place. Returns whether the selection changed.
    pub fn expand_to_each(&mut self, doc: &Document, ids: impl IntoIterator<Item = NodeId>) -> bool {
        if self.objects.is_empty() {
            return false;
        }
        // The objects around each id, outermost first.
        let ids: Vec<_> = ids.into_iter().collect();
        // Large part selections can cover much of a document. Look up the paths together
        // while still following the requested order, rather than looking each id up separately.
        // On a cold document, ancestry builds the reusable lookup cache on its first lookup.
        let paths = (ids.len() > 1 && doc.has_lookup_cache()).then(|| doc.index_paths(ids.iter().copied()));
        let chains: Vec<(NodeId, Vec<NodeId>)> = ids
            .into_iter()
            .filter_map(|id| {
                let mut chain = match &paths {
                    Some(paths) => doc.ancestry_at(paths.get(&id)?)?,
                    None => doc.ancestry(id)?,
                };
                chain.pop();
                Some((id, chain))
            })
            .collect();
        if chains.is_empty() {
            return false;
        }
        let selected: HashSet<NodeId> = self.objects.iter().copied().collect();
        if !chains.iter().any(|(_, around)| around.iter().any(|a| selected.contains(a))) {
            return false;
        }
        let editable = doc.editable();
        // The objects inside `id`: first a Shaper Group's original shapes, which never take its
        // place, then those that can.
        let inside = |id: NodeId| {
            let n = doc.node(id);
            let originals = usize::from(n.is_some_and(|n| n.extras().shaper.is_some()));
            let children = n.and_then(|n| n.children()).map(Vec::as_slice).unwrap_or_default();
            children.split_at(originals.min(children.len()))
        };
        let (mut outermost, mut opened) = (HashSet::new(), HashSet::new());
        for (id, around) in &chains {
            let Some(top) = around.iter().position(|a| selected.contains(a)) else { continue };
            let holders = &around[top..];
            if self.anchors.contains_key(&holders[0]) || self.segments.contains_key(&holders[0]) || !editable(*id) {
                continue;
            }
            let below = holders.iter().skip(1).chain([id]);
            if holders.iter().zip(below).all(|(holder, next)| inside(*holder).0.iter().all(|original| original.id != *next)) {
                outermost.insert(holders[0]);
                opened.extend(holders.iter().copied());
            }
        }
        if outermost.is_empty() {
            return false;
        }
        let mut objects = Vec::with_capacity(self.objects.len());
        for o in &self.objects {
            if !opened.contains(o) {
                objects.push(*o);
            } else if outermost.remove(o) {
                let mut level = std::collections::VecDeque::from([*o]);
                while let Some(holder) = level.pop_front() {
                    for c in inside(holder).1.iter().map(|c| c.id) {
                        if opened.contains(&c) {
                            level.push_back(c);
                        } else if editable(c) && !selected.contains(&c) {
                            objects.push(c);
                        }
                    }
                }
            }
        }
        self.remove_all(opened);
        self.objects = objects;
        true
    }
    /// [`Self::add`] for each of `ids` in order, going through the selected objects once.
    pub fn add_all(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.each(ids, false);
    }
    /// [`Self::add_all`], with each of `ids` selected whole: the direct-selected anchors and
    /// segments of its own path and of the paths inside it are cleared. The key object, guide or
    /// anchor stays.
    pub fn add_all_whole(&mut self, doc: &Document, ids: impl IntoIterator<Item = NodeId>) {
        let ids: Vec<NodeId> = ids.into_iter().collect();
        self.add_all(ids.iter().copied());
        if self.anchors.is_empty() && self.segments.is_empty() {
            return;
        }
        let ids: HashSet<NodeId> = ids.into_iter().collect();
        for around in self.picked_ancestries(doc) {
            if around.iter().any(|x| ids.contains(x))
                && let Some(path) = around.last()
            {
                self.anchors.remove(path);
                self.segments.remove(path);
            }
        }
    }
    /// For each path with direct-selected anchors or segments, the ids from its layer down to it,
    /// all found with one search of the tree.
    fn picked_ancestries(&self, doc: &Document) -> Vec<Vec<NodeId>> {
        let found = doc.index_paths(self.anchors.keys().chain(self.segments.keys()).copied());
        found.values().filter_map(|p| doc.ancestry_at(p)).collect()
    }
    /// Is only a part of the object `id` itself selected: direct-selected anchors or segments, its
    /// type path, an object of its dynamic symbol's art or one of its objects on a path? The
    /// anchors and segments of a path inside `id` are not looked at
    /// ([`Self::with_picked_paths`]).
    pub fn is_part_selected(&self, id: NodeId) -> bool {
        self.anchors.contains_key(&id)
            || self.segments.contains_key(&id)
            || self.type_paths.contains(&id)
            || self.symbol_part.as_ref().is_some_and(|p| p.instance == id)
            || (self.on_path_member.is_some() && self.objects == [id])
    }
    /// The paths with direct-selected anchors or segments, and every object and layer around them.
    pub fn with_picked_paths(&self, doc: &Document) -> HashSet<NodeId> {
        self.picked_ancestries(doc).into_iter().flatten().collect()
    }
    /// [`Self::toggle`] for each of `ids` in order, going through the selected objects once. An id
    /// listed twice is removed and then added again at the end. Removing objects keeps the remaining
    /// type paths selected as type paths; adding an object ends that mode.
    pub fn toggle_all(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.each(ids, true);
    }
    /// [`Self::add_all`], or [`Self::toggle_all`] when `toggle` is set. Each selected object slot
    /// carries the number of the activation that made it; an id's slots are kept only when they
    /// carry its current activation, so a removal drops every slot of the id at once. A toggle
    /// that only removes objects preserves the remaining type path selection.
    fn each(&mut self, ids: impl IntoIterator<Item = NodeId>, toggle: bool) {
        use std::collections::hash_map::{Entry, HashMap};
        let ids: Vec<NodeId> = ids.into_iter().collect();
        if ids.is_empty() {
            return;
        }
        self.direction_handles = false;
        self.target = None;
        self.slices.clear();
        self.symbol_part = None;
        self.on_path_member = None;
        if !toggle {
            self.type_paths.clear();
        }
        // Up to [`FEW_TO_ADD`] objects to add are each looked for in the selected objects; more go
        // through a table of the selected objects.
        if !toggle && ids.len() <= FEW_TO_ADD {
            for id in ids {
                if !self.objects.contains(&id) {
                    self.objects.push(id);
                }
            }
            return;
        }
        let mut live: HashMap<NodeId, usize> = self.objects.iter().map(|id| (*id, 0)).collect();
        let mut added: Vec<(NodeId, usize)> = Vec::new();
        let mut removed = false;
        for id in ids {
            match live.entry(id) {
                Entry::Vacant(e) => {
                    self.type_paths.clear();
                    let activation = added.len() + 1;
                    e.insert(activation);
                    added.push((id, activation));
                }
                Entry::Occupied(e) if toggle => {
                    e.remove();
                    self.type_paths.remove(&id);
                    removed = true;
                    self.anchors.remove(&id);
                    self.segments.remove(&id);
                    if self.key == Some(id) {
                        self.key = None;
                    }
                    if self.key_anchor.is_some_and(|(k, _)| k == id) {
                        self.key_anchor = None;
                    }
                }
                Entry::Occupied(_) => {}
            }
        }
        if removed {
            self.objects.retain(|id| live.get(id) == Some(&0));
        }
        self.objects.extend(added.into_iter().filter(|(id, n)| live.get(id) == Some(n)).map(|(id, _)| id));
    }
    /// Select slices `ids` (see [`Selection::slices`]) and nothing else.
    pub fn set_slices(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.clear();
        let mut seen = HashSet::new();
        self.slices.extend(ids.into_iter().filter(|id| seen.insert(*id)));
    }
    /// Select ruler guides `ids` (see [`Selection::guides`]) and nothing else.
    pub fn set_guides(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.clear();
        let mut seen = HashSet::new();
        self.guides.extend(ids.into_iter().filter(|id| seen.insert(*id)));
    }
    /// Add ruler guide `i` to the selection, or take it out, keeping the selected objects (a
    /// Shift-click on a guide).
    pub fn toggle_guide(&mut self, i: NodeId) {
        self.direction_handles = false;
        self.symbol_part = None;
        self.on_path_member = None;
        if let Some(k) = self.guides.iter().position(|g| *g == i) {
            self.guides.remove(k);
            if self.key_guide == Some(i) {
                self.key_guide = None;
            }
        } else {
            self.guides.push(i);
        }
    }
    pub fn toggle(&mut self, id: NodeId) {
        if self.contains(id) { self.remove(id) } else { self.add(id) }
    }
    /// Are some (not all) anchors of `id` direct-selected?
    pub fn partial(&self, id: NodeId) -> Option<&BTreeSet<AnchorRef>> {
        self.anchors.get(&id)
    }
    /// The objects selected whole: those with no direct-selected anchors.
    pub fn whole(&self) -> Vec<NodeId> {
        self.objects.iter().copied().filter(|id| !self.anchors.contains_key(id)).collect()
    }
    /// With direct-selected anchors, what a transform of them measures from: the box around those
    /// anchors and the objects selected whole (`visual`: with their strokes). `None` without any.
    pub fn anchor_bounds(&self, doc: &Document, visual: bool) -> Option<craft_geom::Rect> {
        if self.anchors.is_empty() {
            return None;
        }
        craft_geom::union_opt(doc.bounds_of(&self.whole(), visual), self.anchors_box(doc))
    }
    /// The angle the selection's bounding box stands at in `doc` (counter-clockwise degrees): the
    /// one the outermost selected objects share ([`Document::bbox_angle`]), so an object inside
    /// another selected one adds none. 0 when their angles differ, and with direct-selected
    /// anchors, whose box ([`Self::anchor_bounds`]) is square to the page.
    pub fn box_angle(&self, doc: &Document) -> f64 {
        // The first anchor found settles it. The bounds of the whole objects count only without one.
        let mut anchors = self.anchors.iter().filter_map(|(id, set)| match &doc.node(*id)?.kind {
            NodeKind::Path { path, .. } => set.iter().find_map(|&(si, ai)| path.subpaths.get(si)?.anchors.get(ai)),
            _ => None,
        });
        if anchors.next().is_some() || self.anchor_bounds(doc, false).is_some() {
            return 0.0;
        }
        doc.bbox_angle(&crate::hit::outermost(doc, &self.objects))
    }
    /// The box around the anchors selected with Direct Selection. `None` without any.
    pub fn anchors_box(&self, doc: &Document) -> Option<craft_geom::Rect> {
        self.anchors_box_in(doc, |_| Affine::IDENTITY)
    }

    /// The box around selected anchors where the canvas draws them.
    pub fn drawn_anchors_box(&self, doc: &Document) -> Option<craft_geom::Rect> {
        let frames: HashMap<_, _> = crate::hit::drawn_transforms(doc, self.anchors.keys().copied()).into_iter().collect();
        self.anchors_box_in(doc, |id| frames.get(&id).copied().unwrap_or(Affine::IDENTITY))
    }

    fn anchors_box_in(&self, doc: &Document, frame: impl Fn(NodeId) -> Affine) -> Option<craft_geom::Rect> {
        let mut acc = None;
        for (id, set) in &self.anchors {
            let Some(NodeKind::Path { path, .. }) = doc.node(*id).map(|n| &n.kind) else { continue };
            let frame = frame(*id);
            for a in set.iter().filter_map(|&(si, ai)| path.subpaths.get(si)?.anchors.get(ai)) {
                let p = if frame == Affine::IDENTITY { a.p } else { frame * a.p };
                acc = craft_geom::union_opt(acc, Some(craft_geom::Rect::from_points(p, p)));
            }
        }
        acc
    }
    /// Which direction handles belong to selected segments; both for an anchor selection.
    pub fn handle_sides(&self, id: NodeId, si: usize, ai: usize, sp: &craft_geom::SubPath) -> (bool, bool) {
        let Some(segments) = self.segments.get(&id) else { return (true, true) };
        let previous = ai.checked_sub(1).or_else(|| sp.closed.then_some(sp.segment_count()).and_then(|n| n.checked_sub(1)));
        (previous.is_some_and(|i| segments.contains(&(si, i))), segments.contains(&(si, ai)))
    }
    /// Drop ids that no longer exist or are no longer editable, and end type path selection
    /// when a selected object no longer has a type path outside perspective.
    pub fn prune(&mut self, doc: &Document) {
        // Every id this looks up, found in one walk of the tree.
        let ids = self.objects.iter().chain(self.anchors.keys()).chain(self.segments.keys()).copied().chain(self.key).chain(self.target);
        let mut found = doc.index_paths(ids);
        // A ruler guide is selected in `guides` only, never as an object, an anchor or the key.
        found.retain(|_, p| !doc.node_at(p).is_some_and(|n| n.is_ruler_guide()));
        let previous_count = self.objects.len();
        self.objects.retain(|id| found.contains_key(id));
        if self.objects.len() != previous_count {
            self.direction_handles = false;
        }
        // A type path stays selected while its type is and still has a type path outside
        // perspective, and while the selected objects are all type paths.
        // Share the membership set with segment pruning when several paths have selected
        // segments, so each path need not look through the whole selection.
        let objects: Option<std::collections::HashSet<NodeId>> =
            (!self.type_paths.is_empty() || self.segments.len() > 1).then(|| self.objects.iter().copied().collect());
        self.type_paths.retain(|id| {
            objects.as_ref().is_some_and(|set| set.contains(id))
                && found.get(id).and_then(|p| doc.node_at(p)).is_some_and(|n| {
                    n.extras().perspective.is_none() && matches!(&n.kind, crate::NodeKind::Text(t) if t.type_path_outline().is_some())
                })
        });
        if !self.objects.iter().all(|id| self.type_paths.contains(id)) {
            self.type_paths.clear();
        }
        self.anchors.retain(|id, _| found.contains_key(id));
        if self.pen_endpoint.0.is_some_and(|(id, anchor)| !self.anchors.get(&id).is_some_and(|refs| refs.contains(&anchor))) {
            self.pen_endpoint.0 = None;
        }
        self.segments.retain(|id, refs| {
            let Some(path) = found.get(id).and_then(|p| doc.node_at(p)).and_then(|n| n.path_data()) else { return false };
            refs.retain(|&(si, seg)| path.subpaths.get(si).is_some_and(|sp| seg < sp.segment_count()));
            !refs.is_empty() && objects.as_ref().map_or_else(|| self.objects.contains(id), |set| set.contains(id)) && self.anchors.contains_key(id)
        });
        // Guides that are gone, or hidden or locked (themselves or by their layer), can't stay
        // selected.
        if !self.guides.is_empty() {
            let editable = doc.editable();
            self.guides.retain(|id| doc.node(*id).is_some_and(|n| n.is_ruler_guide()) && editable(*id));
        }
        // The key object stays while another selected object lies outside it, or while ruler
        // guides are selected for it to line up (#2143).
        let keep = self.key.and_then(|k| found.get(&k)).and_then(|p| doc.node_at(p)).is_some_and(|n| {
            let mut inside = BTreeSet::new();
            n.walk(&mut |c| {
                inside.insert(c.id);
            });
            self.objects.iter().any(|o| !inside.contains(o)) || (self.objects.contains(&n.id) && !self.guides.is_empty())
        });
        if !keep {
            self.key = None;
        }
        if self.target.is_some_and(|t| !found.contains_key(&t)) {
            self.target = None;
        }
        self.slices.retain(|id| doc.is_slice(*id));
        // A key guide needs objects to line up on it, and stays selected.
        if self.key.is_some() || self.objects.is_empty() || self.key_guide.is_some_and(|k| !self.guides.contains(&k)) {
            self.key_guide = None;
        }
        // A key anchor needs its point on its path and selected as an anchor point (not as a
        // selected segment's end), with another point selected too: another anchor, or a path
        // selected whole (Align and Distribute act on path points only). It takes the place of a
        // key object or key guide.
        let path_of = |o: &NodeId| found.get(o).and_then(|p| doc.node_at(p)).and_then(|n| n.path_data());
        let whole_path = |o: &NodeId| !self.anchors.contains_key(o) && path_of(o).is_some_and(|path| path.anchors().next().is_some());
        // Selected anchor points that are on their paths, counted up to two.
        let points = || {
            self.anchors
                .iter()
                .flat_map(|(o, set)| {
                    let path = path_of(o);
                    set.iter().filter(move |&&(si, ai)| path.is_some_and(|p| p.subpaths.get(si).is_some_and(|sp| ai < sp.anchors.len())))
                })
                .take(2)
                .count()
        };
        // An edit that leaves a path selected whole changes which anchors are selected.
        if self.direction_handles && (points() == 0 || self.objects.iter().any(|id| !self.anchors.contains_key(id))) {
            self.direction_handles = false;
        }
        let anchor_kept = self.key_anchor.is_some_and(|(id, (si, ai))| {
            self.objects.contains(&id)
                && !self.segments.contains_key(&id)
                && (self.anchors.get(&id).is_some_and(|set| set.contains(&(si, ai))) || !self.anchors.contains_key(&id))
                && found
                    .get(&id)
                    .and_then(|p| doc.node_at(p))
                    .and_then(|n| n.path_data())
                    .is_some_and(|path| path.subpaths.get(si).is_some_and(|sp| ai < sp.anchors.len()))
                && (points() >= 2 || self.objects.iter().any(whole_path))
        });
        if anchor_kept {
            self.key = None;
            self.key_guide = None;
        } else {
            self.key_anchor = None;
        }
        // A selected part needs its instance selected alone, with no guides, its symbol dynamic
        // and the object still in the symbol's art as a path, compound path, type or symbol
        // instance, where neither it nor a group or layer around it is hidden, locked or a template.
        let editable_part = |art: &crate::Node, path: &[u32]| {
            crate::symbol_overrides::part(art, path).is_some_and(crate::symbol_overrides::selectable_part)
                && (0..=path.len())
                    .all(|k| crate::symbol_overrides::part(art, &path[..k]).is_some_and(|n| n.visible && !n.locked && !n.is_template()))
        };
        let part_kept = self.symbol_part.as_ref().is_some_and(|sp| {
            self.objects == [sp.instance]
                && self.guides.is_empty()
                && found.get(&sp.instance).and_then(|p| doc.node_at(p)).is_some_and(|n| match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } => {
                        doc.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| s.dynamic && editable_part(&s.art, &sp.path))
                    }
                    _ => false,
                })
        });
        if !part_kept {
            self.symbol_part = None;
        }
        // A chosen object on a path needs its Objects on Path group selected alone, with no anchors
        // or guides, and still one of the group's objects, neither hidden nor locked.
        let member_kept = self.on_path_member.is_some_and(|m| {
            let [g] = self.objects.as_slice() else { return false };
            self.anchors.is_empty()
                && self.guides.is_empty()
                && doc.is_editable(m)
                && found
                    .get(g)
                    .and_then(|p| doc.node_at(p))
                    .and_then(|n| n.extras().objects_on_path.as_deref().filter(|_| crate::objects_on_path::is_objects_on_path(n)))
                    .is_some_and(|rec| rec.members.iter().any(|x| x.id == m))
        });
        if !member_kept {
            self.on_path_member = None;
        }
    }
    /// Deselect the objects that are hidden or locked, themselves or through a group or layer
    /// around them (and so the key object when it is one): hidden or locked art can't stay
    /// selected.
    pub fn deselect_uneditable(&mut self, doc: &Document) {
        let locks = doc.locked_artboards();
        let uneditable: HashSet<NodeId> = self.objects.iter().copied().filter(|o| !doc.is_editable_with(&locks, *o)).collect();
        self.deselect_all(&uneditable);
    }
    /// Deselect the objects on a locked artboard ([`crate::LockedArtboards::holds_id`]), whatever
    /// selected them or moved them there (and so the key object when it is one): they act as
    /// locked art. A targeted layer stays targeted, as it does with locked objects in it.
    pub fn deselect_on_locked_artboards(&mut self, doc: &Document) {
        let locks = doc.locked_artboards();
        if locks.is_empty() {
            return;
        }
        let locked: HashSet<NodeId> = self.objects.iter().copied().filter(|o| locks.holds_id(*o)).collect();
        let layer = self.target.filter(|t| doc.node(*t).is_some_and(crate::Node::is_layer));
        self.deselect_all(&locked);
        if layer.is_some() {
            self.target = layer;
        }
    }
    /// Deselect the objects `gone` in one pass, with their anchors, segments and key.
    fn deselect_all(&mut self, gone: &HashSet<NodeId>) {
        if gone.is_empty() {
            return;
        }
        self.direction_handles = false;
        self.target = None;
        self.slices.clear();
        if self.symbol_part.as_ref().is_some_and(|sp| gone.contains(&sp.instance)) {
            self.symbol_part = None;
        }
        self.objects.retain(|o| !gone.contains(o));
        self.type_paths.retain(|o| !gone.contains(o));
        self.anchors.retain(|id, _| !gone.contains(id));
        self.segments.retain(|id, _| !gone.contains(id));
        if self.key.is_some_and(|k| gone.contains(&k)) {
            self.key = None;
        }
        if self.key_anchor.is_some_and(|(k, _)| gone.contains(&k)) {
            self.key_anchor = None;
        }
    }
    /// Target `id` (see [`Selection::target`]): a layer gets its visible, unlocked art selected
    /// (the art of its sublayers too), anything else is selected itself.
    pub fn set_target(&mut self, doc: &Document, id: NodeId) {
        match doc.node(id) {
            Some(n) if n.is_layer() => self.set(n.layer_art(true)),
            _ => self.set([id]),
        }
        self.target = Some(id);
    }
    /// Shift-clicking `id`'s target circle: it (a layer: its art) joins the selection, or leaves it
    /// when it is all selected already. Several objects are then selected, none targeted. Art on a
    /// locked artboard is neither counted nor added, since
    /// [`Selection::deselect_on_locked_artboards`] deselects it.
    pub fn toggle_target(&mut self, doc: &Document, id: NodeId) {
        let mut ids = match doc.node(id) {
            Some(n) if n.is_layer() => n.layer_art(true),
            _ => vec![id],
        };
        let locks = doc.locked_artboards();
        ids.retain(|i| !locks.holds_id(*i));
        let selected: HashSet<NodeId> = self.objects.iter().copied().collect();
        if ids.iter().all(|i| selected.contains(i)) {
            self.remove_all(ids);
        } else {
            self.add_all(ids);
        }
        self.target = None;
    }
    /// Shift-clicking a range of target circles: the art of every row in `ids` (a layer: its
    /// visible, unlocked art, its sublayers' too; anything else: itself) is selected, or joins the
    /// selection when `add` is set. Several objects are then selected, none targeted. Art on a
    /// locked artboard is left out, as [`Selection::toggle_target`] leaves it out.
    pub fn target_range(&mut self, doc: &Document, ids: &[NodeId], add: bool) {
        let locks = doc.locked_artboards();
        let mut art = Vec::new();
        for &id in ids {
            match doc.node(id) {
                Some(n) if n.is_layer() => art.extend(n.layer_art(true)),
                Some(_) => art.push(id),
                None => {}
            }
        }
        art.retain(|i| !locks.holds_id(*i));
        if add {
            self.add_all(art);
        } else {
            self.set(art);
        }
        self.target = None;
    }
    /// What appearance and transparency edits act on: the targeted object, group or layer, else
    /// the selected objects.
    pub fn subjects(&self) -> &[NodeId] {
        match &self.target {
            Some(t) => std::slice::from_ref(t),
            None => &self.objects,
        }
    }
    /// Top-level ordering: selected ids sorted by paint order (bottom first).
    pub fn in_paint_order(&self, doc: &Document) -> Vec<NodeId> {
        doc.paint_order(self.objects.iter().copied())
    }
}

/// Do the anchors of subpaths `before` have the same numbers in `after`: as many subpaths, each as
/// open or closed and with as many anchors, none with its points in another order, as reversing a
/// path or moving its start point leaves them, and none that traded places with another? Points that
/// were moved as well as put in another order can't be told from points that were only moved.
fn keeps_numbers(before: &[&SubPath], after: &[&SubPath]) -> bool {
    if before.len() != after.len() || before.iter().zip(after).any(|(b, a)| b.closed != a.closed || b.anchors.len() != a.anchors.len()) {
        return false;
    }
    // Each subpath's points in order, and sorted. Adding 0 makes -0 the same as 0.
    let points = |s: &&SubPath| -> Vec<(u64, u64)> { s.anchors.iter().map(|a| ((a.p.x + 0.0).to_bits(), (a.p.y + 0.0).to_bits())).collect() };
    let sorted = |subpaths: &[&SubPath]| -> Vec<Vec<(u64, u64)>> {
        let sort = |mut points: Vec<(u64, u64)>| {
            points.sort_unstable();
            points
        };
        subpaths.iter().map(|s| sort(points(s))).collect()
    };
    let (was, is) = (sorted(before), sorted(after));
    if (0..was.len()).any(|i| was[i] == is[i] && points(&before[i]) != points(&after[i])) {
        return false;
    }
    // Subpaths traded places when the steps from old points to new ones form a ring. A row of
    // subpaths that all moved one place along has an end: taking the steps to points no step leaves,
    // again and again, takes them all. Two subpaths may have the same points.
    let mut leaving: HashMap<_, usize> = HashMap::new();
    let mut from: HashMap<_, Vec<_>> = HashMap::new();
    for (was, is) in was.iter().zip(&is).filter(|(was, is)| was != is) {
        *leaving.entry(was).or_default() += 1;
        from.entry(is).or_default().push(was);
    }
    let mut ends: Vec<_> = from.keys().copied().filter(|points| !leaving.contains_key(points)).collect();
    while let Some(end) = ends.pop() {
        for was in from.remove(end).into_iter().flatten() {
            if let Some(steps) = leaving.get_mut(was) {
                *steps -= 1;
                if *steps == 0 {
                    leaving.remove(was);
                    ends.push(was);
                }
            }
        }
    }
    leaving.is_empty()
}

#[cfg(test)]
mod tests;
