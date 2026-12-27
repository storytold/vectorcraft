//! Every object a document stores, wherever it is kept: in the layers, in opacity-mask art, and in
//! the art of symbols, graph designs and pattern swatches. [`Document::node`] finds objects in the
//! layer tree only; the lookups here find the others by their ids too, which
//! [`Document::fix_next_id`] keeps unique across all of them.

use std::collections::HashSet;
use std::sync::Arc;

use super::limits::MAX_NEXT_ID;
use super::{Document, Node, NodeId, OpacityMask, VariantLookup};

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

/// The steps from `n` to the first node in [`visit`] order with id `id`, and the object whose mask
/// holds it last on the way.
fn find(n: &Node, id: NodeId, steps: &mut Vec<Step>, mask_of: &mut Option<NodeId>) -> bool {
    if n.id == id {
        return true;
    }
    if let Some(m) = &n.extras().mask {
        steps.push(Step::Mask);
        let before = *mask_of;
        *mask_of = Some(n.id);
        if find(&m.art, id, steps, mask_of) {
            return true;
        }
        *mask_of = before;
        steps.pop();
    }
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        steps.push(Step::Child(i));
        if find(c, id, steps, mask_of) {
            return true;
        }
        steps.pop();
    }
    false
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

/// Gives every node from `root` down that `fresh` names, by its place in [`visit`] order, a new id
/// from `next`. What names the nodes by id follows: blend matches, Objects on Path groups, the
/// objects a trace made, and connectors.
fn renumber(root: &mut Arc<Node>, fresh: &impl Fn(usize) -> bool, next: &mut impl FnMut() -> u64) {
    let old = Arc::clone(root);
    renumber_from(root, fresh, &mut 0, next);
    if !Arc::ptr_eq(&old, root) && holds_connector(&old) {
        follow_connectors(&old, root);
    }
}

/// Whether `n`, anything below it or their opacity-mask art is a connector.
fn holds_connector(n: &Node) -> bool {
    n.extras().connector.is_some()
        || n.extras().mask.as_ref().is_some_and(|m| holds_connector(&m.art))
        || n.children().into_iter().flatten().any(|c| holds_connector(c))
}

/// Points the connectors of the tree `new` at the objects they named in `old`, the same tree before
/// its nodes took new ids. The art of each opacity mask is a tree of its own, as it is when it is
/// copied ([`Document::reid`]). A link to an object outside its tree stays as it is.
fn follow_connectors(old: &Node, new: &mut Arc<Node>) {
    let mut ids = std::collections::HashMap::new();
    let mut pairs = vec![(old, &**new)];
    while let Some((was, is)) = pairs.pop() {
        // An id that repeats names the first object that has it.
        ids.entry(was.id).or_insert(is.id);
        if let (Some(a), Some(b)) = (was.children(), is.children()) {
            pairs.extend(a.iter().zip(b).rev().map(|(a, b)| (&**a, &**b)));
        }
    }
    follow_connectors_in(old, new, &ids);
}

