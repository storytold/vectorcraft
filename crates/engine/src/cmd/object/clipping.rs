//! After an edit, a clip group or clipping layer keeps its clipping path wherever the edit puts it
//! among its members, and stops clipping when the edit takes the clipping path out of it.
//! Explicit blend starts follow the same key members when the edit reorders them.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::compound::release_clip;
use crate::cmd::intertwine::fit_freed_wraps;
use crate::cmd::textwrap_results::with_dropped;

/// [`Document::mark_clipping_replacement`]. A clip whose clipping path became art is released
/// ([`refresh`]).
pub(crate) fn mark_replacement(doc: &mut Document, roots: &[NodeId], replacement: &mut Node) {
    doc.mark_clipping_replacement(roots, replacement);
}

/// Transfers indexed once per edit, preserving their order when a conversion records an
/// intermediate identity. Separate clips do not scan each other's transfers.
struct Replacements(HashMap<NodeId, Vec<(usize, NodeId)>>);

impl Replacements {
    fn new(transfers: &[(NodeId, NodeId)]) -> Self {
        let mut by_source: HashMap<NodeId, Vec<(usize, NodeId)>> = HashMap::new();
        for (order, &(source, result)) in transfers.iter().enumerate() {
            by_source.entry(source).or_default().push((order, result));
        }
        Self(by_source)
    }

    /// `source` and each object that took its place in turn, the last one last.
    fn chain(&self, source: NodeId) -> Vec<NodeId> {
        let mut chain = vec![source];
        let mut last = source;
        let mut after = None;
        while let Some(entries) = self.0.get(&last) {
            let next = after.map_or(0, |after| entries.partition_point(|(order, _)| *order <= after));
            let Some(&(order, result)) = entries.get(next) else { break };
            // Orders increase even for self-transfers and cycles, so a query always terminates.
            after = Some(order);
            last = result;
            chain.push(result);
        }
        chain
    }
}

/// What becomes of a clip the edit changed.
enum Outcome {
    /// Its member at this index is its clipping path.
    Keep(usize),
    /// It stops clipping; the clipping path it had, when the edit moved it elsewhere.
    Release(Option<NodeId>),
}

/// What [`refresh`] changes, found before it changes anything.
#[derive(Default)]
struct Changes {
    /// Objects to mark as clipping paths.
    mark: Vec<NodeId>,
    /// Objects to take the mark off.
    unmark: Vec<NodeId>,
    /// Clip groups and clipping layers to release.
    release: Vec<NodeId>,
    /// Explicit blend starts to follow the same key member after a reorder.
    starts: Vec<(NodeId, usize, u32)>,
    /// The blends whose starts count the reordered members already ([`Document::numbered_starts`]).
    numbered: HashSet<NodeId>,
    /// The clipping paths of those, moved out of them.
    moved_out: Vec<NodeId>,
    /// Releasing an ordinary group must not change its scripting type.
    makes_tracing: bool,
}

