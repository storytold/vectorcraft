//! Art to compare with other art, where the art of an opacity mask that objects share is held once and
//! compared once. Copying or comparing it for each object doubles the work at every level of masks nested
//! in one another.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{Node, NodeExtras, NodeId, NodeKind, OpacityMask, RepeatSpec, comparable_art};

/// Trees of objects for comparison, with the art of their opacity masks apart from the objects that use it.
pub struct ArtTrees {
    /// The `roots` trees that were given, then the art of each mask. The masks in a tree have an empty group
    /// for their art, and the numbers beside the tree are the places of that art here, mask by mask.
    trees: Vec<(Arc<Node>, Vec<usize>)>,
    roots: usize,
}

impl ArtTrees {
    /// `art` as it is.
    pub fn of(art: &[Arc<Node>]) -> Self {
        let empty = Arc::new(Node::group(NodeId(0), vec![]));
        let roots = art.len();
        let mut art = art.to_vec();
        let mut places: HashMap<*const Node, usize> = HashMap::new();
        let mut trees = vec![];
        while let Some(mut tree) = art.get(trees.len()).cloned() {
            let mut masks = vec![];
            replace_mask_art(&mut tree, &mut |mask| {
                // `art` keeps the mask, so no other art gets its address.
                let place = *places.entry(Arc::as_ptr(&mask)).or_insert_with(|| {
                    art.push(mask);
                    art.len() - 1
                });
                masks.push(place);
                Arc::clone(&empty)
            });
            trees.push((tree, masks));
        }
        Self { trees, roots }
    }

    /// Each tree of `art` as [`comparable_art`] gives it, whatever ids its objects have. The art of an opacity
    /// mask is numbered on its own: a connector in it names objects of the same art.
    pub fn comparable(art: &[Arc<Node>]) -> Self {
        Self::of(art).map(|tree, _| Arc::new(comparable_art(&tree)))
    }

    /// The trees with what `change` makes of each. It gets a tree, the masks in it without their art, and
    /// whether the tree is one of those given and not the art of a mask. It can move, copy and renumber the
    /// objects, and keeps the names of what stands in for the art of the masks.
    #[must_use]
    pub fn map(mut self, mut change: impl FnMut(Arc<Node>, bool) -> Arc<Node>) -> Self {
        for (i, tree) in self.trees.iter_mut().enumerate() {
            *tree = with_mask_places(change(with_named_masks(tree), i < self.roots));
        }
        self
    }

    /// The trees with what `change` makes of those given, all at once: a connector can name objects of
    /// another one. It gets them as [`Self::map`] does, and returns one tree for each.
    #[must_use]
    pub fn map_roots(mut self, change: impl FnOnce(&[Arc<Node>]) -> Vec<Arc<Node>>) -> Self {
        let named: Vec<_> = self.trees.iter().take(self.roots).map(with_named_masks).collect();
        for (tree, changed) in self.trees.iter_mut().zip(change(&named)) {
            *tree = with_mask_places(changed);
        }
        self
    }

    /// How many trees there are: those given, and one for each art of a mask.
    pub fn tree_count(&self) -> usize {
        self.trees.len()
    }

    /// Is this the same art as `other`, whichever objects of each share their masks?
    pub fn same(&self, other: &Self) -> bool {
        self.compare(other).0
    }

    /// [`Self::same`], and how many pairs of trees it took. Each pair of masks is compared once.
    fn compare(&self, other: &Self) -> (bool, usize) {
        if self.roots != other.roots {
            return (false, 0);
        }
        let mut compared = 0;
        let mut seen = HashSet::new();
        let mut left: Vec<(usize, usize)> = (0..self.roots).map(|i| (i, i)).collect();
        while let Some((have, wanted)) = left.pop() {
            let (Some((have, have_masks)), Some((wanted, wanted_masks))) = (self.trees.get(have), other.trees.get(wanted)) else {
                return (false, compared);
            };
            compared += 1;
            if have_masks.len() != wanted_masks.len() || have != wanted {
                return (false, compared);
            }
            left.extend(have_masks.iter().copied().zip(wanted_masks.iter().copied()).filter(|pair| seen.insert(*pair)));
        }
        (true, compared)
    }
}

