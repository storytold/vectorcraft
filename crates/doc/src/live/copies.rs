//! Room for the anchors of the copies that Transform effects, repeats and blends make, for a writer
//! that holds a limited number of them ([`with_copy_room`]). Outside one, copies have no limit here.

use std::cell::Cell;
use std::collections::HashSet;

use crate::{Node, NodeId, NodeKind, TextKind};

/// The live objects that one evaluation expands hold at most this many times the room together, as an
/// evaluation can expand an object more than once: to measure it, and to draw it.
const EXPANSIONS: usize = 4;

/// The copies of all Transform effects in one evaluation hold at most this many times the room
/// together. It is more than for live objects ([`EXPANSIONS`]): an effect runs again for each group
/// around it that is measured or evaluated, and effects one after another copy each other's copies.
const EFFECT_RUNS: usize = 16;

#[derive(Clone, Copy)]
struct Room {
    /// The most anchors that the copies of one effect hold.
    each: usize,
    /// The anchors that the copies of all live objects may still hold.
    left: usize,
    /// The anchors that the copies of all effects may still hold.
    effects_left: usize,
    /// No copies are made at all, those without anchors included ([`without_copies`]).
    none: bool,
    made: CopiesMade,
}

/// What an evaluation in [`with_copy_room`] did with copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopiesMade {
    /// It made some. They can hold no anchors yet: type, for one, holds them once it is outlined.
    pub copied: bool,
    /// It left some out, as they didn't fit.
    pub cut: bool,
}

std::thread_local! {
    static ROOM: Cell<Option<Room>> = const { Cell::new(None) };
}

/// Puts the room of the enclosing evaluation back.
struct Outer(Option<Room>);

impl Drop for Outer {
    fn drop(&mut self) {
        ROOM.set(self.0);
    }
}

/// `make` run with room for `room` anchors in the copies that each Transform effect, repeat or blend
/// it evaluates makes. The original of an effect, the first instance of a repeat (of each source it
/// places on its own) and the keys of a blend are no copies. Copies that hold no anchors take no room.
/// Once some copies don't fit, no more are made. What `make` returns can hold more than `room` anchors
/// of copies: those of several objects or of nested ones, and those of art that is outlined after it
/// was copied. All the copies it makes, but for those in [`without_copy_room`], hold at most
/// [`EXPANSIONS`] times the room for live objects and [`EFFECT_RUNS`] times the room for effects.
pub fn with_copy_room<T>(room: usize, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    with_copy_room_of(room, room, make)
}

/// [`with_copy_room`] where `room` is what is left of a limit of `limit` anchors for more than `make`.
/// The copies of effects are held to [`EFFECT_RUNS`] times the whole limit: those that are united
/// later, as in a Pathfinder group, can fit in what is left.
pub fn with_copy_room_of<T>(room: usize, limit: usize, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    let (left, effects_left) = (room.saturating_mul(EXPANSIONS), limit.saturating_mul(EFFECT_RUNS));
    within(Room { each: room, left, effects_left, none: false, made: CopiesMade::default() }, make)
}

/// `make` run without making any copies: the art in the form that [`with_copy_room`]'s is compared
/// with to count what its copies hold.
pub fn without_copies<T>(make: impl FnOnce() -> T) -> T {
    within(Room { each: 0, left: 0, effects_left: 0, none: true, made: CopiesMade::default() }, make).0
}

fn within<T>(room: Room, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    let _outer = Outer(ROOM.replace(Some(room)));
    let out = make();
    (out, ROOM.get().map(|room| room.made).unwrap_or_default())
}

/// `make` run without the limit of an enclosing [`with_copy_room`], for copies that are only
/// measured and never written as paths.
pub fn without_copy_room<T>(make: impl FnOnce() -> T) -> T {
    let _outer = Outer(ROOM.replace(None));
    make()
}

/// Whether there is a limit on the anchors of copies.
pub(crate) fn copy_room_limited() -> bool {
    ROOM.get().is_some()
}

/// Whether this evaluation has left copies out, as they didn't fit ([`with_copy_room`]) or as it makes
/// none ([`without_copies`]). Fewer copies than an effect asks for are then no fault of the effect.
pub fn copies_left_out() -> bool {
    ROOM.get().is_some_and(|room| room.made.cut)
}

/// `make`, where an evaluation that is dropped for another (`None`) gives back the room its copies took,
/// and the copies it left out don't count. The copies that its effects made still count toward what all
/// effects make ([`with_copy_room`]).
pub fn dropping_unused_copies<T>(make: impl FnOnce() -> Option<T>) -> Option<T> {
    let room = CopyRoom::now();
    let out = make();
    if out.is_none() {
        room.put_back();
    }
    out
}

/// The room for copies at one time, to put back when what was made since is dropped.
pub(super) struct CopyRoom(Option<Room>);

