//! Art for tests with opacity masks that objects share, in one another.

use std::collections::HashSet;
use std::sync::Arc;

use crate::swatches::walk_with_masks_once;
use crate::{Document, Node, OpacityMask};

/// How many shared masks are in one another in [`rows`]. A walk that enters a mask for each object that has it
/// does not end.
pub const LEVELS: usize = 40;

/// A group of two objects whose opacity masks have `arts`.
pub fn pair(doc: &mut Document, arts: [Arc<Node>; 2]) -> Node {
    let masked = arts.map(|art| {
        let mask = OpacityMask { art, clip: true, invert: false, disabled: false, linked: true };
        Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask))))
    });
    Node::group(doc.alloc_id(), masked.into())
}

/// A group of two objects that share an opacity mask, whose art is such a group too, and so on through `levels`
/// masks. The art of the innermost mask is `innermost`.
pub fn nested(doc: &mut Document, innermost: Node, levels: usize) -> Node {
    (0..levels).fold(innermost, |art, _| {
        let art = Arc::new(art);
        pair(doc, [art.clone(), art])
    })
}

/// A tree that holds an object in one of the ways that [`rows`] lists.
pub struct Row {
    pub name: &'static str,
    pub art: Node,
    /// How many copies of the object are in memory.
    pub copies: usize,
    /// How many shared masks are in one another.
    pub shared: usize,
}

/// `object` in shared masks in one another, in two masks that are equal but not shared, and in no mask.
pub fn rows(doc: &mut Document, object: &Node) -> [Row; 3] {
    let own = [Arc::new(object.clone()), Arc::new(object.clone())];
    [
        Row { name: "shared masks", art: nested(doc, object.clone(), LEVELS), copies: 1, shared: LEVELS },
        Row { name: "masks of their own", art: pair(doc, own), copies: 2, shared: 0 },
        Row { name: "no mask", art: Node::group(doc.alloc_id(), vec![Arc::new(object.clone())]), copies: 1, shared: 0 },
    ]
}

/// How many masks in one another the two objects of `n` share, from `n` inward.
pub fn shared_levels(n: &Node) -> usize {
    let (mut n, mut levels) = (n, 0);
    while let Some([a, b]) = n.children().map(Vec::as_slice)
        && let (Some(first), Some(second)) = (a.extras().mask.as_deref(), b.extras().mask.as_deref())
        && Arc::ptr_eq(&first.art, &second.art)
    {
        n = &first.art;
        levels += 1;
    }
    levels
}

/// What `read` gives for the objects of `n` and its masks, each object in memory once.
pub fn read_each<T>(n: &Node, read: impl Fn(&Node) -> Option<T>) -> Vec<T> {
    let mut found = vec![];
    walk_with_masks_once(n, &mut HashSet::new(), &mut |n| found.extend(read(n)));
    found
}
