//! After an edit, a clip group or clipping layer keeps its clipping path wherever the edit puts it
//! among its members, and stops clipping when the edit takes the clipping path out of it.
//! Explicit blend starts follow the same key members when the edit reorders them.

use std::collections::HashMap;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::compound::release_clip;

/// Record the source and result identities and carry the clipping role onto the conversion result. Only a mask in
/// the destination parent qualifies; selecting a clip group itself does not make its result a mask.
pub(crate) fn mark_replacement(doc: &mut Document, roots: &[NodeId], replacement: &mut Node) {
    let mask = roots.last().and_then(|id| doc.parent_of(*id)).and_then(|id| doc.node(id)).and_then(Node::clipping_path);
    let source = mask.filter(|mask| roots.contains(&mask.id)).map(|mask| mask.id);
    replacement.set_clipping_path(source.is_some());
    if let Some(source) = source {
        doc.clipping_replacements.push((source, replacement.id));
    }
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

    fn result(&self, mut source: NodeId) -> NodeId {
        let mut after = None;
        while let Some(entries) = self.0.get(&source) {
            let next = after.map_or(0, |after| entries.partition_point(|(order, _)| *order <= after));
            let Some(&(order, result)) = entries.get(next) else { break };
            // Orders increase even for self-transfers and cycles, so a query always terminates.
            after = Some(order);
            source = result;
        }
        source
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
    /// The clipping paths of those, moved out of them.
    moved_out: Vec<NodeId>,
}

/// After any edit ([`crate::Session::edit`]), for each layer and group the edit changed:
/// - A clip group or clipping layer whose clipping path is still one of its members keeps it,
///   wherever it now is among them: reordering them, or putting art below the clipping path,
///   changes nothing that shows. The clipping path is marked ([`Node::set_clipping_path`]) when its
///   place no longer makes it the one the clip finds ([`Node::clipping_path_index`]), and any other
///   member marked as one (a copy of it) loses the mark.
/// - One whose clipping path the edit deleted, or moved out (into another layer or group, or into
///   a group made of it and art inside the clip), is released as Release Clipping Mask releases it
///   ([`release_clip`]), so no other member becomes its clipping path. The clipping path the edit
///   moved loses the mark, unless it is the clipping path of the clip it went into.
/// - When a conversion explicitly records the identity of the art it made of the clipping path
///   (such as type's outlines), that art is the clipping path. When it made members of the
///   clipping path's parts (a compound path released), the bottom one is, wherever it is. When it
///   wrapped the clipping path alone in a new member (Group, Make Compound Path), that member is,
///   and the clip clips by its shape as before; the path inside it loses the mark.
/// - A layer or group that starts clipping in the edit (Make Clipping Mask) keeps the clipping path
///   it was made with, and its other members lose the mark.
/// - In a layer or group that doesn't clip, an object the edit put there loses the mark: a copy of
///   a clipping path, or one taken out of its clip, is a plain object.
///
/// Layers and groups the edit did not change are not visited.
pub(crate) fn refresh(before: &Document, doc: &mut Document) {
    let mut out = Changes::default();
    let replacements = Replacements::new(&doc.clipping_replacements);
    walk(before, doc, &before.layers, &doc.layers, &replacements, &mut out);
    for &(id, key, start) in &out.starts {
        if let Some(NodeKind::Blend { spec, .. }) = doc.node_mut(id).map(|n| &mut n.kind) {
            spec.starts[key] = Some(start);
        }
    }
    doc.clipping_replacements.clear();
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
            remap_starts(was, a, out);
        }
        decide(was, a, doc, replacements, out);
        walk(old, doc, was.and_then(Node::children).map_or(&[], Vec::as_slice), children, replacements, out);
    }
}

/// An explicit start keeps its member when an edit reorders a blend key's children.
fn remap_starts(before: &Node, after: &Node, out: &mut Changes) {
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
/// before the edit, if it was in the document).
fn decide(was: Option<&Node>, now: &Node, doc: &Document, replacements: &Replacements, out: &mut Changes) {
    let Some(children) = now.children() else { return };
    // A guide-only layer still has a stored flag to release when its mask left.
    if !matches!(now.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. }) {
        let came = |c: &&Arc<Node>| was.and_then(Node::children).is_none_or(|w| w.iter().all(|o| o.id != c.id));
        out.unmark.extend(children.iter().filter(|c| c.is_clipping_path()).filter(came).map(|c| c.id));
        return;
    }
    match outcome(was, now, doc, replacements) {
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
/// it. None when it has no members.
fn outcome(was: Option<&Node>, now: &Node, doc: &Document, replacements: &Replacements) -> Option<Outcome> {
    let children = now.children()?;
    let before = was.filter(|w| w.clips()).and_then(|w| {
        let k = w.clipping_path_index()?;
        Some((w, k, w.children()?.get(k)?.id))
    });
    // A clip made in this edit: as it was made.
    let Some((was, k, path)) = before else { return now.clipping_path_index().map(Outcome::Keep) };
    if let Some(i) = children.iter().position(|c| c.id == path) {
        return Some(Outcome::Keep(i));
    }
    let old: std::collections::HashSet<NodeId> = was.children().into_iter().flatten().map(|o| o.id).collect();
    let had = |id: NodeId| old.contains(&id);
    // Wrapped alone in an object the edit made of it (Group, Make Compound Path): that object takes
    // its place and clips by its shape.
    let wraps_it = |c: &Arc<Node>| c.children().is_some_and(|w| matches!(w.as_slice(), [only] if only.id == path));
    if let Some(i) = children.iter().position(|c| !had(c.id) && wraps_it(c)) {
        return Some(Outcome::Keep(i));
    }
    // A conversion may retain its source elsewhere (Stencil Bridges' hidden originals).
    // Its explicitly recorded replacement in this parent takes precedence over that moved source.
    let replacement = replacements.result(path);
    if replacement != path
        && let Some(i) = children.iter().position(|c| c.id == replacement)
    {
        return Some(Outcome::Keep(i));
    }
    if doc.node(path).is_some() {
        return Some(Outcome::Release(Some(path)));
    }
    // Deleted, unless surviving parts identify its art.
    // Its parts, members of their own now (a compound path released): the bottom one, wherever
    // the edit put it among the others, which other objects released with it may have moved.
    let mut parts = std::collections::HashSet::new();
    if let Some(old) = was.children().and_then(|w| w.get(k)) {
        old.walk(&mut |n| {
            parts.insert(n.id);
        });
        parts.remove(&old.id);
    }
    if let Some(i) = children.iter().position(|c| !had(c.id) && parts.contains(&c.id)) {
        return Some(Outcome::Keep(i));
    }
    // A new child at the old index alone does not identify a replacement for a deleted mask.
    Some(Outcome::Release(None))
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
        assert_eq!(index.result(a), c, "the original transfer follows its intermediate result");
        assert_eq!(index.result(other), other, "unrecorded art has no replacement");
        assert_eq!(Replacements::new(&[]).result(a), a);
        let cycle = Replacements::new(&[(a, b), (b, a)]);
        assert_eq!(cycle.result(a), a, "only later transfers may be followed, even in a cycle");
        assert_eq!(cycle.result(b), a);
    }
}
