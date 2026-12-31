//! Objects in the art of opacity masks, which [`vectorcraft_doc::Document::node`] doesn't find: where
//! they are, putting other art in their place, and taking them out. [`super::WarpedType`] settles warped
//! type in masks, type with dashes aligned to corners there, and the other objects there that are checked
//! against their drawn looks, with these. Mask art that several objects share stays shared.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::{MAX_DEPTH, Node, NodeId, NodeKind};

use super::envelope::{can_go, take_place};
use super::read::mask_for_look;
use super::with_parts;
use crate::import::native::compare::{non_printing_in, on_page};

/// An object in the art of an opacity mask ([`objects_in_masks`]).
pub(super) struct InMask {
    pub(super) node: Node,
    /// Whether the document shows it: the masked object shows, its mask isn't disabled, and nothing
    /// around the object in the mask is hidden or at 0% opacity ([`Around::draws`]).
    pub(super) shown: bool,
    /// How deep it is in the document, where art that several objects share is the deepest.
    pub(super) depth: usize,
    /// The object that holds it and its place among that object's children: `None` for a mask's root.
    pub(super) place: Option<(NodeId, usize)>,
    /// Whether it is the clipping path of the group around it.
    pub(super) clips: bool,
    /// Whether it can go, or another object take its place, with what holds it staying what it is
    /// ([`can_go`]). Another object can take the place of a mask's root.
    pub(super) can_go: bool,
}

/// What is around an object, as far as whether the page draws the object goes ([`Self::draws`]).
#[derive(Clone, Copy)]
pub(super) struct Around {
    /// Whether the page draws the layers here that don't print ([`on_page`]).
    non_printing: bool,
    /// Whether an object here knocks out what is below it, at 0% opacity too unless its opacity defines the
    /// shape it knocks out ([`Node::knockout_shape`]).
    knockout: bool,
    /// Whether an object at 0% opacity can also show here by its shape as it clips, or is somewhere in what
    /// clips, in something other than a group or a layer, or in one with fills, strokes or effects of its own.
    shapes: bool,
}

impl Around {
    /// Around the root of a mask's art. The canvas draws it whether it is visible or not.
    const MASK: Self = Self { non_printing: true, knockout: false, shapes: false };

    /// Around the layers of a document whose page draws those that don't print where `non_printing`.
    pub(super) fn layers(non_printing: bool) -> Self {
        Self { non_printing, knockout: false, shapes: false }
    }

    /// Around the child `at` of `n`, itself with this around it.
    pub(super) fn child(self, n: &Node, at: usize) -> Self {
        let unpainted = n.appearance.items.is_empty() && n.appearance.effects.is_empty();
        let plain = unpainted && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.clipping_path_index() != Some(at);
        Self { non_printing: non_printing_in(n, self.non_printing), knockout: n.knockout.resolve(self.knockout), shapes: self.shapes || !plain }
    }

    /// Does the page draw `n`, one of the layers or an object on them, as far as its visibility, its
    /// opacity and its layer settings go?
    pub(super) fn draws(self, n: &Node) -> bool {
        n.visible && on_page(n, self.non_printing) && self.paints(n)
    }

    /// Does `n` leave paint at its opacity, or its shape without any?
    fn paints(self, n: &Node) -> bool {
        // With Opacity & Mask Define Knockout Shape, an object at 0% knocks out nothing either.
        n.opacity > 0.0 || self.knockout && !n.knockout_shape || self.shapes
    }
}

/// The objects of `wanted` in the art of the opacity masks on `layers` and on the art kept `aside` (each
/// with how deep it would be), by id. Nothing kept aside shows, nor does what the page doesn't draw
/// ([`Around::draws`], `non_printing` as in [`Around::layers`]).
pub(super) fn objects_in_masks(
    layers: &[Arc<Node>],
    aside: &[(usize, &mut Node)],
    wanted: &HashSet<NodeId>,
    non_printing: bool,
) -> HashMap<NodeId, InMask> {
    let mut find = Find { wanted, passed: HashMap::new(), found: HashMap::new() };
    let around = Around::layers(non_printing);
    for l in layers {
        find.node(l, around.draws(l), 1, false, around);
    }
    for (depth, n) in aside {
        find.node(n, false, *depth, false, around);
    }
    find.found
}

