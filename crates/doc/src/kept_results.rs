//! The latest results of costly geometry. Drawing an object makes its geometry once to measure it and once
//! more to paint it, an export makes it for its warnings as well, and a dialog's preview asks again for values
//! it showed before.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use craft_geom::{Anchor, PathData, SubPath};

/// How many times the budget is kept while a [`Room`] is held.
const ROOM: usize = 4;

/// A result with what it was made from.
#[derive(Debug)]
struct Made<F, R> {
    from: F,
    result: R,
    /// The bytes that `from` and `result` keep allocated.
    bytes: usize,
}

/// One result that is kept.
#[derive(Debug)]
struct Entry<F, R> {
    from: F,
    result: R,
    bytes: usize,
    /// Its key in [`Kept::used`].
    stamp: u64,
}

/// Results by the hash of what they were made from.
#[derive(Debug)]
struct Kept<F, R> {
    entries: BTreeMap<u64, Entry<F, R>>,
    /// The hashes of `entries` in the order they were last used.
    used: BTreeMap<u64, u64>,
    bytes: usize,
    clock: u64,
    budget: usize,
    /// How many [`Room`]s are held.
    rooms: usize,
}

impl<F, R> Kept<F, R> {
    const fn new(budget: usize) -> Self {
        Self { entries: BTreeMap::new(), used: BTreeMap::new(), bytes: 0, clock: 0, budget, rooms: 0 }
    }

    /// The most bytes kept now.
    fn limit(&self) -> usize {
        if self.rooms > 0 { self.budget * ROOM } else { self.budget }
    }

    /// Whether a result that takes `bytes` with what it was made from can be kept.
    fn takes(&self, bytes: usize) -> bool {
        size_of::<Entry<F, R>>() + bytes <= self.limit()
    }

    fn insert(&mut self, key: u64, Made { from, result, bytes }: Made<F, R>) {
        if !self.takes(bytes) {
            return;
        }
        let bytes = size_of::<Entry<F, R>>() + bytes;
        let limit = self.limit();
        self.remove(key);
        while self.bytes + bytes > limit
            && let Some((_, &oldest)) = self.used.first_key_value()
        {
            self.remove(oldest);
        }
        self.clock += 1;
        self.used.insert(self.clock, key);
        self.entries.insert(key, Entry { from, result, bytes, stamp: self.clock });
        self.bytes += bytes;
    }

    fn remove(&mut self, key: u64) {
        if let Some(entry) = self.entries.remove(&key) {
            self.used.remove(&entry.stamp);
            self.bytes -= entry.bytes;
        }
    }
}

impl<F, R: Clone> Kept<F, R> {
    /// The result under `key` when it was made from what `same` recognizes.
    fn get(&mut self, key: u64, same: impl FnOnce(&F) -> bool) -> Option<R> {
        let entry = self.entries.get_mut(&key).filter(|e| same(&e.from))?;
        self.used.remove(&entry.stamp);
        self.clock += 1;
        entry.stamp = self.clock;
        self.used.insert(entry.stamp, key);
        Some(entry.result.clone())
    }
}

/// Results that all threads share, up to a number of bytes. Those used least recently make room for new ones.
/// Each is kept under the hash of what it was made from, and results with the same hash are told apart by
/// what they were made from.
#[derive(Debug)]
pub struct KeptResults<F, R>(Mutex<Kept<F, R>>);

/// Room for more results in a [`KeptResults`], four times as many bytes as usual, until it is dropped.
/// The results over the usual size go when the next one is made after the last of these was dropped.
#[derive(Debug)]
pub struct Room<'a, F, R>(&'a KeptResults<F, R>);

impl<F, R> Drop for Room<'_, F, R> {
    fn drop(&mut self) {
        self.0.locked().rooms -= 1;
    }
}

impl<F, R> KeptResults<F, R> {
    /// Keeps up to `budget` bytes of results.
    #[must_use]
    pub const fn new(budget: usize) -> Self {
        Self(Mutex::new(Kept::new(budget)))
    }

