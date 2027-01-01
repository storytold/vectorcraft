//! A cache of every node's index path, so a lookup by id checks one path instead of walking the
//! tree.
//!
//! The tree is edited in many places through public fields, so the cache can't be kept in step
//! with it. It is checked instead: a cached path is used only while the node at that path still
//! has the id (a check as deep as the tree). A path that no longer checks out rebuilds the cache,
//! and an id the cache doesn't have (added since, or removed) is looked up by walking.
//! An id that appears more than once (a damaged file) is never cached, so lookups keep returning
//! its first place in tree order.
//!
//! The path a walk finds for an id the table doesn't have is kept beside the table, shared by every
//! document that reads it, and checked the same way before it is used. Documents that each start
//! from the same copy and add the same object (every preview of a drag starts from the document as
//! it was at the press) then find that object without walking the tree.
//!
//! [`crate::Document::remove_many`] keeps the cache and notes the nodes it removes, so the cache
//! places each node after a removed sibling one lower and finds no path for a removed node or one
//! inside it. Once the removed nodes are half the cache's entries, the cache is let go. The first
//! lookup with no cache builds it and answers from it.
//!
//! The one case a cached lookup can answer differently from a walk: a second node with an
//! existing id put in the tree *after* the cache was built, earlier in tree order than the first.
//! The lookup then returns the original node (also one with that id) instead of the new one. The
//! same holds for an id the table doesn't have: once a walk in one document has found it, a copy
//! that holds a second node with that id earlier in tree order gets the node at the path the walk
//! found. The app never makes such a node (paste and duplicate give new ids, undo restores whole
//! trees); duplicated ids come from damaged files, which are cached afresh when opened.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, RwLock};

use crate::{Node, NodeId};

/// Hasher for node ids: one multiply, by a number chosen at random once per run (a document's ids
/// are its author's, and a fixed multiplier lets them be picked to collide). The default SipHash
/// dominated the cost of building the cache.
#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(multiplier());
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
}

/// The odd multiplier of [`IdHasher`], random per run.
fn multiplier() -> u64 {
    static KEY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *KEY.get_or_init(|| std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0x9e37_79b9_7f4a_7c15_u64) | 1)
}

/// A map keyed by node id with [`IdHasher`].
pub type IdMap<V> = HashMap<NodeId, V, BuildHasherDefault<IdHasher>>;
/// A set of node ids with [`IdHasher`].
pub type IdSet = HashSet<NodeId, BuildHasherDefault<IdHasher>>;

/// The children removed from each parent since the table was built: the parent's entry (`u32::MAX`
/// for the top-level layers) and the removed children's indices in the table, sorted.
type Gaps = HashMap<u32, Vec<u32>>;

/// The cache as a document reads it: the table, and the nodes removed from the tree since it was
/// built. A node's index among its siblings is its index in the table less the removed siblings
/// before it.
#[derive(Clone)]
pub(crate) struct Paths {
    table: Arc<Table>,
    gaps: Arc<Gaps>,
    /// The index paths that walks found for ids the table doesn't have, at most [`ADDED_PATHS`] of
    /// them. Every document that reads the table reads them too, and checks a path against its own
    /// tree before using it.
    added: Arc<RwLock<IdMap<Vec<usize>>>>,
}

/// The most paths [`Paths`] keeps for ids its table doesn't have; one more lets the kept ones go.
pub(crate) const ADDED_PATHS: usize = 4096;

/// Where each node was when the cache was built: its parent's entry (`u32::MAX` for a top-level
/// layer) and its index among its siblings. One flat table, so building it allocates nothing per
/// node.
#[derive(Default)]
struct Table {
    /// Each id's entry in `at`; `None` for an id that appears more than once.
    ids: IdMap<Option<u32>>,
    at: Vec<(u32, u32)>,
}

