//! The latest results of the Offset Path effect. Drawing an object makes its geometry once to measure
//! it and once more to paint it, and a dialog's preview asks again for values it showed before.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, MutexGuard};

use craft_geom::{Anchor, FillRule, PathData, SubPath};
use craft_pathops::{Join, PathOpsError};

/// The most bytes that [`KEPT`] holds of paths and their offsets. The results used least recently make
/// room for new ones.
const BUDGET: usize = 64 << 20;

/// How many times [`BUDGET`] is kept while an [`OffsetRoom`] is held.
const ROOM: usize = 4;

/// What a path is offset by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Values {
    /// The rule that tells what the closed subpaths fill.
    pub(crate) rule: FillRule,
    /// The offset in points. Positive grows, negative insets.
    pub(crate) delta: f64,
    /// The shape of outer corners.
    pub(crate) join: Join,
    /// The longest miter, as a multiple of the offset, before a [`Join::Miter`] corner is beveled.
    pub(crate) miter_limit: f64,
}

/// The offset of a path and a flag, or why the path can't be offset. The flag is false when the
/// outline of what the rule fills was found but could not be offset, so the path was offset as it is.
/// Copies of a path share its anchors.
pub(super) type Made = Result<(PathData, bool), PathOpsError>;

/// One result with what it was made from.
struct Entry {
    path: PathData,
    values: Values,
    made: Made,
    bytes: usize,
    /// Its key in [`Kept::used`].
    stamp: u64,
}

/// Results by the hash of what they were made from.
struct Kept {
    entries: BTreeMap<u64, Entry>,
    /// The hashes of `entries` in the order they were last used.
    used: BTreeMap<u64, u64>,
    bytes: usize,
    clock: u64,
    budget: usize,
    /// How many [`OffsetRoom`]s are held.
    rooms: usize,
}

static KEPT: Mutex<Kept> = Mutex::new(Kept::new(BUDGET));

/// Keeps more Offset Path results (256 MB instead of 64 MB) while it is held, so that the results made ahead for a
/// preview of many objects are all there when it draws. The results over the usual size go when the next one is made
/// after the last of these was dropped.
#[derive(Debug)]
pub struct OffsetRoom(());

impl OffsetRoom {
    /// Room for more results until this is dropped.
    #[must_use]
    pub fn take() -> Self {
        locked(&KEPT).rooms += 1;
        Self(())
    }
}

impl Drop for OffsetRoom {
    fn drop(&mut self) {
        locked(&KEPT).rooms -= 1;
    }
}

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The results made on this thread because [`KEPT`] did not have them.
    pub(crate) static OFFSETS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Kept {
    const fn new(budget: usize) -> Self {
        Self { entries: BTreeMap::new(), used: BTreeMap::new(), bytes: 0, clock: 0, budget, rooms: 0 }
    }

    /// The most bytes kept now.
    fn limit(&self) -> usize {
        if self.rooms > 0 { self.budget * ROOM } else { self.budget }
    }

    fn get(&mut self, key: u64, path: &PathData, values: Values) -> Option<Made> {
        let entry = self.entries.get_mut(&key).filter(|e| e.values == values && e.path == *path)?;
        self.used.remove(&entry.stamp);
        self.clock += 1;
        entry.stamp = self.clock;
        self.used.insert(entry.stamp, key);
        Some(entry.made.clone())
    }

    fn insert(&mut self, key: u64, path: &PathData, values: Values, made: &Made) {
        let bytes = size_of::<Entry>() + bytes_of(path) + made.as_ref().map_or(0, |(offset, _)| bytes_of(offset));
        let limit = self.limit();
        if bytes > limit {
            return;
        }
        self.remove(key);
        while self.bytes + bytes > limit
            && let Some((_, &oldest)) = self.used.first_key_value()
        {
            self.remove(oldest);
        }
        self.clock += 1;
        self.used.insert(self.clock, key);
        self.entries.insert(key, Entry { path: path.clone(), values, made: made.clone(), bytes, stamp: self.clock });
        self.bytes += bytes;
    }

    fn remove(&mut self, key: u64) {
        if let Some(entry) = self.entries.remove(&key) {
            self.used.remove(&entry.stamp);
            self.bytes -= entry.bytes;
        }
    }
}

/// The bytes that a copy of `path` keeps allocated: its subpaths, and the chunks that hold their anchors
/// with the room left in them.
fn bytes_of(path: &PathData) -> usize {
    // A chunk's list and the two counts of its `Arc`.
    const CHUNK: usize = size_of::<Vec<Anchor>>() + 2 * size_of::<usize>();
    let chunks = |sp: &SubPath| sp.anchors.chunk_allocations().map(|(_, capacity)| CHUNK + capacity * size_of::<Anchor>()).sum::<usize>();
    path.subpaths.iter().map(|sp| size_of::<SubPath>() + sp.anchors.table_bytes() + chunks(sp)).sum()
}

