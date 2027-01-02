//! Every object a document stores, wherever it is kept: in the layers, in opacity-mask art, and in
//! the art of symbols, graph designs and pattern swatches. [`Document::node`] finds objects in the
//! layer tree only; the lookups here find the others by their ids too, which
//! [`Document::fix_next_id`] keeps unique across all of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::art_trees::replace_mask_art;
use super::document_guides::same_set;
use super::limits::MAX_NEXT_ID;
use super::placed_document::RESOURCE_PREFIX;
use super::random_transform::{settle_own, takes_own_shares};
use super::{ChangedMasks, Document, Node, NodeId, NodeKind, OpacityMask, VariantLookup, is_symbol_set};

/// The art a stored object belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredRoot {
    /// Layer `index` of [`Document::layers`].
    Layer(usize),
    /// Symbol `index` of [`Document::symbols`].
    Symbol(usize),
    /// Graph design `index` of [`Document::graph_designs`].
    GraphDesign(usize),
    /// Object `art` of pattern swatch `pattern` of [`Document::patterns`].
    Pattern { pattern: usize, art: usize },
    /// Root `index` of [`Document::mounted_art`].
    Mounted(usize),
}

/// Where a stored object is: its root and, inside opacity-mask art, the object that mask belongs
/// to (the innermost one when masks hold masks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredPlace {
    pub root: StoredRoot,
    pub mask_of: Option<NodeId>,
}

impl StoredPlace {
    /// Is the object in the layer tree itself, where [`Document::node`] finds it and the canvas
    /// draws it as itself?
    pub fn in_layers(self) -> bool {
        matches!(self.root, StoredRoot::Layer(_)) && self.mask_of.is_none()
    }
}

/// One step down from a node: to its child at an index, or to its opacity-mask art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Child(usize),
    Mask,
}

/// `n` and everything below it with its place, the opacity-mask art right after the object it
/// masks, then the children.
fn visit<'a>(n: &'a Arc<Node>, place: StoredPlace, f: &mut dyn FnMut(&'a Arc<Node>, StoredPlace)) {
    visit_where(n, place, None, false, &|_, _, _| true, f);
}

fn visit_where<'a>(
    n: &'a Arc<Node>,
    place: StoredPlace,
    mask: Option<&OpacityMask>,
    symbol_root: bool,
    include: &impl Fn(&Node, Option<&OpacityMask>, bool) -> bool,
    f: &mut dyn FnMut(&'a Arc<Node>, StoredPlace),
) {
    if !include(n, mask, symbol_root) {
        return;
    }
    f(n, place);
    if let Some(m) = &n.extras().mask {
        visit_where(&m.art, StoredPlace { mask_of: Some(n.id), ..place }, Some(m), false, include, f);
    }
    for c in n.children().into_iter().flatten() {
        visit_where(c, place, None, false, include, f);
    }
}

/// [`visit`], also telling `f` whether each node is art of a placed document
/// ([`shows_placed_art`]), as all of `n` is when `placed` is set.
fn visit_with_placed<'a>(n: &'a Node, place: StoredPlace, placed: bool, f: &mut dyn FnMut(&'a Node, StoredPlace, bool)) {
    f(n, place, placed);
    if let Some(m) = &n.extras().mask {
        visit_with_placed(&m.art, StoredPlace { mask_of: Some(n.id), ..place }, placed, f);
    }
    let placed = placed || shows_placed_art(n);
    for c in n.children().into_iter().flatten() {
        visit_with_placed(c, place, placed, f);
    }
}

/// Whether `n` is a placed document that [`Document::placed_as_groups`] made a group: its only child
/// is the root of the art, a group with the id of `n`. Not for an `n` that is such a root itself: its
/// children are objects of the file, and one of them can have the placed document's id.
fn shows_placed_art(n: &Node) -> bool {
    let NodeKind::Group { children, .. } = &n.kind else { return false };
    matches!(&children[..], [art] if art.id == n.id && n.id.0 != 0 && matches!(art.kind, NodeKind::Group { .. }))
}

/// The steps from `n` to the first node in [`visit`] order with id `id`, and the object whose mask
/// holds it last on the way. `searched` has the art of the opacity masks that were searched without finding it.
fn find(n: &Node, id: NodeId, steps: &mut Vec<Step>, mask_of: &mut Option<NodeId>, searched: &mut HashSet<*const Node>) -> bool {
    if n.id == id {
        return true;
    }
    if let Some(m) = &n.extras().mask
        && searched.insert(Arc::as_ptr(&m.art))
    {
        steps.push(Step::Mask);
        let before = *mask_of;
        *mask_of = Some(n.id);
        if find(&m.art, id, steps, mask_of, searched) {
            return true;
        }
        *mask_of = before;
        steps.pop();
    }
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        steps.push(Step::Child(i));
        if find(c, id, steps, mask_of, searched) {
            return true;
        }
        steps.pop();
    }
    false
}

/// Add the envelopes around the nodes `ids` in `n` to `out` with their depths, each once. `around` has the
/// envelopes around `n` that `out` lacks. The art of an opacity mask adds nothing to the box of an envelope
/// around the object it masks, so only the envelopes in that art count for the nodes in it. A node that is
/// found leaves `ids`, and the envelopes in it are not looked at, but for those in its own mask. `searched` has
/// the art of the opacity masks that were looked at.
fn add_envelopes_around<'a>(
    n: &'a Arc<Node>,
    depth: usize,
    ids: &mut HashSet<NodeId>,
    searched: &mut HashSet<*const Node>,
    around: &mut Vec<(usize, &'a Arc<Node>)>,
    out: &mut Vec<(usize, &'a Arc<Node>)>,
) {
    if ids.is_empty() {
        return;
    }
    let found = ids.remove(&n.id);
    if found {
        out.append(around);
    }
    if let Some(m) = &n.extras().mask
        && searched.insert(Arc::as_ptr(&m.art))
    {
        add_envelopes_around(&m.art, depth + 1, ids, searched, &mut vec![], out);
    }
    if found {
        return;
    }
    let outer = around.len();
    if matches!(n.kind, NodeKind::Envelope { .. }) {
        around.push((depth, n));
    }
    for c in n.children().into_iter().flatten() {
        add_envelopes_around(c, depth + 1, ids, searched, around, out);
    }
    around.truncate(outer);
}

/// The node `steps` below `n`.
fn at<'a>(mut n: &'a Arc<Node>, steps: &[Step]) -> Option<&'a Arc<Node>> {
    for s in steps {
        n = match s {
            Step::Mask => &n.extras().mask.as_ref()?.art,
            Step::Child(i) => n.children()?.get(*i)?,
        };
    }
    Some(n)
}

/// The node `steps` below `n` to change, the nodes on the way copied when shared.
fn at_mut<'a>(mut n: &'a mut Arc<Node>, steps: &[Step]) -> Option<&'a mut Node> {
    for s in steps {
        let node = Arc::make_mut(n);
        n = match s {
            Step::Mask => &mut node.extras_if_any()?.mask.as_mut()?.art,
            Step::Child(i) => node.children_mut()?.get_mut(*i)?,
        };
    }
    Some(Arc::make_mut(n))
}

/// `n` with the art of each opacity mask in it as `change` makes it, once for the objects that share the art: `masks`
/// holds the masks changed so far, and `change` gets it for the masks in that art. `None` when nothing changes. Only the
/// nodes on the way to a change are copied.
fn map_masks(
    n: &Arc<Node>,
    masks: &mut ChangedMasks,
    change: &mut impl FnMut(&Arc<Node>, &mut ChangedMasks) -> Option<Arc<Node>>,
) -> Option<Arc<Node>> {
    let mut new: Option<Node> = None;
    if let Some(mask) = &n.extras().mask
        && let Some(art) = masks.changed(&mask.art, &mut *change)
        && let Some(mask) = new.get_or_insert_with(|| Node::clone(n)).extras_mut().mask.as_mut()
    {
        mask.art = art;
    }
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(changed) = map_masks(child, masks, change)
            && let Some(slot) = new.get_or_insert_with(|| Node::clone(n)).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = changed;
        }
    }
    new.map(Arc::new)
}

/// `n` with the opacity masks that `masks` has a change for changed, those in the art of other masks too.
fn with_changed_masks(n: &Arc<Node>, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    map_masks(n, masks, &mut with_changed_masks)
}

/// The ids that [`Document::make_ids_unique`] looks for in opacity masks, and what it found.
struct RepeatedIds {
    /// The ids to look for, those of objects outside the layer tree.
    wanted: HashSet<NodeId>,
    /// The ones found so far.
    seen: HashSet<NodeId>,
    /// The ids asked for and the new ones of the objects that had one of them.
    ids: Vec<NodeId>,
    /// Whether one of the ids still names several objects.
    left: bool,
}

/// Gives every node from `root` down that `fresh` names, by its place in [`visit`] order, a new id
/// from `next`. What names the nodes by id follows: blend matches, Objects on Path groups, the
/// objects a trace made, connectors and dimensions.
fn renumber(root: &mut Arc<Node>, fresh: &impl Fn(usize) -> bool, next: &mut impl FnMut() -> u64) {
    let old = Arc::clone(root);
    renumber_from(root, fresh, &mut 0, next);
    if !Arc::ptr_eq(&old, root) && holds_link(&old) {
        follow_links(&old, root);
    }
}

/// Whether `n`, anything below it or their opacity-mask art is a connector or a linked dimension.
pub(crate) fn holds_link(n: &Node) -> bool {
    let mut found = false;
    crate::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| {
        let extras = n.extras();
        found |= extras.connector.is_some() || extras.dimension.as_ref().is_some_and(|d| d.source.is_some());
    });
    found
}

/// Points the connectors and dimensions of the tree `new` at the objects they named in `old`, the
/// same tree before its nodes took new ids. The art of each opacity mask is a tree of its own, as it
/// is when it is copied ([`Document::reid`]), and so is the art of each placed document made a group
/// ([`shows_placed_art`]). A link to an object outside its tree stays as it is.
fn follow_links(old: &Node, new: &mut Arc<Node>) {
    let ids = new_ids([(old, &**new)]);
    follow_links_in(old, new, &ids, false);
}

/// The new ids of the nodes of `trees`, each tree before and after its nodes took new ids, by the
/// old ones, without the art of placed documents below them. An id that repeats names the first
/// object that has it.
fn new_ids<'a>(trees: impl IntoIterator<Item = (&'a Node, &'a Node)>) -> HashMap<NodeId, NodeId> {
    fn collect(was: &Node, is: &Node, ids: &mut HashMap<NodeId, NodeId>) {
        ids.entry(was.id).or_insert(is.id);
        if shows_placed_art(was) {
            return;
        }
        for (a, b) in was.children().into_iter().flatten().zip(is.children().into_iter().flatten()) {
            collect(a, b, ids);
        }
    }
    let mut ids = HashMap::new();
    for (was, is) in trees {
        collect(was, is, &mut ids);
    }
    ids
}

/// [`follow_links`] for the node `new` and those below it, with the new ids of the tree's nodes by
/// their old ones. `art_root` tells that the node is the root of a placed document's art
/// ([`shows_placed_art`]). Only the nodes on the way to a change are copied.
fn follow_links_in(old: &Node, new: &mut Arc<Node>, ids: &HashMap<NodeId, NodeId>, art_root: bool) {
    let renamed = |id: NodeId| ids.get(&id).copied().unwrap_or(id);
    let mut connector = new.extras().connector;
    for link in connector.iter_mut().flat_map(|c| [&mut c.start, &mut c.end]).flatten() {
        link.object = renamed(link.object);
    }
    let source = new.extras().dimension.as_ref().and_then(|d| d.source.as_ref()).and_then(|was| {
        let mut source = was.clone();
        source.map_nodes(renamed);
        (source != *was).then_some(source)
    });
    if connector != new.extras().connector {
        Arc::make_mut(new).extras_mut().connector = connector;
    }
    if source.is_some()
        && let Some(dimension) = Arc::make_mut(new).extras_if_any().and_then(|e| e.dimension.as_mut())
    {
        dimension.source = source;
    }
    if let (Some(was), Some(is)) = (&old.extras().mask, &new.extras().mask) {
        let mut art = Arc::clone(&is.art);
        follow_links(&was.art, &mut art);
        if !Arc::ptr_eq(&art, &is.art)
            && let Some(m) = Arc::make_mut(new).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
        }
    }
    let own_art = art_root || !shows_placed_art(old);
    for (i, was) in old.children().into_iter().flatten().enumerate() {
        let Some(is) = new.children().and_then(|c| c.get(i)) else { break };
        let mut child = Arc::clone(is);
        if own_art {
            follow_links_in(was, &mut child, ids, false);
        } else if holds_link(was) {
            // The root of the art has the id of the placed document, which can be the id of an
            // object of its file too: a link names the object.
            let art = was.children().into_iter().flatten().zip(is.children().into_iter().flatten());
            follow_links_in(was, &mut child, &new_ids(art.map(|(was, is)| (&**was, &**is))), true);
        }
        if !Arc::ptr_eq(&child, is)
            && let Some(slot) = Arc::make_mut(new).children_mut().and_then(|c| c.get_mut(i))
        {
            *slot = child;
        }
    }
}

/// Gives `new` and the nodes below it whose port frame is plain ([`Node::has_plain_port_frame`]) the frame of their
/// counterparts in `old`, the same tree before an edit, where that is plain too or absent. Nodes are paired by
/// position and id. Only the nodes on the way to a change are copied. Returns whether a frame changed.
fn put_back_plain_port_frames(old: &Arc<Node>, new: &mut Arc<Node>) -> bool {
    if Arc::ptr_eq(old, new) || old.id != new.id {
        return false;
    }
    let was = old.extras().port_frame;
    let mut changed = was != new.extras().port_frame && new.has_plain_port_frame() && (was.is_none() || old.has_plain_port_frame());
    if changed {
        Arc::make_mut(new).extras_mut().port_frame = was;
    }
    if let (Some(was), Some(is)) = (&old.extras().mask, &new.extras().mask) {
        let mut art = Arc::clone(&is.art);
        if put_back_plain_port_frames(&was.art, &mut art)
            && let Some(m) = Arc::make_mut(new).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
            changed = true;
        }
    }
    for (i, was) in old.children().into_iter().flatten().enumerate() {
        let Some(is) = new.children().and_then(|c| c.get(i)) else { break };
        let mut child = Arc::clone(is);
        if put_back_plain_port_frames(was, &mut child)
            && let Some(slot) = Arc::make_mut(new).children_mut().and_then(|c| c.get_mut(i))
        {
            *slot = child;
            changed = true;
        }
    }
    changed
}

/// The ids of the nodes of `trees`, as [`new_ids`] takes them.
fn tree_ids<'a>(trees: impl IntoIterator<Item = &'a Node>) -> HashSet<NodeId> {
    new_ids(trees.into_iter().map(|n| (n, n))).into_keys().collect()
}

/// Whether the art of a placed document in `n` ([`shows_placed_art`]) holds a connector or a linked
/// dimension.
fn holds_placed_link(n: &Node) -> bool {
    // `searched` has the mask art that was looked at outside the art of placed documents.
    fn holds(n: &Node, searched: &mut HashSet<*const Node>) -> bool {
        let placed = shows_placed_art(n);
        n.extras().mask.as_ref().is_some_and(|m| searched.insert(Arc::as_ptr(&m.art)) && holds(&m.art, searched))
            || n.children().into_iter().flatten().any(|c| if placed { holds_link(c) } else { holds(c, searched) })
    }
    holds(n, &mut HashSet::new())
}

/// The mask art that [`unlink_placed_below`] changed, by its address: as it was, which keeps the address
/// taken, and as it is now.
type UnlinkedMasks = HashMap<*const Node, (Arc<Node>, Arc<Node>)>;

/// [`unlink_placed_art`] for the art of each placed document in `n`. Objects that share the art of an
/// opacity mask still share it afterward.
fn unlink_placed_below(n: &mut Node, masks: &mut UnlinkedMasks) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && holds_placed_link(&m.art)
    {
        let was = m.art.clone();
        if let Some((_, now)) = masks.get(&Arc::as_ptr(&was)) {
            m.art = now.clone();
        } else {
            unlink_placed_below(Arc::make_mut(&mut m.art), masks);
            masks.insert(Arc::as_ptr(&was), (was, m.art.clone()));
        }
    }
    let placed = shows_placed_art(n);
    for c in n.children_mut().into_iter().flatten() {
        if placed {
            unlink_placed_art(Arc::make_mut(c));
        } else {
            unlink_placed_below(Arc::make_mut(c), masks);
        }
    }
}

/// Lets the connectors and dimensions in `art`, the art of a placed document, go of the objects of
/// its file that are not in the art: their ids can name other objects where the art is shown.
pub(crate) fn unlink_placed_art(art: &mut Node) {
    if !holds_link(art) {
        return;
    }
    // The root has the id of the placed document.
    let ids = tree_ids(art.children().into_iter().flatten().map(|c| &**c));
    unlink_outside(art, &ids, true);
}

/// Lets the connectors and dimensions of `n` and the nodes below it go of the objects that are not
/// in `ids`, those of their tree. The art of each opacity mask and of each placed document is a tree
/// of its own ([`follow_links`]); `art_root` tells that `n` is the root of the latter. A connector
/// that loses one of its two ends keeps its route, as a copy does.
fn unlink_outside(n: &mut Node, ids: &HashSet<NodeId>, art_root: bool) {
    if let Some(e) = n.extras_if_any() {
        if let Some(connector) = &mut e.connector {
            let bound = connector.start.is_some() && connector.end.is_some();
            for end in [&mut connector.start, &mut connector.end] {
                *end = end.filter(|link| ids.contains(&link.object));
            }
            let one_end = connector.start.is_some() != connector.end.is_some();
            connector.keep_copied_route = (connector.keep_copied_route || bound) && one_end;
        }
        if let Some(dimension) = &mut e.dimension
            && dimension.source.as_ref().is_some_and(|source| source.nodes().iter().any(|id| !ids.contains(id)))
        {
            dimension.source = None;
        }
        if let Some(m) = &mut e.mask {
            let ids = tree_ids([&*m.art]);
            unlink_outside(Arc::make_mut(&mut m.art), &ids, false);
        }
    }
    let placed = !art_root && shows_placed_art(n);
    for c in n.children_mut().into_iter().flatten() {
        if placed {
            unlink_placed_art(Arc::make_mut(c));
        } else {
            unlink_outside(Arc::make_mut(c), ids, false);
        }
    }
}