/// After any edit ([`crate::Session::edit`]), for each layer and group the edit changed:
/// - A clip group or clipping layer whose clipping path is still one of its members, with no other
///   member recorded as its replacement, keeps it, wherever it now is among them: reordering them,
///   or putting art below the clipping path, changes nothing that shows. The clipping path is marked ([`Node::set_clipping_path`]) when its
///   place no longer makes it the one the clip finds ([`Node::clipping_path_index`]), and any other
///   member marked as one (a copy of it) loses the mark.
/// - One whose clipping path the edit deleted, or moved out (into another layer or group, or into
///   a group or another object made of it and art inside the clip), is released as Release Clipping Mask releases it
///   ([`release_clip`]), so no other member becomes its clipping path. The clipping path the edit
///   moved loses the mark, unless it is the clipping path of the clip it went into (Group makes one of the
///   clipping path and all the art it clips).
/// - When a conversion explicitly records the identity of the art it made of the clipping path
///   (such as type's outlines), that art is the clipping path. When it made members of the
///   clipping path's parts (a compound path released), the explicitly recorded bottom one is. When it
///   explicitly wrapped the clipping path in a new member (Group, Make Compound Path), that member is,
///   and the clip clips by its shape as before; the path inside it loses the mark. Without a
///   record, a marked member the edit made is the clipping path, unless it is an unchanged copy of a
///   clipping path ([`Document::clipping_copies`]).
/// - A layer or group that starts clipping in the edit (Make Clipping Mask) keeps the clipping path
///   it was made with, and its other members lose the mark.
/// - In a layer or group that doesn't clip, an object the edit put there loses the mark: a copy of
///   a clipping path, or one taken out of its clip, is a plain object. In one the edit stopped from
///   clipping, every member loses it.
///
/// Layers and groups the edit did not change are not visited. The recorded replacements stay for
/// the passes of the same edit that call this again after they change art. A release that would turn an
/// ordinary image group into a tracing returns an error so the edit rolls back atomically.
pub(crate) fn refresh(before: &Document, doc: &mut Document) -> crate::Result<()> {
    let mut out = Changes { numbered: doc.numbered_starts.iter().copied().collect(), ..Default::default() };
    let replacements = Replacements::new(&doc.clipping_replacements);
    walk(before, doc, &before.layers, &doc.layers, &replacements, &mut out);
    if out.makes_tracing
        || out.release.iter().any(|id| {
            doc.node(*id).is_some_and(|n| {
                let mut released = n.clone();
                released.set_clips(false);
                crate::cmd::is_trace_group(&released)
            })
        })
    {
        return Err(crate::EngineError::Other("releasing this clipping mask can make a tracing; rename the group first".into()));
    }
    for &(id, key, start) in &out.starts {
        if let Some(NodeKind::Blend { spec, .. }) = doc.node_mut(id).map(|n| &mut n.kind) {
            spec.starts[key] = Some(start);
        }
    }
    for id in &out.release {
        release_clip(doc, *id);
    }
    mark(doc, &out.mark, true);
    mark(doc, &out.unmark, false);
    for path in out.moved_out {
        let clips_there = doc.parent_of(path).and_then(|p| doc.node(p)).and_then(Node::clipping_path).is_some_and(|c| c.id == path);
        if !clips_there {
            mark(doc, &[path], false);
        }
    }
    Ok(())
}

/// [`decide`] for the objects with members among `after` (the list `before` was before the edit)
/// and inside them that are not the same nodes as before, outer ones first.
fn walk<'a>(old: &'a Document, doc: &Document, before: &'a [Arc<Node>], after: &[Arc<Node>], replacements: &Replacements, out: &mut Changes) {
    let mut by_id: Option<HashMap<NodeId, &'a Arc<Node>>> = None;
    for (i, a) in after.iter().enumerate() {
        let b = match before.get(i) {
            Some(b) if b.id == a.id => Some(b),
            _ => by_id.get_or_insert_with(|| before.iter().map(|b| (b.id, b)).collect()).get(&a.id).copied(),
        };
        if b.is_some_and(|b| Arc::ptr_eq(b, a)) {
            continue;
        }
        let Some(children) = a.children() else { continue };
        // One the edit moved is found wherever it was (one the edit made, with an id given out
        // after `old`, is not looked for).
        let was = b.map(|b| &**b).or_else(|| if a.id.0 < old.peek_next_id() { old.node(a.id) } else { None });
        if let Some(was) = was {
            out.makes_tracing |= was.clips() && crate::cmd::is_trace_group(a);
            remap_starts(was, a, out);
        }
        decide(was, a, (old, doc), replacements, out);
        walk(old, doc, was.and_then(Node::children).map_or(&[], Vec::as_slice), children, replacements, out);
    }
}

/// An explicit start keeps its member when an edit reorders a blend key's children, unless the edit
/// numbered it for their new order.
fn remap_starts(before: &Node, after: &Node, out: &mut Changes) {
    if out.numbered.contains(&after.id) {
        return;
    }
    let (NodeKind::Blend { children: old, spec: was }, NodeKind::Blend { children: new, spec: now }) = (&before.kind, &after.kind) else { return };
    for (key, start) in now.starts.iter().enumerate() {
        let Some(start) = *start else { continue };
        if was.starts.get(key) != Some(&Some(start)) {
            continue;
        }
        let Some((b, a)) = old.get(key).zip(new.get(key)).filter(|(b, a)| b.id == a.id) else { continue };
        if Arc::ptr_eq(b, a) {
            continue;
        }
        let moved = vectorcraft_doc::blend::reordered_start(b, a, start as usize);
        if let Ok(moved) = u32::try_from(moved)
            && moved != start
        {
            out.starts.push((after.id, key, moved));
        }
    }
}