/// Those of `wanted` that show in the art of the opacity masks on `layers`: the ones a writer counts as
/// compared with the pages they are on when its file is opened ([`super::WarpedType::settle_masked`]).
/// Layers that don't print count as shown where `non_printing` is true.
pub fn shown_in_masks(layers: &[Arc<Node>], wanted: &HashSet<NodeId>, non_printing: bool) -> HashSet<NodeId> {
    let found = objects_in_masks(layers, &[], wanted, non_printing);
    found.into_iter().filter(|(_, n)| n.shown).map(|(id, _)| id).collect()
}

/// Is all of `n`, the art of its opacity masks included, within the depth limit when it is `depth` deep?
pub(super) fn fits(n: &Node, depth: usize) -> bool {
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    depth <= MAX_DEPTH && n.children().into_iter().flatten().chain(mask).all(|c| fits(c, depth + 1))
}

/// The search of [`objects_in_masks`].
struct Find<'a> {
    wanted: &'a HashSet<NodeId>,
    /// The mask art passed so far by its address, with whether it showed and the deepest it was.
    passed: HashMap<*const Node, (bool, usize)>,
    found: HashMap<NodeId, InMask>,
}

impl Find<'_> {
    /// Looks through `n`, which shows or not (`shown`), is `depth` deep and is part of a mask's art or
    /// not (`in_mask`), with `around` it.
    fn node(&mut self, n: &Node, shown: bool, depth: usize, in_mask: bool, around: Around) {
        if in_mask && self.wanted.contains(&n.id) {
            let root = || InMask { node: n.clone(), shown, depth, place: None, clips: false, can_go: true };
            let found = self.found.entry(n.id).or_insert_with(root);
            (found.shown, found.depth) = (found.shown || shown, found.depth.max(depth));
        }
        if let Some(mask) = n.extras().mask.as_deref() {
            self.art(&mask.art, shown && !mask.disabled, depth + 1);
        }
        for (at, c) in n.children().into_iter().flatten().enumerate() {
            let around = around.child(n, at);
            self.node(c, shown && around.draws(c), depth + 1, in_mask, around);
            if in_mask && let Some(found) = self.found.get_mut(&c.id) {
                (found.place, found.clips, found.can_go) = (Some((n.id, at)), n.clipping_path_index() == Some(at), can_go(n, at));
            }
        }
    }

    /// Looks through mask art `art` once, and again only when it is on an object that shows after ones
    /// that don't, or deeper than before. The canvas draws the art's root whether the root is visible or not.
    fn art(&mut self, art: &Arc<Node>, shown: bool, depth: usize) {
        let shown = shown && Around::MASK.paints(art);
        let before = self.passed.get(&Arc::as_ptr(art)).copied();
        if before.is_none_or(|(showed, deepest)| (shown && !showed) || depth > deepest) {
            let (showed, deepest) = before.unwrap_or_default();
            self.passed.insert(Arc::as_ptr(art), (shown || showed, depth.max(deepest)));
            self.node(art, shown, depth, true, Around::MASK);
        }
    }
}

/// The objects with a drawn look in `looks` that are compared with it on their own: those that show in the
/// art of an opacity mask on `layers` outside the other such objects. What such an object holds, in it or in
/// its opacity mask, is compared as part of it there, but for a mask that its look takes too ([`mask_for_look`]
/// with `alpha_masked`). The masks on the parts of a compound path don't show: it is drawn as one path. Nor do
/// those on what the page doesn't draw ([`Around::draws`], `non_printing` as in [`Around::layers`]).
pub(super) fn compared_in_masks(
    layers: &[Arc<Node>],
    looks: &BTreeMap<NodeId, Node>,
    non_printing: bool,
    alpha_masked: &HashSet<NodeId>,
) -> HashSet<NodeId> {
    let mut outermost = Outermost { looks, alpha_masked, passed: HashSet::new(), found: HashSet::new() };
    let around = Around::layers(non_printing);
    for l in layers.iter().filter(|l| around.draws(l)) {
        outermost.node(l, false, around);
    }
    outermost.found
}