    /// Room for more results until what this gives is dropped.
    #[must_use]
    pub fn room(&self) -> Room<'_, F, R> {
        self.locked().rooms += 1;
        Room(self)
    }

    /// The results, emptied first when a panic stopped a change to them: their indexes and byte count may
    /// not agree then.
    fn locked(&self) -> MutexGuard<'_, Kept<F, R>> {
        self.0.lock().unwrap_or_else(|poisoned| {
            let mut guard = poisoned.into_inner();
            *guard = Kept { rooms: guard.rooms, ..Kept::new(guard.budget) };
            self.0.clear_poison();
            guard
        })
    }
}

impl<F, R: Clone> KeptResults<F, R> {
    /// The result that was made before from what `same` recognizes, kept under its hash `key`, or what `make`
    /// makes now. `make` also gives the bytes that copies of the result and of what it is made from keep
    /// allocated, and `from` copies the latter when there is room for both. Neither runs with the lock:
    /// threads that ask for the same result at once each make it.
    pub fn get_or_make(&self, key: u64, same: impl FnOnce(&F) -> bool, make: impl FnOnce() -> (R, usize), from: impl FnOnce() -> F) -> R {
        if let Some(result) = self.locked().get(key, same) {
            return result;
        }
        let (result, bytes) = make();
        let takes = self.locked().takes(bytes);
        if takes {
            let made = Made { from: from(), result: result.clone(), bytes };
            self.locked().insert(key, made);
        }
        result
    }
}

