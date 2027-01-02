//! Which page of an imported PDF drew each of its objects.

use vectorcraft_doc::{Node, NodeId};

/// The page that drew each object of an imported document. An object can reach over the artboard of
/// another page, so its box doesn't tell. The default has no pages.
#[derive(Clone, Debug, Default)]
pub struct ArtPages {
    /// The first id of each page's objects, in the order of the artboards.
    starts: Vec<NodeId>,
    /// The first id after the objects of the last page.
    end: NodeId,
}

impl ArtPages {
    /// Pages whose objects have the ids from each of `starts` up to the next one, and up to `end` for the
    /// last. `starts` must be in ascending order. A page that drew nothing starts where the next one does.
    pub fn new(starts: Vec<NodeId>, end: NodeId) -> Self {
        Self { starts, end }
    }

    /// The index of the page that drew `n`, which is that of the page's artboard in the imported document:
    /// it differs from the page's place in the file when only some pages were imported. A group made after the pages were read is on the page of the
    /// objects in it. `None` when that isn't known, or when several pages drew them.
    pub fn page_of(&self, n: &Node) -> Option<usize> {
        // Without pages, no object under `n` has one.
        if self.starts.is_empty() {
            return None;
        }
        let mut page = None;
        let mut left = vec![n];
        while let Some(n) = left.pop() {
            match self.page_of_id(n.id) {
                Some(on) if *page.get_or_insert(on) != on => return None,
                Some(_) => {}
                None => left.extend(n.children().into_iter().flatten().map(|child| &**child)),
            }
        }
        page
    }

    fn page_of_id(&self, id: NodeId) -> Option<usize> {
        if id >= self.end {
            return None;
        }
        self.starts.partition_point(|start| *start <= id).checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn group(id: u64, children: Vec<Node>) -> Node {
        Node::group(NodeId(id), children.into_iter().map(Arc::new).collect())
    }

    /// An object has the page whose ids its own is among, and a group made later has that of its objects.
    #[test]
    fn an_object_is_on_the_page_that_drew_it() {
        let pages = ArtPages::new(vec![NodeId(10), NodeId(20), NodeId(20)], NodeId(30));
        let object = |id| group(id, vec![]);
        let found = [9, 10, 19, 20, 29, 30].map(|id| pages.page_of(&object(id)));
        assert_eq!(found, [None, Some(0), Some(0), Some(2), Some(2), None], "the second page drew nothing");
        assert_eq!(pages.page_of(&group(31, vec![object(30), group(32, vec![object(12)])])), Some(0));
        assert_eq!(pages.page_of(&group(31, vec![object(12), object(25)])), None, "two pages drew it");
        assert_eq!(ArtPages::default().page_of(&object(12)), None);
    }
}