/// `art` to compare with other art whatever ids the objects of each have: its objects, those of
/// opacity-mask art included, are numbered by their place, and what names them by id follows
/// ([`renumber`]), so art still differs when, say, another child is the path of an Objects on Path
/// group. A link to an object outside `art` keeps the id it names. Blends take the matches they draw
/// with. The comparison leaves out type measurements (including inline graphic sizes), expanded
/// mesh session state, and Filled Lines tags that can be absent from the same drawn graph art.
pub fn comparable_art(art: &Node) -> Node {
    let mut art = art.clone();
    settle(&mut art);
    Arc::unwrap_or_clone(numbered_by_place(Arc::new(art)))
}

/// `art` with its objects, those of opacity-mask art included, numbered by their place, and with what names
/// them by id following ([`renumber`]).
pub fn numbered_by_place(mut art: Arc<Node>) -> Arc<Node> {
    // Above every id a document gives out, so that a link out of `art` never reads as one into it.
    let mut next = MAX_NEXT_ID;
    renumber(&mut art, &|_| true, &mut || take_id(&mut next));
    art
}

/// Ids for copies that stand beside the art they are copied from in art to compare. They are above those of any
/// document and of [`numbered_by_place`].
pub(crate) struct ComparedCopyIds(u64);

impl Default for ComparedCopyIds {
    fn default() -> Self {
        Self(2 * MAX_NEXT_ID)
    }
}

impl ComparedCopyIds {
    /// Gives the objects of `copy` ids of their own, and what names them by id in `copy` follows ([`renumber`]).
    /// Opacity masks stay as they are and shared.
    pub(crate) fn number(&mut self, copy: &mut Arc<Node>) {
        let mut masks = vec![];
        let empty = Arc::new(Node::group(NodeId(0), vec![]));
        replace_mask_art(copy, &mut |art| {
            masks.push(art);
            Arc::clone(&empty)
        });
        renumber(copy, &|_| true, &mut || take_id(&mut self.0));
        let mut masks = masks.into_iter();
        replace_mask_art(copy, &mut |empty| masks.next().unwrap_or(empty));
    }
}

/// Gives the blends of `n` and everything below it the matches they draw with, and drops what
/// [`comparable_art`] leaves out.
fn settle(n: &mut Node) {
    n.resolve_blend_matches();
    if let crate::NodeKind::Text(t) = &mut n.kind {
        t.cached_bounds = None;
        t.cached_baselines.clear();
        t.cached_ink = None;
        t.cached_fit = None;
        t.runs.iter_mut().filter_map(|r| r.inline.as_mut()).for_each(|a| a.bounds = None);
    }
    if let Some(e) = n.extras_if_any() {
        e.filled_line = None;
        e.mesh_ink_sources = None;
        e.mesh_grid = None;
        e.expanded_mesh_session = None;
        if let Some(m) = e.mask.as_mut() {
            settle(Arc::make_mut(&mut m.art));
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        settle(Arc::make_mut(c));
    }
}

/// [`renumber`] from `n` down, counting nodes from `*count`, without the connectors and dimensions;
/// only the nodes on the way to a change are copied. Each part below is renumbered through a second
/// handle, so a new pointer marks a change.
fn renumber_from(n: &mut Arc<Node>, fresh: &impl Fn(usize) -> bool, count: &mut usize, next: &mut impl FnMut() -> u64) {
    let own = fresh(*count);
    *count += 1;
    let mask = n.extras().mask.as_ref().and_then(|m| {
        let mut art = Arc::clone(&m.art);
        renumber_from(&mut art, fresh, count, next);
        (!Arc::ptr_eq(&art, &m.art)).then_some(art)
    });
    let mut slots = vec![];
    // Children's new ids by their old ones. An id another child keeps still names that child.
    let mut renamed = HashMap::new();
    let mut kept = HashSet::new();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let mut new = Arc::clone(c);
        renumber_from(&mut new, fresh, count, next);
        if new.id == c.id {
            kept.insert(c.id);
        } else {
            renamed.insert(c.id, new.id);
        }
        if !Arc::ptr_eq(&new, c) {
            slots.push((i, new));
        }
    }
    renamed.retain(|old, _| !kept.contains(old));
    if !own && mask.is_none() && slots.is_empty() {
        return;
    }
    let traced = n.trace_made().map(|made| (Arc::clone(n), made));
    let clip_paint = n.extras().clip_paint_bounds.is_some().then(|| Arc::clone(n));
    let node = Arc::make_mut(n);
    if own {
        node.id = NodeId(next());
    }
    if let (Some(art), Some(m)) = (mask, node.extras_if_any().and_then(|e| e.mask.as_mut())) {
        m.art = art;
    }
    node.remap_blend_child_ids(|node| {
        if let Some(children) = node.children_mut() {
            for (i, c) in slots {
                if let Some(slot) = children.get_mut(i) {
                    *slot = c;
                }
            }
        }
    });
    if !renamed.is_empty()
        && let Some(children) = node.children_mut()
    {
        crate::fitted_text::rename(children, &renamed);
    }
    if !renamed.is_empty()
        && let Some(on_path) = node.extras_if_any().and_then(|e| e.objects_on_path.as_mut())
    {
        on_path.rename(&renamed);
    }
    // Separated clipping paint can sit in a plain group below. A child comes before an object below
    // it that has the same id.
    if let Some(old) = clip_paint {
        let below = ids_below(&old, node);
        kept.extend(below.iter().filter(|(old, new)| old == new).map(|(old, _)| *old));
        for (old, new) in below.into_iter().filter(|(old, _)| !kept.contains(old)) {
            renamed.entry(old).or_insert(new);
        }
        if let Some(bounds) = node.extras_if_any().and_then(|e| e.clip_paint_bounds.as_mut()) {
            bounds.rename(&renamed);
        }
    }
    if let Some((old, made)) = traced {
        let below = ids_below(&old, node);
        node.set_trace_made(&crate::TraceMade::of(below.into_iter().filter(|(old, _)| made.contains(*old)).map(|(_, new)| new)));
    }
}

/// The ids of the nodes below `old`, each with the one it has in `new`, the same tree after its
/// nodes took new ids. Without the art of the placed documents in it ([`shows_placed_art`]), whose
/// ids are those of another file.
fn ids_below(old: &Node, new: &Node) -> Vec<(NodeId, NodeId)> {
    fn collect(old: &Node, new: &Node, ids: &mut Vec<(NodeId, NodeId)>) {
        for (was, is) in old.children().into_iter().flatten().zip(new.children().into_iter().flatten()) {
            ids.push((was.id, is.id));
            if !shows_placed_art(was) {
                collect(was, is, ids);
            }
        }
    }
    let mut ids = vec![];
    collect(old, new, &mut ids);
    ids
}

/// Fresh IDs for temporary copies of stored artwork.
pub struct CopiedArtIds {
    start: u64,
    next: u64,
    gaps: Option<GapIds>,
}

struct GapIds {
    next: u64,
    used: std::iter::Peekable<std::vec::IntoIter<u64>>,
}

fn each_stored_id<'a>(doc: &Document, unmounted: impl IntoIterator<Item = &'a Node>, mut see: impl FnMut(u64)) {
    doc.visit_stored(|n, _| see(n.id.0));
    doc.slices.iter().for_each(|slice| see(slice.id.0));
    doc.saved_guides.iter().filter_map(|guide| guide.id).for_each(|id| see(id.0));
    doc.assets.iter().for_each(|asset| see(asset.id));
    for root in unmounted {
        crate::swatches::walk_with_masks(root, &mut |node| see(node.id.0));
    }
}

fn copy_size(roots: &[Arc<Node>]) -> u64 {
    let mut count = 0u64;
    for root in roots {
        crate::swatches::walk_with_masks(root, &mut |_| count = count.saturating_add(1));
    }
    count
}

fn number_copies(roots: &mut [Arc<Node>], mut next: impl FnMut() -> u64) {
    for root in roots {
        renumber(root, &|_| true, &mut next);
    }
}

impl CopiedArtIds {
    /// Start above the stored IDs in `doc` and the IDs in the supplied unmounted art.
    pub fn new<'a>(doc: &Document, unmounted: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut max = 0;
        each_stored_id(doc, unmounted, |id| {
            if id < MAX_NEXT_ID {
                max = max.max(id);
            }
        });
        let start = doc.peek_next_id().min(MAX_NEXT_ID).max(max + 1);
        Self { start, next: start, gaps: None }
    }

    /// Number all the private trees, including masks and internal references. Returns false
    /// without changing any tree or spending IDs if the entire batch will not fit.
    pub fn number(&mut self, roots: &mut [Arc<Node>]) -> bool {
        if copy_size(roots) > MAX_NEXT_ID - self.next {
            return false;
        }
        number_copies(roots, || take_id(&mut self.next));
        true
    }

    /// For a temporary document only, fall back to unused IDs below the original counter.
    /// Pass the same original document and unmounted art used to construct this allocator.
    pub fn number_with_gaps<'a>(&mut self, roots: &mut [Arc<Node>], doc: &Document, unmounted: impl IntoIterator<Item = &'a Node>) -> bool {
        if self.number(roots) {
            return true;
        }
        let gaps = self.gaps.get_or_insert_with(|| {
            let mut used = Vec::new();
            each_stored_id(doc, unmounted, |id| {
                if id > 0 && id < self.start {
                    used.push(id);
                }
            });
            used.sort_unstable();
            used.dedup();
            GapIds { next: 1, used: used.into_iter().peekable() }
        });
        if copy_size(roots) > self.start - gaps.next - gaps.used.len() as u64 {
            return false;
        }
        number_copies(roots, || {
            while gaps.used.next_if_eq(&gaps.next).is_some() {
                gaps.next += 1;
            }
            take_id(&mut gaps.next)
        });
        true
    }

    /// Reserve the allotted IDs in `doc`.
    pub fn finish(self, doc: &mut Document) {
        doc.raise_next_id(self.next);
    }
}

fn take_id(next: &mut u64) -> u64 {
    let id = *next;
    *next += 1;
    id
}

/// The groups of stored objects that [`Document::renumber_stored_duplicates`] goes through, in this
/// order: an object of an earlier group keeps an id that one of a later group has too.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rank {
    /// Objects that keep their ids whatever they are.
    Taken,
    Layers,
    OutsideLayers,
    PlacedInLayers,
    PlacedOutsideLayers,
}

/// A stored object to renumber or not: the index of its root and its place there in [`visit`] order.
struct Ranked<'a> {
    rank: Rank,
    root: usize,
    at: usize,
    id: NodeId,
    /// Whether it is the document's own. The art of placed documents and mounted art are not.
    own: bool,
    /// Whether it is in the art of an opacity mask.
    in_mask: bool,
    node: &'a Node,
}

impl Ranked<'_> {
    /// Whether it is at one of the places `fresh` has for each root.
    fn is_in(&self, fresh: &[HashSet<usize>]) -> bool {
        fresh.get(self.root).is_some_and(|places| places.contains(&self.at))
    }
}

/// Symbol Set Densities by the root of the set and its place there in [`visit`] order.
type PlacedDensities = HashMap<(usize, usize), serde_json::Value>;

/// The places in [`visit`] order, by the index of their root, of the document's own objects in opacity masks that
/// take random shares by their ids ([`takes_own_shares`]) and are at one of the places `fresh` has for each root.
fn random_in_masks(stored: &[Ranked<'_>], fresh: &[HashSet<usize>]) -> HashMap<usize, HashSet<usize>> {
    let mut random: HashMap<usize, HashSet<usize>> = HashMap::new();
    for s in stored.iter().filter(|s| s.own && s.in_mask && s.id.0 != 0 && s.is_in(fresh) && takes_own_shares(s.node)) {
        random.entry(s.root).or_default().insert(s.at);
    }
    random
}

/// [`settle_own`] for the objects from `root` down at `places` in [`visit`] order. What a repeat copies stays as it
/// is, since the copies take their shares by the id 0. So do the keys of a blend with random effects, since the
/// steps made from them do too.
fn settle_all_but_sources(root: &mut Arc<Node>, places: &HashSet<usize>) {
    let mut picked = Picked::default();
    picked.add(root, &|at, _| places.contains(&at), Seed::Own);
    if !picked.random.is_empty() {
        settle_places(root, &picked.random, &mut 0);
    }
}

/// The objects of a tree that are to get new ids.
#[derive(Default)]
struct Picked {
    /// Their places in [`visit`] order.
    places: HashSet<usize>,
    /// Their ids, in that order.
    ids: Vec<NodeId>,
    /// The places of those that take random shares by their ids ([`takes_own_shares`]).
    random: HashSet<usize>,
    /// How many objects were looked at.
    seen: usize,
}

/// The id that an object takes its random shares by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seed {
    /// Its own.
    Own,
    /// 0, as in every copy that a repeat makes, whatever the id of the object it copies.
    Zero,
    /// Its own as a key of a blend, and 0 in the steps made from it.
    Both,
}

impl Picked {
    /// Pick borrowed objects in `n` whose ids can change without changing how they draw. `borrowed` gets the
    /// place and the id of each object. Objects with [`Seed::Both`] keep their ids.
    fn add(&mut self, n: &Node, borrowed: &impl Fn(usize, NodeId) -> bool, seed: Seed) {
        if seed != Seed::Both && borrowed(self.seen, n.id) {
            self.places.insert(self.seen);
            self.ids.push(n.id);
            if seed == Seed::Own && takes_own_shares(n) {
                self.random.insert(self.seen);
            }
        }
        self.seen += 1;
        if let Some(m) = &n.extras().mask {
            self.add(&m.art, borrowed, seed);
        }
        let seed = match n.kind {
            NodeKind::Repeat(_) if seed == Seed::Own => Seed::Zero,
            _ if seed == Seed::Own && blends_random(n) => Seed::Both,
            _ => seed,
        };
        for c in n.children().into_iter().flatten() {
            self.add(c, borrowed, seed);
        }
    }
}

/// Whether `n`, an object in it or one in their opacity masks takes random shares by its own id
/// ([`takes_own_shares`]). What a repeat copies takes them by the id 0.
fn holds_random(n: &Node) -> bool {
    takes_own_shares(n)
        || n.extras().mask.as_ref().is_some_and(|m| holds_random(&m.art))
        || !matches!(n.kind, NodeKind::Repeat(_)) && n.children().into_iter().flatten().any(|c| holds_random(c))
}

/// Whether `n` is a blend whose keys hold an object that takes random shares.
fn blends_random(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. }) && n.children().into_iter().flatten().any(|key| holds_random(key))
}

fn has_borrowed_random_keys(n: &Node, borrowed: &impl Fn(NodeId) -> bool) -> bool {
    blends_random(n)
        && n.children().into_iter().flatten().any(|key| {
            let mut found = false;
            crate::swatches::walk_with_masks_once(key, &mut HashSet::new(), &mut |n| found = found || borrowed(n.id));
            found
        })
}

impl Node {
    /// Whether this tree, including opacity masks, has a blend with borrowed random keys.
    /// Blends inside the sources of a repeat stay live.
    pub fn holds_random_blend(&self, borrowed: &impl Fn(NodeId) -> bool) -> bool {
        has_borrowed_random_keys(self, borrowed)
            || self.extras().mask.as_ref().is_some_and(|m| m.art.holds_random_blend(borrowed))
            || !matches!(self.kind, NodeKind::Repeat(_)) && self.children().into_iter().flatten().any(|c| c.holds_random_blend(borrowed))
    }

    /// Replace blends with borrowed random keys by groups of their keys and steps. All conversions
    /// share one [`crate::live::MAX_GENERATED`] allowance. Returns false if a blend is refused.
    pub fn group_random_blends(&mut self, borrowed: &impl Fn(NodeId) -> bool) -> bool {
        let left = std::cell::Cell::new(crate::live::MAX_GENERATED);
        let charge = |count: usize| left.get().checked_sub(count).map(|rest| left.set(rest)).is_some();
        group_random_blends(self, borrowed, &charge)
    }
}

/// Convert matching blends until one is refused. The caller can discard any partial conversion.
fn group_random_blends(n: &mut Node, borrowed: &impl Fn(NodeId) -> bool, charge: &dyn Fn(usize) -> bool) -> bool {
    if has_borrowed_random_keys(n, borrowed) {
        let Some(group) = crate::live::blend_as_group(n, charge) else { return false };
        *n = group;
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && m.art.holds_random_blend(borrowed)
        && !group_random_blends(Arc::make_mut(&mut m.art), borrowed, charge)
    {
        return false;
    }
    matches!(n.kind, NodeKind::Repeat(_))
        || n.children_mut().into_iter().flatten().all(|c| !c.holds_random_blend(borrowed) || group_random_blends(Arc::make_mut(c), borrowed, charge))
}

/// [`settle_own`] for the nodes from `n` down at `places` in [`visit`] order, counted from `*at`. Only
/// the nodes on the way to one of them are copied, as in [`renumber_from`].
fn settle_places(n: &mut Arc<Node>, places: &HashSet<usize>, at: &mut usize) {
    let own = places.contains(at);
    *at += 1;
    let mask = n.extras().mask.as_ref().and_then(|m| {
        let mut art = Arc::clone(&m.art);
        settle_places(&mut art, places, at);
        (!Arc::ptr_eq(&art, &m.art)).then_some(art)
    });
    let mut slots = vec![];
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let mut new = Arc::clone(c);
        settle_places(&mut new, places, at);
        if !Arc::ptr_eq(&new, c) {
            slots.push((i, new));
        }
    }
    if !own && mask.is_none() && slots.is_empty() {
        return;
    }
    let node = Arc::make_mut(n);
    if own {
        settle_own(node);
    }
    if let (Some(art), Some(m)) = (mask, node.extras_if_any().and_then(|e| e.mask.as_mut())) {
        m.art = art;
    }
    for (i, new) in slots {
        if let Some(slot) = node.children_mut().and_then(|c| c.get_mut(i)) {
            *slot = new;
        }
    }
}

