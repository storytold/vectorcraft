//! The limit on the anchors that the copies made by baking hold, for a writer that has one
//! ([`with_copied_anchor_limit`]).
//!
//! The copies are counted for each outermost object that is baked as a whole: a layer or group with
//! nothing of its own to bake leaves the counting to its members. The object is baked a second time
//! without copies, and the anchors it then holds are its own art, which has no limit. An object whose
//! copies don't fit keeps that form.

use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{PathData, Rect};
use vectorcraft_doc::color::{GradientKind, Paint};
use vectorcraft_doc::live::{
    gradient_lines, is_drawn_live, own_anchors, paint_lines, path_gradient_boxes, replaces_instance, unpainted_lines, with_copy_room_of,
    without_copies,
};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{AppearanceItem, Document, ImageBlob, Node, NodeId, NodeKind};

use super::{
    ART_LOST, BLEND_STEPS_LOST, DROPPED_NODES, Flag, FreshMasks, GROUP_EFFECTS_KEPT, GROUP_EFFECTS_LOST, HIDDEN_REPEATERS, KEYS_ALONE,
    NESTED_DROPPED, NESTED_NODES, PLACED_NODES, REPEATER_LEFT, STEPS_BAKED, blend_steps_left_out, item_effects, needs_bake, needs_own_bake,
};
use crate::adjust::{adjust_noting_images, forget_shared_copies};
use crate::group::{draws, has_plain_group_paint, member_shapes};
use crate::reshape::{clip_bounds, geometry_makes_copies, is_drawn_image};

/// Once the copies left out were made with this many times the anchors that may be kept, no more are
/// tried until the document is baked again ([`bake_copies_again`]).
const REFUSED_LIMITS: usize = 2;

/// What baking did with the copies of art ([`with_copied_anchor_limit`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BakedCopies {
    /// The anchors that the copies hold, with the text of their type and the lines of their gradients
    /// ([`vectorcraft_doc::live::own_anchors`]), but for those in the art that takes the place of a symbol
    /// instance. That art keeps the instance's id, so a writer can count it as it writes it.
    pub anchors: usize,
    /// Whether an object was baked without its copies, in any of the bakes ([`bake_copies_again`]).
    pub left_out: bool,
    /// The anchors that there was room for when blend steps were made and then dropped, as the copies in
    /// the keys fit only without them: the sum over the objects of the last bake. None of them are in
    /// `anchors`, and they don't set `left_out`. A writer that bakes many objects one at a time takes them
    /// from what it may still make.
    pub steps_refused: usize,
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
    /// The anchors that blend steps were tried with which gave way to the copies in their keys
    /// ([`KEYS_ALONE`]), since the document was last baked again.
    steps_refused: usize,
    /// Whether copies were left out in any of the bakes: the template layers in the art of an earlier
    /// one are kept.
    left_out: bool,
    /// How many objects of each id were counted since the document was last baked again.
    seen: HashMap<NodeId, usize>,
    /// The changes to `held` and `seen` in order, for [`Mark::put_back`].
    changes: Vec<Change>,
}

/// What a change to the maps of a [`Counting`] replaced.
enum Change {
    /// An object of this id was counted.
    Seen(NodeId),
    /// The copies of this object held this before.
    Held(Baked, Option<Held>),
    /// [`Counting::seen`] was this before the document was baked again.
    Again(HashMap<NodeId, usize>),
}

/// What the copies in [`with_copied_anchor_limit`] held at a moment, for a bake that runs a second time.
pub(crate) struct Mark {
    anchors: usize,
    in_instances: usize,
    refused: usize,
    steps_refused: usize,
    left_out: bool,
    changes: usize,
}

impl Mark {
    /// `None` outside [`with_copied_anchor_limit`].
    pub(crate) fn now() -> Option<Self> {
        counting(|c| Self {
            anchors: c.anchors,
            in_instances: c.in_instances,
            refused: c.refused,
            steps_refused: c.steps_refused,
            left_out: c.left_out,
            changes: c.changes.len(),
        })
    }

