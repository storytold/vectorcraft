//! The limits on the objects that baking makes of others, checked while it makes them: the copies of
//! Transform effects, outlines, generated art and the rest. Art made for something that is itself copied
//! multiplies, so it cannot wait to be counted until all of it is there.
//!
//! In a Repeater or live object, and wherever else a placement limit runs, they come out of that limit
//! ([`vectorcraft_doc::live::reserve_placement_work`]). In the art of symbol instances they come out of
//! separate limits of [`vectorcraft_doc::live::MAX_GENERATED`] for written and omitted art, and in other
//! objects out of two more such limits.

use std::cell::Cell;

#[cfg(test)]
use vectorcraft_doc::live::MAX_GENERATED;
use vectorcraft_doc::live::{charging_unreserved, reserve_placement_work, with_inner_placement_work};
use vectorcraft_doc::{Document, Node, NodeKind};

use super::{
    IN_REPEATER, IN_UNWRITTEN_MASK, INSTANCE_DEPTH, UNWRITTEN, charges_hidden, only_holds_members, reshapes_repeater_masks, subtree_makes_copies,
};

/// How many objects baking has added to written art and to omitted art, in that order.
type Added = (usize, usize);

/// How many objects baking has added in the outermost bake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Counts {
    /// Those in the art of symbol instances.
    pub(super) instances: Added,
    /// Those in other objects ([`in_object`]).
    pub(super) objects: Added,
}

impl Counts {
    /// What the counts are now.
    pub(super) fn now() -> Self {
        COUNTS.get()
    }

    /// Counts with room for `room` more objects of each kind before the limit, or for as many as it allows
    /// when that is less.
    pub(super) fn leaving(room: usize) -> Self {
        let used = limit().saturating_sub(room);
        Self { instances: (used, used), objects: (used, used) }
    }

    /// Makes these the counts.
    pub(super) fn put_back(self) {
        COUNTS.set(self);
    }

    /// What the counts gained since they were `self`.
    pub(super) fn gained(self) -> Self {
        let gained = |now: Added, before: Added| (now.0.saturating_sub(before.0), now.1.saturating_sub(before.1));
        let now = Self::now();
        Self { instances: gained(now.instances, self.instances), objects: gained(now.objects, self.objects) }
    }

    /// Takes what art baked before added ([`Self::gained`]) once more, for another object that uses it.
    /// When it does not fit, nothing is taken: the caller bakes the art again, which refuses it.
    pub(super) fn take_again(self) -> bool {
        let limit = limit();
        let total = |now: usize, more: usize| {
            let total = now.saturating_add(more);
            (more == 0 || total <= limit).then_some(total)
        };
        let both = |now: Added, more: Added| Some((total(now.0, more.0)?, total(now.1, more.1)?));
        let now = Self::now();
        let (Some(instances), Some(objects)) = (both(now.instances, self.instances), both(now.objects, self.objects)) else {
            return false;
        };
        Self { instances, objects }.put_back();
        true
    }
}

thread_local! {
    /// What baking has added so far.
    static COUNTS: Cell<Counts> = const { Cell::new(Counts { instances: (0, 0), objects: (0, 0) }) };
    /// Whether an object outside symbol art is being baked that stays as it is when what its effects make
    /// does not fit ([`in_object`]).
    static IN_OBJECT: Cell<bool> = const { Cell::new(false) };
    /// Whether what the instance or object being baked holds did not fit ([`in_instance`], [`in_object`]).
    static REFUSED: Cell<bool> = const { Cell::new(false) };
    /// The address of the object being baked ([`MaskScan`]), and what [`reshapes_repeater_masks`] tells of
    /// it, once asked.
    static MASK_SCAN: Cell<Option<(*const Node, Option<bool>)>> = const { Cell::new(None) };
}

/// While held, the opacity masks of the object being baked are looked through once for all the kinds of
/// art that its effects can make. Holds what was known of the object around it.
#[must_use]
pub(super) struct MaskScan<'a> {
    outer: Option<(*const Node, Option<bool>)>,
    /// The object stays where it is for as long as its address tells it from others.
    _object: std::marker::PhantomData<&'a Node>,
}