/// `tree` with the place of each mask's art as the name of what stands in for that art. The name goes along
/// with the object that has the mask, wherever a change puts it.
fn with_named_masks((tree, masks): &(Arc<Node>, Vec<usize>)) -> Arc<Node> {
    let mut named = Arc::clone(tree);
    if !masks.is_empty() {
        let mut places = masks.iter();
        replace_mask_art(&mut named, &mut |_| {
            let mut place = Node::group(NodeId(0), vec![]);
            place.name = places.next().map(ToString::to_string);
            Arc::new(place)
        });
    }
    named
}

/// `tree`, whose masks are named by [`with_named_masks`], with empty groups for their art and the places of it.
fn with_mask_places(mut tree: Arc<Node>) -> (Arc<Node>, Vec<usize>) {
    let empty = Arc::new(Node::group(NodeId(0), vec![]));
    let mut masks = vec![];
    replace_mask_art(&mut tree, &mut |art| {
        masks.extend(art.name.as_deref().and_then(|name| name.parse::<usize>().ok()));
        Arc::clone(&empty)
    });
    (tree, masks)
}

/// Is `have` the same art as `wanted`, with the same ids? Each pair of opacity masks is compared once, and
/// objects that both hold are not read.
pub fn same_art_exactly(have: &[Arc<Node>], wanted: &[Arc<Node>]) -> bool {
    let mut masks = HashSet::new();
    have.len() == wanted.len() && have.iter().zip(wanted).all(|(have, wanted)| same_tree(have, wanted, &mut masks))
}

/// [`same_art_exactly`] of one tree. `masks` holds the pairs of mask art already compared.
fn same_tree(have: &Arc<Node>, wanted: &Arc<Node>, masks: &mut HashSet<(*const Node, *const Node)>) -> bool {
    if Arc::ptr_eq(have, wanted) {
        return true;
    }
    let children = |n: &Arc<Node>| n.children().map_or(0, Vec::len);
    if children(have) != children(wanted) || !same_own_fields(have, wanted) {
        return false;
    }
    if let (Some(have), Some(wanted)) = (have.extras().mask.as_deref(), wanted.extras().mask.as_deref())
        && masks.insert((Arc::as_ptr(&have.art), Arc::as_ptr(&wanted.art)))
        && !same_tree(&have.art, &wanted.art, masks)
    {
        return false;
    }
    let (have, wanted) = (have.children().into_iter().flatten(), wanted.children().into_iter().flatten());
    have.zip(wanted).all(|(have, wanted)| same_tree(have, wanted, masks))
}

/// Compare the nodes' fields, skipping their children and opacity mask art.
fn same_own_fields(have: &Node, wanted: &Node) -> bool {
    #[cfg(test)]
    crate::node::NODES_COMPARED.with(|c| c.set(c.get() + 1));
    let Node { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras: _ } = have;
    *id == wanted.id
        && *name == wanted.name
        && *visible == wanted.visible
        && *locked == wanted.locked
        && *opacity == wanted.opacity
        && *blend == wanted.blend
        && *isolate == wanted.isolate
        && *knockout == wanted.knockout
        && *knockout_shape == wanted.knockout_shape
        && *appearance == wanted.appearance
        && *bbox_angle == wanted.bbox_angle
        && same_kind_fields(kind, &wanted.kind)
        && same_extras(have.extras(), wanted.extras())
}

fn same_kind_fields(have: &NodeKind, wanted: &NodeKind) -> bool {
    use NodeKind::{Blend, Compound, Envelope, Group, Intertwine, Layer, Repeat};

    match (have, wanted) {
        (
            Layer { children: _, color, template, printable, clip, preview, dim_images, dim_all_art },
            Layer {
                children: _,
                color: other_color,
                template: other_template,
                printable: other_printable,
                clip: other_clip,
                preview: other_preview,
                dim_images: other_dim_images,
                dim_all_art: other_dim_all_art,
            },
        ) => {
            (color, template, printable, clip, preview, dim_images, dim_all_art)
                == (other_color, other_template, other_printable, other_clip, other_preview, other_dim_images, other_dim_all_art)
        }
        (Group { children: _, clip }, Group { children: _, clip: other }) => clip == other,
        (Compound { children: _, rule }, Compound { children: _, rule: other }) => rule == other,
        (Blend { children: _, spec }, Blend { children: _, spec: other }) => spec == other,
        (
            Envelope { content: _, kind, fidelity, editing, options, frame },
            Envelope { content: _, kind: other_kind, fidelity: other_fidelity, editing: other_editing, options: other_options, frame: other_frame },
        ) => (kind, fidelity, editing, options, frame) == (other_kind, other_fidelity, other_editing, other_options, other_frame),
        (Repeat(RepeatSpec { source: _, kind }), Repeat(RepeatSpec { source: _, kind: other })) => kind == other,
        (Intertwine { children: _ }, Intertwine { children: _ }) => true,
        // Equality checks the discriminant first and compares fields only for matching leaf kinds here.
        _ => have == wanted,
    }
}