    /// Take back what the copies baked since then hold, as if they were not baked.
    pub(crate) fn put_back(&self) {
        counting(|c| {
            for change in c.changes.split_off(self.changes.min(c.changes.len())).into_iter().rev() {
                match change {
                    Change::Seen(id) => {
                        if let Some(seen) = c.seen.get_mut(&id) {
                            *seen = seen.saturating_sub(1);
                        }
                    }
                    Change::Held(baked, Some(before)) => drop(c.held.insert(baked, before)),
                    Change::Held(baked, None) => drop(c.held.remove(&baked)),
                    Change::Again(before) => c.seen = before,
                }
            }
            (c.anchors, c.in_instances) = (self.anchors, self.in_instances);
            (c.refused, c.steps_refused, c.left_out) = (self.refused, self.steps_refused, self.left_out);
        });
    }
}

impl Counting {
    /// The next object of id `id`. An object without an id is another one each time.
    fn next(&mut self, id: NodeId) -> Baked {
        self.changes.push(Change::Seen(id));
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

    /// Whether so many blend steps gave way to the copies in their keys that no more are tried.
    fn keys_alone(&self) -> bool {
        self.steps_refused > 0 && self.steps_refused >= self.limit.saturating_mul(REFUSED_LIMITS)
    }

    fn keep(&mut self, baked: Baked, copies: Option<Held>) {
        let Some(now) = copies else {
            self.left_out = true;
            return;
        };
        let held = self.held.get(&baked).copied();
        self.changes.push(Change::Held(baked, held));
        let before = held.unwrap_or_default();
        let most = if now.anchors > before.anchors { now } else { before };
        self.held.insert(baked, most);
        self.anchors = (self.anchors - before.anchors).saturating_add(most.anchors);
        self.in_instances = (self.in_instances - before.in_instances).saturating_add(most.in_instances);
    }
}

// Not carried: one effect sets them and reads them, on one thread.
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
    let counting = Counting {
        limit,
        held: HashMap::new(),
        anchors: 0,
        in_instances: 0,
        refused: 0,
        steps_refused: 0,
        left_out: false,
        seen: HashMap::new(),
        changes: vec![],
    };
    let _outer = Outer(COUNTING.with(|c| c.borrow_mut().replace(counting)));
    let out = bake();
    let copies = COUNTING.with(|c| {
        let counting = c.borrow();
        counting.as_ref().map_or_else(BakedCopies::default, |c| BakedCopies {
            anchors: c.anchors.saturating_sub(c.in_instances),
            left_out: c.left_out,
            steps_refused: c.steps_refused,
        })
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
        c.changes.push(Change::Again(c.seen.clone()));
        c.seen.retain(|id, _| *id == NodeId(0));
        (c.refused, c.steps_refused) = (0, 0);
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
        && n.clipping_path().is_none_or(|clip| !copies_art(clip))
}

/// What the bakes of one document have spent of their limits so far, how many groups lost their
/// effects in them ([`super::group_effects_left_out`]) and how many symbol instances and live objects were
/// left as they are ([`super::art_left_out`]), and which blends were baked key by key
/// ([`super::blend_steps_left_out`]): how many, and the ids of those after an earlier count. Also whether
/// the limit on the art of instances has refused what is being baked ([`super::made::instance_refused`]).
pub(crate) struct Spent {
    repeaters: Option<usize>,
    hidden_repeaters: usize,
    effects_lost: u64,
    /// [`super::group_effects_kept`].
    effects_kept: u64,
    /// [`crate::geometry::incomplete_bake_counts`].
    incomplete: (u64, u64),
    art_lost: u64,
    steps_lost: u64,
    lost_since: (u64, Vec<NodeId>),
    nested: u64,
    nested_dropped: u64,
    placed: u64,
    dropped: u64,
    made: super::made::Counts,
    refused: bool,
}

impl Spent {
    pub(crate) fn now() -> Self {
        Self {
            repeaters: REPEATER_LEFT.get(),
            hidden_repeaters: HIDDEN_REPEATERS.get(),
            effects_lost: GROUP_EFFECTS_LOST.get(),
            effects_kept: GROUP_EFFECTS_KEPT.get(),
            incomplete: crate::geometry::incomplete_bake_counts(),
            art_lost: ART_LOST.get(),
            steps_lost: blend_steps_left_out(),
            lost_since: (blend_steps_left_out(), vec![]),
            nested: NESTED_NODES.get(),
            nested_dropped: NESTED_DROPPED.get(),
            placed: PLACED_NODES.get(),
            dropped: DROPPED_NODES.get(),
            made: super::made::Counts::now(),
            refused: super::made::instance_refused(),
        }
    }

    /// What they have spent now, with the blends baked key by key since `before`, which
    /// [`Self::put_back`] of `before` drops.
    fn since(before: &Self) -> Self {
        let kept = before.steps_lost;
        Self { lost_since: (kept, BLEND_STEPS_LOST.with_borrow(|lost| lost.since(kept))), ..Self::now() }
    }

    pub(crate) fn put_back(&self) {
        REPEATER_LEFT.set(self.repeaters);
        HIDDEN_REPEATERS.set(self.hidden_repeaters);
        GROUP_EFFECTS_LOST.set(self.effects_lost);
        GROUP_EFFECTS_KEPT.set(self.effects_kept);
        crate::geometry::restore_incomplete_bake_counts(self.incomplete);
        ART_LOST.set(self.art_lost);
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
        self.made.put_back();
        super::made::set_instance_refused(self.refused);
    }
}

/// `n` with an empty group for each of its members, at any depth of layers, groups and compound paths, that
/// takes the place of a symbol instance with an id in `instances`: the others keep their places, such as
/// that of a clipping path. `None` when it has no such member.
fn without_replaced(n: &Node, instances: &HashSet<NodeId>) -> Option<Node> {
    if instances.is_empty() || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. }) {
        return None;
    }
    let mut out: Option<Node> = None;
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let left = if replaces_instance(c, instances) { Some(Node::group(c.id, vec![])) } else { without_replaced(c, instances) };
        let Some(left) = left else { continue };
        if let Some(place) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i)) {
            *place = Arc::new(left);
        }
    }
    out
}