impl Paths {
    /// The index path of `id`: `Some(None)` when the id appears more than once, `None` when it
    /// isn't in the table or it, or a node it is in, was removed.
    pub(crate) fn get(&self, id: &NodeId) -> Option<Option<Vec<usize>>> {
        let e = (*self.table.ids.get(id)?)?;
        note_path_copy();
        let mut path = Vec::new();
        let mut cur = e;
        // Each step goes to a parent entry, made before its children: at most `at.len()` steps.
        for _ in 0..=self.table.at.len() {
            let Some(&(parent, i)) = self.table.at.get(cur as usize) else { return Some(None) };
            path.push(self.shifted(parent, i)? as usize);
            if parent == u32::MAX {
                path.reverse();
                return Some(Some(path));
            }
            cur = parent;
        }
        Some(None)
    }
    /// The node with `id` in `layers` at the place the table has for it, found without copying its index path: `None`
    /// when the table does not have one place for `id`, its path is deeper than [`NODE_IN_DEPTH`], or the node there
    /// does not have the id (the tree changed). The caller then looks it up as [`crate::Document::index_path`] does.
    pub(crate) fn node_in<'a>(&self, layers: &'a [Arc<Node>], id: NodeId) -> Option<&'a Node> {
        self.placed_in(layers, id).map(|(_, node)| node)
    }
    /// The parent of `id` using either cached path: `Some(None)` for a top-level layer, or `None` if neither path works.
    pub(crate) fn parent_in(&self, layers: &[Arc<Node>], id: NodeId) -> Option<Option<NodeId>> {
        self.placed_in(layers, id).or_else(|| self.added_place_in(layers, id)).map(|(parent, _)| parent.map(|p| p.id))
    }
    /// The node of [`Paths::node_in`] and, before it, the node that holds it: `Some((None, node))` for a top-level layer.
    /// `None` as for `node_in`.
    fn placed_in<'a>(&self, layers: &'a [Arc<Node>], id: NodeId) -> Option<(Option<&'a Node>, &'a Node)> {
        let mut cur = (*self.table.ids.get(&id)?)?;
        let mut steps = [0u32; NODE_IN_DEPTH];
        let mut depth = 0;
        loop {
            let &(parent, i) = self.table.at.get(cur as usize)?;
            *steps.get_mut(depth)? = self.shifted(parent, i)?;
            depth += 1;
            if parent == u32::MAX {
                break;
            }
            cur = parent;
        }
        let mut path = steps[..depth].iter().rev();
        let mut node: &Node = layers.get(*path.next()? as usize)?;
        let mut parent = None;
        for &i in path {
            parent = Some(node);
            node = node.children()?.get(i as usize)?;
        }
        (node.id == id).then_some((parent, node))
    }
    /// Where the table has `id` as it was built: its parent's entry and its index among its
    /// siblings then; `None` when the id isn't in the table or appears more than once.
    pub(crate) fn table_place(&self, id: &NodeId) -> Option<(u32, u32)> {
        let e = (*self.table.ids.get(id)?)?;
        self.table.at.get(e as usize).copied()
    }
    pub(crate) fn contains_key(&self, id: &NodeId) -> bool {
        self.table.ids.contains_key(id)
    }
    pub(crate) fn len(&self) -> usize {
        self.table.ids.len()
    }
    /// The entry of `id` in the table: `Some(None)` when the id appears more than once, `None`
    /// when it isn't in the table.
    pub(crate) fn entry(&self, id: &NodeId) -> Option<Option<u32>> {
        self.table.ids.get(id).copied()
    }
    /// Entry `e`'s parent entry (`u32::MAX` for a top-level layer) and its index among its
    /// siblings; `None` when the node at `e` was removed.
    pub(crate) fn place(&self, e: u32) -> Option<(u32, u32)> {
        let (parent, i) = self.table.at.get(e as usize).copied()?;
        Some((parent, self.shifted(parent, i)?))
    }
    /// The index among its siblings of the child of `parent` at index `i` in the table: `i` less
    /// the removed children before it, or `None` when that child was removed.
    fn shifted(&self, parent: u32, i: u32) -> Option<u32> {
        let Some(gone) = self.gaps.get(&parent) else { return Some(i) };
        match gone.binary_search(&i) {
            Ok(_) => None,
            Err(k) => Some(i - k as u32),
        }
    }
    /// The index path a walk found for `id`, an id the table doesn't have ([`Paths::note_added`]);
    /// the caller checks that the node there has the id.
    pub(crate) fn added(&self, id: &NodeId) -> Option<Vec<usize>> {
        let path = self.added.read().ok()?.get(id)?.clone();
        note_path_copy();
        Some(path)
    }
    /// The node with `id` in `layers` at the path [`Paths::added`] has for it, found without copying
    /// the path: `None` when there is none or the node there does not have the id.
    pub(crate) fn added_node_in<'a>(&self, layers: &'a [Arc<Node>], id: NodeId) -> Option<&'a Node> {
        self.added_place_in(layers, id).map(|(_, node)| node)
    }
    /// The added node and its parent, found by borrowing the cached path.
    fn added_place_in<'a>(&self, layers: &'a [Arc<Node>], id: NodeId) -> Option<(Option<&'a Node>, &'a Node)> {
        let added = self.added.read().ok()?;
        let (first, rest) = added.get(&id)?.split_first()?;
        let mut node: &Node = layers.get(*first)?;
        let mut parent = None;
        for &i in rest {
            parent = Some(node);
            node = node.children()?.get(i)?;
        }
        (node.id == id).then_some((parent, node))
    }
    /// Keep `path`, which a walk found for `id`, when the table doesn't have `id`. Past
    /// [`ADDED_PATHS`] ids, the kept paths are let go first.
    pub(crate) fn note_added(&self, id: NodeId, path: &[usize]) {
        if self.table.ids.contains_key(&id) {
            return;
        }
        let Ok(mut added) = self.added.write() else { return };
        if added.len() >= ADDED_PATHS && !added.contains_key(&id) {
            added.clear();
        }
        added.insert(id, path.to_vec());
    }
}

