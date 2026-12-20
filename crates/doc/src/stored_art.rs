//! Every object a document stores, wherever it is kept: in the layers, in opacity-mask art, and in
//! the art of symbols, graph designs and pattern swatches. [`Document::node`] finds objects in the
//! layer tree only; the lookups here find the others by their ids too, which
//! [`Document::fix_next_id`] keeps unique across all of them.

use std::collections::HashSet;
use std::sync::Arc;

use super::limits::MAX_NEXT_ID;
use super::{Document, Node, NodeId, OpacityMask};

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

/// Gives every node from `n` down that `fresh` names a new id from `next`, counting nodes in
/// [`visit`] order from `*count`; only the nodes on the way to one are copied. Each part below is
/// renumbered through a second handle, so a new pointer marks a change.
fn renumber(n: &mut Arc<Node>, fresh: &impl Fn(usize) -> bool, count: &mut usize, next: &mut impl FnMut() -> u64, copied: bool) {
    let own = fresh(*count);
    *count += 1;
    let mask = n.extras().mask.as_ref().and_then(|m| {
        let mut art = Arc::clone(&m.art);
        renumber(&mut art, fresh, count, next, copied);
        (!Arc::ptr_eq(&art, &m.art)).then_some(art)
    });
    let mut slots = vec![];
    // Children's new ids by their old ones, for an Objects on Path group, which names its path and
    // members by id. An id another child keeps still names that child.
    let mut renamed = std::collections::HashMap::new();
    let mut kept = HashSet::new();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let mut new = Arc::clone(c);
        renumber(&mut new, fresh, count, next, copied);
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
    let traced = copied.then(|| n.trace_made().map(|made| (Arc::clone(n), made))).flatten();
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
        && let Some(on_path) = node.extras_if_any().and_then(|e| e.objects_on_path.as_mut())
    {
        on_path.rename(&renamed);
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
        renumber(root, &|_| true, &mut 0, &mut next, true);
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
    pub fn visit_stored_where<'a>(&'a self, include: impl Fn(&Node, Option<&OpacityMask>, bool) -> bool, mut f: impl FnMut(&'a Node)) {
        for (root, r) in self.stored_roots() {
            visit_where(root, StoredPlace { root: r, mask_of: None }, None, matches!(r, StoredRoot::Symbol(_)), &include, &mut |n, _| f(n));
        }
    }

    /// Where object `id` is stored: the root, and the steps from it.
    fn stored_path(&self, id: NodeId) -> Option<(StoredPlace, Vec<Step>)> {
        if let Some(path) = self.index_path(id) {
            let (first, rest) = path.split_first()?;
            return Some((StoredPlace { root: StoredRoot::Layer(*first), mask_of: None }, rest.iter().map(|i| Step::Child(*i)).collect()));
        }
        // Not in the layer tree: in mask art (in the layers too) or in a definition's art.
        for (root, r) in self.stored_roots() {
            let (mut steps, mut mask_of) = (vec![], None);
            if find(root, id, &mut steps, &mut mask_of) {
                return Some((StoredPlace { root: r, mask_of }, steps));
            }
        }
        None
    }

    /// Stored object `id` (see [`Self::visit_stored`]) with its place: one in the layer tree as
    /// [`Self::node`] finds it, else the first in visiting order.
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
                renumber(root, &|i| f.contains(&i), &mut 0, &mut || take_id(&mut next), false);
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