/// [`follow_connectors`] for the node `new` and those below it, with the new ids of the tree's nodes
/// by their old ones. Only the nodes on the way to a change are copied.
fn follow_connectors_in(old: &Node, new: &mut Arc<Node>, ids: &std::collections::HashMap<NodeId, NodeId>) {
    if let Some(was) = new.extras().connector {
        let mut connector = was;
        for link in [&mut connector.start, &mut connector.end].into_iter().flatten() {
            link.object = ids.get(&link.object).copied().unwrap_or(link.object);
        }
        if connector != was {
            Arc::make_mut(new).extras_mut().connector = Some(connector);
        }
    }
    if let (Some(was), Some(is)) = (&old.extras().mask, &new.extras().mask) {
        let mut art = Arc::clone(&is.art);
        follow_connectors(&was.art, &mut art);
        if !Arc::ptr_eq(&art, &is.art)
            && let Some(m) = Arc::make_mut(new).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            m.art = art;
        }
    }
    for (i, was) in old.children().into_iter().flatten().enumerate() {
        let Some(is) = new.children().and_then(|c| c.get(i)) else { break };
        let mut child = Arc::clone(is);
        follow_connectors_in(was, &mut child, ids);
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

/// `art` to compare with other art whatever ids the objects of each have: its objects, those of
/// opacity-mask art included, are numbered by their place, and what names them by id follows
/// ([`renumber`]), so art still differs when, say, another child is the path of an Objects on Path
/// group. A link to an object outside `art` keeps the id it names. Blends take the matches they draw
/// with. The comparison leaves out type measurements (including inline graphic sizes), expanded
/// mesh session state, and Filled Lines tags that can be absent from the same drawn graph art.
pub fn comparable_art(art: &Node) -> Node {
    let mut art = art.clone();
    settle(&mut art);
    let mut root = Arc::new(art);
    // Above every id a document gives out, so that a link out of `art` never reads as one into it.
    let mut next = MAX_NEXT_ID;
    renumber(&mut root, &|_| true, &mut || take_id(&mut next));
    Arc::unwrap_or_clone(root)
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

/// [`renumber`] from `n` down, counting nodes from `*count`, without the connectors; only the nodes
/// on the way to a change are copied. Each part below is renumbered through a second handle, so a
/// new pointer marks a change.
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
    let mut renamed = std::collections::HashMap::new();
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
        && let Some(extras) = node.extras_if_any()
    {
        if let Some(bounds) = &mut extras.clip_paint_bounds {
            bounds.rename(&renamed);
        }
        if let Some(on_path) = &mut extras.objects_on_path {
            on_path.rename(&renamed);
        }
    }
    if let Some((old, made)) = traced {
        let mut previous = vec![];
        let mut updated = vec![];
        old.walk(&mut |node| previous.push(node.id));
        node.walk(&mut |node| updated.push(node.id));
        node.set_trace_made(&crate::TraceMade::of(
            previous.into_iter().zip(updated).skip(1).filter(|(old, _)| made.contains(*old)).map(|(_, new)| new),
        ));
    }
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
        for (root, r) in self.stored_roots().filter(|(_, r)| !variants.is_variant_art(self, *r)) {
            let (mut steps, mut mask_of) = (vec![], None);
            if find(root, id, &mut steps, &mut mask_of) {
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

    /// Stored object `id` (see [`Self::visit_stored`]) with its place: one in the layer tree as
    /// [`Self::node`] finds it, else the first in visiting order. The objects of a symbol variant's art
    /// are not found ([`Self::is_variant_art`]).
    pub fn stored_node(&self, id: NodeId) -> Option<(&Arc<Node>, StoredPlace)> {
        let (place, steps) = self.stored_path(id)?;
        let root = self.stored_roots().find(|(_, r)| *r == place.root)?.0;
        Some((at(root, &steps)?, place))
    }

    /// [`Self::stored_node`] to change; the nodes on the way are copied when shared.
    pub fn stored_node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let (place, steps) = self.stored_path(id)?;
        at_mut(self.stored_root_mut(place.root)?, &steps)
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
        self.stored_roots().map(|(_, root)| self.root_in_knockout_group(root)).collect()
    }

    fn root_in_knockout_group(&self, root: StoredRoot) -> bool {
        match root {
            StoredRoot::Layer(_) => self.page_knockout,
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
        let mut enclosing = self.root_in_knockout_group(root);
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

    /// Gives the objects outside the layer tree (in opacity-mask art and in the art of symbols,
    /// graph designs and patterns) whose id is 0, past the id range, or already taken by an object
    /// visited before them (the layer tree's own objects first) a new id, so every stored object
    /// can be named by its id. Returns how many changed; the id counter then stands above them.
    pub(crate) fn renumber_stored_duplicates(&mut self) -> usize {
        self.renumber_duplicates_in(|_| true)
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
        self.renumber_duplicates_in(|r| matches!(r, StoredRoot::Mounted(_)))
    }

    /// [`Self::renumber_stored_duplicates`] for the roots `pick` holds for only; the objects of the
    /// others still count as taken.
    fn renumber_duplicates_in(&mut self, pick: impl Fn(StoredRoot) -> bool) -> usize {
        #[cfg(test)]
        tests::REPAIR_LAYER_VISITS.with(|n| n.set(0));
        let mut seen: HashSet<NodeId> = HashSet::new();
        for l in &self.layers {
            l.walk(&mut |n| {
                #[cfg(test)]
                tests::REPAIR_LAYER_VISITS.with(|n| n.set(n.get() + 1));
                seen.insert(n.id);
            });
        }
        self.slices.iter().for_each(|s| {
            seen.insert(s.id);
        });
        // Per root, the visiting indices of the nodes that take a new id.
        let mut fresh: Vec<(StoredRoot, HashSet<usize>)> = vec![];
        for (root, r) in self.stored_roots() {
            let (mut i, mut here, take) = (0, HashSet::new(), pick(r));
            visit(root, StoredPlace { root: r, mask_of: None }, &mut |n, place| {
                if !place.in_layers() && (n.id.0 == 0 || n.id.0 >= MAX_NEXT_ID || !seen.insert(n.id)) && take {
                    here.insert(i);
                }
                i += 1;
            });
            if !here.is_empty() {
                fresh.push((r, here));
            }
        }
        let total = fresh.iter().map(|(_, f)| f.len()).sum();
        if total == 0 {
            return 0;
        }
        // No id left to give: the objects keep theirs rather than share one given out later.
        if self.peek_next_id().saturating_add(total as u64) > MAX_NEXT_ID {
            return 0;
        }
        let mut next = self.peek_next_id();
        for (r, f) in fresh {
            if let Some(root) = self.stored_root_mut(r) {
                renumber(root, &|i| f.contains(&i), &mut || take_id(&mut next));
            }
        }
        self.raise_next_id(next);
        total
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
        let mut children: Vec<Arc<Node>> = (100..356).map(|id| Arc::new(rect(id))).collect();
        // Historically the repair leaves ordinary layer IDs alone, even malformed ones.
        children.extend([Arc::new(rect(100)), Arc::new(rect(0)), Arc::new(rect(MAX_NEXT_ID))]);
        *layer.children_mut().unwrap() = children;
        d.next_id = 1;
        let before = Arc::clone(&d.layers[0]);
        REPAIR_LAYER_VISITS.with(|n| n.set(0));
        d.fix_next_id();
        assert_eq!(d.peek_next_id(), 356);
        assert!(Arc::ptr_eq(&d.layers[0], &before));
        assert_eq!(REPAIR_LAYER_VISITS.with(std::cell::Cell::get), 0, "ordinary art needs no stored duplicate repair");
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
        assert_eq!(d.renumber_stored_duplicates(), 0);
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