impl<'a> MaskScan<'a> {
    pub(super) fn enter(n: &'a Node) -> Self {
        Self { outer: MASK_SCAN.replace(Some((std::ptr::from_ref(n), None))), _object: std::marker::PhantomData }
    }
}

impl Drop for MaskScan<'_> {
    fn drop(&mut self) {
        MASK_SCAN.set(self.outer);
    }
}

/// [`reshapes_repeater_masks`], asked once for the object being baked. `instance`: as in
/// [`within_mask_work`].
fn moves_repeater_masks(d: &Document, n: &Node, instance: bool) -> bool {
    let object = std::ptr::from_ref(n);
    let baking = !instance && MASK_SCAN.get().is_some_and(|(baked, _)| std::ptr::eq(baked, object));
    if baking && let Some((_, Some(known))) = MASK_SCAN.get() {
        return known;
    }
    #[cfg(test)]
    MASK_SCANS.with_borrow_mut(|scans| scans.push(n.id));
    let moves = reshapes_repeater_masks(d, n, instance);
    if baking {
        MASK_SCAN.set(Some((object, Some(moves))));
    }
    moves
}

#[cfg(test)]
thread_local! {
    /// The objects whose masks were looked through ([`moves_repeater_masks`]).
    pub(super) static MASK_SCANS: std::cell::RefCell<Vec<vectorcraft_doc::NodeId>> = const { std::cell::RefCell::new(vec![]) };
    /// A lower limit for tests in place of [`MAX_GENERATED`].
    pub(super) static LIMIT: Cell<usize> = const { Cell::new(MAX_GENERATED) };
}

/// The lower limit that a test set on this thread ([`LIMIT`]), for the work of an export carried to another thread.
#[cfg(test)]
pub(super) fn lower_limit() -> usize {
    LIMIT.get()
}

/// Sets [`lower_limit`] on this thread.
#[cfg(test)]
pub(super) fn set_lower_limit(limit: usize) {
    LIMIT.set(limit);
}

/// The limit on the art of instances, and on that of other objects. Each is for all art of a bake
/// ([`super::shared_limit`]).
pub(super) fn limit() -> usize {
    super::shared_limit(evaluation_limit())
}

/// The limit on one evaluation, and on the copies in the steps and cells of a live object that stays live
/// ([`super::bake_kept_members`]).
pub(super) fn evaluation_limit() -> usize {
    #[cfg(test)]
    return LIMIT.get();
    #[cfg(not(test))]
    vectorcraft_doc::live::max_generated()
}

/// The count that the art being baked adds to: that of instances or of other objects.
fn count_of(instances: bool) -> usize {
    let counts = COUNTS.get();
    let (written, omitted) = if instances { counts.instances } else { counts.objects };
    if in_omitted() { omitted } else { written }
}

/// Is baking in art that the export omits, that of an opacity mask included ([`super::UnwrittenMask`]), or in
/// a hidden object of a bake that does not know whether its caller writes it ([`charges_hidden`])?
fn in_omitted() -> bool {
    UNWRITTEN.get() || IN_UNWRITTEN_MASK.get() || charges_hidden()
}

/// Adds `more` to [`count_of`]. Does it fit? What does not fit counts too, so nothing more is made after
/// it ([`spent`]). Art without added objects fits also after the limit.
fn add_to(instances: bool, more: usize) -> bool {
    let mut counts = COUNTS.get();
    let added = if instances { &mut counts.instances } else { &mut counts.objects };
    let count = if in_omitted() { &mut added.1 } else { &mut added.0 };
    *count = count.saturating_add(more);
    let fits = more == 0 || *count <= limit();
    COUNTS.set(counts);
    fits
}

/// Has a limit refused what is being baked? The rest of it is then left as it is, as the caller that
/// set the limit drops it.
pub(super) fn refused() -> bool {
    REFUSED.get() || !reserve_placement_work(|| 0)
}

/// Has the limit refused the instance or other object being baked ([`in_instance`], [`in_object`])?
pub(super) fn instance_refused() -> bool {
    REFUSED.get()
}

