//! Room for the anchors of the copies that Transform effects, repeats and blends make, for a writer
//! that holds a limited number of them ([`with_copy_room`]). Outside one, copies have no limit here.

use std::cell::Cell;
use std::collections::HashSet;

use crate::{Node, NodeId, NodeKind, TextKind};

/// The live objects that one evaluation expands hold at most this many times the room together, as an
/// evaluation can expand an object more than once: to measure it, and to draw it.
const EXPANSIONS: usize = 4;

#[derive(Clone, Copy)]
struct Room {
    /// The most anchors that the copies of one effect or live object hold.
    each: usize,
    /// The anchors that the copies of all live objects may still hold.
    left: usize,
    made: CopiesMade,
}

/// What an evaluation in [`with_copy_room`] did with copies that hold anchors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopiesMade {
    /// It made some.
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
/// places on its own) and the keys of a blend are no copies, and neither the copies of art without
/// anchors nor those of type that stays type take room. Once copies don't fit, no more that hold
/// anchors are made, so with no room at all the art has its form without copies. What `make` returns
/// can hold more than `room` anchors of copies, by those of several objects or of nested ones.
pub fn with_copy_room<T>(room: usize, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    let outer = ROOM.replace(Some(Room { each: room, left: room.saturating_mul(EXPANSIONS), made: CopiesMade::default() }));
    let _outer = Outer(outer);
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

/// Whether an effect may make one more copy, with which its copies hold `anchors` anchors in all.
pub fn copies_fit(anchors: usize) -> bool {
    allow(anchors, |room| anchors <= room.each)
}

/// Whether a live object may make one more copy, of `anchors` anchors, which are then taken.
pub(crate) fn take_copy(anchors: usize) -> bool {
    allow(anchors, |room| {
        let left = room.left.checked_sub(anchors);
        room.left = left.unwrap_or(room.left);
        left.is_some()
    })
}

fn allow(anchors: usize, fits: impl FnOnce(&mut Room) -> bool) -> bool {
    let Some(mut room) = ROOM.get().filter(|_| anchors > 0) else { return true };
    let fits = !room.made.cut && fits(&mut room);
    room.made.copied |= fits;
    room.made.cut |= !fits;
    ROOM.set(Some(room));
    fits
}

/// The anchors of the paths in `n`, and of the frames and paths its type is in or on, the art of
/// opacity masks included. The art that takes the place of a symbol instance whose id is in
/// `instances` isn't counted.
pub fn drawn_anchors(n: &Node, instances: &HashSet<NodeId>) -> usize {
    let replaced = !matches!(n.kind, NodeKind::SymbolInstance { .. }) && instances.contains(&n.id);
    let mask = n.extras().mask.as_deref().map_or(0, |m| drawn_anchors(&m.art, instances));
    if replaced {
        return mask;
    }
    let own = match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Text(t) => match &t.kind {
            TextKind::Point => 0,
            TextKind::Area { frame } => frame.anchor_count(),
            TextKind::OnPath { path, .. } => path.anchor_count(),
        },
        _ => 0,
    };
    let members = n.children().into_iter().flatten().map(|c| drawn_anchors(c, instances));
    members.fold(own.saturating_add(mask), usize::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies fit while they stay within the room. Once some don't, no other that holds anchors does,
    /// copies without anchors always do, and the enclosing room comes back afterwards.
    #[test]
    fn copies_past_the_room_are_refused() {
        assert!(copies_fit(usize::MAX) && !copy_room_limited());
        let (inner, outer) = with_copy_room(10, || {
            assert!(copies_fit(10) && copies_fit(10));
            let (_, inner) = with_copy_room(0, || assert!(copies_fit(0) && !copies_fit(1)));
            assert!(without_copy_room(|| copies_fit(11)));
            inner
        });
        assert_eq!((inner, outer), (CopiesMade { copied: false, cut: true }, CopiesMade { copied: true, cut: false }));
        let (_, made) = with_copy_room(10, || assert!(!copies_fit(11) && !copies_fit(1) && copies_fit(0)));
        assert_eq!(made, CopiesMade { copied: false, cut: true });
        // Live objects share the room of their expansions.
        let (taken, made) = with_copy_room(10, || (0..10).filter(|_| take_copy(10)).count());
        assert_eq!((taken, made), (EXPANSIONS, CopiesMade { copied: true, cut: true }));
        assert!(!copy_room_limited());
    }
}