impl CopyRoom {
    pub(super) fn now() -> Self {
        Self(ROOM.get())
    }

    /// What the copies of effects took stays taken: their room is for the work of making them.
    pub(super) fn put_back(self) {
        let effects_left = ROOM.get().map(|room| room.effects_left);
        ROOM.set(self.0.map(|room| Room { effects_left: effects_left.unwrap_or(room.effects_left), ..room }));
    }
}

/// Whether a fresh effect can copy `anchors` without spending room or recording a refusal.
pub fn effect_copies_fit(anchors: usize) -> bool {
    ROOM.get().is_none_or(|room| !room.none && !room.made.cut && (anchors == 0 || (anchors <= room.each && anchors <= room.effects_left)))
}

/// The copies that one run of an effect has made.
#[derive(Default)]
pub struct EffectCopies {
    /// The anchors they hold.
    anchors: usize,
}

impl EffectCopies {
    /// Whether the effect may make one more copy (or more at once), of `anchors` anchors, which are
    /// then taken from the room that all effects share ([`with_copy_room`]).
    pub fn take(&mut self, anchors: usize) -> bool {
        let held = self.anchors.saturating_add(anchors);
        let fits = allow(
            || anchors,
            |room| {
                let left = room.effects_left.checked_sub(anchors).filter(|_| held <= room.each);
                room.effects_left = left.unwrap_or(room.effects_left);
                left.is_some()
            },
        );
        if fits {
            self.anchors = held;
        }
        fits
    }
}

/// Whether a live object may make one more copy, of the anchors that `anchors` counts, which are then
/// taken. They are counted only when copies may still be made.
pub(crate) fn take_copy(anchors: impl FnOnce() -> usize) -> bool {
    let held = Cell::new(0);
    allow(
        || {
            held.set(anchors());
            held.get()
        },
        |room| {
            let left = room.left.checked_sub(held.get());
            room.left = left.unwrap_or(room.left);
            left.is_some()
        },
    )
}

fn allow(anchors: impl FnOnce() -> usize, fits: impl FnOnce(&mut Room) -> bool) -> bool {
    let Some(room) = ROOM.get() else { return true };
    // Counting can evaluate art, which is over before the room is read again.
    let anchors = if room.none || room.made.cut { None } else { Some(anchors()) };
    let Some(mut room) = ROOM.get() else { return true };
    let fits = anchors.is_some_and(|anchors| anchors == 0 || fits(&mut room));
    room.made.copied |= fits;
    room.made.cut |= !fits;
    ROOM.set(Some(room));
    fits
}

/// The anchors of the paths in `n`, and of the frames and paths its type is in or on, the art of
/// opacity masks included. The art that takes the place of a symbol instance whose id is in
/// `instances` isn't counted.
pub fn drawn_anchors(n: &Node, instances: &HashSet<NodeId>) -> usize {
    let mask = n.extras().mask.as_deref().map_or(0, |m| drawn_anchors(&m.art, instances));
    if replaces_instance(n, instances) {
        return mask;
    }
    let members = n.children().into_iter().flatten().map(|c| drawn_anchors(c, instances));
    members.fold(own_anchors(n).saturating_add(mask), usize::saturating_add)
}

/// Whether `n` is the art that takes the place of a symbol instance whose id is in `instances`.
pub fn replaces_instance(n: &Node, instances: &HashSet<NodeId>) -> bool {
    !matches!(n.kind, NodeKind::SymbolInstance { .. }) && instances.contains(&n.id)
}