/// Lookups that had to walk (the cache didn't have the id, or its path no longer checks out)
/// before the cache is rebuilt: a rebuild costs a few walks, so rebuilding only after a few keeps
/// a lookup's cost within a small factor of a walk whatever the edit pattern (say, delete an
/// object and look the next one up, again and again).
const MISSES_PER_REBUILD: u32 = 4;

// Not carried: only tests read it.
thread_local! {
    /// [`tree_walks`] of this thread.
    static TREE_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times lookups by id on this thread have walked a document's tree, reading up to all of
/// its nodes: one count per search of the tree and per rebuild of the cache. An edit that looks its
/// objects up one at a time counts about one walk per object; one that looks them all up at once
/// counts a few.
pub fn tree_walks() -> u64 {
    TREE_WALKS.get()
}

/// Adds one to [`tree_walks`].
pub(crate) fn note_tree_walk() {
    TREE_WALKS.set(TREE_WALKS.get().saturating_add(1));
}

// Not carried: only tests read it.
thread_local! {
    /// [`path_lookups`] of this thread.
    static PATH_LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`crate::Document::index_path`] has run on this thread, the lookups that
/// [`crate::Document::node`] and [`crate::Document::ancestry`] make through it included.
pub fn path_lookups() -> u64 {
    PATH_LOOKUPS.get()
}

/// Adds one to [`path_lookups`].
pub(crate) fn note_path_lookup() {
    PATH_LOOKUPS.set(PATH_LOOKUPS.get().saturating_add(1));
}

/// The deepest index path [`Paths::node_in`] follows without copying it.
const NODE_IN_DEPTH: usize = 32;

// Not carried: only tests read it.
thread_local! {
    /// [`path_copies`] of this thread.
    static PATH_COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many index paths the lookup cache has copied out on this thread, one for each [`crate::Document::index_path`]
/// that it answered. [`crate::Document::node`] reads the node from the cache without one.
pub fn path_copies() -> u64 {
    PATH_COPIES.get()
}

/// Adds one to [`path_copies`].
fn note_path_copy() {
    PATH_COPIES.set(PATH_COPIES.get().saturating_add(1));
}

/// The cache, shared by clones of a document (each checks every path it uses against its own tree),
/// the lookups that missed it, and the nodes removed from the tree since it was built.
#[derive(Default)]
pub struct IdIndex(RwLock<Option<Arc<Paths>>>, std::sync::atomic::AtomicU32, std::sync::atomic::AtomicUsize);

impl IdIndex {
    /// The current cache, if one was built.
    pub(crate) fn get(&self) -> Option<Arc<Paths>> {
        self.0.read().ok().and_then(|g| g.clone())
    }

    /// Let go of the cache (a document kept in the undo history): the next lookup builds it again.
    pub(crate) fn clear(&self) {
        if let Ok(mut g) = self.0.write() {
            *g = None;
        }
        self.1.store(0, std::sync::atomic::Ordering::Relaxed);
        self.2.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    /// Note the nodes removed from the tree while the cache is kept (their entries go stale); true
    /// when the stale entries are half the cache or more, and it's time to let it go. `count(limit)`
    /// counts the removed nodes, and may stop once it reaches `limit`, the number that makes half.
    /// With no cache, `count` isn't called.
    pub(crate) fn removed(&self, count: impl FnOnce(usize) -> usize) -> bool {
        let Some(paths) = self.get() else { return false };
        let half = paths.len().div_ceil(2);
        let n = count(half.saturating_sub(self.2.load(std::sync::atomic::Ordering::Relaxed)));
        self.2.fetch_add(n, std::sync::atomic::Ordering::Relaxed).saturating_add(n) >= half
    }

    /// Whether a cache was built (and not cleared since).
    pub(crate) fn is_built(&self) -> bool {
        self.0.read().is_ok_and(|g| g.is_some())
    }

    /// Note the nodes that [`crate::Document::remove_many`] took out of the tree, each as its place
    /// in the table ([`Paths::table_place`]): the cache then places their later siblings one lower
    /// for each, and has no path for them or the nodes in them. With no cache, it does nothing.
    pub(crate) fn take_out(&self, gone: &[(u32, u32)]) {
        let Ok(mut g) = self.0.write() else { return };
        let Some(paths) = g.as_mut() else { return };
        // Clones of the document keep the cache as it was.
        let gaps = Arc::make_mut(&mut Arc::make_mut(paths).gaps);
        let mut gone = gone.to_vec();
        gone.sort_unstable();
        // One merge of sorted lists per parent, so a removal of many children costs one pass.
        for run in gone.chunk_by(|a, b| a.0 == b.0) {
            let Some(&(parent, _)) = run.first() else { continue };
            let list = gaps.entry(parent).or_default();
            let old = std::mem::take(list);
            list.reserve(old.len() + run.len());
            let (mut a, mut b) = (old.into_iter().peekable(), run.iter().map(|&(_, i)| i).peekable());
            loop {
                let next = match (a.peek(), b.peek()) {
                    (Some(x), Some(y)) if x <= y => a.next(),
                    (Some(_), Some(_)) | (None, Some(_)) => b.next(),
                    (Some(_), None) => a.next(),
                    (None, None) => break,
                };
                if let Some(i) = next
                    && list.last() != Some(&i)
                {
                    list.push(i);
                }
            }
        }
    }

    /// Rebuild the cache from `layers` (one walk) and return it.
    pub(crate) fn rebuild(&self, layers: &[Arc<Node>]) -> Arc<Paths> {
        fn walk(nodes: &[Arc<Node>], parent: u32, out: &mut Table) {
            for (i, n) in nodes.iter().enumerate() {
                let e = out.at.len() as u32;
                out.at.push((parent, i as u32));
                out.ids.entry(n.id).and_modify(|x| *x = None).or_insert(Some(e));
                if let Some(ch) = n.children() {
                    walk(ch, e, out);
                }
            }
        }
        note_tree_walk();
        let mut table = Table::default();
        walk(layers, u32::MAX, &mut table);
        let out = Arc::new(Paths { table: Arc::new(table), gaps: Arc::default(), added: Arc::default() });
        if let Ok(mut g) = self.0.write() {
            *g = Some(out.clone());
        }
        self.1.store(0, std::sync::atomic::Ordering::Relaxed);
        self.2.store(0, std::sync::atomic::Ordering::Relaxed);
        out
    }

    /// Note a lookup that had to walk (an id the cache didn't have, or a path that no longer
    /// checks out); true when it's time to rebuild.
    pub(crate) fn missed(&self) -> bool {
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 >= MISSES_PER_REBUILD
    }
}

impl Clone for IdIndex {
    fn clone(&self) -> Self {
        IdIndex(RwLock::new(self.get()), Default::default(), self.2.load(std::sync::atomic::Ordering::Relaxed).into())
    }
}

/// A cache, not document content: two documents are equal whatever their caches hold.
impl PartialEq for IdIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for IdIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdIndex")
    }
}
