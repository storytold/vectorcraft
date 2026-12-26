//! The limit on the anchors that the copies made by baking hold, for a writer that has one
//! ([`with_copied_anchor_limit`]).
//!
//! The copies are counted for each outermost object that is baked as a whole: a layer or group with
//! nothing of its own to bake leaves the counting to its members. The object is baked a second time
//! without copies, and the anchors it then holds are its own art, which has no limit. An object whose
//! copies don't fit keeps that form.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};

use vectorcraft_doc::live::{is_drawn_live, own_anchors, replaces_instance, with_copy_room_of, without_copies};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{
    BLEND_STEPS_LOST, DROPPED_NODES, GROUP_EFFECTS_LOST, HIDDEN_REPEATERS, NESTED_DROPPED, NESTED_NODES, PLACED_NODES, REPEATER_LEFT,
    blend_steps_left_out, item_effects, needs_bake, needs_own_bake,
};
use crate::adjust::{adjust_noting_images, forget_shared_copies};
use crate::group::{has_plain_group_paint, paints};
use crate::reshape::{geometry_makes_copies, is_drawn_image};

/// Once the copies left out were made with this many times the anchors that may be kept, no more are
/// tried until the document is baked again ([`bake_copies_again`]).
const REFUSED_LIMITS: usize = 2;

/// What baking did with the copies of art ([`with_copied_anchor_limit`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BakedCopies {
    /// The anchors that the copies hold, but for those in the art that takes the place of a symbol
    /// instance. That art keeps the instance's id, so a writer can count it as it writes it.
    pub anchors: usize,
    /// Whether an object was baked without its copies, in any of the bakes ([`bake_copies_again`]).
    pub left_out: bool,
}

/// An object baked with a limit on its copies: its id, and which of the objects with that id it is.
type Baked = (NodeId, usize);

/// The anchors of an object's copies.
#[derive(Clone, Copy, Default)]
struct Held {
    anchors: usize,
    /// Those of `anchors` that are in the art of symbol instances ([`BakedCopies::anchors`]).
    in_instances: usize,
}

struct Counting {
    limit: usize,
    /// What the copies of each object hold whose copies fit. An object that is baked again
    /// ([`bake_copies_again`]) counts once, as the most that its copies held in one bake: the art of
    /// its template layers is kept from the bake that has it, with the copies in it.
    held: HashMap<Baked, Held>,
    /// The sum of `held`.
    anchors: usize,
    in_instances: usize,
    /// The anchors that copies left out were tried with since the document was last baked again.
    refused: usize,
    /// Whether copies were left out in any of the bakes: the template layers in the art of an earlier
    /// one are kept.
    left_out: bool,
    /// How many objects of each id were counted since the document was last baked again.
    seen: HashMap<NodeId, usize>,
}

impl Counting {
    /// The next object of id `id`. An object without an id is another one each time.
    fn next(&mut self, id: NodeId) -> Baked {
        let seen = self.seen.entry(id).or_default();
        *seen += 1;
        (id, *seen)
    }

    /// The anchors that the copies of `baked` may hold: what they held before is theirs again. Copies
    /// left out before are tried again, as the object can hold less art now.
    fn room(&self, baked: Baked) -> usize {
        match self.held.get(&baked) {
            Some(before) => self.limit.saturating_sub(self.anchors - before.anchors),
            None if self.refused >= self.limit.saturating_mul(REFUSED_LIMITS) => 0,
            None => self.limit.saturating_sub(self.anchors),
        }
    }

    fn keep(&mut self, baked: Baked, copies: Option<Held>) {
        let Some(now) = copies else {
            self.left_out = true;
            return;
        };
        let before = self.held.get(&baked).copied().unwrap_or_default();
        let most = if now.anchors > before.anchors { now } else { before };
        self.held.insert(baked, most);
        self.anchors = (self.anchors - before.anchors).saturating_add(most.anchors);
        self.in_instances = (self.in_instances - before.in_instances).saturating_add(most.in_instances);
    }
}