/// The search of [`compared_in_masks`].
struct Outermost<'a> {
    looks: &'a BTreeMap<NodeId, Node>,
    /// The images whose alpha channel is their opacity mask.
    alpha_masked: &'a HashSet<NodeId>,
    /// The mask art passed so far, by its address.
    passed: HashSet<*const Node>,
    found: HashSet<NodeId>,
}

impl Outermost<'_> {
    /// Looks through `n`, which shows and is part of a mask's art or not (`in_mask`), with
    /// `around` it. The canvas draws the art's root whether the root is visible or not.
    fn node(&mut self, n: &Node, in_mask: bool, around: Around) {
        let look = self.looks.get(&n.id).filter(|_| in_mask);
        let apart = look.is_none_or(|look| mask_for_look(look, n, self.alpha_masked).is_some());
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| apart && !m.disabled && Around::MASK.paints(&m.art))
            && self.passed.insert(Arc::as_ptr(&mask.art))
        {
            self.node(&mask.art, true, Around::MASK);
        }
        if look.is_some() {
            self.found.insert(n.id);
        } else if !matches!(n.kind, NodeKind::Compound { .. }) {
            for (at, c) in n.children().into_iter().flatten().enumerate() {
                let around = around.child(n, at);
                if around.draws(c) {
                    self.node(c, in_mask, around);
                }
            }
        }
    }
}

/// `n`, an object in a mask's art, with `looks` in the place of the objects with their ids that it and its
/// masks hold; `None` when they hold none.
pub(super) fn with_looks_in(n: &Node, looks: &mut HashMap<NodeId, Node>) -> Option<Node> {
    if looks.is_empty() {
        return None;
    }
    let mut replace = Replace { looks: std::mem::take(looks), gone: HashSet::new(), done: HashMap::new() };
    let placed = replace.parts(n, true);
    *looks = replace.looks;
    placed
}

