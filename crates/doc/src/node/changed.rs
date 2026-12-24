use std::collections::HashMap;

use super::{Arc, Node, NodeId};

#[cfg(test)]
thread_local! {
    /// Tests: how many nodes [`changed_nodes`] looked up a counterpart for on this thread.
    pub(crate) static COUNTERPART_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The nodes of `after` that are not the same nodes as their counterparts in `before` (the same
/// list before an edit), with their positions in `after`. A node's counterpart is the node at the
/// same position when it has the same id, else the node in `before` with its id, else `None` (the
/// node is new). A node that is the same node as the one at its position in `before` is skipped
/// without reading it, so a list of many unchanged nodes costs one pointer comparison per node.
pub fn changed_nodes<'a>(before: &'a [Arc<Node>], after: &'a [Arc<Node>]) -> impl Iterator<Item = (usize, &'a Arc<Node>, Option<&'a Arc<Node>>)> {
    let mut by_id: Option<HashMap<NodeId, &'a Arc<Node>>> = None;
    after.iter().enumerate().filter_map(move |(i, a)| {
        if before.get(i).is_some_and(|b| Arc::ptr_eq(b, a)) {
            return None;
        }
        #[cfg(test)]
        COUNTERPART_LOOKUPS.with(|c| c.set(c.get() + 1));
        let b = match before.get(i) {
            Some(b) if b.id == a.id => Some(b),
            _ => by_id.get_or_insert_with(|| before.iter().map(|b| (b.id, b)).collect()).get(&a.id).copied(),
        };
        if b.is_some_and(|b| Arc::ptr_eq(b, a)) {
            return None;
        }
        Some((i, a, b))
    })
}