/// Set what [`instance_refused`] gives, for a bake that starts again from an earlier state.
pub(super) fn set_instance_refused(refused: bool) {
    REFUSED.set(refused);
}

/// Is baking in the art of an instance or in another object with a limit ([`in_object`])?
fn limited() -> bool {
    INSTANCE_DEPTH.get() > 0 || IN_OBJECT.get()
}

/// Take `count` more objects from the limit on the art of instances, or on that of other objects, outside
/// Repeaters and live objects, which have their own.
pub(super) fn take(count: impl FnOnce() -> usize) -> bool {
    if !limited() {
        return true;
    }
    let fits = !REFUSED.get() && (IN_REPEATER.get() || add_to(INSTANCE_DEPTH.get() > 0, count()));
    if !fits {
        REFUSED.set(true);
    }
    fits
}

/// Take the `count` objects that the effects of a symbol instance, and those in its art, added when they
/// reshaped it. In a Repeater or live object they are charged there. The caller leaves an instance that
/// does not fit as it is.
pub(super) fn take_for_instance(count: impl FnOnce() -> usize) -> bool {
    IN_REPEATER.get() || add_to(true, count())
}

/// Has the art of instances made more than its limit already? The instance being baked is then refused
/// before its effects make anything.
pub(super) fn spent() -> bool {
    let spent = INSTANCE_DEPTH.get() > 0 && instance_allowance_spent();
    if spent {
        REFUSED.set(true);
    }
    spent
}

/// Have the objects outside symbol art made more than their limit already? The one being baked, whose
/// effects make copies, is then refused before they do.
pub(super) fn spent_by_objects() -> bool {
    let spent = IN_OBJECT.get() && INSTANCE_DEPTH.get() == 0 && !IN_REPEATER.get() && count_of(false) > limit();
    if spent {
        REFUSED.set(true);
    }
    spent
}

/// Checks the shared instance allowance before baking an instance's own effects.
pub(super) fn instance_allowance_spent() -> bool {
    !IN_REPEATER.get() && count_of(true) > limit()
}

/// Reserve `count` objects before they are made.
pub(super) fn reserve(count: usize) -> bool {
    reserve_placement_work(|| count) && take(|| count)
}

/// Returns what `make` makes to replace `n` and charges the objects it adds. Returns `None` when they do
/// not fit or a limit has already refused the art ([`refused`]). An instance outside symbol art uses its
/// own allowance ([`take_for_instance`]). `d` has the symbols of the instances in `n`.
pub(super) fn made(d: &Document, n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if INSTANCE_DEPTH.get() == 0 && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return placed(n, make);
    }
    placed(n, || within_mask_work(d, n, false, || within_work(n, make)).flatten()).filter(|art| take(|| added(n, art)))
}

/// What `make` makes of `n`, whose distorted Repeaters in opacity masks that effects reshape
/// ([`reshapes_repeater_masks`]) are expanded under a work limit of four times the object limit, as in
/// [`within_work`]. The allowance for distorted Repeaters does not count those. `None` when they do not
/// fit, or when the art that they count toward has passed its limit before. `instance`: `n` is the art of a
/// symbol, which an instance of it reshapes, and the caller leaves that instance out. An `n` that is itself
/// an instance in the art of another is left out alone too ([`super::skip_instance_art`]). Otherwise the
/// object being baked is refused. A group whose members alone have effects ([`only_holds_members`]) leaves
/// the limit to each of them. In a Repeater or live object they are charged there.
pub(super) fn within_mask_work<T>(d: &Document, n: &Node, instance: bool, make: impl FnOnce() -> T) -> Option<T> {
    if IN_REPEATER.get() || !(instance || limited() && !only_holds_members(n)) || !moves_repeater_masks(d, n, instance) {
        return Some(make());
    }
    let instances = instance || INSTANCE_DEPTH.get() > 0;
    let mut made = None;
    if count_of(instances) <= limit() {
        let mut work = limit().saturating_mul(4);
        made = with_inner_placement_work(&mut work, || (make(), 0)).map(|(art, _)| art);
        if made.is_none() && reserve_placement_work(|| 0) {
            // Exhausting this work limit stops later objects from expanding more.
            add_to(instances, limit().saturating_add(1));
        }
    }
    if made.is_none() && !instance && !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        REFUSED.set(true);
    }
    made
}

