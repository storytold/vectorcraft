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
    /// Whether results stay while a [`Room`] is held, and one that does not fit beside them is not kept.
    keep_existing_with_room: bool,
}

impl<F, R> Kept<F, R> {
    const fn new(budget: usize) -> Self {
        Self { entries: BTreeMap::new(), used: BTreeMap::new(), bytes: 0, clock: 0, budget, rooms: 0, keep_existing_with_room: false }
    }

    /// The most bytes kept now.
    fn limit(&self) -> usize {
        if self.rooms > 0 { self.budget * ROOM } else { self.budget }
    }

    /// Whether a result that takes `bytes` with what it was made from can be kept.
    fn takes(&self, key: u64, bytes: usize) -> bool {
        let occupied =
            if self.keep_existing_with_room && self.rooms > 0 { self.bytes - self.entries.get(&key).map_or(0, |entry| entry.bytes) } else { 0 };
        size_of::<Entry<F, R>>().saturating_add(bytes) <= self.limit().saturating_sub(occupied)
    }

    fn insert(&mut self, key: u64, Made { from, result, bytes }: Made<F, R>) {
        if !self.takes(key, bytes) {
            return;
        }
        let bytes = size_of::<Entry<F, R>>() + bytes;
        self.remove(key);
        self.shrink_to(self.limit() - bytes);
        self.clock += 1;
        self.used.insert(self.clock, key);
        self.entries.insert(key, Entry { from, result, bytes, stamp: self.clock });
        self.bytes += bytes;
    }

    /// Removes the results used least recently until the others take at most `most` bytes.
    fn shrink_to(&mut self, most: usize) {
        while self.bytes > most
            && let Some((_, &oldest)) = self.used.first_key_value()
        {
            self.remove(oldest);
        }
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

/// Results that all threads share, up to a number of bytes.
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
    /// Keeps up to `budget` bytes of results. Those used least recently make room for new ones.
    #[must_use]
    pub const fn new(budget: usize) -> Self {
        Self(Mutex::new(Kept::new(budget)))
    }

    /// Keeps results as [`Self::new`] does, for work that asks for the same ones in the same order several
    /// times: while a [`Room`] is held, the results in it stay, and one that does not fit beside them is not
    /// kept. One under the same hash still takes the place of the one before it.
    #[must_use]
    pub const fn new_preserving_entries_with_room(budget: usize) -> Self {
        let mut kept = Kept::new(budget);
        kept.keep_existing_with_room = true;
        Self(Mutex::new(kept))
    }

    /// Room for more results until what this gives is dropped.
    #[must_use]
    pub fn room(&self) -> Room<'_, F, R> {
        self.locked().rooms += 1;
        Room(self)
    }

    /// Removes the results over the size that can be kept now, those used least recently first.
    pub fn trim(&self) {
        let mut kept = self.locked();
        let limit = kept.limit();
        kept.shrink_to(limit);
    }

    /// The results, emptied first when a panic stopped a change to them: their indexes and byte count may
    /// not agree then.
    fn locked(&self) -> MutexGuard<'_, Kept<F, R>> {
        self.0.lock().unwrap_or_else(|poisoned| {
            let mut guard = poisoned.into_inner();
            *guard = Kept { rooms: guard.rooms, keep_existing_with_room: guard.keep_existing_with_room, ..Kept::new(guard.budget) };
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
        let takes = self.locked().takes(key, bytes);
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
    fn held_room_preserves_the_results_that_fit_across_rounds() {
        let results = KeptResults::new_preserving_entries_with_room(room_for(2).budget);
        let room = results.room();
        let ask = |key, from: u32| {
            let mut makes = 0;
            let mut copies = 0;
            let result = results.get_or_make(
                key,
                |f| *f == from,
                || {
                    makes += 1;
                    (from * 10, BYTES)
                },
                || {
                    copies += 1;
                    from
                },
            );
            assert_eq!(result, from * 10);
            (makes, copies)
        };
        // There is room for eight.
        let round = || [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|from| ask(u64::from(from), from));
        let (mut first, mut later) = ([(1, 1); 9], [(0, 0); 9]);
        (first[8], later[8]) = ((1, 0), (1, 0));
        assert_eq!(round(), first);
        assert_eq!(round(), later);
        assert_eq!(round(), later);

        assert_eq!(ask(0, 10), (1, 1));
        assert_eq!(ask(0, 10), (0, 0));
        drop(room);
        assert_eq!(ask(9, 9), (1, 1));
        let mut kept = results.locked();
        assert_eq!(kept.get(0, |f| *f == 10), Some(100));
        assert_eq!([7, 9].map(|from| get(&mut kept, from)), [None, Some(90)]);
    }

    #[test]
    fn a_trim_removes_the_results_that_only_fit_in_held_room() {
        let results = KeptResults::new(room_for(2).budget);
        let room = results.room();
        for from in [1, 2, 3, 4] {
            results.locked().insert(from.into(), made(from));
        }
        results.trim();
        assert_eq!(results.locked().used.len(), 4);
        drop(room);
        results.trim();
        let mut kept = results.locked();
        assert_eq!((kept.bytes, kept.used.len()), (kept.budget, 2));
        assert_eq!([1, 2, 3, 4].map(|from| get(&mut kept, from)), [None, None, Some(30), Some(40)]);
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
        assert_eq!([BYTES + 1, usize::MAX].map(ask), [(10, 0), (10, 0)]);
        assert!(results.locked().entries.is_empty());
        assert_eq!(ask(BYTES), (10, 1));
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

    #[test]
    fn a_poisoned_lock_preserves_the_held_room_rule() {
        let results = KeptResults::new_preserving_entries_with_room(room_for(1).budget);
        let _room = results.room();
        let panicked = std::panic::catch_unwind(|| {
            let _guard = results.0.lock().unwrap();
            panic!("stopped while changing the results");
        });
        assert!(panicked.is_err());
        assert!(results.0.is_poisoned());

        let mut kept = results.locked();
        for from in 0..=ROOM as u32 {
            kept.insert(from.into(), made(from));
        }
        assert_eq!(get(&mut kept, 0), Some(0));
        assert_eq!(get(&mut kept, ROOM as u32), None);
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
