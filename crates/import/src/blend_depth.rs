//! Blends that an imported drawing nests too deep for a document to keep.

use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::{MAX_DEPTH, Node, NodeId, NodeKind};

/// The warning for the blends that [`unblend_deep`] takes apart.
pub(crate) const UNBLENDED: &str = "blends nested too deep were drawn without their steps";

/// Put the objects of a blend in `nodes` (each `depth` deep) in its place when they reach past
/// [`MAX_DEPTH`]. That gives them back the level the blend takes, so that the depth limit
/// ([`vectorcraft_doc::Document::limit_depth`]) merges no more than it would without the blend.
/// The objects of a hidden or locked blend stay hidden or locked. `copies` are the objects that the
/// import itself copied into blends: the ones in a blend taken apart are left out, and their ids
/// leave the set. Returns whether there was such a blend.
pub(crate) fn unblend_deep(nodes: &mut Vec<Arc<Node>>, depth: usize, copies: &mut HashSet<NodeId>) -> bool {
    let mut found = false;
    let mut kept = Vec::with_capacity(nodes.len());
    for mut n in std::mem::take(nodes) {
        if let NodeKind::Blend { children, .. } = &n.kind
            && depth + levels(&n) > MAX_DEPTH + 1
        {
            let mut children = children.clone();
            children.retain(|child| !copies.remove(&child.id));
            for child in children.iter_mut().filter(|child| (child.visible && !n.visible) || (!child.locked && n.locked)) {
                let child = Arc::make_mut(child);
                child.visible &= n.visible;
                child.locked |= n.locked;
            }
            unblend_deep(&mut children, depth, copies);
            kept.extend(children);
            found = true;
            continue;
        }
        if n.children().is_some()
            && let Some(children) = Arc::make_mut(&mut n).children_mut()
        {
            found |= unblend_deep(children, depth + 1, copies);
        }
        kept.push(n);
    }
    *nodes = kept;
    found
}

/// How many levels of objects `n` has, those of its opacity mask included: 1 without objects in it.
fn levels(n: &Node) -> usize {
    let mask = n.extras().mask.as_ref().map(|mask| levels(&mask.art));
    1 + n.children().into_iter().flatten().map(|n| levels(n)).chain(mask).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::OpacityMask;

    use super::*;

    fn path(id: u64) -> Node {
        Node::path(NodeId(id), Default::default(), Default::default())
    }

    /// A blend of two paths, the second one with an opacity mask when `masked`.
    fn blend(masked: bool) -> Node {
        let mut key = path(2);
        if masked {
            key.extras_mut().mask = Some(Box::new(OpacityMask::new(path(3), true)));
        }
        Node::new(NodeId(4), NodeKind::Blend { children: vec![Arc::new(path(1)), Arc::new(key)], spec: Default::default() })
    }

    /// The objects of a hidden and locked blend stay hidden and locked when they take its place.
    #[test]
    fn the_objects_of_a_hidden_blend_stay_hidden() {
        let mut hidden = blend(false);
        (hidden.visible, hidden.locked) = (false, true);
        let mut nodes = vec![Arc::new(hidden)];
        assert!(unblend_deep(&mut nodes, MAX_DEPTH, &mut HashSet::new()));
        let states: Vec<_> = nodes.iter().map(|n| (n.id.0, n.visible, n.locked)).collect();
        assert_eq!(states, [(1, false, true), (2, false, true)]);
    }

    /// A blend taken apart leaves out the object the import copied into it and keeps its own hidden
    /// one. A blend that stays keeps the copy.
    #[test]
    fn a_blend_taken_apart_leaves_out_the_copy_in_it() {
        for (depth, ids, copies_left) in [(MAX_DEPTH, vec![1], 0), (MAX_DEPTH - 1, vec![4], 1)] {
            let mut deep = blend(false);
            for child in deep.children_mut().unwrap() {
                Arc::make_mut(child).visible = false;
            }
            let mut copies = HashSet::from([NodeId(2)]);
            let mut nodes = vec![Arc::new(deep)];
            assert_eq!(unblend_deep(&mut nodes, depth, &mut copies), copies_left == 0, "{depth}");
            assert_eq!(nodes.iter().map(|n| n.id.0).collect::<Vec<_>>(), ids, "{depth}");
            assert_eq!(copies.len(), copies_left, "{depth}");
        }
    }

    /// An opacity mask on an object of a blend counts as a level.
    #[test]
    fn a_mask_past_the_depth_limit_takes_the_blend_apart() {
        for (masked, apart) in [(false, false), (true, true)] {
            let mut nodes = vec![Arc::new(blend(masked))];
            assert_eq!(unblend_deep(&mut nodes, MAX_DEPTH - 1, &mut HashSet::new()), apart, "{masked}");
            assert_eq!(nodes.len(), if apart { 2 } else { 1 }, "{masked}");
        }
    }

    /// A blend in an object of a blend that is taken apart is taken apart too when it is still too
    /// deep.
    #[test]
    fn a_blend_in_an_object_of_a_deep_blend_is_taken_apart() {
        let group = Node::group(NodeId(5), vec![Arc::new(blend(false))]);
        let outer = Node::new(NodeId(6), NodeKind::Blend { children: vec![Arc::new(path(7)), Arc::new(group)], spec: Default::default() });
        let mut nodes = vec![Arc::new(outer)];
        assert!(unblend_deep(&mut nodes, MAX_DEPTH - 1, &mut HashSet::new()));
        let [first, group] = nodes.as_slice() else { panic!("{nodes:?}") };
        assert_eq!(first.id, NodeId(7));
        let kids: Vec<u64> = group.children().unwrap().iter().map(|n| n.id.0).collect();
        assert_eq!(kids, [1, 2]);
    }
}