/// Runs `make` under a work limit when `n` or its descendants make copies outside symbols and Repeaters.
/// Refuses the object before evaluation if the shared object allowance is spent and drawn art makes
/// copies. The work limit is four times the object limit because each pass can charge for both copied
/// subpaths and placed objects, and the trial that preserves type can be followed by a full container
/// evaluation. Any surrounding placement budget also pays for the work, including work done before a refusal.
pub(super) fn within_work(n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if !IN_OBJECT.get() || INSTANCE_DEPTH.get() > 0 || IN_REPEATER.get() || !subtree_makes_copies(n, false) {
        return make();
    }
    if subtree_makes_copies(n, true) && spent_by_objects() {
        return None;
    }
    let mut work = limit().saturating_mul(4);
    let Some((art, _)) = with_inner_placement_work(&mut work, || (make(), 0)) else {
        // Exhausting this work limit stops later objects from making copies.
        if reserve_placement_work(|| 0) {
            add_to(false, limit().saturating_add(1));
        }
        REFUSED.set(true);
        return None;
    };
    art
}

/// [`made`] for the art of symbol instance `n`, charged only to a placement limit: its symbol's art is not
/// made by effects, and [`take_for_instance`] takes what they add to it.
pub(super) fn placed(n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if refused() {
        return None;
    }
    charging_unreserved(make, |art| art.as_ref().map_or(0, |art| added(n, art))).flatten()
}

/// How many more objects `art` has than `n`, whose place it takes.
fn added(n: &Node, art: &Node) -> usize {
    art.count_with_masks().saturating_sub(n.count_with_masks())
}

/// Has [`REFUSED`] tell of the art baked from here on, until it is dropped: that, how deep baking is in
/// instances, and whether it is in an object with a limit are then what they were.
struct Scope {
    refused: bool,
    instances: usize,
    object: bool,
}

impl Scope {
    fn enter() -> Self {
        Self { refused: REFUSED.replace(false), instances: INSTANCE_DEPTH.get(), object: IN_OBJECT.get() }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        REFUSED.set(self.refused);
        INSTANCE_DEPTH.set(self.instances);
        IN_OBJECT.set(self.object);
    }
}

/// `bake` run for the art of a symbol instance, and whether that art did not fit: the instance then stays
/// as it is.
pub(super) fn in_instance<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    let scope = Scope::enter();
    INSTANCE_DEPTH.set(scope.instances + 1);
    let out = bake();
    (out, REFUSED.get())
}

/// What `bake` makes of `n`, an object that the export omits. When that does not fit, `n` stays as it is,
/// which does not refuse the written art around it. Art that a limit leaves live in `n` loses the copies in
/// its own clipping paths only: those of the written art stay. A hidden object in a clipping path can shape
/// what written art shows, so there the art around it loses its copies as well.
pub(super) fn omitted(n: &Node, bake: impl FnOnce() -> Option<Node>) -> Option<Node> {
    use super::left_clips::{drop_art_clip_copies, note_left, noting_left};

    let _scope = Scope::enter();
    let (out, left) = noting_left(bake);
    let out = out.filter(|_| !REFUSED.get());
    if REFUSED.get() {
        crate::note_incomplete_effect();
    } else if !left {
        return out;
    }
    if super::baking_clipping_path() {
        note_left();
        return out;
    }
    drop_art_clip_copies(out.as_ref().unwrap_or(n), true).or(out)
}

/// Does an object baked here start a limit of its own ([`in_object`])? Not in one that has one already,
/// in the art of an instance, or in a Repeater or live object.
pub(super) fn starts_object() -> bool {
    !limited() && !IN_REPEATER.get()
}

/// `bake` run for an object outside symbol art, and whether what the effects of the object and of those in
/// it make did not fit: the object then stays as it is. All such objects of a bake share the limit.
pub(super) fn in_object<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    let _scope = Scope::enter();
    IN_OBJECT.set(true);
    let out = bake();
    (out, REFUSED.get())
}