/// What [`refresh`] changes in `now`, an object with members that the edit changed (`was`: it
/// before the edit, if it was in the document). `docs`: the document before the edit and after it.
fn decide(was: Option<&Node>, now: &Node, docs: (&Document, &Document), replacements: &Replacements, out: &mut Changes) {
    let Some(children) = now.children() else { return };
    // A guide-only layer still has a stored flag to release when its mask left.
    if !matches!(now.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. }) {
        // Its clipping path stays in one that clipped before the edit.
        let was = was.filter(|w| !w.clips());
        let came = |c: &&Arc<Node>| was.and_then(Node::children).is_none_or(|w| w.iter().all(|o| o.id != c.id));
        out.unmark.extend(children.iter().filter(|c| c.is_clipping_path()).filter(came).map(|c| c.id));
        return;
    }
    match outcome(was, now, docs, replacements) {
        Some(Outcome::Keep(k)) => {
            if now.clipping_path_index() != Some(k) {
                out.mark.extend(children.get(k).map(|c| c.id));
            }
            out.unmark.extend(children.iter().enumerate().filter(|(i, c)| *i != k && c.is_clipping_path()).map(|(_, c)| c.id));
        }
        Some(Outcome::Release(path)) => {
            out.release.push(now.id);
            out.moved_out.extend(path);
        }
        None => {}
    }
}

/// What becomes of `now`, a clip group or clipping layer the edit changed, which was `was` before
/// it, in the document `old` that the edit made `doc`. None when neither state identifies a
/// clipping path.
fn outcome(was: Option<&Node>, now: &Node, (old, doc): (&Document, &Document), replacements: &Replacements) -> Option<Outcome> {
    let children = now.children()?;
    let before = was.filter(|w| w.clips()).and_then(Node::clipping_path).map(|n| n.id);
    // A clip made in this edit: as it was made.
    let Some(path) = before else { return now.clipping_path_index().map(Outcome::Keep) };
    // A conversion may retain its source, elsewhere (Stencil Bridges' hidden originals) or in this
    // clip (a patch that gives it another clipping path). Its last recorded replacement in this
    // parent takes precedence over the source. Later ones elsewhere are another clip's: a patch can
    // take the clipping path of a clip inside this one for it, and give that clip another.
    let chain = replacements.chain(path);
    let in_chain = |(i, c): (usize, &Arc<Node>)| chain.iter().rposition(|id| *id == c.id).map(|at| (at, i));
    if let Some((_, i)) = children.iter().enumerate().filter_map(in_chain).max() {
        return Some(Outcome::Keep(i));
    }
    // A conversion that marks the art it makes of the clipping path says as much without a record. A
    // mark on an object from before the edit doesn't: it is an old one, or came from another clip. Nor
    // does the mark that an unchanged copy of a clipping path has from its source.
    let marked = |c: &Arc<Node>| c.is_clipping_path() && c.id.0 >= old.peek_next_id() && !doc.clipping_copies.contains(&c.id);
    if let Some(i) = children.iter().position(marked) {
        return Some(Outcome::Keep(i));
    }
    if doc.node(path).is_some() {
        return Some(Outcome::Release(Some(path)));
    }
    // A new child at the old index alone does not identify a replacement for a deleted mask.
    Some(Outcome::Release(None))
}

/// Takes text wrap options off art that no longer clips in `doc` as it did in `before`, the document before
/// the edit, as far as the work limit needs it ([`fit_freed_wraps`]). Returns whether it took any off.
///
/// Type wraps around a clip group by its clipping path, and around a clipping path that clips to where its
/// members overlap by that overlap. Once they do not clip, type wraps around all their members.
pub(crate) fn fit_released(before: &Document, doc: &mut Arc<Document>) -> crate::Result<bool> {
    let released = released(before, doc);
    if released.is_empty() {
        return Ok(false);
    }
    let ((), dropped) = with_dropped(|| fit_freed_wraps(before, Arc::make_mut(doc), released))?;
    Ok(dropped)
}

/// Returns the clip groups and overlap clipping paths that stop clipping after the edit from `before` to
/// `doc` ([`fit_released`]), with or without text wrap options. The outermost surviving descendants stand
/// for a clip group or clipping path that is gone.
pub(crate) fn released(before: &Document, doc: &Document) -> Vec<NodeId> {
    let mut out = vec![];
    let lookup = ReleaseLookup { doc, nodes: OnceCell::new() };
    unclipped(&before.layers, &doc.layers, &lookup, &mut out);
    // A removed clip group and its removed overlap path can expose the same descendants.
    let mut seen = HashSet::new();
    out.retain(|id| seen.insert(*id));
    out
}

