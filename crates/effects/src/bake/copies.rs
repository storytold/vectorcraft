//! The limit on the anchors that the copies made by baking hold, for a writer that has one
//! ([`with_copied_anchor_limit`]).
//!
//! The copies are counted for each outermost object that is baked as a whole: a layer or group with
//! nothing of its own to bake leaves the counting to its members. The object is baked a second time
//! with no room for copies, and the anchors it then holds are its own art, which has no limit. An
//! object whose copies don't fit keeps that form.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use vectorcraft_doc::live::{drawn_anchors, with_copy_room};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{NESTED_DROPPED, NESTED_NODES, REPEATER_LEFT, item_effects, needs_bake, needs_own_bake};
use crate::reshape::geometry_makes_copies;

/// Once the copies left out were made with this many times the anchors that may be kept, no more are
/// tried.
const REFUSED_LIMITS: usize = 2;

/// What baking did with the copies of art ([`with_copied_anchor_limit`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BakedCopies {
    /// The anchors that the copies hold.
    pub anchors: usize,
    /// Whether an object is baked without its copies.
    pub left_out: bool,
}

/// An object baked with a limit on its copies: its id, and which of the objects with that id it is.
type Baked = (NodeId, usize);

struct Counting {
    limit: usize,
    /// The anchors of each object's copies, or `None` when they are left out. An object that is baked
    /// again counts once ([`bake_copies_again`]).
    held: HashMap<Baked, Option<usize>>,
    /// The sum of `held`.
    anchors: usize,
    refused: usize,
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

    /// The anchors that the copies of `baked` may hold: none when they were left out before, and what
    /// they held before is theirs again.
    fn room(&self, baked: Baked) -> usize {
        match self.held.get(&baked) {
            Some(None) => 0,
            Some(Some(before)) => self.limit.saturating_sub(self.anchors - before),
            None if self.refused >= self.limit.saturating_mul(REFUSED_LIMITS) => 0,
            None => self.limit.saturating_sub(self.anchors),
        }
    }

    fn keep(&mut self, baked: Baked, copies: Option<usize>) {
        let before = self.held.insert(baked, copies).flatten().unwrap_or(0);
        self.anchors = (self.anchors - before).saturating_add(copies.unwrap_or(0));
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
/// fit is baked without them. The copies that a symbol instance's own effects make of the symbol's
/// art, which keeps the instance's id, aren't counted.
pub fn with_copied_anchor_limit<T>(limit: usize, bake: impl FnOnce() -> T) -> (T, BakedCopies) {
    struct Outer(Option<Counting>);
    impl Drop for Outer {
        fn drop(&mut self) {
            COUNTING.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let counting = Counting { limit, held: HashMap::new(), anchors: 0, refused: 0, seen: HashMap::new() };
    let _outer = Outer(COUNTING.with(|c| c.borrow_mut().replace(counting)));
    let out = bake();
    let copies = COUNTING.with(|c| {
        let counting = c.borrow();
        counting.as_ref().map_or_else(BakedCopies::default, |c| BakedCopies { anchors: c.anchors, left_out: c.held.values().any(Option::is_none) })
    });
    (out, copies)
}

fn counting<T>(f: impl FnOnce(&mut Counting) -> T) -> Option<T> {
    COUNTING.with(|c| c.borrow_mut().as_mut().map(f))
}

/// In [`with_copied_anchor_limit`], what is baked from here on is the same document again, with other
/// art of its template layers: the copies of an object baked before count once, as they are now.
pub fn bake_copies_again() {
    counting(|c| c.seen.retain(|id, _| *id == NodeId(0)));
}

/// Can baking `n` make copies: does it, or anything in it, have a Transform effect that copies, or is
/// it a repeat or a blend, or a symbol instance or placed document whose art can hold them?
fn copies_art(n: &Node) -> bool {
    let mut copies = false;
    walk_with_masks(n, &mut |n| {
        copies = copies
            || matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || geometry_makes_copies(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| geometry_makes_copies(item_effects(i)));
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

/// What the bakes of one document have spent of their limits so far.
struct Spent {
    repeaters: Option<usize>,
    nested: u64,
    dropped: u64,
}

impl Spent {
    fn now() -> Self {
        Self { repeaters: REPEATER_LEFT.get(), nested: NESTED_NODES.get(), dropped: NESTED_DROPPED.get() }
    }

    fn put_back(&self) {
        REPEATER_LEFT.set(self.repeaters);
        NESTED_NODES.set(self.nested);
        NESTED_DROPPED.set(self.dropped);
    }
}

/// `n` baked by `bake` in `d`, with its copies counted, or without them when they don't fit
/// ([`with_copied_anchor_limit`]).
pub(super) fn counted(d: &mut Document, n: &Node, bake: impl Fn(&mut Document) -> Option<Node>) -> Option<Node> {
    if INSIDE.get() || COUNTING.with(|c| c.borrow().is_none()) || holds_members(n) {
        return bake(d);
    }
    let _inside = Inside::enter();
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) || !needs_bake(n) || !copies_art(n) {
        return bake(d);
    }
    let Some((object, room)) = counting(|c| {
        let object = c.next(n.id);
        (object, c.room(object))
    }) else {
        return bake(d);
    };
    // With room for copies, the form without them is baked in a copy of the document.
    let before = (room > 0).then(|| (d.clone(), Spent::now()));
    let (baked, made) = with_copy_room(room, || bake(d));
    let Some((mut other, spent)) = before.filter(|_| made.copied || made.cut) else {
        counting(|c| c.keep(object, (!made.cut).then_some(0)));
        return baked;
    };
    let whole = Spent::now();
    spent.put_back();
    let (plain, _) = with_copy_room(0, || bake(&mut other));
    let mut instances = HashSet::new();
    walk_with_masks(n, &mut |n| {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.id != NodeId(0) {
            instances.insert(n.id);
        }
    });
    let held = |baked: &Option<Node>| drawn_anchors(baked.as_ref().unwrap_or(n), &instances);
    let copies = held(&baked).saturating_sub(held(&plain));
    if made.cut || copies > room {
        counting(|c| {
            c.refused = c.refused.saturating_add(room);
            c.keep(object, None);
        });
        *d = other;
        return plain;
    }
    whole.put_back();
    counting(|c| c.keep(object, Some(copies)));
    baked
}