/// The anchors of `n` itself: those of a path, and of the frame or path that type is in or on.
pub fn own_anchors(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Text(t) => match &t.kind {
            TextKind::Point => 0,
            TextKind::Area { frame } => frame.anchor_count(),
            TextKind::OnPath { path, .. } => path.anchor_count(),
        },
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether an effect may make copies of `anchors` anchors.
    fn copies_fit(anchors: usize) -> bool {
        EffectCopies::default().take(anchors)
    }

    #[test]
    fn planning_effect_copies_leaves_the_room_unchanged() {
        assert!(without_copy_room(|| effect_copies_fit(usize::MAX)));
        assert!(!without_copies(|| effect_copies_fit(0)));
        assert_eq!(with_copy_room(10, || effect_copies_fit(10)), (true, CopiesMade::default()));
        let (_, made) = with_copy_room(10, || {
            assert!(!effect_copies_fit(11));
            for _ in 0..EFFECT_RUNS {
                assert!(effect_copies_fit(10) && copies_fit(10));
            }
            assert!(!effect_copies_fit(1) && effect_copies_fit(0));
        });
        assert_eq!(made, CopiesMade { copied: true, cut: false });
        let (_, made) = with_copy_room(10, || {
            assert!(!copies_fit(11) && !effect_copies_fit(0));
        });
        assert!(made.cut);
    }

    /// Copies fit while they stay within the room. Once some don't, no others do, and the enclosing
    /// room comes back afterwards. Copies without anchors take no room, but they are copies.
    #[test]
    fn copies_past_the_room_are_refused() {
        assert!(copies_fit(usize::MAX) && !copy_room_limited());
        let (inner, outer) = with_copy_room(10, || {
            assert!(copies_fit(10) && copies_fit(10));
            let (_, inner) = with_copy_room(0, || assert!(!copies_fit(1)));
            assert!(without_copy_room(|| copies_fit(11)));
            inner
        });
        assert_eq!((inner, outer), (CopiesMade { copied: false, cut: true }, CopiesMade { copied: true, cut: false }));
        let (_, made) = with_copy_room(10, || assert!(!copies_fit(11) && !copies_fit(1) && !copies_fit(0)));
        assert_eq!(made, CopiesMade { copied: false, cut: true });
        // Live objects share the room of their expansions.
        let (taken, made) = with_copy_room(10, || (0..10).filter(|_| take_copy(|| 10)).count());
        assert_eq!((taken, made), (EXPANSIONS, CopiesMade { copied: true, cut: true }));
        // GUARDS: copies of art without anchors, such as type that is outlined later, went unnoticed.
        for fits in [|| copies_fit(0), || take_copy(|| 0)] {
            assert_eq!(with_copy_room(0, fits), (true, CopiesMade { copied: true, cut: false }));
            assert!(!without_copies(fits));
        }
        assert!(!copy_room_limited());
    }

    /// The copies of one effect stay within the room, and those of all effects within the room they
    /// share. The room of live objects is another.
    #[test]
    fn the_copies_of_all_effects_share_their_room() {
        let (taken, made) = with_copy_room(10, || {
            let mut copies = EffectCopies::default();
            (0..5).filter(|_| copies.take(4)).count()
        });
        assert_eq!((taken, made), (2, CopiesMade { copied: true, cut: true }), "one effect, copies of 4 anchors in 10");
        // GUARDS: each effect was held to the room alone, however many effects there were.
        let (taken, made) = with_copy_room(10, || (0..EFFECT_RUNS + 5).filter(|_| copies_fit(10)).count());
        assert_eq!((taken, made), (EFFECT_RUNS, CopiesMade { copied: true, cut: true }));
        // The copies of an evaluation that is dropped were made all the same.
        let (_, made) = with_copy_room(10, || {
            let dropped = dropping_unused_copies(|| (0..EFFECT_RUNS).all(|_| copies_fit(10)).then_some(()).filter(|()| false));
            assert!(dropped.is_none() && !copies_left_out());
            assert!(take_copy(|| 10) && !copies_fit(1));
        });
        assert_eq!(made, CopiesMade { copied: true, cut: true });
        // What is left of a limit holds each effect, and the whole limit all of them.
        let (taken, _) = with_copy_room_of(1, 10, || (0..1000).filter(|_| copies_fit(1)).count());
        assert_eq!(taken, 10 * EFFECT_RUNS);
        // GUARDS: more room than the limit, as in a copy of art, gave all effects that much more.
        let (taken, _) = with_copy_room_of(40, 10, || (0..1000).filter(|_| copies_fit(1)).count());
        assert_eq!(taken, 10 * EFFECT_RUNS);
    }

    /// The anchors of a copy are counted by evaluating it, which has room of its own.
    #[test]
    fn counting_a_copy_leaves_the_room_as_it_was() {
        let counted = || without_copies(|| usize::from(copies_fit(0)) + 6);
        let (taken, made) = with_copy_room(3, || (0..5).filter(|_| take_copy(counted)).count());
        assert_eq!((taken, made), (2, CopiesMade { copied: true, cut: true }), "two copies of 6 anchors in 4 times 3");
    }

    /// An evaluation that is dropped gives back the room its copies took, and the copies it left out
    /// don't count. One that is kept does not.
    #[test]
    fn dropped_work_gives_back_the_room_for_copies() {
        let room = 10 * EXPANSIONS;
        let (_, made) = with_copy_room(10, || {
            let dropped = super::super::undoing_failed_work(|| {
                assert!(take_copy(|| room) && !take_copy(|| 1) && copies_left_out());
                Err::<(), ()>(())
            });
            assert!(dropped.is_err() && !copies_left_out());
            let dropped = dropping_unused_copies(|| (take_copy(|| room) && take_copy(|| 1)).then_some(()));
            assert!(dropped.is_none() && !copies_left_out());
            assert_eq!(super::super::undoing_failed_work(|| take_copy(|| room).then_some(()).ok_or(())), Ok(()), "all of it was given back");
            assert!(!take_copy(|| 1) && copies_left_out());
        });
        assert_eq!(made, CopiesMade { copied: true, cut: true });
        assert!(!copies_left_out());
    }
}