fn same_extras(have: &NodeExtras, wanted: &NodeExtras) -> bool {
    match (have.mask.as_deref(), wanted.mask.as_deref()) {
        (None, None) => have == wanted,
        (Some(mask), Some(other)) => {
            let OpacityMask { art: _, clip, invert, disabled, linked } = mask;
            let without_mask = |extras: &NodeExtras| {
                let mut extras = extras.clone();
                extras.mask = None;
                extras
            };
            (*clip, *invert, *disabled, *linked) == (other.clip, other.invert, other.disabled, other.linked)
                && without_mask(have) == without_mask(wanted)
        }
        _ => false,
    }
}

/// Replace the art of each opacity mask in tree `n` through `replace`, each object before its children. The art
/// is not searched for masks of its own. Only the nodes on the way to a mask are copied.
pub(crate) fn replace_mask_art(n: &mut Arc<Node>, replace: &mut dyn FnMut(Arc<Node>) -> Arc<Node>) {
    if n.extras().mask.is_some()
        && let Some(mask) = Arc::make_mut(n).extras_if_any().and_then(|e| e.mask.as_deref_mut())
    {
        mask.art = replace(Arc::clone(&mask.art));
    }
    for i in 0..n.children().map_or(0, Vec::len) {
        let Some(child) = n.children().and_then(|children| children.get(i)) else { continue };
        let mut new = Arc::clone(child);
        replace_mask_art(&mut new, replace);
        if !Arc::ptr_eq(&new, child)
            && let Some(slot) = Arc::make_mut(n).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = new;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVELS: usize = 8;

    /// Object `id`, masked by `mask`.
    fn masked(id: u64, mask: &OpacityMask) -> Arc<Node> {
        Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))))
    }

    /// An object with [`LEVELS`] masks nested in one another, where two objects share the mask at each level. The
    /// ids count from `base`, and the innermost mask has an object of opacity `opacity`.
    fn nested(base: u64, opacity: f32) -> Vec<Arc<Node>> {
        let mut inner = Node::group(NodeId(base), vec![]);
        inner.opacity = opacity;
        let mut mask = OpacityMask::new(inner, true);
        for _ in 1..LEVELS {
            let members = vec![masked(base + 1, &mask), masked(base + 2, &mask)];
            mask = OpacityMask::new(Node::group(NodeId(base + 3), members), true);
        }
        vec![masked(base + 4, &mask)]
    }

    /// Objects that share masks nested in one another take one comparison for each level, with the ids they
    /// have and with other ones.
    #[test]
    fn nested_shared_masks_are_compared_level_by_level() {
        let (have, same, other) = (nested(1, 1.0), nested(1, 1.0), nested(1, 0.5));
        assert_eq!(ArtTrees::of(&have).compare(&ArtTrees::of(&same)), (true, LEVELS + 1));
        assert_eq!([&same, &other, &nested(20, 1.0)].map(|art| same_art_exactly(&have, art)), [true, false, false]);

        let [first, renumbered, differs] = [&have, &nested(20, 1.0), &nested(20, 0.5)].map(|art| ArtTrees::comparable(art));
        assert_eq!(first.compare(&renumbered), (true, LEVELS + 1));
        assert!(!first.same(&differs));
    }

    /// Trees that change places keep their masks, and the art of a mask that they share stays one tree.
    #[test]
    fn trees_changed_all_at_once_keep_their_masks() {
        let mask = |opacity: f32| {
            let mut art = Node::group(NodeId(9), vec![]);
            art.opacity = opacity;
            OpacityMask::new(art, true)
        };
        let (shared, other) = (mask(1.0), mask(0.5));
        let art = [masked(1, &shared), masked(2, &other), masked(3, &shared)];
        let turned: Vec<_> = art.iter().rev().cloned().collect();
        let changed = ArtTrees::of(&art).map_roots(|roots| roots.iter().rev().cloned().collect());
        assert_eq!(changed.tree_count(), ArtTrees::of(&art).tree_count());
        assert_eq!([&turned[..], &art].map(|art| changed.same(&ArtTrees::of(art))), [true, false]);
        // The objects as they are changed, with the masks of the others.
        let mixed = [masked(3, &other), masked(2, &shared), masked(1, &shared)];
        assert!(!changed.same(&ArtTrees::of(&mixed)));
    }

    /// Comparing two groups that hold the same objects does not read those, nor a mask that both have, and takes
    /// one comparison for each pair of nested masks.
    #[test]
    fn art_that_both_sides_hold_is_not_read() {
        let compared = |have: &[Arc<Node>], wanted: &[Arc<Node>]| {
            let before = crate::node::NODES_COMPARED.with(std::cell::Cell::get);
            assert!(same_art_exactly(have, wanted));
            crate::node::NODES_COMPARED.with(std::cell::Cell::get) - before
        };
        let held = nested(1, 1.0);
        let group = || [Arc::new(Node::group(NodeId(100), held.clone()))];
        assert_eq!(compared(&group(), &group()), 1, "the group");
        let copied = || [Arc::new(Node::clone(&held[0]))];
        assert_eq!(compared(&copied(), &copied()), 1, "the masked object");
        // The root and innermost mask each take one comparison. Each other mask is a group of two masked objects.
        assert_eq!(compared(&held, &nested(1, 1.0)), 1 + 3 * (LEVELS - 1) + 1);
    }

    /// Art matches whichever of its objects share a mask, and every mask counts.
    #[test]
    fn art_is_the_same_whichever_objects_share_a_mask() {
        let mask = |id: u64, opacity: f32| {
            let mut art = Node::group(NodeId(id), vec![]);
            art.opacity = opacity;
            OpacityMask::new(art, true)
        };
        let shared = mask(1, 1.0);
        let tile = |masks: [&OpacityMask; 3]| [2, 3, 4].into_iter().zip(masks).map(|(id, mask)| masked(id, mask)).collect::<Vec<_>>();
        let have = tile([&shared; 3]);
        assert_eq!(ArtTrees::comparable(&have).tree_count(), 4, "three objects and one mask");
        let apart = tile([&mask(1, 1.0), &mask(1, 1.0), &mask(1, 1.0)]);
        let last_differs = tile([&shared, &shared, &mask(1, 0.5)]);
        assert_eq!([&apart, &last_differs].map(|art| same_art_exactly(&have, art)), [true, false]);
        let comparable = ArtTrees::comparable(&have);
        assert_eq!([&apart, &last_differs].map(|art| comparable.same(&ArtTrees::comparable(art))), [true, false]);
        assert!(!comparable.same(&ArtTrees::comparable(&have[..2])));
    }

    /// A change that puts the objects in another order keeps each one's mask with it.
    #[test]
    fn a_changed_tree_keeps_each_mask_with_its_object() {
        let mask = |opacity: f32| {
            let mut art = Node::group(NodeId(1), vec![]);
            art.opacity = opacity;
            OpacityMask::new(art, true)
        };
        let (light, dark) = (masked(2, &mask(0.2)), masked(3, &mask(0.8)));
        let group = |members: [&Arc<Node>; 2]| [Arc::new(Node::group(NodeId(4), members.map(Arc::clone).to_vec()))];
        let turned = ArtTrees::of(&group([&light, &dark])).map(|mut tree, root| {
            if root {
                Arc::make_mut(&mut tree).children_mut().unwrap().reverse();
            }
            tree
        });
        assert_eq!([[&dark, &light], [&light, &dark]].map(|members| turned.same(&ArtTrees::of(&group(members)))), [true, false]);
    }
}
