use std::collections::HashMap;

use super::{Arc, Node, NodeId};

#[cfg(test)]
thread_local! {
    /// Tests: how many nodes [`changed_nodes`] looked up a counterpart for on this thread.
    pub(crate) static COUNTERPART_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many nodes [`changed_nodes`] listed by their ids for that.
    pub(crate) static COUNTERPARTS_LISTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The nodes of `after` that are not the same nodes as their counterparts in `before` (the same
/// list before an edit), with their positions in `after`. A node's counterpart is the node at the
/// same position when it has the same id, else the node in `before` with its id, else `None` (the
/// node is new). A node that is the same node at its position is skipped without reading it, and
/// after the first node that came, went or moved, so are the nodes that both lists end with. So a
/// list of many unchanged nodes costs one or two pointer comparisons per node. The ids in a list are
/// taken to differ: a second node with the id of an unchanged one counts as new.
pub fn changed_nodes<'a>(before: &'a [Arc<Node>], after: &'a [Arc<Node>]) -> impl Iterator<Item = (usize, &'a Arc<Node>, Option<&'a Arc<Node>>)> {
    changed_nodes_where(before, after, |_| true)
}

/// Those of [`changed_nodes`] that are `wanted`. No counterpart is looked for when a node is not.
pub fn changed_nodes_where<'a>(
    before: &'a [Arc<Node>],
    after: &'a [Arc<Node>],
    wanted: impl Fn(&Node) -> bool,
) -> impl Iterator<Item = (usize, &'a Arc<Node>, Option<&'a Arc<Node>>)> {
    // The first position with a changed node that is not wanted. Up to it, or up to the first node
    // that has another one's position, both lists hold the same ids in the same order.
    let mut unwanted = usize::MAX;
    // The nodes of `before` from there up to the nodes that both lists end with, by id, and the
    // position in `after` where those start.
    let mut moved: Option<(HashMap<NodeId, &'a Arc<Node>>, usize)> = None;
    after.iter().enumerate().filter_map(move |(i, a)| {
        let beside = before.get(i);
        if beside.is_some_and(|b| Arc::ptr_eq(b, a)) || moved.as_ref().is_some_and(|(_, end)| i >= *end) {
            return None;
        }
        if !wanted(a) {
            unwanted = unwanted.min(i);
            return None;
        }
        #[cfg(test)]
        COUNTERPART_LOOKUPS.with(|c| c.set(c.get() + 1));
        let b = match beside {
            Some(b) if b.id == a.id => Some(b),
            _ => {
                let from = unwanted.min(i);
                let (by_id, end) = moved.get_or_insert_with(|| {
                    let (old, new) = (before.get(from..).unwrap_or_default(), after.get(from..).unwrap_or_default());
                    let same = old.iter().rev().zip(new.iter().rev()).take_while(|(b, a)| Arc::ptr_eq(b, a)).count();
                    let (old, _) = old.split_at(old.len() - same);
                    #[cfg(test)]
                    COUNTERPARTS_LISTED.with(|c| c.set(c.get() + old.len()));
                    (old.iter().map(|b| (b.id, b)).collect(), after.len() - same)
                });
                if i >= *end {
                    return None;
                }
                by_id.get(&a.id).copied()
            }
        };
        if b.is_some_and(|b| Arc::ptr_eq(b, a)) {
            return None;
        }
        Some((i, a, b))
    })
}