/// The bytes that a copy of `path` keeps allocated: its subpaths, and the chunks that hold their anchors
/// with the room left in them.
#[must_use]
pub fn path_bytes(path: &PathData) -> usize {
    // A chunk's list and the two counts of its `Arc`.
    const CHUNK: usize = size_of::<Vec<Anchor>>() + 2 * size_of::<usize>();
    let chunks = |sp: &SubPath| sp.anchors.chunk_allocations().map(|(_, capacity)| CHUNK + capacity * size_of::<Anchor>()).sum::<usize>();
    path.subpaths.iter().map(|sp| size_of::<SubPath>() + sp.anchors.table_bytes() + chunks(sp)).sum()
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;

    use super::*;

    /// The bytes that [`made`] says its source and result take.
    const BYTES: usize = 100;

    fn made(from: u32) -> Made<u32, u32> {
        Made { from, result: from * 10, bytes: BYTES }
    }

    /// Room for `count` results of [`made`].
    fn room_for(count: usize) -> Kept<u32, u32> {
        Kept::new(count * (size_of::<Entry<u32, u32>>() + BYTES))
    }

    fn get(kept: &mut Kept<u32, u32>, from: u32) -> Option<u32> {
        kept.get(from.into(), |f| *f == from)
    }

    #[test]
    fn the_result_used_least_recently_makes_room() {
        let mut kept = room_for(2);
        kept.insert(1, made(1));
        kept.insert(2, made(2));
        assert_eq!(get(&mut kept, 1), Some(10));
        kept.insert(3, made(3));
        assert_eq!([1, 2, 3].map(|from| get(&mut kept, from)), [Some(10), None, Some(30)]);
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget, 2));
    }

    /// While room is held, more results stay than the usual size takes. They stay when it is let go of, until the next
    /// one is made.
    #[test]
    fn held_room_keeps_more_results_until_the_next_one_is_made() {
        let mut kept = room_for(2);
        kept.rooms = 1;
        for from in 0..=2 * ROOM as u32 {
            kept.insert(from.into(), made(from));
        }
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget * ROOM, 2 * ROOM));
        assert_eq!(get(&mut kept, 0), None);
        kept.rooms = 0;
        for from in 1..=2 * ROOM as u32 {
            assert_eq!(get(&mut kept, from), Some(from * 10));
        }
        kept.insert(100, made(100));
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget, 2));
    }

    #[test]
    fn each_held_room_is_counted_until_it_is_dropped() {
        let results = KeptResults::<u32, u32>::new(1);
        let limit = || results.locked().limit();
        let (first, second) = (results.room(), results.room());
        drop(first);
        assert_eq!(limit(), ROOM);
        drop(second);
        assert_eq!(limit(), 1);
    }

    #[test]
    fn two_older_results_make_room() {
        let mut kept = room_for(3);
        for from in [1, 2, 3] {
            kept.insert(from.into(), made(from));
        }
        assert_eq!(get(&mut kept, 1), Some(10));
        kept.insert(4, Made { bytes: BYTES + 1, ..made(4) });
        assert_eq!([1, 2, 3, 4].map(|from| get(&mut kept, from)), [Some(10), None, None, Some(40)]);
        assert!(kept.bytes <= kept.budget);
        assert_eq!(kept.bytes, kept.entries.values().map(|entry| entry.bytes).sum::<usize>());
        assert_eq!(kept.entries.len(), kept.used.len());
    }

    #[test]
    fn a_result_over_the_budget_is_not_kept_and_the_others_stay() {
        let mut kept = room_for(1);
        kept.insert(1, made(1));
        kept.insert(2, Made { bytes: BYTES + 1, ..made(2) });
        assert_eq!([1, 2].map(|from| get(&mut kept, from)), [Some(10), None]);
    }

    #[test]
    fn what_a_result_over_the_budget_was_made_from_is_not_copied() {
        let results = KeptResults::<u32, u32>::new(room_for(1).budget);
        let copies = std::cell::Cell::new(0);
        let ask = |bytes: usize| {
            let copy = || {
                copies.set(copies.get() + 1);
                1
            };
            (results.get_or_make(1, |_| false, || (10, bytes), copy), copies.get())
        };
        assert_eq!([BYTES + 1, BYTES].map(ask), [(10, 0), (10, 1)]);
    }

    /// Results whose hashes are the same take each other's place and are never given for one another.
    #[test]
    fn a_result_is_only_given_for_what_it_was_made_from() {
        let results = KeptResults::new(room_for(3).budget);
        let times = std::cell::Cell::new(0);
        let ask = |from: u32| {
            let make = || {
                times.set(times.get() + 1);
                (from * 10, BYTES)
            };
            results.get_or_make(7, |f| *f == from, make, || from)
        };
        assert_eq!([1, 1, 2, 2, 1].map(ask), [10, 10, 20, 20, 10]);
        assert_eq!(times.get(), 3);
        let kept = results.locked();
        assert_eq!((kept.entries.len(), kept.used.len()), (1, 1));
    }

    #[test]
    fn a_poisoned_lock_discards_results_and_can_be_used_again() {
        let results = KeptResults::new(room_for(1).budget);
        let room = results.room();
        results.locked().insert(1, made(1));
        std::thread::scope(|scope| {
            let panicked = scope.spawn(|| {
                let mut guard = results.0.lock().unwrap();
                guard.used.clear();
                panic!("stopped while changing the results");
            });
            assert!(panicked.join().is_err());
        });
        assert!(results.0.is_poisoned());

        let mut guard = results.locked();
        assert!(guard.entries.is_empty() && guard.used.is_empty());
        assert_eq!((guard.bytes, guard.budget, guard.rooms), (0, room_for(1).budget, 1));
        assert!(!results.0.is_poisoned());
        guard.insert(2, made(2));
        drop(guard);
        drop(room);
        assert_eq!(get(&mut results.0.lock().unwrap(), 2), Some(20));
    }

    /// Many subpaths of a few anchors count for more than one subpath with all the anchors.
    #[test]
    fn the_bytes_of_a_path_count_what_its_subpaths_allocate() {
        let square = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let squares = PathData::new((0..50).flat_map(|i| square(f64::from(i)).subpaths).collect());
        let anchors: Vec<Anchor> = squares.subpaths.iter().flat_map(|sp| sp.anchors.iter().copied()).collect();
        let one = PathData::single(SubPath::new(anchors, true));
        assert_eq!(one.anchor_count(), squares.anchor_count());
        assert!(path_bytes(&one) >= one.anchor_count() * size_of::<Anchor>());
        let subpaths = 50 * (size_of::<SubPath>() + size_of::<Vec<Anchor>>());
        assert!(path_bytes(&squares) >= squares.anchor_count() * size_of::<Anchor>() + subpaths);
    }
}