thread_local! {
    static COUNTING: RefCell<Option<Counting>> = const { RefCell::new(None) };
    /// Whether an object is baked as a whole, whose copies are counted with it.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

struct Inside;

impl Inside {
    fn enter() -> Self {
        INSIDE.set(true);
        Self
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        INSIDE.set(false);
    }
}

/// `bake` run with the copies that Transform effects, repeats and blends make in what it bakes
/// ([`super::bake_document`]) holding at most `limit` anchors together. An object whose copies don't
/// fit is baked without them.
pub fn with_copied_anchor_limit<T>(limit: usize, bake: impl FnOnce() -> T) -> (T, BakedCopies) {
    struct Outer(Option<Counting>);
    impl Drop for Outer {
        fn drop(&mut self) {
            COUNTING.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let counting = Counting { limit, held: HashMap::new(), anchors: 0, in_instances: 0, refused: 0, left_out: false, seen: HashMap::new() };
    let _outer = Outer(COUNTING.with(|c| c.borrow_mut().replace(counting)));
    let out = bake();
    let copies = COUNTING.with(|c| {
        let counting = c.borrow();
        counting
            .as_ref()
            .map_or_else(BakedCopies::default, |c| BakedCopies { anchors: c.anchors.saturating_sub(c.in_instances), left_out: c.left_out })
    });
    (out, copies)
}

fn counting<T>(f: impl FnOnce(&mut Counting) -> T) -> Option<T> {
    COUNTING.with(|c| c.borrow_mut().as_mut().map(f))
}

/// In [`with_copied_anchor_limit`], what is baked from here on is the same document again, with other
/// art of its template layers: the copies of an object baked before count once, as the most they held
/// in one bake, and those left out before are tried again.
pub fn bake_copies_again() {
    counting(|c| {
        c.seen.retain(|id, _| *id == NodeId(0));
        c.refused = 0;
    });
}

/// Can baking `n` make copies: does it, or anything in it, have a Transform effect that copies (the
/// path of type included), or is it a repeat or a blend, or a symbol instance or placed document whose
/// art can hold them?
fn copies_art(n: &Node) -> bool {
    let of_effects =
        |n: &Node| geometry_makes_copies(&n.appearance.effects) || n.appearance.items.iter().any(|i| geometry_makes_copies(item_effects(i)));
    let mut copies = false;
    walk_with_masks(n, &mut |n| {
        copies = copies
            || matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || of_effects(n)
            || n.type_path_shape().is_some_and(|path| of_effects(&path));
    });
    copies
}

/// Is `n` a layer or group that baking leaves as it is but for its members?
fn holds_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
        && !n.is_compound_shape()
        && !needs_own_bake(n)
        && !(n.clips() && n.children().and_then(|c| c.first()).is_some_and(|clip| copies_art(clip)))
}

/// What the bakes of one document have spent of their limits so far, how many groups lost their
/// effects in them ([`super::group_effects_left_out`]), and which blends were baked key by key
/// ([`super::blend_steps_left_out`]): how many, and the ids of those after an earlier count.
struct Spent {
    repeaters: Option<usize>,
    hidden_repeaters: usize,
    effects_lost: u64,
    steps_lost: u64,
    lost_since: (u64, Vec<NodeId>),
    nested: u64,
    nested_dropped: u64,
    placed: u64,
    dropped: u64,
}

impl Spent {
    fn now() -> Self {
        Self {
            repeaters: REPEATER_LEFT.get(),
            hidden_repeaters: HIDDEN_REPEATERS.get(),
            effects_lost: GROUP_EFFECTS_LOST.get(),
            steps_lost: blend_steps_left_out(),
            lost_since: (blend_steps_left_out(), vec![]),
            nested: NESTED_NODES.get(),
            nested_dropped: NESTED_DROPPED.get(),
            placed: PLACED_NODES.get(),
            dropped: DROPPED_NODES.get(),
        }
    }

    /// What they have spent now, with the blends baked key by key since `before`, which
    /// [`Self::put_back`] of `before` drops.
    fn since(before: &Self) -> Self {
        let kept = before.steps_lost;
        Self { lost_since: (kept, BLEND_STEPS_LOST.with_borrow(|lost| lost.since(kept))), ..Self::now() }
    }

    fn put_back(&self) {
        REPEATER_LEFT.set(self.repeaters);
        HIDDEN_REPEATERS.set(self.hidden_repeaters);
        GROUP_EFFECTS_LOST.set(self.effects_lost);
        BLEND_STEPS_LOST.with_borrow_mut(|lost| {
            lost.forget_since(self.lost_since.0);
            self.lost_since.1.iter().for_each(|id| lost.add(*id));
            // Some of them may no longer have been held.
            lost.count = self.steps_lost;
        });
        NESTED_NODES.set(self.nested);
        NESTED_DROPPED.set(self.nested_dropped);
        PLACED_NODES.set(self.placed);
        DROPPED_NODES.set(self.dropped);
    }
}

/// The anchors that `n`, art of `doc`, holds once a writer has evaluated the live objects left in it,
/// such as those in its opacity masks: type in an envelope and a placed document hold none before. A
/// gradient mesh stays one. Each fill and stroke that a group such as a blend's step has of its own
/// ([`has_plain_group_paint`]) counts as many again as the shapes it paints hold: a writer makes art in
/// the shape of the group's members of it ([`crate::group::member_shapes`]). Opacity masks, the paint
/// that groups among the members have of their own and what a clip group shows inside its clipping path
/// are not part of those shapes. The copies that those live objects make are left out, as the writer
/// counts them when it evaluates the objects, and so is the art in place of the symbol instances with
/// the ids `instances`. Art that holds more than `most` isn't counted further.
pub fn written_anchors(doc: &Document, n: &Node, instances: &HashSet<NodeId>, most: usize) -> usize {
    /// Adds the anchors of `n` to `total`. The anchors of the shape that a group around `n` paints of
    /// it are given back.
    fn add(doc: &Document, n: &Node, instances: &HashSet<NodeId>, most: usize, total: &mut usize) -> usize {
        if *total > most {
            return 0;
        }
        if let Some(m) = n.extras().mask.as_deref() {
            add(doc, &m.art, instances, most, total);
        }
        if replaces_instance(n, instances) {
            return 0;
        }
        let live = is_drawn_live(n) && !matches!(n.kind, NodeKind::Mesh(_));
        let evaluated = live.then(|| without_copies(|| crate::live::expand_live_deep(Some(doc), n)));
        let art = evaluated.as_ref().unwrap_or(n);
        let own = own_anchors(art);
        *total = total.saturating_add(own);
        let (mut shape, clips) = (own, art.clips());
        for (i, c) in art.children().into_iter().flatten().enumerate() {
            let member = add(doc, c, instances, most, total);
            // A clip group's shape is that of its clipping path, its first member.
            if !clips || i == 0 {
                shape = shape.saturating_add(member);
            }
        }
        if has_plain_group_paint(art) {
            let rows = art.appearance.items.iter().filter(|i| paints(i)).count();
            *total = total.saturating_add(rows.saturating_mul(shape));
        }
        let unpainted = !n.visible || n.is_guide() || n.extras().drawn_instance || is_drawn_image(n);
        if unpainted { 0 } else { shape }
    }
    let mut total = 0;
    add(doc, n, instances, most, &mut total);
    total
}

/// The images that a bake has added to a document ([`ImageAdditions`]).
struct AddedImages {
    /// Where the document is, to tell it from others that are baked meanwhile. Only compared.
    doc: *const Document,
    keys: HashSet<String>,
}

thread_local! {
    /// Those of the bakes that run now, the innermost last.
    static ADDED_IMAGES: RefCell<Vec<AddedImages>> = const { RefCell::new(Vec::new()) };
}

/// Notes the recolored images that a bake adds to a document ([`adjusted`]) until it is dropped. The
/// images are then noted for the bake of that document around it.
pub(super) struct ImageAdditions;

impl ImageAdditions {
    pub(super) fn start(d: &Document) -> Self {
        let added = AddedImages { doc: std::ptr::from_ref(d), keys: HashSet::new() };
        ADDED_IMAGES.with_borrow_mut(|bakes| bakes.push(added));
        Self
    }

    /// The keys of the images noted so far, which the bake around does not get.
    fn take(self) -> HashSet<String> {
        ADDED_IMAGES.with_borrow_mut(|bakes| bakes.last_mut().map(|added| std::mem::take(&mut added.keys)).unwrap_or_default())
    }

    /// Takes the images noted so far out of `d`.
    pub(super) fn discard(self, d: &mut Document) {
        for key in self.take() {
            if let Some(blob) = d.images.remove(&key) {
                forget_shared_copies(&blob.bytes);
            }
        }
    }
}

impl Drop for ImageAdditions {
    fn drop(&mut self) {
        ADDED_IMAGES.with_borrow_mut(|bakes| {
            if let Some(added) = bakes.pop()
                && let Some(around) = bakes.iter_mut().rfind(|around| std::ptr::eq(around.doc, added.doc))
            {
                around.keys.extend(added.keys);
            }
        });
    }
}

/// `bake` run on `d`, and the keys of the recolored images it added to it ([`adjusted`]).
fn noting_images<T>(d: &mut Document, bake: impl FnOnce(&mut Document) -> T) -> (T, HashSet<String>) {
    let images = ImageAdditions::start(d);
    let out = bake(d);
    (out, images.take())
}

/// `n` recolored by its adjustments in `d` ([`crate::adjust_in_document`]). The images that this adds
/// are noted for the bake of `d` around it ([`ImageAdditions`]).
pub(super) fn adjusted(d: &mut Document, n: &Node) -> Option<Node> {
    let doc = std::ptr::from_ref::<Document>(d);
    adjust_noting_images(d, n, None, &mut |key| {
        ADDED_IMAGES.with_borrow_mut(|bakes| {
            if let Some(added) = bakes.iter_mut().rfind(|added| std::ptr::eq(added.doc, doc)) {
                added.keys.insert(key.to_owned());
            }
        });
    })
}

/// `n` baked by `bake` in `d`, with its copies counted, or without them when they don't fit
/// ([`with_copied_anchor_limit`]).
pub(super) fn counted(d: &mut Document, n: &Node, bake: impl Fn(&mut Document) -> Option<Node>) -> Option<Node> {
    if INSIDE.get() || COUNTING.with(|c| c.borrow().is_none()) || holds_members(n) {
        return bake(d);
    }
    // Art baked in its opacity mask alone is counted there.
    if !needs_bake(n) || !copies_art(n) {
        return bake(d);
    }
    let _inside = Inside::enter();
    let Some((object, room, limit)) = counting(|c| {
        let object = c.next(n.id);
        (object, c.room(object), c.limit)
    }) else {
        return bake(d);
    };
    let (first_id, spent) = (d.peek_next_id(), Spent::now());
    let ((baked, made), images) = noting_images(d, |d| with_copy_room_of(room, limit, || bake(d)));
    if !made.copied && !made.cut {
        counting(|c| c.keep(object, Some(Held::default())));
        return baked;
    }
    // The form without copies is baked in the document as it was, which is put back rather than copied
    // before: a bake only takes ids of it and adds recolored images to it.
    let (next_id, whole) = (d.peek_next_id(), Spent::since(&spent));
    let images: BTreeMap<_, _> = images.iter().filter_map(|key| d.images.remove_entry(key)).collect();
    d.take_back_ids(first_id);
    spent.put_back();
    let (plain, plain_images) = noting_images(d, |d| without_copies(|| bake(d)));
    // Both are counted with the images of both: a key is made from the content of its image.
    let whole_images: HashSet<String> = images.keys().cloned().collect();
    d.images.extend(images);
    let copied = |instances: &HashSet<NodeId>| {
        let own = written_anchors(d, plain.as_ref().unwrap_or(n), instances, usize::MAX);
        // One anchor past the room tells that they don't fit.
        let most = own.saturating_add(room);
        written_anchors(d, baked.as_ref().unwrap_or(n), instances, most).saturating_sub(own)
    };
    let copies = (!made.cut).then(|| copied(&HashSet::new())).filter(|anchors| *anchors <= room).map(|anchors| {
        let mut instances = HashSet::new();
        walk_with_masks(n, &mut |n| {
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.id != NodeId(0) {
                instances.insert(n.id);
            }
        });
        let in_instances = if instances.is_empty() { 0 } else { anchors.saturating_sub(copied(&instances)) };
        Held { anchors, in_instances }
    });
    counting(|c| {
        if copies.is_none() {
            c.refused = c.refused.saturating_add(room);
        }
        c.keep(object, copies);
    });
    // What the form that is dropped added to the document goes with it.
    if copies.is_none() {
        for key in whole_images.difference(&plain_images) {
            d.images.remove(key);
        }
        return plain;
    }
    for key in plain_images.difference(&whole_images) {
        d.images.remove(key);
    }
    d.take_back_ids(next_id);
    d.raise_next_id(next_id);
    whole.put_back();
    baked
}