/// Puts each of `looks` in the place of the object with its id in `n`, or of `n` itself where `whole`, with
/// what the object keeps ([`take_place`]), and returns how many it put in. `n` is a copy with ids of its
/// own, which shares no art and is `depth` deep in the document. An object whose place takes no other
/// ([`can_go`]), or whose look would go past the depth limit there with the object's mask ([`fits`]), stays,
/// and one that an object replaced here held is gone with it. `alpha_masked` has the images whose alpha channel
/// is their opacity mask, and gets the new id of each such look.
pub(super) fn put_looks_in(n: &mut Node, whole: bool, looks: &mut HashMap<NodeId, Node>, depth: usize, alpha_masked: &mut HashSet<NodeId>) -> usize {
    if looks.is_empty() || depth > MAX_DEPTH {
        return 0;
    }
    let mut put = 0;
    if let Some(mut look) = looks.remove(&n.id).filter(|_| whole) {
        take_place(&mut look, n, alpha_masked);
        if fits(&look, depth) {
            if alpha_masked.contains(&look.id) {
                alpha_masked.insert(n.id);
            }
            look.id = n.id;
            // The mark is the mask's.
            if n.extras().compact_unlinked_mask {
                look.extras_mut().compact_unlinked_mask = true;
            }
            *n = look;
            put = 1;
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        put += put_looks_in(Arc::make_mut(&mut mask.art), true, looks, depth + 1, alpha_masked);
    }
    for at in 0..n.children().map_or(0, Vec::len) {
        let goes = can_go(n, at);
        if let Some(c) = n.children_mut().and_then(|c| c.get_mut(at)) {
            put += put_looks_in(Arc::make_mut(c), goes, looks, depth + 1, alpha_masked);
        }
    }
    put
}

/// Puts `looks` in the place of the objects with their ids in the art of the opacity masks on
/// `layers` and on the art kept `aside`, the masks on the looks themselves included, and takes the
/// objects of `gone`, none of them a mask's root, out of that art.
pub(super) fn replace_in_masks(layers: &mut [Arc<Node>], aside: &mut [(usize, &mut Node)], looks: HashMap<NodeId, Node>, gone: HashSet<NodeId>) {
    if looks.is_empty() && gone.is_empty() {
        return;
    }
    let mut replace = Replace { looks, gone, done: HashMap::new() };
    for l in layers {
        if let Some(changed) = replace.node(l, false) {
            *l = Arc::new(changed);
        }
    }
    for (_, n) in aside {
        if let Some(changed) = replace.node(n, false) {
            **n = changed;
        }
    }
}

/// The replacement of [`replace_in_masks`].
struct Replace {
    looks: HashMap<NodeId, Node>,
    /// The objects taken out.
    gone: HashSet<NodeId>,
    /// The mask art passed so far by its address, held so that no other takes it, and what it became
    /// when that is other art.
    done: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
}

impl Replace {
    /// `n`, part of a mask's art or not (`in_mask`), with the looks in their places and without the
    /// objects taken out; `None` when it has none of either. A look takes no object's place inside
    /// itself, where its parts can have the id of the object it is the look of.
    fn node(&mut self, n: &Node, in_mask: bool) -> Option<Node> {
        let look = if in_mask { self.looks.remove(&n.id) } else { None };
        let changed = self.parts(look.as_ref().unwrap_or(n), in_mask);
        let Some(look) = look else { return changed };
        let placed = changed.unwrap_or_else(|| look.clone());
        self.looks.insert(n.id, look);
        Some(placed)
    }

    /// `from` with the looks in the places of objects in it and in its mask, and without the objects
    /// taken out of it; `None` when it has none of either.
    fn parts(&mut self, from: &Node, in_mask: bool) -> Option<Node> {
        let mask = from.extras().mask.as_deref().and_then(|m| self.art(&m.art));
        let (mut changed, mut fewer) = (vec![], false);
        for (i, c) in from.children().into_iter().flatten().enumerate() {
            if in_mask && self.gone.contains(&c.id) {
                fewer = true;
            } else {
                changed.extend(self.node(c, in_mask).map(|c| (i, Arc::new(c))));
            }
        }
        if mask.is_none() && changed.is_empty() && !fewer {
            return None;
        }
        let mut n = with_parts(from, mask, changed);
        if let Some(children) = n.children_mut().filter(|_| fewer) {
            children.retain(|c| !self.gone.contains(&c.id));
        }
        Some(n)
    }

    /// Mask art `art` with the looks in their places and without the objects taken out; `None` when it
    /// has none of either.
    fn art(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        if let Some((_, done)) = self.done.get(&Arc::as_ptr(art)) {
            return done.clone();
        }
        let mut changed = self.node(art, true);
        // The mark is the mask's: a look that takes the place of the art's root takes it too.
        if let Some(root) = changed.as_mut().filter(|_| art.extras().compact_unlinked_mask) {
            root.extras_mut().compact_unlinked_mask = true;
        }
        let changed = changed.map(Arc::new);
        self.done.insert(Arc::as_ptr(art), (art.clone(), changed.clone()));
        changed
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{OpacityMask, TextObject};

    use super::*;

    fn text(id: u64) -> Node {
        Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(kurbo::Point::ZERO, "Type", Default::default()))))
    }

    fn group(id: u64, children: Vec<Node>) -> Node {
        Node::group(NodeId(id), children.into_iter().map(Arc::new).collect())
    }

    fn masked(mut n: Node, art: &Arc<Node>, disabled: bool) -> Node {
        n.extras_mut().mask = Some(Box::new(OpacityMask { art: art.clone(), clip: true, invert: false, disabled, linked: true }));
        n
    }

    /// Type shows where any object that shares the mask shows it, whichever is passed first, and not
    /// in a disabled mask, in a hidden group of the mask or on art kept aside.
    #[test]
    fn type_in_a_mask_shows_as_the_masked_object_and_the_mask_do() {
        let mut spare = group(30, vec![text(31)]);
        spare.visible = false;
        let art = Arc::new(group(1, vec![text(2), spare]));
        let mut hidden = masked(group(10, vec![]), &art, false);
        hidden.visible = false;
        let shown = masked(group(11, vec![]), &art, false);
        let wanted = HashSet::from([NodeId(2), NodeId(31)]);
        let find = |layers: &[Arc<Node>], aside: &[(usize, &mut Node)]| {
            let mut found: Vec<(u64, bool)> = objects_in_masks(layers, aside, &wanted, false).into_iter().map(|(id, o)| (id.0, o.shown)).collect();
            found.sort_unstable();
            found
        };
        let layer = |children: Vec<Node>| [Arc::new(group(20, children))];
        assert_eq!(find(&layer(vec![hidden.clone(), shown.clone()]), &[]), [(2, true), (31, false)]);
        assert_eq!(find(&layer(vec![shown.clone(), hidden.clone()]), &[]), [(2, true), (31, false)]);
        assert_eq!(find(&layer(vec![hidden]), &[]), [(2, false), (31, false)]);
        assert_eq!(find(&layer(vec![masked(group(12, vec![]), &art, true)]), &[]), [(2, false), (31, false)]);
        assert_eq!(find(&[], &[(2, &mut shown.clone())]), [(2, false), (31, false)]);
        // Outside masks, type is the layers' own.
        assert_eq!(find(&layer(vec![text(2)]), &[]), []);
    }

    /// Type in mask art that several objects share is as deep as the deepest of them has it, whichever
    /// is passed first, and what fits there counts the masks on it.
    #[test]
    fn type_in_shared_mask_art_is_as_deep_as_its_deepest_object() {
        let art = Arc::new(text(2));
        let object = |id| masked(group(id, vec![]), &art, false);
        let deep = || group(13, vec![group(12, vec![object(11)])]);
        let depth = |children: Vec<Node>, aside: &[(usize, &mut Node)]| {
            objects_in_masks(&[Arc::new(group(20, children))], aside, &HashSet::from([NodeId(2)]), false)[&NodeId(2)].depth
        };
        assert_eq!(depth(vec![object(10)], &[]), 3);
        assert_eq!(depth(vec![object(10), deep()], &[]), 5);
        assert_eq!(depth(vec![deep(), object(10)], &[]), 5);
        assert_eq!(depth(vec![object(10)], &[(7, &mut object(14))]), 8);
        let look = object(1);
        assert!(fits(&look, MAX_DEPTH - 1) && !fits(&look, MAX_DEPTH));
    }

    /// A look takes the place of type at the root of a mask with the mask's mark, and of type in the
    /// mask on another look. Art that two objects share stays shared.
    #[test]
    fn looks_take_the_place_of_type_in_shared_and_nested_masks() {
        let inner = Arc::new(text(2));
        let mut root = masked(text(1), &inner, false);
        root.extras_mut().compact_unlinked_mask = true;
        let outer = Arc::new(root);
        let object = |id| Arc::new(masked(group(id, vec![]), &outer, false));
        let mut layers = [Arc::new(Node::group(NodeId(20), vec![object(10), object(11)]))];
        let mut aside = masked(group(12, vec![]), &outer, false);
        // The look of the outer type has that type's own mask.
        let looks = HashMap::from([(NodeId(1), masked(group(1, vec![]), &inner, false)), (NodeId(2), group(2, vec![]))]);
        replace_in_masks(&mut layers, &mut [(2, &mut aside)], looks, HashSet::new());
        let art = |n: &Node| n.extras().mask.as_ref().expect("a mask").art.clone();
        let objects = layers[0].children().expect("a group");
        let changed = art(&objects[0]);
        assert!(Arc::ptr_eq(&changed, &art(&objects[1])) && Arc::ptr_eq(&changed, &art(&aside)));
        assert!(matches!(changed.kind, NodeKind::Group { .. }) && changed.extras().compact_unlinked_mask, "{changed:#?}");
        assert!(matches!(art(&changed).kind, NodeKind::Group { .. }), "{changed:#?}");
    }
}