impl Document {
    /// Whether edits that began with `start` have come back to it in this document. A path or compound path that a
    /// transform and its inverse put back can have gained a port frame along its bounding box
    /// ([`crate::NodeExtras::port_frame`]), which leaves its connector ports where they were. Such a frame is not a
    /// difference on an object that had none in `start`, nor is its rounding on one that had it. Any other frame is
    /// compared as it is.
    pub fn is_back_at(&self, start: &Document) -> bool {
        if self == start {
            return true;
        }
        // The document is copied only when the frames put its art back: a copy takes the lock of every image.
        let mut put_back = vec![];
        for (i, (is, was)) in self.art_roots().zip(start.art_roots()).enumerate() {
            let mut art = Arc::clone(is);
            if put_back_plain_port_frames(was, &mut art) {
                if art != *was {
                    return false;
                }
                put_back.push((i, art));
            }
        }
        if put_back.is_empty() {
            return false;
        }
        let mut now = self.clone();
        let mut put_back = put_back.into_iter().peekable();
        for (i, root) in now.art_roots_mut().enumerate() {
            if let Some((_, art)) = put_back.next_if(|(at, _)| *at == i) {
                *root = art;
            }
        }
        now == *start
    }

    /// The roots of the art kept outside the layers, each with its [`StoredRoot`].
    fn definition_roots(&self) -> impl Iterator<Item = (&Arc<Node>, StoredRoot)> {
        let symbols = self.symbols.iter().enumerate().map(|(i, s)| (&s.art, StoredRoot::Symbol(i)));
        let designs = self.graph_designs.iter().enumerate().map(|(i, g)| (&g.art, StoredRoot::GraphDesign(i)));
        let patterns = self
            .patterns
            .iter()
            .enumerate()
            .flat_map(|(p, def)| def.art.iter().enumerate().map(move |(a, n)| (n, StoredRoot::Pattern { pattern: p, art: a })));
        let mounted = self.mounted_art.iter().enumerate().map(|(i, (n, _))| (n, StoredRoot::Mounted(i)));
        symbols.chain(designs).chain(patterns).chain(mounted)
    }

    /// Every root of stored art: the layers, then the art of symbols, graph designs and patterns,
    /// then [`Document::mounted_art`].
    fn stored_roots(&self) -> impl Iterator<Item = (&Arc<Node>, StoredRoot)> {
        self.layers.iter().enumerate().map(|(i, l)| (l, StoredRoot::Layer(i))).chain(self.definition_roots())
    }

    /// The root `root` names, to change.
    fn stored_root_mut(&mut self, root: StoredRoot) -> Option<&mut Arc<Node>> {
        match root {
            StoredRoot::Layer(i) => self.layers.get_mut(i),
            StoredRoot::Symbol(i) => self.symbols.get_mut(i).map(|s| &mut s.art),
            StoredRoot::GraphDesign(i) => self.graph_designs.get_mut(i).map(|g| &mut g.art),
            StoredRoot::Pattern { pattern, art } => self.patterns.get_mut(pattern)?.art.get_mut(art),
            StoredRoot::Mounted(i) => self.mounted_art.get_mut(i).map(|(n, _)| n),
        }
    }

    /// Visit every stored object with its place: the layer tree with the opacity-mask art of its
    /// objects, then the art of symbols, graph designs and pattern swatches (their definitions,
    /// once each, never the copies instances and tiles draw), then [`Document::mounted_art`].
    pub fn visit_stored<'a>(&'a self, mut f: impl FnMut(&'a Node, StoredPlace)) {
        self.visit_stored_arcs(|n, place| f(n, place));
    }

    /// [`Self::visit_stored`] with each object's shared handle, which keeps its identity from one
    /// look to the next while the object is unchanged (for caches such as thumbnails).
    pub fn visit_stored_arcs<'a>(&'a self, mut f: impl FnMut(&'a Arc<Node>, StoredPlace)) {
        for (root, r) in self.stored_roots() {
            visit(root, StoredPlace { root: r, mask_of: None }, &mut f);
        }
    }

    /// Visit stored objects that pass `include` along with all their ancestors, in stored-art order.
    /// The predicate receives the mask at a mask root, and a flag at a symbol definition root.
    pub fn visit_stored_where<'a>(&'a self, include: impl Fn(&Node, Option<&OpacityMask>, bool) -> bool, mut f: impl FnMut(&'a Node, StoredPlace)) {
        for (root, r) in self.stored_roots() {
            let place = StoredPlace { root: r, mask_of: None };
            visit_where(root, place, None, matches!(r, StoredRoot::Symbol(_)), &include, &mut |n, place| f(n, place));
        }
    }

    /// Is the art at `root` a symbol variant's ([`Document::variant_base`])? It is worked out from
    /// its base symbol's art, so its objects are drawn but never listed or changed by their ids.
    pub fn is_variant_art(&self, root: StoredRoot) -> bool {
        matches!(root, StoredRoot::Symbol(i) if self.symbols.get(i).is_some_and(|s| self.variant_base(&s.name).is_some()))
    }

    /// Where object `id` is stored: the root, and the steps from it. The art of symbol variants is
    /// passed over ([`Self::is_variant_art`]).
    fn stored_path(&self, id: NodeId) -> Option<(StoredPlace, Vec<Step>)> {
        if let Some(path) = self.index_path(id) {
            let (first, rest) = path.split_first()?;
            return Some((StoredPlace { root: StoredRoot::Layer(*first), mask_of: None }, rest.iter().map(|i| Step::Child(*i)).collect()));
        }
        // Not in the layer tree: in mask art (in the layers too) or in a definition's art.
        let variants = VariantLookup::default();
        let mut searched = HashSet::new();
        for (root, r) in self.stored_roots().filter(|(_, r)| !variants.is_variant_art(self, *r)) {
            let (mut steps, mut mask_of) = (vec![], None);
            if find(root, id, &mut steps, &mut mask_of, &mut searched) {
                return Some((StoredPlace { root: r, mask_of }, steps));
            }
        }
        None
    }

    /// How deep stored object `id` ([`Self::stored_node`]) is nested: 1 for a layer or the art of a
    /// symbol, graph design or pattern, and one more in each container or opacity mask, as the cap
    /// on nesting counts it ([`crate::MAX_DEPTH`]).
    pub fn stored_depth(&self, id: NodeId) -> Option<usize> {
        self.stored_path(id).map(|(_, steps)| steps.len() + 1)
    }

    /// The envelopes around the stored objects `ids` that are not in the layer tree, in the mask or definition
    /// art that holds each object, with their depths there. Those in the objects `ids` are left out.
    pub(crate) fn stored_envelopes_around(&self, mut ids: HashSet<NodeId>) -> Vec<(usize, &Arc<Node>)> {
        let mut out = vec![];
        let mut searched = HashSet::new();
        let variants = VariantLookup::default();
        for (root, r) in self.stored_roots() {
            if ids.is_empty() {
                break;
            }
            if !variants.is_variant_art(self, r) {
                add_envelopes_around(root, 0, &mut ids, &mut searched, &mut vec![], &mut out);
            }
        }
        out
    }

    /// Stored object `id` (see [`Self::visit_stored`]) with its place: one in the layer tree as
    /// [`Self::node`] finds it, else the first in visiting order. The objects of a symbol variant's art
    /// are not found ([`Self::is_variant_art`]).
    pub fn stored_node(&self, id: NodeId) -> Option<(&Arc<Node>, StoredPlace)> {
        let (place, steps) = self.stored_path(id)?;
        let root = self.stored_roots().find(|(_, r)| *r == place.root)?.0;
        Some((at(root, &steps)?, place))
    }

