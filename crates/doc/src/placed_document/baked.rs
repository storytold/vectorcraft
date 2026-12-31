//! What baking made of the art of a placed file ([`Document::bake_placed_art`]), and which of the
//! files placed in that file it no longer shows at each of their places.
//!
//! [`Document::bake_placed_art`]: crate::Document::bake_placed_art

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use super::ReadDocument;
use crate::{Node, NodeId, NodeKind};

/// What baking made of the art of a placed file.
#[derive(Clone)]
pub(super) struct BakedArt {
    pub(super) art: Arc<Node>,
    /// [`Node::count`] of `art`, which each placement of the file is charged.
    pub(super) count: usize,
    /// The mounted keys of the files that lost a place in `art` ([`lost_places`]), and of those that a
    /// symbol, a pattern, a graph design or a brush of the file places. What became of an object that
    /// shows one of these is not followed.
    lost: Arc<BTreeSet<String>>,
}

impl BakedArt {
    /// `art`, made from what `read`, mounted under `key`, shows without it.
    pub(super) fn new(art: Node, read: &ReadDocument, key: &str) -> Self {
        let mut lost = match read.replaced_art() {
            Some(source) => lost_places(source, "", &art),
            None => lost_places(&read.art, &read.resource_prefix(key), &art),
        };
        let prefix = read.mounted_prefix(key);
        read.doc.visit_placed(|_, p| {
            lost.insert(format!("{prefix}{}", p.key));
        });
        Self { count: art.count(), art: Arc::new(art), lost: Arc::new(lost) }
    }

    /// Whether the art still shows the file mounted under `key` at each place that the art it was
    /// made from has for it. `false` when a definition of the file places it too.
    pub(super) fn keeps(&self, key: &str) -> bool {
        !self.lost.contains(key)
    }
}

/// The keys of the files that `source` places and `baked`, made from it, no longer shows at each of
/// their places: an image or expanded art, which holds the file's art as it was, took a place. The
/// keys in `baked` start with `prefix`, as those returned do; those in `source` do not have it.
///
/// Each place counts for the innermost object around it, itself included, that both trees have. Copies
/// that a Repeat or a Blend makes in one object therefore do not stand in for a place lost in another.
fn lost_places(source: &Node, prefix: &str, baked: &Node) -> BTreeSet<String> {
    // Most files place none: their objects are not numbered.
    if !places_any(source) {
        return BTreeSet::new();
    }
    let source = Objects::of(source);
    let mut kept = Kept { prefix, matched: vec![false; source.parents.len()], places: HashMap::new() };
    kept.matched[0] = true;
    kept.count(&source, baked, 0);

    let mut had: HashMap<(usize, &str), usize> = HashMap::new();
    for &(mut at, key) in &source.places {
        while !kept.matched[at] {
            at = source.parents[at];
        }
        *had.entry((at, key)).or_default() += 1;
    }
    let lost = had.into_iter().filter(|(place, had)| kept.places.get(place).is_none_or(|kept| kept < had));
    lost.map(|((_, key), _)| format!("{prefix}{key}")).collect()
}

/// The art directly in `n`: that of its opacity mask, then its members.
fn members(n: &Node) -> impl Iterator<Item = &Node> {
    let mask = n.extras().mask.iter().map(|m| &*m.art);
    mask.chain(n.children().into_iter().flatten().map(|c| &**c))
}

fn places_any(n: &Node) -> bool {
    matches!(n.kind, NodeKind::PlacedDocument(_)) || members(n).any(places_any)
}

/// The objects of a tree, numbered in the order they are walked; the root is 0.
#[derive(Default)]
struct Objects<'a> {
    /// The object around each; the root has itself.
    parents: Vec<usize>,
    /// The number after the last object in each.
    ends: Vec<usize>,
    /// The objects with each id, in order.
    by_id: HashMap<NodeId, Vec<usize>>,
    /// The placed documents, with their keys.
    places: Vec<(usize, &'a str)>,
}

impl<'a> Objects<'a> {
    fn of(root: &'a Node) -> Self {
        let mut objects = Self::default();
        objects.add(root, 0);
        objects
    }

    fn add(&mut self, n: &'a Node, parent: usize) {
        let at = self.parents.len();
        self.parents.push(parent);
        self.ends.push(at);
        self.by_id.entry(n.id).or_default().push(at);
        if let NodeKind::PlacedDocument(p) = &n.kind {
            self.places.push((at, &p.key));
        }
        for member in members(n) {
            self.add(member, at);
        }
        self.ends[at] = self.parents.len();
    }