struct ReleaseLookup<'a> {
    doc: &'a Document,
    nodes: OnceCell<HashMap<NodeId, &'a Node>>,
}

impl<'a> ReleaseLookup<'a> {
    /// The first missing ID triggers one tree walk for the remaining lookups.
    fn node(&self, id: NodeId) -> Option<&'a Node> {
        if let Some(nodes) = self.nodes.get() {
            return nodes.get(&id).copied();
        }
        self.doc.node(id).or_else(|| {
            let nodes = self.nodes.get_or_init(|| {
                let mut nodes = HashMap::new();
                self.doc.walk(|node| {
                    nodes.entry(node.id).or_insert(node);
                });
                nodes
            });
            nodes.get(&id).copied()
        })
    }
}

/// Collects the objects of [`released`] among and inside the container's `before` members. `after` holds
/// the container's current members. Objects that the edit did not change are not visited.
fn unclipped(before: &[Arc<Node>], after: &[Arc<Node>], lookup: &ReleaseLookup<'_>, out: &mut Vec<NodeId>) {
    let mut by_id: Option<HashMap<NodeId, &Arc<Node>>> = None;
    for (i, was) in before.iter().enumerate() {
        let Some(children) = was.children() else { continue };
        let beside = match after.get(i) {
            Some(n) if n.id == was.id => Some(n),
            _ => by_id.get_or_insert_with(|| after.iter().map(|n| (n.id, n)).collect()).get(&was.id).copied(),
        };
        let now = beside.map(|n| &**n).or_else(|| lookup.node(was.id));
        if now.is_some_and(|n| std::ptr::eq(n, &**was)) {
            continue;
        }
        if was.clips() && !was.is_layer() {
            match now {
                Some(n) if n.clips() => {}
                Some(n) => out.push(n.id),
                None => surviving_descendants(was, lookup, out),
            }
        }
        if let Some(path) = was.clipping_path().filter(|path| path.holds_clip_overlap()) {
            let clips = |n: &Node| {
                n.holds_clip_overlap()
                    && lookup.doc.parent_of(n.id).and_then(|p| lookup.node(p)).and_then(Node::clipping_path).is_some_and(|c| c.id == n.id)
            };
            match lookup.node(path.id) {
                Some(n) if clips(n) => {}
                Some(n) => out.push(n.id),
                None => surviving_descendants(path, lookup, out),
            }
        }
        unclipped(children, now.and_then(Node::children).map_or(&[], Vec::as_slice), lookup, out);
    }
}

/// Adds the outermost descendants of `node` that still exist in the edited document.
fn surviving_descendants(node: &Node, lookup: &ReleaseLookup<'_>, out: &mut Vec<NodeId>) {
    for child in node.children().into_iter().flatten() {
        if lookup.node(child.id).is_some() {
            out.push(child.id);
        } else {
            surviving_descendants(child, lookup, out);
        }
    }
}

/// Mark the objects `ids` as clipping paths, or take the mark off them.
fn mark(doc: &mut Document, ids: &[NodeId], on: bool) {
    for id in ids {
        if let Some(n) = doc.node_mut(*id)
            && n.is_clipping_path() != on
        {
            n.set_clipping_path(on);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeId, Replacements};

    #[test]
    fn replacement_index_follows_ordered_chains_without_accepting_later_alternatives() {
        let (a, b, c, other) = (NodeId(1), NodeId(2), NodeId(3), NodeId(4));
        let index = Replacements::new(&[(a, b), (b, c), (a, other), (c, c)]);
        assert_eq!(index.chain(a), [a, b, c, c], "the original transfer follows its intermediate result");
        assert_eq!(index.chain(other), [other], "unrecorded art has no replacement");
        assert_eq!(Replacements::new(&[]).chain(a), [a]);
        let cycle = Replacements::new(&[(a, b), (b, a)]);
        assert_eq!(cycle.chain(a), [a, b, a], "only later transfers may be followed, even in a cycle");
        assert_eq!(cycle.chain(b), [b, a]);
    }
}