/// The lines of the gradient of `row`, a fill or stroke of a group whose bounds `bounds` gives, on each
/// shape it paints. A gradient without a place of its own that has no length across those bounds, such as
/// a horizontal one over a vertical line, is written as a color and has none.
fn shape_lines(row: &AppearanceItem, bounds: impl FnOnce() -> Option<Rect>) -> usize {
    let lines = gradient_lines(row.paint(), None);
    if lines == 0 || !matches!(row.paint(), Paint::Gradient(g) if g.geom.is_none()) {
        return lines;
    }
    let fit = bounds().map(|bounds| match row {
        AppearanceItem::Fill(_) => bounds,
        AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
    });
    if fit.is_some_and(|fit| gradient_lines(row.paint(), Some((fit, fit))) == 0) { 0 } else { lines }
}

/// The anchors that `n`, art of `doc`, holds after a writer evaluates the live objects left in it,
/// such as those in its opacity masks: a placed document holds none before. The text of its type and the
/// lines of its gradients count as anchors ([`own_anchors`]). A gradient mesh stays one. Each fill and
/// stroke that a group such as a blend's step has of its own ([`has_plain_group_paint`]) counts as many
/// again as the shapes it paints hold, and the lines of its gradient once for each shape: a writer makes
/// art in the shape of the group's members ([`crate::group::member_shapes`]). The shape of type is its
/// glyph outlines, and its text counts once. Opacity masks, the paint that groups among the members
/// have of their own and what a clip group shows inside its clipping path are not part of those
/// shapes. The copies that those live objects make are left out, as the writer counts them when it
/// evaluates the objects, and so is the art in place of the symbol instances with the ids `instances`.
/// Art that holds more than `most` isn't counted further.
pub fn written_anchors(doc: &Document, n: &Node, instances: &HashSet<NodeId>, most: usize) -> usize {
    /// Adds the anchors of `n` to `total`. The anchors of the shapes that a group around `n` paints of
    /// it, and how many shapes those are, are given back. `painted` is true if an enclosing group
    /// has a fill or stroke of its own.
    fn add(doc: &Document, n: &Node, instances: &HashSet<NodeId>, most: usize, total: &mut usize, painted: bool) -> (usize, usize) {
        if *total > most {
            return (0, 0);
        }
        if let Some(m) = n.extras().mask.as_deref() {
            add(doc, &m.art, instances, most, total, false);
        }
        if replaces_instance(n, instances) {
            return (0, 0);
        }
        let live = is_drawn_live(n) && !matches!(n.kind, NodeKind::Mesh(_));
        let evaluated = live.then(|| without_copies(|| crate::live::expand_live_deep(Some(doc), n)));
        let art = evaluated.as_ref().unwrap_or(n);
        let own = own_anchors(art);
        *total = total.saturating_add(own);
        // A shape painted anew holds none of the lines of the gradients of what it is the shape of.
        let mut shape = match &art.kind {
            NodeKind::Text(t) if painted && art.visible && *total <= most => {
                PathData::from_bezpath(&crate::reshape::glyph_outlines(t)).anchor_count()
            }
            NodeKind::Text(_) => 0,
            _ => own.saturating_sub(paint_lines(art)),
        };
        let clip_at = art.clipping_path_index();
        // A path, a compound path with its members, a compound shape and type with outlines are one shape each.
        let whole = matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) || art.is_compound_shape();
        let mut shapes = usize::from(whole && (!matches!(art.kind, NodeKind::Text(_)) || shape > 0));
        let group_paint = has_plain_group_paint(art);
        let separated = art.clip_paint_bounds();
        for (i, c) in art.children().into_iter().flatten().enumerate() {
            // A clip group's shape is that of its clipping path. Paint separated from a clipping path is
            // no part of the group's shape.
            let shown = clip_at.map_or_else(|| separated.is_none_or(|bounds| !bounds.excludes_node(c)), |at| at == i);
            let before = *total;
            let (member, members) = add(doc, c, instances, most, total, (painted || group_paint) && shown);
            // The art in place of an instance counted its mask alone.
            if !replaces_instance(c, instances) {
                *total = before.max(total.saturating_sub(unpainted_lines(art, c)));
            }
            if shown {
                shape = shape.saturating_add(member);
                if !whole {
                    // The members of a clipping path clip as one region.
                    shapes = shapes.saturating_add(if clip_at.is_some() { members.min(1) } else { members });
                }
            }
        }
        if *total <= most && group_paint {
            // Each shape is painted by a path with a gradient of its own, one that repeats with the runs
            // that cross the shape.
            let bounds = LazyCell::new(|| without_copies(|| clip_bounds(Some(doc), art)));
            let mut geometry = None;
            for row in art.appearance.items.iter().filter(|i| draws(i)) {
                let lines = if matches!(row.paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Linear && g.gradient.is_spread()) {
                    let members = geometry.get_or_insert_with(|| {
                        let counted = without_replaced(art, instances);
                        without_copies(|| member_shapes(Some(doc), counted.as_ref().unwrap_or(art)))
                    });
                    members.iter().filter(|(path, _)| path.anchor_count() > 0).fold(0usize, |sum, (path, _)| {
                        let place = path_gradient_boxes(row, &path.to_bezpath(), *bounds);
                        sum.saturating_add(gradient_lines(row.paint(), Some(place)))
                    })
                } else {
                    shape_lines(row, || *bounds).saturating_mul(shapes)
                };
                *total = total.saturating_add(shape).saturating_add(lines);
                if *total > most {
                    break;
                }
            }
        }
        let unpainted = !n.visible || n.is_guide() || n.extras().drawn_instance || is_drawn_image(n);
        if unpainted { (0, 0) } else { (shape, shapes) }
    }
    let mut total = 0;
    add(doc, n, instances, most, &mut total, false);
    total
}

