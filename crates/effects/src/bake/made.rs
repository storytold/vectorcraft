//! The limits on the objects that baking makes of others, checked while it makes them: the copies of
//! Transform effects, outlines, generated art and the rest. Art made for something that is itself copied
//! multiplies, so it cannot wait to be counted until all of it is there.
//!
//! In a Repeater or live object, and wherever else a placement limit runs, they come out of that limit
//! ([`vectorcraft_doc::live::reserve_placement_work`]). In the art of symbol instances they come out of
//! separate limits of [`vectorcraft_doc::live::MAX_GENERATED`] for written and omitted art. Other
//! objects have no limit here.

use std::cell::Cell;

use vectorcraft_doc::Node;
#[cfg(test)]
use vectorcraft_doc::live::MAX_GENERATED;
use vectorcraft_doc::live::{charging_unreserved, reserve_placement_work};

use super::{IN_REPEATER, INSTANCE_DEPTH, UNWRITTEN};

thread_local! {
    /// How many objects baking has added to written symbol instance art in the outermost bake.
    static IN_WRITTEN_INSTANCES: Cell<usize> = const { Cell::new(0) };
    /// How many objects baking has added to omitted symbol instance art in the outermost bake.
    static IN_UNWRITTEN_INSTANCES: Cell<usize> = const { Cell::new(0) };
    /// Whether what the instance being baked holds did not fit ([`in_instance`]).
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// A lower limit for tests in place of [`MAX_GENERATED`].
    pub(super) static LIMIT: Cell<usize> = const { Cell::new(MAX_GENERATED) };
}

/// The limit on the art of instances, and on the copies in the steps and cells of a live object that
/// stays live ([`super::bake_kept_members`]).
pub(super) fn limit() -> usize {
    #[cfg(test)]
    return LIMIT.get();
    #[cfg(not(test))]
    vectorcraft_doc::live::max_generated()
}

/// The counts of objects added to written and omitted instance art, in that order.
pub(super) fn in_instances() -> (usize, usize) {
    (IN_WRITTEN_INSTANCES.get(), IN_UNWRITTEN_INSTANCES.get())
}

/// Restores both counts saved by [`in_instances`].
pub(super) fn set_in_instances((written, unwritten): (usize, usize)) {
    IN_WRITTEN_INSTANCES.set(written);
    IN_UNWRITTEN_INSTANCES.set(unwritten);
}

/// What both counts gained since [`in_instances`] gave `before`.
pub(super) fn added_since(before: (usize, usize)) -> (usize, usize) {
    let (written, unwritten) = in_instances();
    (written.saturating_sub(before.0), unwritten.saturating_sub(before.1))
}

/// Takes what art baked before added ([`added_since`]) once more, for another object that uses it. When
/// it does not fit, nothing is taken: the caller bakes the art again, which refuses it.
pub(super) fn take_again(added: (usize, usize)) -> bool {
    let (written, unwritten) = in_instances();
    let total = (written.saturating_add(added.0), unwritten.saturating_add(added.1));
    let fits = |added: usize, total: usize| added == 0 || total <= limit();
    if !fits(added.0, total.0) || !fits(added.1, total.1) {
        return false;
    }
    set_in_instances(total);
    true
}

/// Selects the counter for the art being baked.
fn instance_count() -> &'static std::thread::LocalKey<Cell<usize>> {
    if UNWRITTEN.get() { &IN_UNWRITTEN_INSTANCES } else { &IN_WRITTEN_INSTANCES }
}

/// Has a limit refused what is being baked? The rest of it is then left as it is, as the caller that
/// set the limit drops it.
pub(super) fn refused() -> bool {
    REFUSED.get() || !reserve_placement_work(|| 0)
}

/// Has the limit on the art of instances refused the instance being baked ([`in_instance`])?
pub(super) fn instance_refused() -> bool {
    REFUSED.get()
}

/// Set what [`instance_refused`] gives, for a bake that starts again from an earlier state.
pub(super) fn set_instance_refused(refused: bool) {
    REFUSED.set(refused);
}

/// Take `count` more objects from the limit on the art of instances, when baking is in one outside
/// Repeaters and live objects, which have their own.
pub(super) fn take(count: impl FnOnce() -> usize) -> bool {
    if INSTANCE_DEPTH.get() == 0 {
        return true;
    }
    let fits = !REFUSED.get() && take_for_instance(count);
    if !fits {
        REFUSED.set(true);
    }
    fits
}

/// Take the `count` objects that the effects of a symbol instance, and those in its art, added when they
/// reshaped it. In a Repeater or live object they are charged there. The caller leaves an instance that
/// does not fit as it is. What did not fit counts too, so nothing more is made after it ([`spent`]).
pub(super) fn take_for_instance(count: impl FnOnce() -> usize) -> bool {
    if IN_REPEATER.get() {
        return true;
    }
    let (used, count) = (instance_count(), count());
    let total = used.get().saturating_add(count);
    used.set(total);
    // Art without added objects fits also after the limit.
    count == 0 || total <= limit()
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

/// Checks the shared instance allowance before baking an instance's own effects.
pub(super) fn instance_allowance_spent() -> bool {
    !IN_REPEATER.get() && instance_count().get() > limit()
}

/// Reserve `count` objects before they are made.
pub(super) fn reserve(count: usize) -> bool {
    reserve_placement_work(|| count) && take(|| count)
}

/// What `make` makes to take the place of `n`, with the objects it adds charged. `None` as well when they
/// do not fit or a limit has refused before ([`refused`]).
pub(super) fn made(n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    placed(n, make).filter(|art| take(|| added(n, art)))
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

/// `bake` run for the art of a symbol instance, and whether that art did not fit: the instance then stays
/// as it is.
pub(super) fn in_instance<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    let before = REFUSED.replace(false);
    INSTANCE_DEPTH.set(INSTANCE_DEPTH.get() + 1);
    let out = bake();
    INSTANCE_DEPTH.set(INSTANCE_DEPTH.get() - 1);
    (out, REFUSED.replace(before))
}