/// A hash of `path` and `values`. Two of them with the same hash are told apart by comparing them.
fn key_of(path: &PathData, values: Values) -> u64 {
    let mut hash = DefaultHasher::new();
    let Values { rule, delta, join, miter_limit } = values;
    (rule == FillRule::EvenOdd, delta.to_bits(), miter_limit.to_bits()).hash(&mut hash);
    std::mem::discriminant(&join).hash(&mut hash);
    for sp in &path.subpaths {
        (sp.closed, sp.anchors.len()).hash(&mut hash);
        for a in sp.anchors.iter() {
            [a.p, a.h_in, a.h_out].map(|p| (p.x.to_bits(), p.y.to_bits())).hash(&mut hash);
        }
    }
    hash.finish()
}

/// The results, emptied first when a panic stopped a change to them: their indexes and byte count may
/// not agree then.
fn locked(kept: &Mutex<Kept>) -> MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(|poisoned| {
        let mut guard = poisoned.into_inner();
        *guard = Kept { rooms: guard.rooms, ..Kept::new(guard.budget) };
        kept.clear_poison();
        guard
    })
}

/// What `make` makes of `path` offset by `values`, or what it made of the same path and values before.
/// `make` runs without the lock: threads that ask for the same result at once each make it.
pub(super) fn kept_or(path: &PathData, values: Values, make: impl FnOnce() -> Made) -> Made {
    let key = key_of(path, values);
    if let Some(made) = locked(&KEPT).get(key, path, values) {
        return made;
    }
    #[cfg(any(test, feature = "work-count"))]
    OFFSETS_MADE.set(OFFSETS_MADE.get() + 1);
    let made = make();
    locked(&KEPT).insert(key, path, values, &made);
    made
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;

    use super::*;

    const VALUES: Values = Values { rule: FillRule::NonZero, delta: 2.0, join: Join::Miter, miter_limit: 4.0 };

    fn square(x: f64) -> PathData {
        craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0))
    }

    fn made(x: f64) -> Made {
        Ok((square(x), true))
    }

    /// Room for `count` squares with a square as the result.
    fn room_for(count: usize) -> Kept {
        Kept::new(count * (size_of::<Entry>() + 2 * bytes_of(&square(0.0))))
    }

    #[test]
    fn the_result_used_least_recently_makes_room() {
        let mut kept = room_for(2);
        for key in [1, 2] {
            kept.insert(key, &square(key as f64), VALUES, &made(key as f64));
        }
        assert_eq!(kept.get(1, &square(1.0), VALUES), Some(made(1.0)));
        kept.insert(3, &square(3.0), VALUES, &made(3.0));
        assert_eq!(kept.get(2, &square(2.0), VALUES), None);
        assert_eq!(kept.get(1, &square(1.0), VALUES), Some(made(1.0)));
        assert_eq!(kept.get(3, &square(3.0), VALUES), Some(made(3.0)));
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget, 2));
    }

    /// While room is held, more results stay than the usual size takes. They stay when it is let go of, until the next
    /// one is made.
    #[test]
    fn held_room_keeps_more_results_until_the_next_one_is_made() {
        let mut kept = room_for(2);
        kept.rooms = 1;
        for key in 0..=2 * ROOM as u64 {
            kept.insert(key, &square(key as f64), VALUES, &made(key as f64));
        }
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget * ROOM, 2 * ROOM));
        assert_eq!(kept.get(0, &square(0.0), VALUES), None);
        kept.rooms = 0;
        for key in 1..=2 * ROOM as u64 {
            assert_eq!(kept.get(key, &square(key as f64), VALUES), Some(made(key as f64)));
        }
        kept.insert(100, &square(100.0), VALUES, &made(100.0));
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget, 2));
    }

    #[test]
    fn each_held_room_is_counted_until_it_is_dropped() {
        let rooms = || locked(&KEPT).rooms;
        let before = rooms();
        let (first, second) = (OffsetRoom::take(), OffsetRoom::take());
        assert_eq!(rooms(), before + 2);
        drop((first, second));
        assert_eq!(rooms(), before);
    }

    #[test]
    fn two_older_results_make_room() {
        let mut kept = room_for(3);
        for key in [1, 2, 3] {
            kept.insert(key, &square(key as f64), VALUES, &made(key as f64));
        }
        assert_eq!(kept.get(1, &square(1.0), VALUES), Some(made(1.0)));

        let path = PathData::new((4..7).flat_map(|i| square(f64::from(i) * 10.0).subpaths).collect());
        let square_bytes = room_for(1).budget;
        let new_bytes = size_of::<Entry>() + bytes_of(&path) + bytes_of(&square(4.0));
        assert!(new_bytes > square_bytes && new_bytes <= 2 * square_bytes);
        kept.insert(4, &path, VALUES, &made(4.0));

        assert_eq!(kept.get(2, &square(2.0), VALUES), None);
        assert_eq!(kept.get(3, &square(3.0), VALUES), None);
        assert_eq!(kept.get(1, &square(1.0), VALUES), Some(made(1.0)));
        assert_eq!(kept.get(4, &path, VALUES), Some(made(4.0)));
        assert!(kept.bytes <= kept.budget);
        assert_eq!(kept.bytes, kept.entries.values().map(|entry| entry.bytes).sum::<usize>());
        assert_eq!(kept.entries.len(), kept.used.len());
    }

    #[test]
    fn a_poisoned_lock_discards_results_and_can_be_used_again() {
        let mut results = room_for(1);
        let budget = results.budget;
        results.insert(1, &square(1.0), VALUES, &made(1.0));
        let kept = Mutex::new(results);
        std::thread::scope(|scope| {
            let panicked = scope.spawn(|| {
                let mut guard = kept.lock().unwrap();
                guard.used.clear();
                panic!("stopped while changing the results");
            });
            assert!(panicked.join().is_err());
        });
        assert!(kept.is_poisoned());

        let mut guard = locked(&kept);
        assert!(guard.entries.is_empty());
        assert!(guard.used.is_empty());
        assert_eq!(guard.bytes, 0);
        assert_eq!(guard.budget, budget);
        assert!(!kept.is_poisoned());
        guard.insert(2, &square(2.0), VALUES, &made(2.0));
        drop(guard);
        assert_eq!(kept.lock().unwrap().get(2, &square(2.0), VALUES), Some(made(2.0)));
    }

    #[test]
    fn a_result_over_the_budget_is_not_kept_and_the_others_stay() {
        let mut kept = room_for(1);
        kept.insert(1, &square(1.0), VALUES, &made(1.0));
        let many = PathData::new((0..50).flat_map(|i| square(f64::from(i)).subpaths).collect());
        kept.insert(2, &many, VALUES, &made(1.0));
        assert_eq!(kept.get(2, &many, VALUES), None);
        assert_eq!(kept.get(1, &square(1.0), VALUES), Some(made(1.0)));
    }

    /// Many subpaths of a few anchors count for more than one subpath with all the anchors.
    #[test]
    fn the_bytes_of_a_path_count_what_its_subpaths_allocate() {
        let squares = PathData::new((0..50).flat_map(|i| square(f64::from(i)).subpaths).collect());
        let anchors: Vec<Anchor> = squares.subpaths.iter().flat_map(|sp| sp.anchors.iter().copied()).collect();
        let one = PathData::single(SubPath::new(anchors, true));
        assert_eq!(one.anchor_count(), squares.anchor_count());
        assert!(bytes_of(&one) >= one.anchor_count() * size_of::<Anchor>());
        let subpaths = 50 * (size_of::<SubPath>() + size_of::<Vec<Anchor>>());
        assert!(bytes_of(&squares) >= squares.anchor_count() * size_of::<Anchor>() + subpaths);
    }

    /// Results whose hashes are the same take each other's place and are never given for one another.
    #[test]
    fn a_result_is_only_given_for_its_own_path_and_values() {
        let mut kept = room_for(3);
        kept.insert(7, &square(1.0), VALUES, &made(1.0));
        assert_eq!(kept.get(7, &square(2.0), VALUES), None);
        assert_eq!(kept.get(7, &square(1.0), Values { delta: 3.0, ..VALUES }), None);
        kept.insert(7, &square(2.0), VALUES, &Err(PathOpsError::TooComplex));
        assert_eq!(kept.get(7, &square(1.0), VALUES), None);
        assert_eq!(kept.get(7, &square(2.0), VALUES), Some(Err(PathOpsError::TooComplex)));
        assert_eq!((kept.entries.len(), kept.used.len()), (1, 1));
    }

    /// Every value of the effect, and every coordinate of the path, is in the hash.
    #[test]
    fn the_hash_tells_values_and_paths_apart() {
        let mut handle = square(0.0);
        handle.subpaths[0].anchors[1].h_out.y += 1.0;
        let mut open = square(0.0);
        open.subpaths[0].closed = false;
        let others = [
            (square(0.0), Values { rule: FillRule::EvenOdd, ..VALUES }),
            (square(0.0), Values { delta: -2.0, ..VALUES }),
            (square(0.0), Values { join: Join::Round, ..VALUES }),
            (square(0.0), Values { miter_limit: 5.0, ..VALUES }),
            (square(1.0), VALUES),
            (handle, VALUES),
            (open, VALUES),
        ];
        let own = key_of(&square(0.0), VALUES);
        for (path, values) in others {
            assert_ne!(key_of(&path, values), own, "{values:?} {path:?}");
        }
        assert_eq!(key_of(&square(0.0), VALUES), own);
    }
}