/// Are the copies made in `art`, the art of an opacity mask, counted for that art alone
/// ([`with_copied_anchor_limit`]), and not with an object around it?
pub(super) fn counts_alone(art: &Node) -> bool {
    !INSIDE.get() && COUNTING.with(|c| c.borrow().is_some()) && copies_art(art)
}

/// The images that a bake has added to a document ([`ImageAdditions`]).
struct AddedImages {
    /// Where the document is, to tell it from others that are baked meanwhile. Only compared.
    doc: *const Document,
    keys: HashSet<String>,
}

// Not carried: one effect sets it and reads it, on one thread.
thread_local! {
    /// Those of the bakes that run now, the innermost last.
    static ADDED_IMAGES: RefCell<Vec<AddedImages>> = const { RefCell::new(Vec::new()) };
}

/// Notes the recolored images that a bake adds to a document ([`adjusted`]) until it is dropped. The
/// images are then noted for the bake of that document around it.
pub(super) struct ImageAdditions(usize);

impl ImageAdditions {
    pub(super) fn start(d: &Document) -> Self {
        let added = AddedImages { doc: std::ptr::from_ref(d), keys: HashSet::new() };
        ADDED_IMAGES.with_borrow_mut(|bakes| bakes.push(added));
        Self(d.symbols.len())
    }