    /// [`Self::stored_node`] to change; the nodes on the way are copied when shared. An object in an opacity mask
    /// that several objects have changes for the first of them only: [`Self::change_stored`] changes it for all.
    pub fn stored_node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let (place, steps) = self.stored_path(id)?;
        at_mut(self.stored_root_mut(place.root)?, &steps)
    }

    /// Run `change` on stored object `id` ([`Self::stored_node`]). Objects that have it in an opacity mask they
    /// share each get the changed one, and go on sharing the mask. An object with the same id in another mask stays
    /// as it is: the masks of two objects that shared one have the same ids after one of the two moved
    /// ([`Self::make_ids_unique`]). Returns whether the object was found.
    pub fn change_stored(&mut self, id: NodeId, change: impl FnOnce(&mut Node)) -> bool {
        let Some((place, steps)) = self.stored_path(id) else { return false };
        let Some(root) = self.stored_root_mut(place.root) else { return false };
        let Some(mask) = steps.iter().rposition(|step| *step == Step::Mask) else {
            let Some(n) = at_mut(root, &steps) else { return false };
            change(n);
            return true;
        };
        let (to_art, in_art) = steps.split_at(mask + 1);
        let Some(art) = at(root, to_art).cloned() else { return false };
        let mut changed = Arc::clone(&art);
        let Some(n) = at_mut(&mut changed, in_art) else { return false };
        change(n);
        let mut masks = ChangedMasks::default();
        masks.changed(&art, |_, _| Some(changed));
        for r in self.roots_with_ids() {
            if let Some(root) = self.stored_root_mut(r)
                && let Some(new) = with_changed_masks(root, &mut masks)
            {
                *root = new;
            }
        }
        true
    }

    /// The roots of stored art whose objects are found by their ids: all but the art of symbol variants
    /// ([`Self::is_variant_art`]).
    fn roots_with_ids(&self) -> Vec<StoredRoot> {
        let variants = VariantLookup::default();
        self.stored_roots().map(|(_, r)| r).filter(|r| !variants.is_variant_art(self, *r)).collect()
    }

    /// Makes each of `ids` name one stored object. When objects that shared an opacity mask move apart, their masks
    /// keep the same ids. A repeated object with one of `ids` gets a new id, and a symbol set keeps its Symbol Set
    /// Density. Objects that share a mask go on sharing it. An object whose own random Transform effects take their
    /// values from its id keeps the id. The objects of a mask also keep their ids when the document has too few ids
    /// left. Returns `ids` with the new ids, and whether one of them still names several objects.
    pub fn make_ids_unique(&mut self, ids: &[NodeId]) -> (Vec<NodeId>, bool) {
        let wanted: HashSet<NodeId> = ids.iter().copied().filter(|id| self.node(*id).is_none()).collect();
        if wanted.is_empty() {
            return (ids.to_vec(), false);
        }
        let mut repeated = RepeatedIds { wanted, seen: HashSet::new(), ids: ids.to_vec(), left: false };
        let mut masks = ChangedMasks::default();
        for r in self.roots_with_ids() {
            let Some(root) = self.stored_root_mut(r).cloned() else { continue };
            let new = map_masks(&root, &mut masks, &mut |art, masks| self.with_unique_ids(art, &mut repeated, masks));
            if let (Some(new), Some(slot)) = (new, self.stored_root_mut(r)) {
                *slot = new;
            }
        }
        (repeated.ids, repeated.left)
    }

    /// The art `art` of an opacity mask for [`Self::make_ids_unique`], with new ids for the objects in it and in its
    /// own masks that repeat one of the ids. `None` when nothing changes.
    fn with_unique_ids(&mut self, art: &Arc<Node>, repeated: &mut RepeatedIds, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
        // The places of the objects that get a new id, in the order of `renumber`, where a mask takes one place.
        let (mut places, mut at) = (HashSet::new(), 0);
        art.walk(&mut |n| {
            if repeated.wanted.contains(&n.id) && !repeated.seen.insert(n.id) {
                if takes_own_shares(n) {
                    repeated.left = true;
                } else {
                    places.insert(at);
                }
            }
            at += 1 + usize::from(n.extras().mask.is_some());
        });
        let new = map_masks(art, masks, &mut |art, masks| self.with_unique_ids(art, repeated, masks));
        if places.is_empty() {
            return new;
        }
        let mut next = self.peek_next_id();
        if next.saturating_add(places.len() as u64) > MAX_NEXT_ID {
            repeated.left = true;
            return new;
        }
        let new = new.unwrap_or_else(|| Arc::clone(art));
        let densities = self.set_densities_in([&*new]);
        // The masks in `new` have their ids already. An empty group stands in for each of them here, so that
        // `renumber` looks at one object for a mask.
        let mut done = HashMap::new();
        let bare = map_masks(&new, &mut ChangedMasks::default(), &mut |art, _| {
            let stand_in = Arc::new(Node::group(NodeId(0), vec![]));
            done.insert(Arc::as_ptr(&stand_in), Arc::clone(art));
            Some(stand_in)
        });
        let mut renumbered = bare.unwrap_or_else(|| Arc::clone(&new));
        renumber(&mut renumbered, &|at| places.contains(&at), &mut || take_id(&mut next));
        self.raise_next_id(next);
        let whole = map_masks(&renumbered, &mut ChangedMasks::default(), &mut |art, _| done.get(&Arc::as_ptr(art)).cloned());
        let renumbered = whole.unwrap_or(renumbered);
        let mut was = vec![];
        new.walk(&mut |n| was.push(n.id));
        let mut was = was.into_iter();
        let mut moved = BTreeMap::new();
        renumbered.walk(&mut |n| {
            if let Some(old) = was.next()
                && old != n.id
            {
                repeated.ids.push(n.id);
                moved.extend(densities.get(&old).map(|density| (n.id, density.clone())));
            }
        });
        self.add_set_densities(moved);
        Some(renumbered)
    }

    /// Whether stored object `id` ([`Self::stored_node`]) is the clipping path of a clip group or
    /// clipping layer, or in one. The art that a clip group in a clipping path clips is not.
    pub fn stored_in_clipping_path(&self, id: NodeId) -> bool {
        let Some((place, steps)) = self.stored_path(id) else { return false };
        let Some((mut n, _)) = self.stored_roots().find(|(_, r)| *r == place.root) else { return false };
        let mut clips = false;
        for step in &steps {
            clips = match step {
                Step::Mask => false,
                Step::Child(i) if n.clips() => n.clipping_path_index() == Some(*i),
                Step::Child(_) => clips,
            };
            let Some(next) = at(n, std::slice::from_ref(step)) else { return false };
            n = next;
        }
        clips
    }

    /// Whether each root of stored art, in the order of the layers and then of the art of symbols,
    /// graph designs and patterns and of [`Document::mounted_art`], may be drawn in a knockout group.
    /// Instances of one symbol can be inside and outside such a group, so a symbol's art may be, and
    /// so may a graph design's and mounted art. A pattern's tile is a picture of its own.
    pub(crate) fn roots_in_knockout_groups(&self) -> Vec<bool> {
        let on_page = self.layers_in_knockout_page();
        self.stored_roots().map(|(_, root)| self.root_in_knockout_group(root, &on_page)).collect()
    }

    /// `on_page` tells whether a layer is in a knockout page ([`Self::layers_in_knockout_page`]).
    fn root_in_knockout_group(&self, root: StoredRoot, on_page: &impl Fn(NodeId) -> bool) -> bool {
        match root {
            StoredRoot::Layer(i) => self.layers.get(i).is_some_and(|l| on_page(l.id)),
            StoredRoot::Symbol(_) | StoredRoot::GraphDesign(_) | StoredRoot::Mounted(_) => true,
            StoredRoot::Pattern { .. } => false,
        }
    }

    /// Whether stored object `id` ([`Self::stored_node`]) may be drawn where the objects around it
    /// knock each other out ([`Node::members_knock_out`]): in the layers as the canvas draws it, and
    /// in the art of a symbol, a graph design or [`Document::mounted_art`] as if an instance were in a
    /// knockout group. Opacity-mask art takes no part in a knockout group around its object.
    pub fn stored_in_knockout_group(&self, id: NodeId) -> bool {
        let Some((place, steps)) = self.stored_path(id) else { return false };
        let Some((mut n, root)) = self.stored_roots().find(|(_, r)| *r == place.root) else { return false };
        let mut enclosing = self.root_in_knockout_group(root, &self.layers_in_knockout_page());
        for step in &steps {
            enclosing = match step {
                Step::Mask => false,
                Step::Child(_) => n.members_knock_out(enclosing),
            };
            let Some(next) = at(n, std::slice::from_ref(step)) else { return false };
            n = next;
        }
        enclosing
    }

    /// The objects around stored object `id` ([`Self::stored_node`]) in its art, outermost first. For one
    /// in opacity-mask art, those in the mask art alone.
    pub fn stored_ancestors(&self, id: NodeId) -> Vec<&Node> {
        let mut around: Vec<&Node> = vec![];
        let Some((place, steps)) = self.stored_path(id) else { return around };
        let Some((mut n, _)) = self.stored_roots().find(|(_, r)| *r == place.root) else { return around };
        for step in &steps {
            match step {
                Step::Mask => around.clear(),
                Step::Child(_) => around.push(n),
            }
            let Some(next) = at(n, std::slice::from_ref(step)) else { break };
            n = next;
        }
        around
    }

    /// Gives the stored objects whose id is 0 or already taken by an object before them a new id, so
    /// every stored object can be named by its id. The layer tree's objects come first, then those
    /// outside it (in opacity-mask art and in the art of symbols, graph designs and patterns), whose
    /// ids past the id range are new too, and the art of placed documents ([`shows_placed_art`], and
    /// the symbols and patterns that a save for an older version named for one) comes after the
    /// document's own objects. Before that, connectors and dimensions in the art of
    /// placed documents let go of objects outside it ([`unlink_placed_art`]). Returns how many
    /// objects got a new id; the id counter then stands above them.
    ///
    /// With `keep_random`, the document's own objects in opacity masks keep the values that their random Transform
    /// effects take by their old ids ([`random_in_masks`]).
    pub(crate) fn renumber_stored_duplicates(&mut self, keep_random: bool) -> usize {
        let linked: Vec<StoredRoot> = self.stored_roots().filter(|(n, _)| holds_placed_link(n)).map(|(_, r)| r).collect();
        let mut masks = UnlinkedMasks::new();
        for r in linked {
            if let Some(root) = self.stored_root_mut(r) {
                unlink_placed_below(Arc::make_mut(root), &mut masks);
            }
        }
        let placed = |d: &Self, root| match root {
            StoredRoot::Symbol(i) => d.symbols.get(i).is_some_and(|s| s.name.starts_with(RESOURCE_PREFIX)),
            StoredRoot::Pattern { pattern, .. } => d.patterns.get(pattern).is_some_and(|p| p.name.starts_with(RESOURCE_PREFIX)),
            StoredRoot::Layer(_) | StoredRoot::GraphDesign(_) | StoredRoot::Mounted(_) => false,
        };
        self.renumber_duplicates_in(placed, |_, _| true, keep_random)
    }

    /// Give borrowed objects in `art`, including opacity masks, new IDs without changing the tree's shape.
    /// ID references follow the renamed objects, and connectors and dimensions resolve repeated IDs by
    /// scope ([`Self::with_links_kept`]). Random Transform effects keep the values they draw with under
    /// their old IDs. Repeat sources keep their random effects because copies use ID 0. The key trees
    /// of blends with random effects keep their IDs because keys and steps use different seeds.
    /// If there are too few IDs available, all objects keep their IDs. Returns the old and new IDs
    /// of renamed objects in [`crate::swatches::walk_with_masks`] order.
    pub fn renumber_borrowed(&mut self, art: &mut Node, borrowed: impl Fn(NodeId) -> bool) -> Vec<(NodeId, NodeId)> {
        let mut picked = Picked::default();
        picked.add(art, &|_, id| borrowed(id), Seed::Own);
        let Picked { places, ids, random, .. } = picked;
        let mut next = self.peek_next_id();
        if places.is_empty() || next.saturating_add(places.len() as u64) > MAX_NEXT_ID {
            return vec![];
        }
        self.with_links_kept(art, |_, art| {
            let mut root = Arc::new(art.clone());
            if !random.is_empty() {
                settle_places(&mut root, &random, &mut 0);
            }
            renumber(&mut root, &|at| places.contains(&at), &mut || take_id(&mut next));
            *art = Arc::unwrap_or_clone(root);
        });
        self.raise_next_id(next);
        let (mut old, mut at) = (ids.into_iter(), 0);
        let mut renamed = vec![];
        crate::swatches::walk_with_masks(art, &mut |n| {
            if places.contains(&at)
                && let Some(old) = old.next()
            {
                renamed.push((old, n.id));
            }
            at += 1;
        });
        renamed
    }

    /// Raises the id counter above the ids of the stored objects, then gives the art of placed
    /// documents new ids as [`Self::renumber_stored_duplicates`] does. The document's own objects
    /// keep theirs. The symbols and patterns that [`Self::with_placed_art`] added and the graph
    /// designs from `own_designs` on belong to placed documents.
    pub(crate) fn renumber_placed_duplicates(&mut self, own_designs: usize) -> usize {
        let mut max = 0;
        each_stored_id(self, [], |id| {
            if id < MAX_NEXT_ID {
                max = max.max(id);
            }
        });
        self.raise_next_id(max.saturating_add(1));
        let placed = |d: &Self, root| match root {
            StoredRoot::Symbol(i) => d.symbols.get(i).is_some_and(|s| d.mounted_symbol(&s.name)),
            StoredRoot::Pattern { pattern, .. } => d.patterns.get(pattern).is_some_and(|p| d.mounted_pattern(&p.name)),
            StoredRoot::GraphDesign(i) => i >= own_designs,
            StoredRoot::Layer(_) | StoredRoot::Mounted(_) => false,
        };
        self.renumber_duplicates_in(placed, |_, placed| placed, false)
    }

    /// Raises the id counter above the ids of [`Document::mounted_art`]'s objects, then gives those
    /// objects whose id is 0, past the id range, or already taken by an object visited before them
    /// (every other stored object first) a new id, as [`Self::renumber_stored_duplicates`] gives
    /// them. Returns how many changed.
    pub fn number_mounted_art(&mut self) -> usize {
        let mut max = 0;
        for (i, (root, _)) in self.mounted_art.iter().enumerate() {
            visit(root, StoredPlace { root: StoredRoot::Mounted(i), mask_of: None }, &mut |n, _| {
                if n.id.0 < MAX_NEXT_ID {
                    max = max.max(n.id.0);
                }
            });
        }
        self.raise_next_id(max.saturating_add(1));
        self.renumber_duplicates_in(|_, _| false, |r, _| matches!(r, StoredRoot::Mounted(_)), false)
    }

    /// [`Self::renumber_stored_duplicates`] for the objects `pick` holds for only, given their root
    /// and whether they are art of a placed document; the others still count as taken. All the art
    /// of a root that `placed_root` holds for came with a placed document.
    fn renumber_duplicates_in(
        &mut self,
        placed_root: impl Fn(&Self, StoredRoot) -> bool,
        pick: impl Fn(StoredRoot, bool) -> bool,
        keep_random: bool,
    ) -> usize {
        #[cfg(test)]
        tests::REPAIR_LAYER_VISITS.with(|n| n.set(0));
        let mut stored = vec![];
        let mut roots = vec![];
        for (index, (root, r)) in self.stored_roots().enumerate() {
            roots.push(r);
            let mut at = 0;
            visit_with_placed(root, StoredPlace { root: r, mask_of: None }, placed_root(self, r), &mut |n, place, placed| {
                #[cfg(test)]
                if place.in_layers() {
                    tests::REPAIR_LAYER_VISITS.with(|n| n.set(n.get() + 1));
                }
                let rank = match (pick(r, placed), placed, place.in_layers()) {
                    (false, ..) => Rank::Taken,
                    (true, false, true) => Rank::Layers,
                    (true, false, false) => Rank::OutsideLayers,
                    (true, true, true) => Rank::PlacedInLayers,
                    (true, true, false) => Rank::PlacedOutsideLayers,
                };
                let own = !placed && !matches!(r, StoredRoot::Mounted(_));
                stored.push(Ranked { rank, root: index, at, id: n.id, own, in_mask: place.mask_of.is_some(), node: n });
                at += 1;
            });
        }
        let mut seen: HashSet<NodeId> = stored.iter().filter(|s| s.rank == Rank::Taken).map(|s| s.id).collect();
        // Per root, the visiting indices of the nodes that take a new id.
        let mut fresh: Vec<HashSet<usize>> = vec![HashSet::new(); roots.len()];
        for rank in [Rank::Layers, Rank::OutsideLayers, Rank::PlacedInLayers, Rank::PlacedOutsideLayers] {
            let past_range = matches!(rank, Rank::OutsideLayers | Rank::PlacedOutsideLayers);
            for s in stored.iter().filter(|s| s.rank == rank) {
                if (s.id.0 == 0 || past_range && s.id.0 >= MAX_NEXT_ID || !seen.insert(s.id))
                    && let Some(here) = fresh.get_mut(s.root)
                {
                    here.insert(s.at);
                }
            }
            if rank == Rank::Layers {
                seen.extend(self.slices.iter().map(|s| s.id));
                // These become nodes of the layers again ([`Document::guides_into_nodes`]).
                seen.extend(self.saved_guides.iter().filter_map(|g| g.id));
            }
        }
        let total: usize = fresh.iter().map(HashSet::len).sum();
        if total == 0 {
            return 0;
        }
        // No id left to give: the objects keep theirs rather than share one given out later.
        if self.peek_next_id().saturating_add(total as u64) > MAX_NEXT_ID {
            return 0;
        }
        let densities = self.densities_to_move(&stored, &fresh);
        let random = if keep_random { random_in_masks(&stored, &fresh) } else { HashMap::new() };
        let mut next = self.peek_next_id();
        let mut new_id = || take_id(&mut next);
        let layers = self.layers.clone();
        for (index, (r, f)) in roots.into_iter().zip(fresh).enumerate().filter(|(_, (_, f))| !f.is_empty()) {
            let Some(root) = self.stored_root_mut(r) else { continue };
            if let Some(places) = random.get(&index) {
                settle_all_but_sources(root, places);
            }
            match r {
                StoredRoot::Layer(_) => renumber_from(root, &|i| f.contains(&i), &mut 0, &mut new_id),
                _ => renumber(root, &|i| f.contains(&i), &mut new_id),
            }
        }
        self.follow_layer_links(&layers);
        self.drop_lookup_cache();
        self.raise_next_id(next);
        self.record_moved_densities(&densities);
        total
    }

    /// The Symbol Set Densities of the document's own symbol sets that take new ids: those at the places `fresh`
    /// has for each root. A density stays with the id when a symbol set keeps that id. Objects can share the art of
    /// an opacity mask, which a file has once for each of them, so a set in a mask has the density too when the set
    /// that keeps the id is the same one in another mask ([`same_set`]).
    fn densities_to_move(&self, stored: &[Ranked<'_>], fresh: &[HashSet<usize>]) -> PlacedDensities {
        let Some(serde_json::Value::Object(record)) = self.unknown.get(Self::SYMBOL_SET_DENSITY_KEY) else { return HashMap::new() };
        let own_sets = || stored.iter().filter(|s| s.own && is_symbol_set(s.node));
        let kept: HashMap<NodeId, &Ranked<'_>> = own_sets().filter(|s| !s.is_in(fresh)).map(|s| (s.id, s)).collect();
        let is_shared = |a: &Ranked<'_>, b: &Ranked<'_>| a.in_mask && b.in_mask && (std::ptr::eq(a.node, b.node) || same_set(a.node, b.node));
        own_sets()
            .filter(|s| s.is_in(fresh))
            .filter_map(|s| {
                let density = record.get(&s.id.0.to_string())?;
                kept.get(&s.id).is_none_or(|k| is_shared(s, k)).then(|| ((s.root, s.at), density.clone()))
            })
            .collect()
    }

    /// Records each of `densities` under the id that the set at its place has now.
    fn record_moved_densities(&mut self, densities: &PlacedDensities) {
        if densities.is_empty() {
            return;
        }
        let mut moved = BTreeMap::new();
        for (index, (root, r)) in self.stored_roots().enumerate() {
            let mut at = 0;
            visit(root, StoredPlace { root: r, mask_of: None }, &mut |n, _| {
                if let Some(density) = densities.get(&(index, at)) {
                    moved.insert(n.id, density.clone());
                }
                at += 1;
            });
        }
        self.add_set_densities(moved);
    }

    /// [`follow_links`] for the layers, which were `old` before their nodes took new ids. They are
    /// one tree: a link in a layer names the first object of all layers that has the id.
    fn follow_layer_links(&mut self, old: &[Arc<Node>]) {
        let linked: Vec<bool> = old.iter().map(|layer| holds_link(layer)).collect();
        if !linked.contains(&true) || old.iter().zip(&self.layers).all(|(was, is)| Arc::ptr_eq(was, is)) {
            return;
        }
        let ids = new_ids(old.iter().zip(&self.layers).map(|(was, is)| (&**was, &**is)));
        for ((was, is), _) in old.iter().zip(&mut self.layers).zip(linked).filter(|(_, linked)| *linked) {
            follow_links_in(was, is, &ids, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GraphDesign, OpacityMask, PatternDef, Symbol};
    use craft_geom::Rect;

    fn rect(id: u64) -> Node {
        Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default_art())
    }

    fn masked(id: u64, art: Node) -> Node {
        rect(id).with_mask(Some(Box::new(OpacityMask::new(art, true))))
    }

    /// `n` with the opacity mask art `art`, which other objects can have too.
    fn sharing(n: Node, art: &Arc<Node>) -> Node {
        n.with_mask(Some(Box::new(OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true })))
    }

    fn mask_of(n: &Node) -> Arc<Node> {
        n.extras().mask.as_ref().unwrap().art.clone()
    }

    /// The mask art of each of the stored objects `ids`.
    fn masks_of<const N: usize>(d: &Document, ids: [u64; N]) -> [Arc<Node>; N] {
        ids.map(|id| mask_of(d.stored_node(NodeId(id)).unwrap().0))
    }

    /// A document with object 10 in its layer, mask art 11 on it, and one object in a symbol,
    /// a graph design and a pattern (ids `defs`).
    fn doc(defs: [u64; 3]) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, masked(10, rect(11))).unwrap();
        d.symbols.push(Symbol { name: "S".into(), art: Arc::new(rect(defs[0])), dynamic: false });
        d.graph_designs.push(GraphDesign { name: "G".into(), art: Arc::new(rect(defs[1])) });
        d.patterns.push(PatternDef::new("P", vec![Arc::new(rect(defs[2]))]));
        d.raise_next_id(20);
        d
    }

    #[test]
    fn stored_objects_are_found_in_every_art() {
        let d = doc([12, 13, 14]);
        let place = |id: u64| d.stored_node(NodeId(id)).map(|(n, p)| (n.id.0, p));
        assert!(place(10).unwrap().1.in_layers());
        assert_eq!(place(11).unwrap().1, StoredPlace { root: StoredRoot::Layer(0), mask_of: Some(NodeId(10)) });
        assert_eq!(place(12).unwrap().1.root, StoredRoot::Symbol(0));
        assert_eq!(place(13).unwrap().1.root, StoredRoot::GraphDesign(0));
        assert_eq!(place(14).unwrap().1.root, StoredRoot::Pattern { pattern: 0, art: 0 });
        assert!(d.node(NodeId(11)).is_none() && d.node(NodeId(12)).is_none(), "the layer lookup stays the layer tree's");
        assert!(d.stored_node(NodeId(99)).is_none());
        let mut seen = vec![];
        d.visit_stored(|n, _| seen.push(n.id.0));
        assert_eq!(seen, [d.layers[0].id.0, 10, 11, 12, 13, 14]);
        let depths = [d.layers[0].id.0, 10, 11, 12, 13, 14, 99].map(|id| d.stored_depth(NodeId(id)));
        assert_eq!(depths, [Some(1), Some(2), Some(3), Some(1), Some(1), Some(1), None]);
    }

    /// A port frame along its object's box is no difference on an object that had none at the start, wherever the
    /// object is stored. The loss of a frame it began with, another frame and any other change are differences.
    #[test]
    fn a_document_is_back_at_its_start_but_for_added_plain_port_frames() {
        use craft_geom::Affine;
        let frame = |d: &mut Document, id: u64, frame: Option<Affine>| {
            d.stored_node_mut(NodeId(id)).unwrap().extras_mut().port_frame = frame;
        };
        let mut start = doc([12, 13, 14]);
        start.stored_node_mut(NodeId(12)).unwrap().bbox_angle = 30.0;
        let along_box = start.stored_node(NodeId(12)).unwrap().0.box_port_frame();
        assert_ne!(along_box, Affine::IDENTITY);
        let plain = [(10, Affine::IDENTITY), (11, Affine::IDENTITY), (12, along_box), (13, Affine::IDENTITY), (14, Affine::IDENTITY)];
        let mut all = start.clone();
        for (id, plain) in plain {
            let mut d = start.clone();
            frame(&mut d, id, Some(plain));
            assert!(d != start && d.is_back_at(&start), "{id}: a frame along the box");
            assert!(!start.is_back_at(&d), "{id}: the frame it began with is gone");
            let framed = d.clone();
            frame(&mut d, id, Some(plain * Affine::scale(1.0 + 1e-15)));
            assert!(d.is_back_at(&start), "{id}: within rounding");
            assert!(d != framed && d.is_back_at(&framed), "{id}: the rounding of a frame it began with");
            frame(&mut d, id, Some(plain * Affine::scale(2.0)));
            assert!(!d.is_back_at(&start) && !d.is_back_at(&framed), "{id}: a scaled frame");
            assert!(!framed.is_back_at(&d), "{id}: a frame along the box in place of the scaled one it began with");
            frame(&mut d, id, Some(plain * Affine::scale(f64::NAN)));
            assert!(!d.is_back_at(&start), "{id}: a frame that gives no ports");
            frame(&mut d, id, Some(plain));
            d.stored_node_mut(NodeId(id)).unwrap().opacity = 0.5;
            assert!(!d.is_back_at(&start), "{id}: another change");
            frame(&mut all, id, Some(plain));
        }
        assert!(all.is_back_at(&start), "every object at once");
        frame(&mut all, 12, Some(Affine::IDENTITY));
        assert!(!all.is_back_at(&start), "the page's axes are not the axes of a turned box");
    }

    #[test]
    fn stored_objects_change_by_id() {
        let mut d = doc([12, 13, 14]);
        let before = d.clone();
        d.stored_node_mut(NodeId(13)).unwrap().name = Some("changed".into());
        assert_eq!(d.graph_designs[0].art.name.as_deref(), Some("changed"));
        assert!(Arc::ptr_eq(&d.symbols[0].art, &before.symbols[0].art), "other art is not copied");
        assert_eq!(before.graph_designs[0].art.name, None, "the earlier document is unchanged");
        d.stored_node_mut(NodeId(11)).unwrap().name = Some("mask".into());
        assert_eq!(d.stored_node(NodeId(11)).unwrap().0.name.as_deref(), Some("mask"));
    }

    /// An object in an opacity mask that objects share changes once for all of them, in the layers and in a
    /// pattern, also one in a mask within that mask. They go on sharing the mask, and other art is not copied.
    #[test]
    fn an_object_in_a_shared_mask_changes_for_every_object_that_has_the_mask() {
        let inner = Arc::new(rect(23));
        let art = Arc::new(Node::group(NodeId(20), [21, 22].map(|id| Arc::new(sharing(rect(id), &inner))).into()));
        let mut d = doc([12, 13, 14]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, sharing(rect(15), &art)).unwrap();
        d.patterns[0].art = [30, 31].map(|id| Arc::new(sharing(rect(id), &art))).into();
        let before = d.clone();
        let mut runs = vec![];
        for id in [21, 23] {
            let found = d.change_stored(NodeId(id), |n| {
                n.name = Some("changed".into());
                runs.push(n.id.0);
            });
            assert!(found, "object {id}");
        }
        assert_eq!(runs, [21, 23], "each changes once");
        let masks = masks_of(&d, [15, 30, 31]);
        assert!(Arc::ptr_eq(&masks[0], &masks[1]) && Arc::ptr_eq(&masks[0], &masks[2]), "the three objects share one mask");
        let [first, second] = &masks[0].children().unwrap()[..] else { panic!("two objects in the mask") };
        assert_eq!([first, second].map(|n| n.name.as_deref()), [Some("changed"), None]);
        let nested = [first, second].map(|n| mask_of(n));
        assert!(Arc::ptr_eq(&nested[0], &nested[1]), "the two objects in it share one too");
        assert_eq!(nested[0].name.as_deref(), Some("changed"));
        assert_eq!((art.children().unwrap()[0].name.as_deref(), inner.name.as_deref()), (None, None), "the earlier document is unchanged");
        assert!(Arc::ptr_eq(&d.symbols[0].art, &before.symbols[0].art), "other art is not copied");
    }

    /// The mask of an object that moved alone has the ids of the mask that the other objects still share. A change by
    /// one of those ids is for the objects that share the first mask with it, and leaves the moved mask as it is.
    #[test]
    fn a_change_by_id_leaves_the_mask_of_an_object_that_moved_alone() {
        let art = Arc::new(Node::group(NodeId(20), vec![Arc::new(rect(21))]));
        let mut moved = sharing(rect(16), &art);
        moved.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let alone = mask_of(&moved);
        assert_eq!(alone.children().unwrap()[0].id, NodeId(21), "the moved mask has the same ids");
        let mut d = doc([12, 13, 14]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, moved).unwrap();
        d.insert(Some(layer), 0, sharing(rect(15), &art)).unwrap();
        d.patterns[0].art = vec![Arc::new(sharing(rect(30), &art))];
        assert!(d.change_stored(NodeId(21), |n| n.name = Some("changed".into())));
        let masks = masks_of(&d, [15, 30, 16]);
        let names = masks.each_ref().map(|mask| mask.children().unwrap()[0].name.as_deref());
        assert_eq!(names, [Some("changed"), Some("changed"), None]);
        assert!(Arc::ptr_eq(&masks[0], &masks[1]), "the other two still share one mask");
        assert!(Arc::ptr_eq(&masks[2], &alone), "the moved mask is not copied");
    }

    /// Two objects that moved together have a mask with the ids of the one that two other objects share. Only the
    /// repeated object with the requested id gets a new id. A symbol set keeps its density, and objects that share
    /// a mask go on sharing it. A second run has nothing to change.
    #[test]
    fn an_id_names_one_object_after_objects_that_share_a_mask_moved_apart() {
        let ids_in = |art: &Node| {
            let mut ids = vec![];
            art.walk(&mut |n| ids.push(n.id));
            ids
        };
        let inner = Arc::new(rect(23));
        let mut set = sharing(Node::group(NodeId(22), vec![Arc::new(rect(24))]), &inner);
        set.name = Some(crate::SYMBOL_SET.into());
        let art = Arc::new(Node::group(NodeId(20), vec![Arc::new(sharing(rect(21), &inner)), Arc::new(set)]));
        let mut moved = sharing(rect(16), &art);
        moved.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let shifted = mask_of(&moved);
        let mut start = doc([12, 13, 14]);
        let layer = start.layers[0].id;
        for (id, art) in [(16, &shifted), (15, &shifted), (18, &art), (17, &art)] {
            start.insert(Some(layer), 0, sharing(rect(id), art)).unwrap();
        }
        start.raise_next_id(30);
        start.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"22": 2.0}));
        for (wanted, same_outside, same_inside) in [(21, 3, 1), (22, 3, 1), (23, 4, 0)] {
            let mut d = start.clone();
            let (ids, left) = d.make_ids_unique(&[10, wanted].map(NodeId));
            assert!(!left, "{wanted}");
            let [first, second, new] = ids[..] else { panic!("{wanted}: {ids:?}") };
            assert_eq!([first, second], [10, wanted].map(NodeId), "{wanted}");
            let masks = masks_of(&d, [17, 18, 15, 16]);
            assert!(Arc::ptr_eq(&masks[0], &art) && Arc::ptr_eq(&masks[1], &art), "{wanted}: the first mask keeps its ids");
            assert!(Arc::ptr_eq(&masks[2], &masks[3]), "{wanted}: the two that moved share one mask");
            let nested = [0, 1].map(|i| mask_of(&masks[2].children().unwrap()[i]));
            assert!(Arc::ptr_eq(&nested[0], &nested[1]), "{wanted}: so do the two objects in it");
            let same = |was: &Node, now: &Node| ids_in(was).iter().zip(ids_in(now)).filter(|(was, now)| **was == *now).count();
            assert_eq!((same(&art, &masks[2]), same(&inner, &nested[0])), (same_outside, same_inside), "{wanted}");
            let left = |id: NodeId| d.stored_node(id).unwrap().0.geometric_bounds().unwrap().x0;
            assert_eq!(left(new) - left(NodeId(wanted)), 40.0, "{wanted}: the id names the object that moved");
            for mask in [&masks[0], &masks[2]] {
                assert_eq!(d.set_densities_in([&**mask]).into_values().collect::<Vec<_>>(), [serde_json::json!(2.0)], "{wanted}");
            }
            if wanted == 22 {
                let record = &d.unknown[Document::SYMBOL_SET_DENSITY_KEY];
                assert_eq!(record["22"], serde_json::json!(2.0));
                assert_eq!(record.get(new.0.to_string()), Some(&serde_json::json!(2.0)));
            }
            assert_eq!(d.make_ids_unique(&ids), (ids, false), "{wanted}");
            let after = masks_of(&d, [17, 15]);
            assert!(Arc::ptr_eq(&after[0], &masks[0]) && Arc::ptr_eq(&after[1], &masks[2]), "{wanted}: nothing is left to change");
        }
    }

    /// A random Transform effect takes its values from the id of its object. Such an object keeps an id that an object
    /// in another mask has too, and the caller learns that the id names both.
    #[test]
    fn an_object_that_takes_random_shares_keeps_its_repeated_id() {
        let art = Arc::new(random_rect(21));
        let mut moved = sharing(rect(16), &art);
        moved.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let mut d = doc([12, 13, 14]);
        d.patterns[0].art = vec![Arc::new(sharing(rect(15), &art)), Arc::new(moved)];
        assert_eq!(d.make_ids_unique(&[NodeId(21)]), (vec![NodeId(21)], true));
        for mask in masks_of(&d, [15, 16]) {
            assert_eq!(mask.id, NodeId(21));
            assert!(takes_own_shares(&mask));
        }
    }

    /// Only the object with the requested id gets a new one. The objects with random Transform effects beside it, in
    /// the blend key and outside the blend, stay as they are.
    #[test]
    fn an_object_in_a_blend_key_can_change_id_beside_objects_that_take_random_shares() {
        let key = Node::group(NodeId(24), vec![Arc::new(rect(21)), Arc::new(random_rect(22))]);
        let keys = vec![Arc::new(key), Arc::new(rect(25))];
        let blend = Node::new(NodeId(23), NodeKind::Blend { children: keys, spec: Box::default() });
        let art = Arc::new(Node::group(NodeId(20), vec![Arc::new(blend), Arc::new(random_rect(26))]));
        let mut moved = sharing(rect(16), &art);
        moved.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let shifted = mask_of(&moved);
        let mut d = doc([12, 13, 14]);
        d.raise_next_id(30);
        d.patterns[0].art = vec![Arc::new(sharing(rect(15), &art)), Arc::new(moved)];
        let (ids, left) = d.make_ids_unique(&[NodeId(21)]);
        assert!(!left);
        let [original, fresh] = ids[..] else { panic!("two ids: {ids:?}") };
        assert_eq!(original, NodeId(21));
        assert_ne!(fresh, original);
        let [first, second] = masks_of(&d, [15, 16]);
        assert!(Arc::ptr_eq(&first, &art));
        let children = second.children().unwrap();
        let key = &children[0].children().unwrap()[0];
        let members = key.children().unwrap();
        assert_eq!([children[0].id, key.id, members[0].id, members[1].id, children[1].id], [NodeId(23), NodeId(24), fresh, NodeId(22), NodeId(26)]);
        let before = shifted.children().unwrap();
        for (was, kept) in [(&before[0].children().unwrap()[0].children().unwrap()[1], &members[1]), (&before[1], &children[1])] {
            assert!(takes_own_shares(kept));
            assert!(Arc::ptr_eq(was, kept));
        }
    }

    /// An object that only the later of two masks has keeps its id beside one that is in both.
    #[test]
    fn an_object_missing_from_the_first_mask_keeps_its_id_in_the_second() {
        let art = Arc::new(Node::group(NodeId(20), vec![Arc::new(rect(21)), Arc::new(rect(22))]));
        let mut moved = sharing(rect(16), &art);
        moved.transform(craft_geom::Affine::translate((40.0, 0.0)), false);
        let first = Arc::new(Node::group(NodeId(20), vec![art.children().unwrap()[0].clone()]));
        let mut d = doc([12, 13, 14]);
        d.raise_next_id(30);
        d.patterns[0].art = vec![Arc::new(sharing(rect(15), &first)), Arc::new(moved)];
        let (ids, left) = d.make_ids_unique(&[NodeId(21), NodeId(22)]);
        assert!(!left);
        let [original, alone, fresh] = ids[..] else { panic!("three ids: {ids:?}") };
        assert_eq!([original, alone], [NodeId(21), NodeId(22)]);
        assert_eq!(ids.iter().copied().collect::<HashSet<_>>().len(), 3);
        let [first, second] = masks_of(&d, [15, 16]);
        let [moved, alone] = &second.children().unwrap()[..] else { panic!("two objects in the second mask") };
        assert_eq!([first.children().unwrap()[0].id, moved.id, alone.id], [original, fresh, NodeId(22)]);
        let objects: Vec<_> = ids.iter().map(|id| Arc::as_ptr(d.stored_node(*id).unwrap().0)).collect();
        assert_eq!(objects.into_iter().collect::<HashSet<_>>().len(), 3);
    }

    /// Each of two mask trees has 40 levels, and the two objects of a level share the mask below them. An id at the
    /// bottom changes once, and the objects go on sharing their masks.
    #[test]
    fn separate_deep_masks_keep_their_shared_art_when_a_bottom_id_changes() {
        let tree = || {
            let mut art = Arc::new(Node::group(NodeId(20), vec![Arc::new(rect(21)), Arc::new(rect(22))]));
            for id in (23..143).step_by(3) {
                let children = [id + 1, id + 2].map(|id| Arc::new(sharing(rect(id), &art)));
                art = Arc::new(Node::group(NodeId(id), children.into()));
            }
            art
        };
        let mut d = doc([12, 13, 14]);
        d.raise_next_id(200);
        d.patterns[0].art = vec![Arc::new(sharing(rect(15), &tree())), Arc::new(sharing(rect(16), &tree()))];
        let (ids, left) = d.make_ids_unique(&[NodeId(21)]);
        assert!(!left);
        let [first, fresh] = ids[..] else { panic!("two ids: {ids:?}") };
        assert_eq!(first, NodeId(21));
        assert_ne!(fresh, first);
        let mut art = mask_of(&d.patterns[0].art[1]);
        for _ in 0..40 {
            let [one, two] = &art.children().unwrap()[..] else { panic!("two mask owners") };
            let [one, two] = [one, two].map(|n| mask_of(n));
            assert!(Arc::ptr_eq(&one, &two));
            art = one;
        }
        assert_eq!(art.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [fresh, NodeId(22)]);
    }

    /// 40 groups inside each other, from id 1000 up. The two objects of each have the group below them as their
    /// opacity mask, and those of the innermost one have `bottom`.
    fn nested_masks(bottom: Node) -> Arc<Node> {
        (0..40).fold(Arc::new(bottom), |art, level| {
            let id = 1000 + level * 3;
            let children = [id + 1, id + 2].map(|id| Arc::new(sharing(rect(id), &art)));
            Arc::new(Node::group(NodeId(id), children.into()))
        })
    }

    /// Objects are found by id behind and in art whose objects share their masks at 40 levels, and so are the
    /// envelopes around them. Each mask is searched once.
    #[test]
    fn objects_are_found_beside_deeply_shared_masks() {
        let mut d = doc([12, 13, 14]);
        let kind = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let kind = crate::NodeKind::Envelope {
            content: vec![Arc::clone(&d.symbols[0].art)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        d.symbols[0].art = Arc::new(Node::new(NodeId(16), kind));
        d.symbols.insert(0, Symbol { name: "Nested".into(), art: nested_masks(rect(5)), dynamic: false });
        assert!(d.stored_node(NodeId(999)).is_none());
        let found = [5, 12].map(|id| d.stored_node(NodeId(id)).map(|(n, place)| (n.id, place)));
        let in_mask = StoredPlace { root: StoredRoot::Symbol(0), mask_of: Some(NodeId(1001)) };
        let in_envelope = StoredPlace { root: StoredRoot::Symbol(1), mask_of: None };
        assert_eq!(found, [Some((NodeId(5), in_mask)), Some((NodeId(12), in_envelope))]);
        let around: Vec<_> = d.stored_envelopes_around(HashSet::from([NodeId(12)])).into_iter().map(|(depth, n)| (depth, n.id)).collect();
        assert_eq!(around, [(0, NodeId(16))]);
        assert!(d.change_stored(NodeId(12), |n| n.opacity = 0.5));
        assert_eq!(d.stored_node(NodeId(12)).map(|(n, _)| n.opacity), Some(0.5));
    }

    /// The searches for links, symbols and matching objects look at each of the masks that objects share at 40
    /// levels once.
    #[test]
    fn searches_look_at_deeply_shared_masks_once() {
        let linked = || Node::clone(&wire(6, 7, 8));
        let placed = || Node::clone(&placed_group(5, vec![wire(6, 7, 8)]));
        let links = [rect(5), linked(), placed()].map(|bottom| {
            let art = nested_masks(bottom);
            (holds_link(&art), holds_placed_link(&art))
        });
        assert_eq!(links, [(false, false), (true, false), (true, true)]);

        let shows = Node::new(NodeId(5), crate::NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
        let (plain, art) = (nested_masks(rect(5)), nested_masks(shows));
        assert_eq!([&plain, &art].map(|art| crate::art_symbol_references(art, true)), [vec![], vec!["S"]]);

        let mut d = doc([12, 13, 14]);
        d.symbols[0].art = plain;
        assert_eq!([5, 999].map(|id| d.any_node(|n| n.id == NodeId(id))), [true, false]);
        let mut changed = 0;
        d.edit_nodes_where(|n| n.id == NodeId(999), |_| changed += 1);
        assert_eq!(changed, 0);
    }

    /// An object in the layers, in the mask of one object and in a symbol changes by its id, and an id that the
    /// document does not have changes nothing.
    #[test]
    fn a_stored_object_that_nothing_shares_changes_by_its_id() {
        let mut d = doc([12, 13, 14]);
        let found = [10, 11, 12, 99].map(|id| d.change_stored(NodeId(id), |n| n.opacity = 0.5));
        assert_eq!(found, [true, true, true, false]);
        let opacity = [10, 11, 12, 13, 14].map(|id| d.stored_node(NodeId(id)).unwrap().0.opacity);
        assert_eq!(opacity, [0.5, 0.5, 0.5, 1.0, 1.0]);
    }

    /// An object in a symbol or a graph design may be drawn in a knockout group unless a group of the
    /// art itself has the setting off. One in a pattern or in mask art is only in the groups of that art.
    #[test]
    fn stored_objects_that_may_be_in_a_knockout_group_are_told_apart() {
        use crate::Knockout::{Off, On};
        let grouped = |id: u64, knockout: crate::Knockout, member: u64| {
            let mut g = Node::group(NodeId(id), vec![Arc::new(rect(member))]);
            g.knockout = knockout;
            Arc::new(g)
        };
        let mut d = doc([12, 13, 14]);
        d.symbols.push(Symbol { name: "Off".into(), art: grouped(30, Off, 31), dynamic: false });
        d.patterns.push(PatternDef::new("On", vec![grouped(32, On, 33)]));
        let ids = [10, 11, 12, 13, 14, 30, 31, 32, 33, 99];
        let may_be = |d: &Document| ids.map(|id| d.stored_in_knockout_group(NodeId(id)));
        assert_eq!(may_be(&d), [false, false, true, true, false, true, false, false, true, false]);
        assert_eq!(d.roots_in_knockout_groups(), [false, true, true, true, false, false], "the layer, two symbols, the design and two patterns");
        d.page_knockout = true;
        assert_eq!(may_be(&d), [true, false, true, true, false, true, false, false, true, false], "Page Knockout Group");
        d.mask_edit = Some(crate::MaskEdit { object: NodeId(10), layer: d.layers[0].id });
        assert_eq!(may_be(&d), [false, false, true, true, false, true, false, false, true, false], "the layer is opacity-mask art that is edited");
        assert_eq!(d.roots_in_knockout_groups(), [false, true, true, true, false, false], "an edited layer");
    }

    /// The layers of a knockout page are elements of its group, but not the layer of an opacity mask or of
    /// a pattern that is being edited. The layer of a pattern that the document no longer has is one again.
    #[test]
    fn the_layers_of_a_knockout_page_leave_out_the_edited_ones() {
        let mut d = Document::new(100.0, 100.0);
        let art = d.layers[0].id;
        let [mask, tile] = ["Mask", "Tile"].map(|name| d.add_layer(Some(name)));
        d.mask_edit = Some(crate::MaskEdit { object: NodeId(99), layer: mask });
        d.pattern_edit = Some(crate::PatternEdit { pattern: "Dots".into(), layer: tile, original: None });
        d.patterns.push(PatternDef::new("Dots", vec![]));
        let on_page = |d: &Document| [art, mask, tile].map(d.layers_in_knockout_page());
        assert_eq!(on_page(&d), [false; 3], "a page that is no knockout group");
        d.page_knockout = true;
        assert_eq!(on_page(&d), [true, false, false]);
        d.patterns.clear();
        assert_eq!(on_page(&d), [true, false, true], "a pattern without its definition");
        d.mask_edit = None;
        assert_eq!(on_page(&d), [true; 3], "no mask is edited");
    }

    /// The objects of a symbol variant's art are visited, but not found by their ids, which name
    /// copies of its base symbol's objects.
    #[test]
    fn the_objects_of_a_variant_are_not_found_by_id() {
        let mut d = doc([12, 13, 14]);
        d.symbols[0].art = Arc::new(masked(12, rect(15)));
        d.symbols.push(Symbol { name: "S variant".into(), art: Arc::new(masked(16, rect(17))), dynamic: true });
        d.set_symbol_variant("S variant", Some(&crate::SymbolVariant { of: "S".into(), swaps: vec![] }));
        let mut seen = vec![];
        d.visit_stored(|n, _| seen.push(n.id.0));
        assert_eq!(seen, [d.layers[0].id.0, 10, 11, 12, 15, 16, 17, 13, 14]);
        assert_eq!([0, 1].map(|i| d.is_variant_art(StoredRoot::Symbol(i))), [false, true]);
        assert_eq!([12, 15, 16, 17].map(|id| d.stored_node(NodeId(id)).is_some()), [true, true, false, false]);
        assert!(d.stored_node_mut(NodeId(16)).is_none());
        assert_eq!([12, 16, 17].map(|id| d.variant_source(NodeId(id))), [None, Some(NodeId(12)), Some(NodeId(15))]);
    }

    /// A clip group's marked object is its clipping path wherever it lies in the group, and the object
    /// below it is art.
    #[test]
    fn a_marked_clipping_path_is_told_apart_above_its_art() {
        let mut d = Document::new(100.0, 100.0);
        let mut path = rect(12);
        path.set_clipping_path(true);
        let mut group = Node::group(NodeId(10), vec![rect(11).into(), path.into()]);
        group.set_clips(true);
        d.insert(d.default_layer(), 0, group).unwrap();
        assert_eq!([11, 12].map(|id| d.stored_in_clipping_path(NodeId(id))), [false, true]);
    }

    /// A clip group's first object is its clipping path in every stored art, with what it holds. Its
    /// other objects, the art of a clip group in a clipping path and mask art are not.
    #[test]
    fn stored_objects_in_a_clipping_path_are_told_apart() {
        let clip_group = |id: u64, children: Vec<Node>| {
            let mut g = Node::group(NodeId(id), children.into_iter().map(Arc::new).collect());
            g.set_clips(true);
            g
        };
        // Clip group 30, where group 31 clips 37. The group holds 32, whose mask art is 33, and
        // clip group 34, where 35 clips 36.
        let art = || {
            let inner = clip_group(34, vec![rect(35), rect(36)]);
            clip_group(30, vec![Node::group(NodeId(31), vec![masked(32, rect(33)).into(), inner.into()]), rect(37)])
        };
        let mut in_layer = Document::new(100.0, 100.0);
        let layer = in_layer.layers[0].id;
        in_layer.insert(Some(layer), 0, art()).unwrap();
        let mut in_symbol = doc([12, 13, 14]);
        in_symbol.symbols[0].art = Arc::new(art());
        for d in [&in_layer, &in_symbol] {
            for (id, want) in [(30, false), (31, true), (32, true), (33, false), (34, true), (35, true), (36, false), (37, false), (99, false)] {
                assert_eq!(d.stored_in_clipping_path(NodeId(id)), want, "object {id}");
            }
        }
        // The first object of a clipping layer is its clipping path.
        in_layer.insert(Some(layer), 1, rect(38)).unwrap();
        Arc::make_mut(&mut in_layer.layers[0]).set_clips(true);
        assert!(in_layer.stored_in_clipping_path(NodeId(30)) && !in_layer.stored_in_clipping_path(NodeId(38)));
        assert!(!in_layer.stored_in_clipping_path(NodeId(37)), "clipped by its own group");

        // What a repeat or an envelope in a clipping path holds is in it, and a clip group in one
        // clips by its first object.
        let repeat =
            |id: u64, source: Node| Node::new(NodeId(id), crate::NodeKind::Repeat(crate::RepeatSpec::mirror(vec![source.into()], 90.0, 0.0)));
        let envelope = |id: u64, content: Node| {
            let kind = crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let kind = crate::NodeKind::Envelope {
                content: vec![content.into()],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Default::default(),
            };
            Node::new(NodeId(id), kind)
        };
        let mut live = Document::new(100.0, 100.0);
        let layer = live.layers[0].id;
        for art in [
            clip_group(40, vec![repeat(41, rect(42)), rect(43)]),
            clip_group(44, vec![envelope(45, rect(46)), rect(47)]),
            envelope(48, clip_group(49, vec![rect(50), rect(51)])),
            repeat(52, clip_group(53, vec![rect(54), rect(55)])),
            // Clip groups in linked mask art.
            clip_group(56, vec![repeat(57, masked(58, clip_group(59, vec![rect(60), rect(61)]))), rect(62)]),
            envelope(63, masked(64, clip_group(65, vec![rect(66), rect(67)]))),
        ] {
            live.insert(Some(layer), 0, art).unwrap();
        }
        for (id, want) in [(41, true), (42, true), (45, true), (46, true), (50, true), (51, false), (54, true), (55, false), (60, true), (66, true)] {
            assert_eq!(live.stored_in_clipping_path(NodeId(id)), want, "object {id}");
        }
    }

    thread_local! {
        pub(super) static REPAIR_LAYER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn fix_next_id_skips_duplicate_repair_for_layer_art_only() {
        let mut d = Document::new(100.0, 100.0);
        let layer = Arc::make_mut(&mut d.layers[0]);
        // Ids past the range that are not repeated stay too.
        *layer.children_mut().unwrap() = (100..356).chain([MAX_NEXT_ID]).map(|id| Arc::new(rect(id))).collect();
        d.next_id = 1;
        let before = Arc::clone(&d.layers[0]);
        REPAIR_LAYER_VISITS.with(|n| n.set(0));
        d.fix_next_id();
        assert_eq!(d.peek_next_id(), 356);
        assert!(Arc::ptr_eq(&d.layers[0], &before));
        assert_eq!(REPAIR_LAYER_VISITS.with(std::cell::Cell::get), 0, "ordinary art needs no stored duplicate repair");
    }

    /// Checks that every stored object of `d` has an id of its own below the id counter, and gives
    /// the ids in visiting order.
    fn own_ids(d: &Document) -> Vec<u64> {
        let mut ids = vec![];
        d.visit_stored(|n, _| ids.push(n.id.0));
        let mut seen = HashSet::new();
        for id in &ids {
            assert!(*id != 0 && *id < d.peek_next_id() && seen.insert(*id), "{id} in {ids:?}");
        }
        ids
    }

    #[test]
    fn fix_next_id_gives_repeated_layer_objects_new_ids() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id.0;
        let children = [10, 11, 10, 0, 0].map(|id| Arc::new(rect(id)));
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = children.to_vec();
        // The lookup is built before the repair.
        assert!(d.node(NodeId(11)).is_some());
        d.fix_next_id();
        let ids = own_ids(&d);
        assert_eq!((ids.len(), &ids[..3]), (6, &[layer, 10, 11][..]), "the first object with an id keeps it");
        for id in &ids {
            assert_eq!(d.node(NodeId(*id)).map(|n| n.id.0), Some(*id));
        }
        let again = d.clone();
        d.fix_next_id();
        assert_eq!(d, again, "a second pass changes nothing");
    }

    /// A symbol set that takes a new id because another object has its id takes its density along. One whose id
    /// a symbol set keeps gets none.
    #[test]
    fn fix_next_id_moves_the_density_of_a_set_to_its_new_id() {
        let set = |id: u64| {
            let mut set = Node::group(NodeId(id), vec![]);
            set.name = Some(crate::SYMBOL_SET.into());
            set
        };
        let mut d = doc([12, 13, 14]);
        d.graph_designs[0].art = Arc::new(set(13));
        d.patterns[0].art = vec![Arc::new(set(12)), Arc::new(set(13))];
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"12": 2.0, "13": 5.0}));
        d.fix_next_id();
        assert_eq!((d.symbols[0].art.id, d.graph_designs[0].art.id), (NodeId(12), NodeId(13)));
        let density = |n: &Node| d.set_densities_in([n]).get(&n.id).and_then(serde_json::Value::as_f64);
        assert_eq!([&d.graph_designs[0].art, &d.patterns[0].art[0], &d.patterns[0].art[1]].map(|n| density(n)), [Some(5.0), Some(2.0), None]);
    }

    /// Two objects that share the art of an opacity mask get a symbol set each in it, both with its density.
    #[test]
    fn fix_next_id_keeps_the_density_of_a_set_in_a_mask_that_objects_share() {
        let mut set = Node::group(NodeId(20), vec![]);
        set.name = Some(crate::SYMBOL_SET.into());
        let art = Arc::new(set);
        let masked = |id: u64| {
            let mut n = rect(id);
            n.extras_mut().mask = Some(Box::new(OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true }));
            Arc::new(n)
        };
        let mut d = doc([12, 13, 14]);
        d.patterns[0].art = vec![masked(30), masked(31)];
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"20": 2.0}));
        d.fix_next_id();
        let sets: Vec<&Node> = d.patterns[0].art.iter().map(|n| &*n.extras().mask.as_ref().unwrap().art).collect();
        assert_ne!(sets[0].id, sets[1].id);
        for set in sets {
            assert_eq!(d.set_densities_in([set]).get(&set.id), Some(&serde_json::json!(2.0)), "{:?}", set.id);
        }
    }

    /// A file has the art of a shared opacity mask once for each object that has it. The sets with one id in those
    /// masks all have its density, also after one was moved. A set with the same id and other objects, or with the
    /// same objects at other distances, has none.
    #[test]
    fn fix_next_id_keeps_the_density_of_a_set_in_each_mask_of_a_file() {
        let shift = |x: f64| craft_geom::Affine::translate((x, 0.0));
        let set = |members: [u64; 2], step: f64| {
            let instances = members.iter().zip([0.0, step]).map(|(id, x)| {
                let kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: shift(x) };
                Arc::new(Node::new(NodeId(*id), kind))
            });
            let mut set = Node::group(NodeId(20), instances.collect());
            set.name = Some(crate::SYMBOL_SET.into());
            set
        };
        let mut moved = set([21, 22], 5.0);
        moved.transform(shift(40.0), false);
        let sets = [set([21, 22], 5.0), moved, set([21, 22], 9.0), set([21, 23], 5.0)];
        let mut d = doc([12, 13, 14]);
        d.patterns[0].art = (30..).zip(sets).map(|(id, set)| Arc::new(masked(id, set))).collect();
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"20": 2.0}));
        d.fix_next_id();
        own_ids(&d);
        let density = |n: &Arc<Node>| {
            let set = &n.extras().mask.as_ref().unwrap().art;
            d.set_densities_in([&**set]).get(&set.id).and_then(serde_json::Value::as_f64)
        };
        assert_eq!(d.patterns[0].art.iter().map(density).collect::<Vec<_>>(), [Some(2.0), Some(2.0), None, None]);
    }

    /// So do two objects beside a placed document whose dimension lets go of an object outside it, also when
    /// the mask art they share holds such a placed document itself.
    #[test]
    fn a_set_in_a_shared_mask_keeps_its_density_beside_a_placed_document_with_a_link() {
        for placed_in_mask in [false, true] {
            let mut set = Node::group(NodeId(20), vec![]);
            set.name = Some(crate::SYMBOL_SET.into());
            let mut art = vec![Arc::new(set)];
            if placed_in_mask {
                art.push(placed_group(40, vec![measure(41, 13)]));
            }
            let art = Arc::new(Node::group(NodeId(19), art));
            let masked = |id: u64| {
                let mut n = rect(id);
                n.extras_mut().mask = Some(Box::new(OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true }));
                Arc::new(n)
            };
            let mut d = doc([12, 13, 14]);
            d.patterns[0].art = vec![masked(30), masked(31), placed_group(50, vec![measure(51, 13)])];
            d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"20": 2.0}));
            assert!(holds_placed_link(&d.patterns[0].art[2]));
            d.fix_next_id();
            let sets = [0, 1].map(|i| d.patterns[0].art[i].extras().mask.as_ref().unwrap().art.children().unwrap()[0].clone());
            assert_ne!(sets[0].id, sets[1].id);
            for set in &sets {
                assert_eq!(d.set_densities_in([&**set]).get(&set.id), Some(&serde_json::json!(2.0)), "{placed_in_mask} {:?}", set.id);
            }
        }
    }

    /// The art of a placed document as a save for an older version holds it: a group in a group that
    /// has its id.
    fn placed_group(id: u64, art: Vec<Arc<Node>>) -> Arc<Node> {
        Arc::new(Node::group(NodeId(id), vec![Arc::new(Node::group(NodeId(id), art))]))
    }

    /// A rectangle `id` with a dimension that measures object `node`.
    fn measure(id: u64, node: u64) -> Arc<Node> {
        use crate::dimension::{Dimension, DimensionSource};
        let mut n = rect(id);
        n.extras_mut().dimension = Some(Box::new(Dimension {
            mode: Default::default(),
            a: craft_geom::Point::ZERO,
            b: craft_geom::Point::new(10.0, 0.0),
            vertex: craft_geom::Point::ZERO,
            offset: 10.0,
            length: 10.0,
            options: Default::default(),
            source: Some(DimensionSource::Circle { node: NodeId(node) }),
            orientation: Default::default(),
            moved: None,
            inks: Default::default(),
        }));
        Arc::new(n)
    }

    /// The objects the dimension `n` measures.
    fn measured(n: &Node) -> Vec<NodeId> {
        n.extras().dimension.as_ref().unwrap().source.as_ref().map(crate::dimension::DimensionSource::nodes).unwrap_or_default()
    }

    /// A placed document's art in front of the document's object 10 has an object 10 too, as does
    /// a symbol it brought. The document's objects keep their ids and links, and the links of the
    /// art follow the new ids.
    #[test]
    fn the_documents_objects_keep_their_ids_before_placed_art() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id.0;
        let art = vec![Arc::new(rect(10)), Arc::new(rect(40)), wire(41, 10, 40), measure(42, 10), Arc::new(rect(0))];
        let own = [placed_group(20, art), Arc::new(rect(10)), wire(21, 10, 40), measure(22, 10)];
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = own.to_vec();
        d.symbols.push(Symbol { name: "placed:a/S".into(), art: Arc::new(rect(10)), dynamic: false });
        d.symbols.push(Symbol { name: "S".into(), art: Arc::new(rect(40)), dynamic: false });
        d.symbols.push(Symbol { name: "placed:a/T".into(), art: Arc::new(rect(43)), dynamic: false });
        d.fix_next_id();
        assert_eq!(own_ids(&d).len(), 14);
        let own = d.layers[0].children().unwrap();
        assert_eq!((d.layers[0].id.0, own[0].id.0, own[1].id.0), (layer, 20, 10));
        // The document's connector to an object outside the layer does not follow the art's object.
        assert_eq!(linked(&own[2]), [NodeId(10), NodeId(40)]);
        assert_eq!(measured(&own[3]), [NodeId(10)]);
        let art = &own[0].children().unwrap()[0];
        let ids = kids(art);
        assert_eq!(&ids[2..4], &[NodeId(41), NodeId(42)], "ids that nothing else has stay");
        assert!(ids[0] != NodeId(10) && ids[1] != NodeId(40), "{ids:?}");
        let art = art.children().unwrap();
        assert_eq!(linked(&art[2]), [ids[0], ids[1]]);
        assert_eq!(measured(&art[3]), [ids[0]]);
        assert_eq!((d.symbols[1].art.id, d.symbols[2].art.id), (NodeId(40), NodeId(43)));
        assert!(std::ptr::eq(d.node(NodeId(10)).unwrap(), &*d.layers[0].children().unwrap()[1]), "the id finds the document's object");
    }

    /// Placed twice, the art links its own objects each time. A mask in it is a tree of its own.
    #[test]
    fn placed_art_repeated_links_its_own_objects() {
        let mut d = Document::new(100.0, 100.0);
        let art = || {
            let mask = Node::group(NodeId(32), vec![Arc::new(rect(30)), wire(33, 30, 30)]);
            vec![Arc::new(rect(30)), wire(31, 30, 30), Arc::new(masked(34, mask))]
        };
        let own = [placed_group(20, art()), placed_group(21, art())];
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = own.to_vec();
        d.fix_next_id();
        assert_eq!(own_ids(&d).len(), 17);
        let groups = d.layers[0].children().unwrap();
        assert_eq!(groups.len(), 2);
        for g in groups {
            let art = g.children().unwrap()[0].children().unwrap();
            assert_eq!(linked(&art[1]), [art[0].id; 2]);
            let mask = art[2].extras().mask.as_ref().unwrap().art.children().unwrap();
            assert_eq!(linked(&mask[1]), [mask[0].id; 2]);
        }
        assert_eq!(groups[0].children().unwrap()[0].children().unwrap()[0].id, NodeId(30), "the first keeps the ids of its file");
    }

    /// An object of the file can have the id of the placed document. It is no placed art of its own:
    /// it, or what is in it, links objects of the whole art. A placed document inside the art is one,
    /// with that id too.
    #[test]
    fn an_object_with_the_id_of_its_placed_document_links_the_art_around_it() {
        let holder = |inner| Arc::new(Node::group(NodeId(20), vec![inner]));
        for linking in [wire(20, 30, 31), measure(20, 30), holder(wire(33, 30, 31)), holder(measure(33, 30))] {
            let mut d = Document::new(100.0, 100.0);
            let art = vec![Arc::new(rect(30)), Arc::new(rect(31)), linking];
            let own = [placed_group(20, art), Arc::new(rect(30)), Arc::new(rect(31))];
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = own.to_vec();
            d.fix_next_id();
            own_ids(&d);
            let own = d.layers[0].children().unwrap();
            assert_eq!((own[0].id, own[1].id, own[2].id), (NodeId(20), NodeId(30), NodeId(31)));
            let art = own[0].children().unwrap()[0].children().unwrap();
            assert!(art[0].id != NodeId(30) && art[1].id != NodeId(31));
            let linking = art[2].children().map_or(&art[2], |c| &c[0]);
            if linking.extras().connector.is_some() {
                assert_eq!(linked(linking), [art[0].id, art[1].id]);
            } else {
                assert_eq!(measured(linking), [art[0].id]);
            }
        }

        let mut d = Document::new(100.0, 100.0);
        let inner = placed_group(20, vec![Arc::new(rect(30)), wire(32, 30, 30)]);
        let own = [placed_group(20, vec![Arc::new(rect(30)), wire(33, 30, 20), inner]), Arc::new(rect(30))];
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = own.to_vec();
        d.fix_next_id();
        own_ids(&d);
        let art = d.layers[0].children().unwrap()[0].children().unwrap()[0].children().unwrap();
        assert_eq!(linked(&art[1]), [art[0].id, art[2].id]);
        let inner = art[2].children().unwrap()[0].children().unwrap();
        assert_eq!(linked(&inner[1]), [inner[0].id; 2]);
        assert!(inner[0].id != art[0].id && inner[0].id != NodeId(30));
    }

    /// The ruler guides of a file, which are not in the layers yet, keep their ids before the art of
    /// placed documents and before the new ids given out.
    #[test]
    fn saved_guides_keep_their_ids_before_placed_art() {
        let mut d = Document::new(100.0, 100.0);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![placed_group(20, vec![Arc::new(rect(30))])];
        d.saved_guides = [30, 31].map(|id| crate::Guide { id: Some(NodeId(id)), ..crate::Guide::new(true, id as f64) }).to_vec();
        d.next_id = 1;
        d.fix_next_id();
        assert_eq!(d.guides_into_nodes(), 2);
        own_ids(&d);
        for id in [30, 31] {
            assert_eq!(d.ruler_guide(NodeId(id)).map(|g| g.pos), Some(id as f64));
        }
    }

    /// The art of a placed document in a file saved with links to objects that the art lacks lets go
    /// of them on opening: their ids can be those of objects of the document, or of a placed document
    /// inside the art.
    #[test]
    fn opened_placed_art_lets_go_of_objects_outside_it() {
        let mut d = Document::new(100.0, 100.0);
        let inner = placed_group(33, vec![Arc::new(rect(34)), wire(35, 34, 30)]);
        let art = vec![Arc::new(rect(30)), wire(31, 30, 50), measure(32, 50), inner, wire(36, 34, 30)];
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![placed_group(20, art), Arc::new(rect(50)), wire(51, 50, 30)];
        d.fix_next_id();
        own_ids(&d);
        let ends = |n: &Node| {
            let c = n.extras().connector.unwrap();
            (c.start.map(|b| b.object.0), c.end.map(|b| b.object.0), c.keep_copied_route)
        };
        let own = d.layers[0].children().unwrap();
        assert_eq!(ends(&own[2]), (Some(50), Some(30), false), "the document's own links stay");
        let art = own[0].children().unwrap()[0].children().unwrap();
        assert_eq!(ends(&art[1]), (Some(30), None, true));
        assert!(measured(&art[2]).is_empty());
        assert_eq!(ends(&art[4]), (None, Some(30), true));
        assert_eq!(ends(&art[3].children().unwrap()[0].children().unwrap()[1]), (Some(34), None, true));
    }

    /// Only a group that is the one child of a group with its id is placed art. An object of the
    /// document that repeats the id of its layer or group some other way keeps its links.
    #[test]
    fn objects_with_the_id_of_their_parent_keep_their_links() {
        let group = |id, art| Arc::new(Node::group(NodeId(id), art));
        let layer = Document::new(100.0, 100.0).layers[0].id.0;
        let links = |id: u64| vec![wire(id, 30, 31), measure(id, 30)];
        let beside = vec![group(20, links(40)), Arc::new(rect(41))];
        for art in [links(layer), vec![group(layer, links(40))], vec![group(20, links(20))], vec![group(20, beside)]] {
            let mut d = Document::new(100.0, 100.0);
            let mut behind = Arc::clone(&d.layers[0]);
            Arc::make_mut(&mut behind).id = NodeId(50);
            *Arc::make_mut(&mut behind).children_mut().unwrap() = [30, 31].map(|id| Arc::new(rect(id))).to_vec();
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = art;
            d.layers.push(behind);
            d.fix_next_id();
            own_ids(&d);
            let mut seen = 0;
            d.visit_stored(|n, _| {
                if n.extras().connector.is_some() {
                    assert_eq!(linked(n), [NodeId(30), NodeId(31)]);
                    seen += 1;
                }
                if n.extras().dimension.is_some() {
                    assert_eq!(measured(n), [NodeId(30)]);
                    seen += 1;
                }
            });
            assert_eq!(seen, 2);
        }
    }

    /// A connector and a dimension stay linked to the first object of all layers with the id they
    /// name, when an object of their own layer or of a later one repeats it, or when it has no id.
    #[test]
    fn links_name_the_first_object_of_all_layers() {
        let mut d = Document::new(100.0, 100.0);
        let layer = |id, children: Vec<Arc<Node>>| {
            let mut layer = Node::clone(&d.layers[0]);
            layer.id = NodeId(id);
            *layer.children_mut().unwrap() = children;
            Arc::new(layer)
        };
        let layers = [
            layer(1, vec![Arc::new(rect(10)), wire(11, 10, 0), measure(12, 0)]),
            layer(2, vec![Arc::new(rect(10)), Arc::new(rect(0)), wire(13, 10, 0), measure(14, 10)]),
        ];
        d.layers = layers.to_vec();
        d.fix_next_id();
        own_ids(&d);
        let [first, second] = [0, 1].map(|i| d.layers[i].children().unwrap());
        let given = second[1].id;
        assert_eq!(first[0].id, NodeId(10));
        assert_ne!(second[0].id, NodeId(10));
        assert_eq!((linked(&first[1]), measured(&first[2])), ([NodeId(10), given], vec![given]));
        assert_eq!((linked(&second[2]), measured(&second[3])), ([NodeId(10), given], vec![NodeId(10)]));
    }

    #[test]
    fn renumbered_clipping_paint_in_a_group_stays_named() {
        let mut d = Document::new(100.0, 100.0);
        let clip = Arc::new(rect(11));
        let paint = Arc::new(Node::group(NodeId(12), vec![Arc::new(rect(10))]));
        let mut holder = Node::group(NodeId(13), vec![clip, paint]);
        holder.extras_mut().clip_paint_bounds = Some(Box::new(crate::ClipPaintBounds { clip: NodeId(11), paint: vec![NodeId(10)] }));
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(rect(10)), Arc::new(rect(11)), Arc::new(holder)];
        d.fix_next_id();
        assert_eq!(own_ids(&d).len(), 7);
        let holder = &d.layers[0].children().unwrap()[2];
        let parts = holder.children().unwrap();
        let bounds = holder.extras().clip_paint_bounds.as_ref().unwrap();
        assert_ne!(parts[0].id, NodeId(11));
        assert_eq!((bounds.clip, &bounds.paint), (parts[0].id, &kids(&parts[1])));
    }

    /// The clipping paint of a placed file stays named when an object of a document placed in that
    /// file has its id and keeps it.
    #[test]
    fn renumbered_clipping_paint_is_not_an_object_of_a_nested_placed_document() {
        let mut d = Document::new(100.0, 100.0);
        let paint = Arc::new(Node::group(NodeId(12), vec![Arc::new(rect(10))]));
        let mut holder = Node::group(NodeId(13), vec![Arc::new(rect(11)), placed_group(14, vec![Arc::new(rect(10))]), paint]);
        holder.extras_mut().clip_paint_bounds = Some(Box::new(crate::ClipPaintBounds { clip: NodeId(11), paint: vec![NodeId(10)] }));
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![placed_group(20, vec![Arc::new(holder)])];
        d.fix_next_id();
        own_ids(&d);
        let holder = &d.layers[0].children().unwrap()[0].children().unwrap()[0].children().unwrap()[0];
        let parts = holder.children().unwrap();
        assert_eq!(kids(&parts[1].children().unwrap()[0]), [NodeId(10)]);
        let bounds = holder.extras().clip_paint_bounds.as_ref().unwrap();
        assert_eq!((bounds.clip, &bounds.paint), (NodeId(11), &kids(&parts[2])));
    }

    /// Links in placed art to objects of its file that the art lacks are let go of: a connector with
    /// one end left keeps its route, and a dimension stays as it is drawn.
    #[test]
    fn placed_art_lets_go_of_objects_outside_it() {
        let mask = Node::group(NodeId(32), vec![Arc::new(rect(35)), wire(33, 35, 30)]);
        let mut art =
            Node::group(NodeId(10), vec![Arc::new(rect(30)), wire(31, 30, 10), wire(36, 98, 99), measure(34, 99), measure(37, 30), wire(38, 30, 30)])
                .with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        unlink_placed_art(&mut art);
        let kids = art.children().unwrap();
        let ends = |n: &Node| {
            let c = n.extras().connector.unwrap();
            (c.start.map(|b| b.object.0), c.end.map(|b| b.object.0), c.keep_copied_route)
        };
        // The group has the id of the placed document, which is not an object of the file.
        assert_eq!(ends(&kids[1]), (Some(30), None, true));
        assert_eq!(ends(&kids[2]), (None, None, false));
        assert_eq!(ends(&kids[5]), (Some(30), Some(30), false));
        assert_eq!((measured(&kids[3]), measured(&kids[4])), (vec![], vec![NodeId(30)]));
        assert_eq!(ends(&art.extras().mask.as_ref().unwrap().art.children().unwrap()[1]), (Some(35), None, true));
    }

    #[test]
    fn fix_next_id_repairs_masks_and_mounted_art_without_library_entries() {
        for mask in [true, false] {
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            let art = if mask { masked(10, rect(10)) } else { rect(10) };
            d.insert(Some(layer), 0, art).unwrap();
            if !mask {
                d.mounted_art = vec![(Arc::new(rect(10)), serde_json::json!({"kind":"brush"}))];
            }
            d.next_id = 1;
            REPAIR_LAYER_VISITS.with(|n| n.set(0));
            d.fix_next_id();
            assert!(REPAIR_LAYER_VISITS.with(std::cell::Cell::get) > 0, "mask: {mask}");
            let mut ids = vec![];
            d.visit_stored(|node, _| ids.push(node.id.0));
            assert_eq!(ids[1], 10);
            assert_eq!(ids.len(), ids.iter().copied().collect::<HashSet<_>>().len(), "{ids:?}");
            assert!(ids.iter().all(|id| *id < d.peek_next_id()));
        }
    }

    #[test]
    fn fix_next_id_gives_nested_duplicates_new_ids() {
        // The symbol's object repeats the layer's object, the design's has no id, and the pattern's
        // repeats the mask art's.
        let mut d = doc([10, 0, 11]);
        d.next_id = 1;
        d.fix_next_id();
        let mut ids = vec![];
        d.visit_stored(|n, _| ids.push(n.id.0));
        let unique: HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        assert!(!ids.contains(&0));
        assert_eq!(&ids[..3], &[d.layers[0].id.0, 10, 11], "the layer tree and the first mask art keep theirs");
        assert!(ids.iter().all(|id| *id < d.peek_next_id()), "{ids:?} {}", d.peek_next_id());
        // Ids already unique are kept, and a second pass changes nothing.
        let again = d.clone();
        assert_eq!(d.renumber_stored_duplicates(false), 0);
        assert_eq!(d, again);
    }

    /// Mounted art is found and changed by id after the other stored art, and numbering it gives
    /// its objects that repeat another stored object's id, or have none, new ids above the counter,
    /// leaving every other object's id and its own unique ones as they are.
    #[test]
    fn mounted_art_is_found_and_numbered_after_the_rest() {
        let mut d = doc([12, 13, 14]);
        let owner = serde_json::json!({ "kind": "brush" });
        d.mounted_art = vec![(Arc::new(masked(10, rect(0))), owner.clone()), (Arc::new(rect(15)), owner)];
        assert_eq!(d.stored_node(NodeId(15)).map(|(_, p)| p.root), Some(StoredRoot::Mounted(1)));
        let before = d.clone();
        assert_eq!(d.number_mounted_art(), 2);
        let mut ids = vec![];
        d.visit_stored(|n, _| ids.push(n.id.0));
        let unique: HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        assert_eq!(&ids[..6], &[d.layers[0].id.0, 10, 11, 12, 13, 14], "the other art keeps its ids");
        assert_eq!(ids[8], 15, "a unique id is kept");
        assert!(ids.iter().all(|id| *id < d.peek_next_id()), "{ids:?} {}", d.peek_next_id());
        assert!(Arc::ptr_eq(&d.symbols[0].art, &before.symbols[0].art) && Arc::ptr_eq(&d.mounted_art[1].0, &before.mounted_art[1].0));
        d.stored_node_mut(NodeId(15)).unwrap().name = Some("changed".into());
        assert_eq!(d.mounted_art[1].0.name.as_deref(), Some("changed"));
        assert_eq!(d.number_mounted_art(), 0, "a second pass changes nothing");
    }

    #[test]
    fn renumbered_objects_on_path_keep_their_path_and_members() {
        // A symbol's Objects on Path group whose path repeats the layer's object 10 and whose
        // member has no id.
        let mut d = doc([12, 13, 14]);
        let (path, member) = (rect(10), rect(0));
        let rec = crate::objects_on_path::ObjectsOnPath::new(path.id, &[&member], crate::objects_on_path::CENTER, 0.0);
        let mut g = Node::new(NodeId(15), crate::NodeKind::Group { children: vec![Arc::new(path), Arc::new(member)], clip: false });
        g.extras_mut().objects_on_path = Some(Box::new(rec));
        d.symbols[0].art = Arc::new(g);
        d.fix_next_id();
        let art = &d.symbols[0].art;
        let kids: Vec<NodeId> = art.children().unwrap().iter().map(|c| c.id).collect();
        assert!(kids.iter().all(|id| id.0 != 10 && id.0 != 0), "{kids:?}");
        let on_path = art.extras().objects_on_path.as_ref().unwrap();
        assert_eq!(on_path.path, kids[0]);
        assert_eq!(on_path.members.iter().map(|m| m.id).collect::<Vec<_>>(), [kids[1]]);
    }

    /// The children of `n`.
    fn kids(n: &Node) -> Vec<NodeId> {
        n.children().unwrap().iter().map(|c| c.id).collect()
    }

    #[test]
    fn a_renumbered_tracing_keeps_naming_what_it_made() {
        // A symbol's tracing made its second object, which repeats the layer's object 10.
        let mut d = doc([12, 13, 14]);
        let mut tracing = Node::group(NodeId(15), vec![Arc::new(rect(16)), Arc::new(rect(10))]);
        tracing.extras_mut().trace = Some(Box::new(serde_json::json!({})));
        tracing.set_trace_made(&crate::TraceMade::of([NodeId(10)]));
        d.symbols[0].art = Arc::new(tracing);
        d.fix_next_id();
        let art = &d.symbols[0].art;
        let ids = kids(art);
        assert!(ids[0] == NodeId(16) && ids[1] != NodeId(10), "{ids:?}");
        assert_eq!(art.trace_made(), Some(crate::TraceMade::of([ids[1]])));
    }

    /// A rectangle `id` linked as a connector from object `start` to object `end`.
    fn wire(id: u64, start: u64, end: u64) -> Arc<Node> {
        use crate::connector::{Binding, Connector, Port, Route};
        let to = |object| Some(Binding { object: NodeId(object), port: Port::Top });
        let mut n = rect(id);
        n.extras_mut().connector = Some(Connector { route: Route::Straight, start: to(start), end: to(end), keep_copied_route: false });
        Arc::new(n)
    }

    /// The objects the connector `n` links.
    fn linked(n: &Node) -> [NodeId; 2] {
        let c = n.extras().connector.unwrap();
        [c.start.unwrap().object, c.end.unwrap().object]
    }

    #[test]
    fn renumbered_objects_keep_their_connectors() {
        // The symbol's object 10 repeats the layer's, as does the object 10 in its mask art. Each
        // connector links the object of its own tree; 99 is an object neither has.
        let mut d = doc([12, 13, 14]);
        let mask = Node::group(NodeId(20), vec![Arc::new(rect(10)), wire(21, 10, 99)]);
        let nested = Arc::new(Node::group(NodeId(22), vec![wire(23, 10, 16)]));
        let art =
            Node::group(NodeId(15), vec![Arc::new(rect(10)), Arc::new(rect(16)), nested]).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        d.symbols[0].art = Arc::new(art);
        let layer = Arc::clone(&d.layers[0]);
        d.fix_next_id();
        let art = &d.symbols[0].art;
        let (own, nested) = (kids(art), &art.children().unwrap()[2]);
        assert_ne!(own[0], NodeId(10));
        assert_eq!(linked(&nested.children().unwrap()[0]), [own[0], NodeId(16)]);
        let mask = &art.extras().mask.as_ref().unwrap().art;
        let in_mask = kids(mask);
        assert!(in_mask[0] != NodeId(10) && in_mask[0] != own[0], "{in_mask:?}");
        assert_eq!(linked(&mask.children().unwrap()[1]), [in_mask[0], NodeId(99)]);
        assert!(Arc::ptr_eq(&d.layers[0], &layer), "the layer tree is not copied");
    }

    /// A rectangle `id` that a Transform effect with Random on moves.
    fn random_rect(id: u64) -> Node {
        let mut n = rect(id);
        let params = serde_json::json!({"random": true, "moveH": 100});
        n.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params, visible: true });
        n
    }

    /// Borrowed objects get new ids, in opacity masks too, and the others keep theirs. A connector
    /// follows, and a random move becomes the one drawn under the old id.
    #[test]
    fn borrowed_objects_get_ids_of_their_own() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(40);
        let moved = random_rect(11).with_mask(Some(Box::new(OpacityMask::new(random_rect(12), true))));
        let mut art = Node::group(NodeId(30), vec![Arc::new(moved), Arc::new(rect(31)), wire(13, 11, 31)]);
        let renamed = d.renumber_borrowed(&mut art, |id| id.0 < 20);

        assert_eq!(renamed.iter().map(|(old, _)| old.0).collect::<Vec<_>>(), [11, 12, 13]);
        let new: HashSet<u64> = renamed.iter().map(|(_, new)| new.0).collect();
        assert_eq!(new, HashSet::from([40, 41, 42]));
        assert_eq!(d.peek_next_id(), 43);
        let [moved, plain, line] = art.children().unwrap().as_slice() else { panic!("three objects") };
        let mask = &moved.extras().mask.as_ref().unwrap().art;
        assert_eq!([moved.id, mask.id, line.id], [renamed[0].1, renamed[1].1, renamed[2].1]);
        assert_eq!([art.id, plain.id], [NodeId(30), NodeId(31)]);
        assert_eq!(linked(line), [moved.id, plain.id]);
        for (n, old) in [(moved, 11), (mask, 12)] {
            let params = &n.appearance.effects[0].params;
            assert_eq!(params["random"], false);
            assert_eq!(params["moveH"], serde_json::json!(100.0 * crate::random_transform::share(old, 2)));
        }
        assert_eq!(d.renumber_borrowed(&mut art, |id| id.0 < 20), []);
    }

    /// Two groups hold the same object 11 and a dimension that measures it. Each dimension measures the
    /// object of its own group, and one outside both measures the first.
    #[test]
    fn borrowed_dimensions_measure_the_object_of_their_own_group() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(40);
        let part = || Arc::new(Node::group(NodeId(12), vec![Arc::new(rect(11)), measure(13, 11)]));
        let mut art = Node::group(NodeId(30), vec![part(), part(), measure(14, 11), measure(15, 99)]);
        assert_eq!(d.renumber_borrowed(&mut art, |id| id.0 < 20).len(), 8);

        let [first, second, beside, outside] = art.children().unwrap().as_slice() else { panic!("four objects") };
        let [(a, by_a), (b, by_b)] = [first, second].map(|part| {
            let [object, dimension] = part.children().unwrap().as_slice() else { panic!("an object and its dimension") };
            (object.id, measured(dimension))
        });
        assert_ne!(a, b);
        assert_eq!([by_a, by_b], [[a], [b]]);
        assert_eq!(measured(beside), [a]);
        assert_eq!(measured(outside), [NodeId(99)], "an object that is not in the art");
    }

    /// Art beside the borrowed objects is not copied.
    #[test]
    fn art_beside_borrowed_objects_stays_shared() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(40);
        let beside = Arc::new(Node::group(NodeId(31), vec![Arc::new(random_rect(32))]));
        let mut art = Node::group(NodeId(30), vec![Arc::clone(&beside), Arc::new(random_rect(11))]);
        let renamed = d.renumber_borrowed(&mut art, |id| id.0 < 20);
        assert_eq!(renamed, [(NodeId(11), NodeId(40))]);
        assert_eq!(kids(&art), [NodeId(31), NodeId(40)]);
        assert!(Arc::ptr_eq(&art.children().unwrap()[0], &beside));
    }

    /// A blend with a random effect in a key becomes the group of its keys and steps, which take the
    /// shares they drew with: the key those of its old id and the step those of the id 0. Any other blend
    /// stays one.
    #[test]
    fn borrowed_blends_with_random_keys_become_groups() {
        for random in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            d.raise_next_id(40);
            let keys = [(11, 0.0), (12, 40.0)].map(|(id, x)| {
                let mut key = if random { random_rect(id) } else { rect(id) };
                key.transform(craft_geom::Affine::translate((x, 0.0)), false);
                Arc::new(key)
            });
            let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(1), ..Default::default() };
            let blend = Node::new(NodeId(13), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
            let mut art = Node::group(NodeId(30), vec![Arc::new(blend)]);
            let borrowed = |id: NodeId| id.0 < 20;
            let renamed = d.renumber_borrowed(&mut art, borrowed);
            let blend = &art.children().unwrap()[0];
            assert!(matches!(blend.kind, NodeKind::Blend { .. }));
            if random {
                assert_eq!(renamed, [(NodeId(13), NodeId(40))]);
                assert_eq!(d.peek_next_id(), 41);
                assert_eq!(kids(blend), [NodeId(11), NodeId(12)]);
            } else {
                assert_eq!(renamed, [(NodeId(13), NodeId(42)), (NodeId(11), NodeId(40)), (NodeId(12), NodeId(41))]);
                assert_eq!(kids(blend), [NodeId(40), NodeId(41)]);
            }

            assert_eq!(art.holds_random_blend(&borrowed), random);
            assert!(art.group_random_blends(&borrowed));
            assert!(!art.holds_random_blend(&borrowed));
            let renamed = d.renumber_borrowed(&mut art, borrowed);
            let blend = &art.children().unwrap()[0];
            if random {
                assert!(matches!(blend.kind, NodeKind::Group { .. }));
                assert_eq!(blend.id, NodeId(40));
                assert_eq!(renamed, [(NodeId(11), NodeId(41)), (NodeId(0), NodeId(42)), (NodeId(12), NodeId(43))]);
                assert_eq!(kids(blend), [NodeId(41), NodeId(42), NodeId(43)]);
                assert_eq!(d.peek_next_id(), 44);
                for (n, old) in blend.children().unwrap().iter().zip([11, 0, 12]) {
                    let effect = n.appearance.effects.first().expect("the effect stays");
                    assert_eq!(effect.params["random"], false);
                    assert_eq!(effect.params["moveH"], serde_json::json!(100.0 * crate::random_transform::share(old, 2)));
                }
            } else {
                assert!(matches!(blend.kind, NodeKind::Blend { .. }));
                assert_eq!(renamed, []);
                assert_eq!(d.peek_next_id(), 43);
            }
        }
    }

    /// What a repeat copies gets new ids and keeps its random effect, which each copy draws under the id 0.
    #[test]
    fn borrowed_repeat_sources_keep_their_random_effects() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(40);
        let source = random_rect(11).with_mask(Some(Box::new(OpacityMask::new(random_rect(12), true))));
        let look = [source.appearance.clone(), source.extras().mask.as_ref().unwrap().art.appearance.clone()];
        let repeat = crate::pattern::RepeatSpec::grid(vec![Arc::new(source)], 0.0, 0.0);
        let mut art = Node::new(NodeId(13), NodeKind::Repeat(repeat));
        let renamed = d.renumber_borrowed(&mut art, |id| id.0 < 20);
        assert_eq!(renamed.iter().map(|(old, _)| old.0).collect::<Vec<_>>(), [13, 11, 12]);
        let source = &art.children().unwrap()[0];
        let mask = &source.extras().mask.as_ref().unwrap().art;
        assert_eq!([art.id, source.id, mask.id], [renamed[0].1, renamed[1].1, renamed[2].1]);
        assert_eq!([source.appearance.clone(), mask.appearance.clone()], look);
    }

    /// A blend whose only random effect is on what a repeat in a key copies stays a blend with new ids.
    #[test]
    fn borrowed_blends_of_repeats_with_random_sources_stay_blends() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(40);
        let repeat = crate::pattern::RepeatSpec::grid(vec![Arc::new(random_rect(11))], 0.0, 0.0);
        let keys = vec![Arc::new(Node::new(NodeId(12), NodeKind::Repeat(repeat))), Arc::new(rect(13))];
        let mut art = Node::new(NodeId(14), NodeKind::Blend { children: keys, spec: Box::default() });
        let borrowed = |id: NodeId| id.0 < 20;
        assert!(!art.holds_random_blend(&borrowed));
        let renamed = d.renumber_borrowed(&mut art, borrowed);
        assert_eq!(renamed.iter().map(|(old, _)| old.0).collect::<Vec<_>>(), [14, 12, 11, 13]);
        assert_eq!(kids(&art), [renamed[1].1, renamed[3].1]);
    }

    /// The objects in the opacity mask of a second object take new ids when two objects share the mask, in memory or
    /// as a file has it. [`Document::fix_next_id_keeping_random`] gives their random effects the values drawn under
    /// the old ids. After [`Document::fix_next_id`] they stay random, and so does an object outside masks after both.
    #[test]
    fn objects_in_a_shared_mask_can_keep_their_random_values_under_new_ids() {
        let mask = OpacityMask::new(random_rect(20), true);
        let in_memory = [30, 31].map(|id| Arc::new(rect(id).with_mask(Some(Box::new(mask.clone())))));
        let in_a_file = [30, 31].map(|id| Arc::new(masked(id, random_rect(20))));
        let random = random_rect(20).appearance;
        for (how, art) in [("in memory", in_memory), ("in a file", in_a_file)] {
            for keep in [true, false] {
                let mut d = doc([12, 13, 14]);
                d.symbols[0].art = Arc::new(random_rect(10));
                d.patterns[0].art = art.to_vec();
                if keep {
                    d.fix_next_id_keeping_random();
                } else {
                    d.fix_next_id();
                }
                own_ids(&d);
                assert_eq!(d.symbols[0].art.appearance, random, "{how} {keep}: the symbol");
                let [first, second] = [0, 1].map(|i| d.patterns[0].art[i].extras().mask.as_ref().unwrap().art.clone());
                assert_eq!((first.id, &first.appearance), (NodeId(20), &random), "{how} {keep}");
                let params = &second.appearance.effects[0].params;
                let drawn = if keep { serde_json::json!(100.0 * crate::random_transform::share(20, 2)) } else { serde_json::json!(100) };
                assert_eq!((&params["random"], &params["moveH"]), (&serde_json::json!(!keep), &drawn), "{how} {keep}");
            }
        }
    }

    /// In the opacity mask of the second object, what a repeat copies and the keys of a blend stay random, since the
    /// copies and the steps draw under the id 0.
    #[test]
    fn repeat_sources_and_blend_keys_in_a_shared_mask_stay_random() {
        let repeat = Node::new(NodeId(21), NodeKind::Repeat(crate::pattern::RepeatSpec::grid(vec![Arc::new(random_rect(22))], 0.0, 0.0)));
        let keys = vec![Arc::new(random_rect(24)), Arc::new(rect(25))];
        let blend = Node::new(NodeId(23), NodeKind::Blend { children: keys, spec: Box::default() });
        let mask = OpacityMask::new(Node::group(NodeId(20), vec![Arc::new(repeat), Arc::new(blend), Arc::new(random_rect(26))]), true);
        let mut d = doc([12, 13, 14]);
        d.patterns[0].art = [30, 31].map(|id| Arc::new(rect(id).with_mask(Some(Box::new(mask.clone()))))).into();
        d.fix_next_id_keeping_random();
        own_ids(&d);
        let random = |n: &Node| {
            let mut effects = vec![];
            n.extras().mask.as_ref().unwrap().art.walk(&mut |n| effects.extend(n.appearance.effects.iter().map(|e| e.params["random"] == true)));
            effects
        };
        let [first, second] = [0, 1].map(|i| random(&d.patterns[0].art[i]));
        assert_eq!((first, second), (vec![true, true, true], vec![true, true, false]), "the repeat's source, the blend's key and a path");
    }

    /// Too few ids left below the largest one: no object gets one that another can have.
    #[test]
    fn borrowed_objects_keep_their_ids_when_too_few_are_left() {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(MAX_NEXT_ID - 1);
        let mut art = Node::group(NodeId(30), vec![Arc::new(rect(11)), Arc::new(rect(12))]);
        let before = art.clone();
        assert_eq!(d.renumber_borrowed(&mut art, |id| id.0 < 20), []);
        assert_eq!(art, before);
        assert_eq!(d.peek_next_id(), MAX_NEXT_ID - 1);
    }

    #[test]
    fn comparable_art_differs_by_what_names_its_objects_and_not_by_ids() {
        use crate::objects_on_path::{CENTER, ObjectsOnPath};
        // An Objects on Path group whose child `path` is the path and whose other child is on it.
        let on_path = |ids: [u64; 3], path: usize| {
            let children = [Arc::new(rect(ids[1])), Arc::new(rect(ids[2]))];
            let record = ObjectsOnPath::new(children[path].id, &[&children[1 - path]], CENTER, 0.0);
            let mut g = Node::group(NodeId(ids[0]), children.to_vec());
            g.extras_mut().objects_on_path = Some(Box::new(record));
            g
        };
        let first = comparable_art(&on_path([3, 4, 5], 0));
        assert_eq!(first, comparable_art(&on_path([9, 8, 7], 0)));
        assert_ne!(first, comparable_art(&on_path([3, 4, 5], 1)), "the other child is the path");

        let linked = |ids: [u64; 4], end: usize| {
            let wire = wire(ids[3], ids[1], ids[end]);
            comparable_art(&Node::group(NodeId(ids[0]), vec![Arc::new(rect(ids[1])), Arc::new(rect(ids[2])), wire]))
        };
        assert_eq!(linked([3, 4, 5, 6], 2), linked([9, 8, 7, 12], 2));
        assert_ne!(linked([3, 4, 5, 6], 2), linked([3, 4, 5, 6], 1), "the connector ends on another object");

        // A link out of the art is not one to the object at the place its id counts to.
        let outside = |end: u64| comparable_art(&Node::group(NodeId(30), vec![Arc::new(rect(31)), Arc::new(rect(32)), wire(33, 31, end)]));
        assert!((1..=4).all(|id| outside(id) != outside(32)));
        assert_ne!(outside(1), outside(2), "two objects outside");
    }

    #[test]
    fn comparable_art_leaves_out_what_files_do_not_keep() {
        let type_in_mask = |id: u64, measured: bool| {
            let mut t = crate::TextObject::point(craft_geom::Point::new(0.0, 10.0), "Hi", crate::CharStyle::default());
            let mut mark = crate::InlineArt::new("Mark");
            mark.bounds = measured.then_some(Rect::new(0.0, 0.0, 5.0, 5.0));
            t.runs.push(crate::TextRun::inline(mark, crate::CharStyle::default()));
            if measured {
                t.cached_bounds = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
                t.cached_baselines = vec![(craft_geom::Point::ZERO, craft_geom::Point::new(10.0, 0.0))];
                t.cached_ink = Some((Rect::ZERO, None));
            }
            masked(id, Node::new(NodeId(id + 1), crate::NodeKind::Text(Box::new(t))))
        };
        assert_eq!(comparable_art(&type_in_mask(3, true)), comparable_art(&type_in_mask(8, false)));
        let mesh = |session: u64| {
            let mut n = rect(3);
            n.extras_mut().mesh_grid = Some((session, craft_geom::Affine::IDENTITY));
            n.extras_mut().expanded_mesh_session = Some((session, NodeId(session), NodeId(3)));
            n
        };
        assert_eq!(comparable_art(&mesh(1)), comparable_art(&mesh(2)));
        assert_eq!(comparable_art(&mesh(1)), comparable_art(&rect(8)));
    }
}

#[cfg(test)]
mod copied_art_id_tests {
    use super::*;

    #[test]
    fn copied_art_leaves_the_whole_tree_unmodified_when_it_cannot_fit() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raise_next_id(MAX_NEXT_ID - 1);
        let child = Arc::new(Node::group(NodeId(6), vec![]));
        let mut tree = Arc::new(Node::group(NodeId(7), vec![child]));
        let original = Arc::clone(&tree);
        let mut ids = CopiedArtIds::new(&doc, []);
        assert!(!ids.number(std::slice::from_mut(&mut tree)));
        assert!(Arc::ptr_eq(&tree, &original));
        let mut single = Arc::new(Node::group(NodeId(9), vec![]));
        assert!(ids.number(std::slice::from_mut(&mut single)));
        assert_eq!(single.id, NodeId(MAX_NEXT_ID - 1));
        let original = Arc::clone(&single);
        assert!(!ids.number(std::slice::from_mut(&mut single)));
        assert!(Arc::ptr_eq(&single, &original));
    }
}