    /// The object with this id inside the object `around`. `None` when several there have it.
    fn only_in(&self, around: usize, id: NodeId) -> Option<usize> {
        let same = self.by_id.get(&id)?;
        let first = same.partition_point(|&at| at <= around);
        let mut inside = same[first..].iter().copied().take_while(|&at| at < self.ends[around]);
        let only = inside.next()?;
        inside.next().is_none().then_some(only)
    }
}

/// What a baked tree has of the [`Objects`] it was made from.
struct Kept<'a> {
    prefix: &'a str,
    /// Which objects it has.
    matched: Vec<bool>,
    /// How often it places a file, by the innermost of those objects around the place and the key
    /// without `prefix`.
    places: HashMap<(usize, &'a str), usize>,
}

impl<'a> Kept<'a> {
    /// Counts `n`, for which `at` is the innermost object of `source` that it is or is in.
    fn count(&mut self, source: &Objects<'_>, n: &'a Node, at: usize) {
        if let NodeKind::PlacedDocument(p) = &n.kind
            && let Some(key) = p.key.strip_prefix(self.prefix)
        {
            *self.places.entry((at, key)).or_default() += 1;
        }
        for member in members(n) {
            let at = source.only_in(at, member.id).unwrap_or(at);
            self.matched[at] = true;
            self.count(source, member, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};

    use super::*;
    use crate::{LinkInfo, OpacityMask, PlacedDocument};

    fn place(id: u64, key: &str) -> Node {
        let p = PlacedDocument {
            link: LinkInfo::new("/art/logo.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 10.0,
            height: 10.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
    }

    fn group(id: u64, members: Vec<Node>) -> Node {
        Node::group(NodeId(id), members.into_iter().map(Arc::new).collect())
    }

    fn square(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Default::default())
    }

    fn lost(source: &Node, baked: &Node) -> Vec<String> {
        lost_places(source, "placed:outer/", baked).into_iter().collect()
    }

    /// Two places of one file, in a group and in an object that is copied.
    #[test]
    fn copies_do_not_stand_in_for_a_place_drawn_into_an_image() {
        let source = group(0, vec![group(2, vec![place(3, "a")]), group(4, vec![place(5, "a")]), place(6, "b")]);
        let key = "placed:outer/a";
        let copies = || group(4, vec![group(0, vec![place(21, key)]), group(22, vec![place(23, key)]), place(3, key)]);
        let other = || place(6, "placed:outer/b");

        // The place in the first group has another id, and is still there.
        let baked = group(0, vec![group(2, vec![square(20), place(24, key)]), copies(), other()]);
        assert_eq!(lost(&source, &baked), [""; 0]);
        // The first group became other art under its own id, then under another id.
        for replacement in [square(2), square(25)] {
            let baked = group(0, vec![replacement, copies(), other()]);
            assert_eq!(lost(&source, &baked), [key]);
        }
        assert_eq!(lost(&source, &group(0, vec![group(2, vec![place(3, key)]), copies()])), ["placed:outer/b"]);
        // Keys without the prefix are those of other files.
        assert_eq!(lost(&source, &source), [key, "placed:outer/b"]);
    }

    /// Objects that share an id in the source count for the object around them.
    #[test]
    fn places_in_objects_with_one_id_count_for_the_object_around_them() {
        let source = group(0, vec![group(2, vec![place(3, "a")]), group(2, vec![place(3, "a")])]);
        let key = "placed:outer/a";
        let baked = |second| group(0, vec![group(2, vec![place(3, key)]), group(9, vec![second])]);
        assert_eq!(lost(&source, &baked(place(8, key))), [""; 0]);
        assert_eq!(lost(&source, &baked(square(8))), [key]);
        // Both groups are still there.
        let kept = || group(2, vec![place(3, key)]);
        assert_eq!(lost(&source, &group(0, vec![kept(), kept()])), [""; 0]);
    }

    /// A place in an opacity mask, beside one in the art.
    #[test]
    fn a_place_in_an_opacity_mask_counts_for_the_masked_object() {
        let masked = |mask: Node| {
            let mut n = square(2);
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            n
        };
        let source = group(0, vec![masked(place(3, "a")), place(5, "a")]);
        let key = "placed:outer/a";
        let baked = |mask| group(0, vec![masked(mask), place(5, key), place(6, key)]);
        assert_eq!(lost(&source, &baked(place(3, key))), [""; 0]);
        assert_eq!(lost(&source, &baked(place(9, key))), [""; 0]);
        assert_eq!(lost(&source, &baked(square(3))), [key]);
    }
}