    /// The keys of the images noted so far, which the bake around does not get.
    fn take(self) -> HashSet<String> {
        ADDED_IMAGES.with_borrow_mut(|bakes| bakes.last_mut().map(|added| std::mem::take(&mut added.keys)).unwrap_or_default())
    }

    /// Removes the images and inline symbols the bake adds to `d`.
    pub(super) fn discard(self, d: &mut Document) {
        super::graphics::discard_since(d, self.0);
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
pub(super) fn adjusted(d: &mut Document, n: &Node, symbol_art: Option<Node>) -> Option<Node> {
    let doc = std::ptr::from_ref::<Document>(d);
    adjust_noting_images(d, n, symbol_art, &mut |key| {
        ADDED_IMAGES.with_borrow_mut(|bakes| {
            if let Some(added) = bakes.iter_mut().rfind(|added| std::ptr::eq(added.doc, doc)) {
                added.keys.insert(key.to_owned());
            }
        });
    })
}

/// Report an effect left incomplete in the art that is kept, when it is `incomplete`.
fn note_incomplete(incomplete: bool) {
    if incomplete {
        crate::note_incomplete_effect();
    }
}

/// What one bake of an object made, out of the document it was baked in.
struct Form {
    baked: Option<Node>,
    /// Did an effect stay incomplete in it?
    incomplete: bool,
    images: BTreeMap<String, ImageBlob>,
    /// The places of the inline symbols that it added, which stay in the document until it is dropped.
    symbols: Range<usize>,
    next_id: u64,
    spent: Spent,
}

impl Form {
    /// Takes `baked` and the `images` that its bake added out of `d`, which then has the next id and
    /// what was spent from before that bake. A bake only takes ids of the document and adds recolored
    /// images and inline symbols to it, those symbols from place `first_symbol` on. `incomplete`: an effect
    /// stayed incomplete in it ([`crate::trial_effects`]).
    fn take_out(
        d: &mut Document,
        ((baked, images), incomplete): ((Option<Node>, HashSet<String>), bool),
        (first_id, first_symbol, spent): (u64, usize, &Spent),
    ) -> Self {
        let (next_id, after) = (d.peek_next_id(), Spent::since(spent));
        let images = images.iter().filter_map(|key| d.images.remove_entry(key)).collect();
        d.take_back_ids(first_id);
        spent.put_back();
        Self { baked, incomplete, images, symbols: first_symbol..d.symbols.len(), next_id, spent: after }
    }

    /// Puts it back into `d`, as if no other form had been baked there.
    fn put_back(self, d: &mut Document) -> Option<Node> {
        note_incomplete(self.incomplete);
        d.images.extend(self.images);
        d.raise_next_id(self.next_id);
        self.spent.put_back();
        self.baked
    }

    /// The anchors that the copies in it hold: what it holds more than `plain`, `n` baked without copies.
    /// `None` when they don't fit in `room`.
    fn copied_anchors(&self, d: &mut Document, n: &Node, plain: &Self, room: usize) -> Option<Held> {
        // Both are counted with the images of both: a key is made from the content of its image.
        d.images.extend(self.images.iter().chain(&plain.images).map(|(key, blob)| (key.clone(), blob.clone())));
        let copied = |instances: &HashSet<NodeId>| {
            let own = written_anchors(d, plain.baked.as_ref().unwrap_or(n), instances, usize::MAX);
            // One anchor past the room tells that they don't fit.
            let most = own.saturating_add(room);
            written_anchors(d, self.baked.as_ref().unwrap_or(n), instances, most).saturating_sub(own)
        };
        let anchors = copied(&HashSet::new());
        let held = (anchors <= room).then(|| {
            let mut instances = HashSet::new();
            walk_with_masks(n, &mut |n| {
                if matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.id != NodeId(0) {
                    instances.insert(n.id);
                }
            });
            let in_instances = if instances.is_empty() { 0 } else { anchors.saturating_sub(copied(&instances)) };
            Held { anchors, in_instances }
        });
        for key in self.images.keys().chain(plain.images.keys()) {
            d.images.remove(key);
        }
        held
    }
}

/// `n` baked by `bake` in `d`, with its copies counted. When they don't fit with the baked steps of its
/// blends, those blends keep their baked keys instead ([`KEYS_ALONE`]), so that the copies in the keys can
/// fit. When they don't fit then either, it is baked without copies ([`with_copied_anchor_limit`]). An
/// effect left incomplete in a form that is dropped is not reported ([`crate::try_whole_effects`]).
pub(super) fn counted(d: &mut Document, n: &Node, bake: impl Fn(&mut Document) -> Option<Node>) -> Option<Node> {
    if INSIDE.get() || COUNTING.with(|c| c.borrow().is_none()) || holds_members(n) {
        return bake(d);
    }
    // Art baked in its opacity mask alone is counted there.
    if !needs_bake(n) || !copies_art(n) {
        return bake(d);
    }
    counted_apart(d, n, &bake)
}

/// [`counted`] for the outermost object whose copies count. Apart from it, as each level of a deep document
/// keeps the frame of [`counted`], and at most one object around another keeps this one.
#[inline(never)]
fn counted_apart(d: &mut Document, n: &Node, bake: &dyn Fn(&mut Document) -> Option<Node>) -> Option<Node> {
    let _inside = Inside::enter();
    let _masks = FreshMasks::enter();
    let Some((object, room, limit, keys_alone)) = counting(|c| {
        let object = c.next(n.id);
        (object, c.room(object), c.limit, c.keys_alone())
    }) else {
        return bake(d);
    };
    let (first_id, spent) = (d.peek_next_id(), Spent::now());
    let first_symbol = d.symbols.len();
    let flags = (Flag::set(&STEPS_BAKED, false), Flag::set(&KEYS_ALONE, keys_alone));
    let (((baked, made), images), incomplete) = crate::trial_effects(|| noting_images(d, |d| with_copy_room_of(room, limit, || bake(d))));
    let steps_baked = STEPS_BAKED.get();
    drop(flags);
    if !made.copied && !made.cut {
        counting(|c| c.keep(object, Some(Held::default())));
        note_incomplete(incomplete);
        return baked;
    }
    // Each form is baked in the document as it was, but for the inline symbols of the forms before it: they
    // stay available while the art of the forms is counted. FreshMasks gives each form its own cache.
    let whole = Form::take_out(d, ((baked, images), incomplete), (first_id, first_symbol, &spent));
    let whole_symbols = whole.symbols.clone();
    let plain = {
        let _keys = Flag::set(&KEYS_ALONE, keys_alone);
        let _masks = FreshMasks::enter();
        let baked = crate::trial_effects(|| noting_images(d, |d| without_copies(|| bake(d))));
        Form::take_out(d, baked, (first_id, whole_symbols.end, &spent))
    };
    let mut copies = if made.cut { None } else { whole.copied_anchors(d, n, &plain, room) };
    let mut kept = whole;
    let give_way = copies.is_none() && steps_baked;
    if give_way {
        let _keys = Flag::set(&KEYS_ALONE, true);
        let _masks = FreshMasks::enter();
        let (((baked, made), images), incomplete) = crate::trial_effects(|| noting_images(d, |d| with_copy_room_of(room, limit, || bake(d))));
        kept = Form::take_out(d, ((baked, images), incomplete), (first_id, plain.symbols.end, &spent));
        copies = if made.cut { None } else { kept.copied_anchors(d, n, &plain, room) };
    }
    counting(|c| {
        // Copies that fit once the steps gave way leave later objects the room that they don't take.
        if copies.is_none() {
            c.refused = c.refused.saturating_add(room);
        } else if give_way {
            c.steps_refused = c.steps_refused.saturating_add(room);
        }
        c.keep(object, copies);
    });
    let (form, other) = if copies.is_some() { (kept, plain) } else { (plain, kept) };
    // The inline symbols of the forms that are dropped go with them, the last ones first, so that the
    // places of the others stay as they are.
    let mut dropped = vec![other.symbols];
    if give_way {
        dropped.push(whole_symbols);
    }
    dropped.sort_by_key(|symbols| std::cmp::Reverse(symbols.start));
    for symbols in dropped {
        super::graphics::discard(d, symbols);
    }
    form.put_back(d)
}
