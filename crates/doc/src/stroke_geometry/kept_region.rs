//! The areas that the outlines of strokes paint, kept from the last time they were made, or made ahead on
//! several threads for one command.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use craft_geom::PathData;
use kurbo::{BezPath, PathEl, Point};

use crate::kept_results::{KeptResults, path_bytes};

/// The most bytes that [`REGIONS`] holds of outlines and their areas.
const BUDGET: usize = 64 << 20;

static REGIONS: KeptResults<BezPath, PathData> = KeptResults::new(BUDGET);

thread_local! {
    /// [`regions_made`] of this thread.
    static REGIONS_MADE: Cell<u64> = const { Cell::new(0) };

    /// The areas that [`kept_region`] looks in first on this thread.
    static AHEAD: RefCell<Option<Ahead>> = const { RefCell::new(None) };
}

/// How many areas [`kept_region`] has made on this thread because it did not have them, including those it
/// made again after they were removed to make room, and those that other threads made for it
/// ([`RegionsAhead::count_made`]).
pub fn regions_made() -> u64 {
    REGIONS_MADE.get()
}

/// The area that the stroke outline `outline` paints as one clean path, as [`craft_pathops::stroke_region`]
/// makes it. The latest areas, and those made ahead ([`RegionsAhead`]), are given again without making them
/// again.
#[must_use]
pub fn kept_region(outline: &BezPath) -> PathData {
    let key = key_of(outline);
    match AHEAD.with_borrow(Clone::clone) {
        Some(Ahead { regions, adds }) => regions.region(key, outline, adds),
        None => stored_region(key, outline),
    }
}

/// [`kept_region`] of `outline`, whose hash is `key`, from [`REGIONS`].
fn stored_region(key: u64, outline: &BezPath) -> PathData {
    REGIONS.get_or_make(key, |from| from == outline, || make(outline), || outline.clone())
}

/// An outline and the area it paints, empty until a thread has made the area.
type Slot = Arc<OnceLock<(BezPath, PathData)>>;

/// The areas of stroke outlines that several threads make for one command before it asks for them.
/// They stay until [`RegionsAhead::clear`]. When they are full, more areas go to the store of [`kept_region`]
/// only, which then still has the latest.
#[derive(Debug)]
pub struct RegionsAhead {
    /// The areas by the hash of their outlines.
    slots: Mutex<HashMap<u64, Slot>>,
    /// The bytes that the outlines and areas in `slots` keep allocated.
    bytes: AtomicUsize,
    /// How many bytes make it full.
    budget: usize,
    /// How many areas its threads made that [`RegionsAhead::count_made`] has not counted yet.
    made: AtomicU64,
    /// How many [`RegionAdder`]s there are.
    adders: AtomicUsize,
}

impl RegionsAhead {
    /// The bytes that the store of [`kept_region`] holds.
    pub const BUDGET: usize = BUDGET;

    /// No areas yet. It is full with `budget` bytes of outlines and areas.
    #[must_use]
    pub fn new(budget: usize) -> Arc<Self> {
        Arc::new(Self { slots: Mutex::default(), bytes: AtomicUsize::new(0), budget, made: AtomicU64::new(0), adders: AtomicUsize::new(0) })
    }

    /// Lets one thread add areas ([`RegionAdder::adding`]) until it drops what this returns. To share the
    /// processors from the start, the adders of all threads are made before the first thread adds.
    #[must_use]
    pub fn adder(self: &Arc<Self>) -> RegionAdder {
        self.adders.fetch_add(1, Ordering::Relaxed);
        RegionAdder(self.clone())
    }

    /// Runs `f`, in which [`kept_region`] adds the areas it gives on this thread to these until they are full.
    /// Of several threads that ask for the same area at once, one makes it and the others wait for it.
    fn adding<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
        let before = regions_made();
        let result = Ahead { regions: self.clone(), adds: true }.during(f);
        self.made.fetch_add(regions_made() - before, Ordering::Relaxed);
        result
    }

    /// Runs `f`, in which [`kept_region`] looks for areas in these first on this thread, and adds none.
    pub fn reading<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
        Ahead { regions: self.clone(), adds: false }.during(f)
    }

    /// Whether the areas take all the bytes they may. Each thread that was making one then may have gone past
    /// that by one area.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.bytes.load(Ordering::Relaxed) >= self.budget
    }

    /// Lets go of all areas. No thread may be adding any.
    pub fn clear(&self) {
        self.locked().clear();
        self.bytes.store(0, Ordering::Relaxed);
    }

    /// Counts the areas that other threads made in [`RegionAdder::adding`] as made on this thread
    /// ([`regions_made`]), each once.
    pub fn count_made(&self) {
        REGIONS_MADE.set(REGIONS_MADE.get() + self.made.swap(0, Ordering::Relaxed));
    }

    fn region(&self, key: u64, outline: &BezPath, adds: bool) -> PathData {
        let slot = if adds && !self.is_full() { Some(self.locked().entry(key).or_default().clone()) } else { self.locked().get(&key).cloned() };
        let Some(slot) = slot else { return stored_region(key, outline) };
        let (from, region) = slot.get_or_init(|| {
            let region = stored_region(key, outline);
            self.bytes.fetch_add(bytes_of(outline, &region), Ordering::Relaxed);
            (outline.clone(), region)
        });
        if from == outline { region.clone() } else { stored_region(key, outline) }
    }

    /// The slots. A panic leaves them as they were: an area that could not be made has an empty slot.
    fn locked(&self) -> MutexGuard<'_, HashMap<u64, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One of the threads that add areas to a [`RegionsAhead`]. They share the processors for work that they
/// divide further. When one is dropped, the others get its share.
#[derive(Debug)]
pub struct RegionAdder(Arc<RegionsAhead>);

impl RegionAdder {
    /// Runs `f`, in which [`kept_region`] adds the areas it gives on this thread until they are full. Of
    /// several threads that ask for the same area at once, one makes it and the others wait for it.
    pub fn adding<T>(&self, f: impl FnOnce() -> T) -> T {
        self.0.adding(f)
    }
}

impl Drop for RegionAdder {
    fn drop(&mut self) {
        self.0.adders.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The areas that a thread looks in first.
#[derive(Clone)]
struct Ahead {
    regions: Arc<RegionsAhead>,
    /// Whether this thread adds areas.
    adds: bool,
}

impl Ahead {
    /// Runs `f` with these in effect on this thread. Those in effect before are so again afterward, also
    /// when `f` panics.
    fn during<T>(self, f: impl FnOnce() -> T) -> T {
        struct Restore(Option<Ahead>);
        impl Drop for Restore {
            fn drop(&mut self) {
                AHEAD.set(self.0.take());
            }
        }
        let _restore = Restore(AHEAD.replace(Some(self)));
        f()
    }
}

/// The areas that [`kept_region`] looks in first on one thread, for the threads that work for it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct RegionLookup {
    ahead: Option<Ahead>,
    /// How many areas the other threads made that [`RegionLookup::count_made`] has not counted yet.
    made: AtomicU64,
}

#[cfg(not(target_arch = "wasm32"))]
impl RegionLookup {
    pub(super) fn capture() -> Self {
        Self { ahead: AHEAD.with_borrow(Clone::clone), made: AtomicU64::new(0) }
    }

    /// How many of the `available` threads the thread may use now. Threads that add areas at once share
    /// them, so the number grows when one of them ends.
    pub(super) fn threads(&self, available: usize) -> usize {
        match &self.ahead {
            Some(Ahead { regions, adds: true }) => (available / regions.adders.load(Ordering::Relaxed).max(1)).max(1),
            _ => available,
        }
    }

    /// Runs `f` on another thread with the same areas to look in. The areas that it makes are counted.
    pub(super) fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        if let Some(Ahead { regions, adds: true }) = &self.ahead {
            return regions.adding(f);
        }
        let before = regions_made();
        let result = match &self.ahead {
            Some(ahead) => ahead.clone().during(f),
            None => f(),
        };
        self.made.fetch_add(regions_made() - before, Ordering::Relaxed);
        result
    }

    /// Counts the areas that other threads made in [`RegionLookup::run`] as made on this thread
    /// ([`regions_made`]). [`RegionsAhead::count_made`] counts those of a thread that adds areas.
    pub(super) fn count_made(&self) {
        REGIONS_MADE.set(REGIONS_MADE.get() + self.made.swap(0, Ordering::Relaxed));
    }
}

/// The area of `outline`, and the bytes that copies of both take.
fn make(outline: &BezPath) -> (PathData, usize) {
    REGIONS_MADE.set(REGIONS_MADE.get() + 1);
    let region = craft_pathops::stroke_region(std::slice::from_ref(outline));
    let bytes = bytes_of(outline, &region);
    (region, bytes)
}

/// The bytes that copies of `outline` and its area `region` keep allocated.
fn bytes_of(outline: &BezPath, region: &PathData) -> usize {
    size_of_val(outline.elements()) + path_bytes(region)
}

/// A hash of `outline`.
fn key_of(outline: &BezPath) -> u64 {
    let mut hash = DefaultHasher::new();
    for el in outline.elements() {
        let (kind, points): (u8, [Point; 3]) = match *el {
            PathEl::MoveTo(p) => (0, [p; 3]),
            PathEl::LineTo(p) => (1, [p; 3]),
            PathEl::QuadTo(a, p) => (2, [a, p, p]),
            PathEl::CurveTo(a, b, p) => (3, [a, b, p]),
            PathEl::ClosePath => (4, [Point::ZERO; 3]),
        };
        kind.hash(&mut hash);
        points.map(|p| (p.x.to_bits(), p.y.to_bits())).hash(&mut hash);
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two bars that cross.
    const CROSS: &str = "M0 10H40V14H0ZM18 0H22V30H18Z";

    fn outline(d: &str) -> BezPath {
        BezPath::from_svg(d).unwrap()
    }

    /// The area of `d`, and how many areas were made for it.
    fn region(d: &str) -> (PathData, u64) {
        let before = regions_made();
        let region = kept_region(&outline(d));
        (region, regions_made() - before)
    }

    #[test]
    fn an_outline_is_cleaned_up_once() {
        let (first, made) = region(CROSS);
        assert_eq!(made, 1);
        assert_eq!(first, craft_pathops::stroke_region(&[outline(CROSS)]));
        assert_eq!(first.subpaths.len(), 1, "the bars are one area");
        assert_eq!(region(CROSS), (first.clone(), 0));
        let (moved, made) = region("M1 10H41V14H1ZM19 0H23V30H19Z");
        assert_eq!(made, 1);
        assert_ne!(moved, first);
        assert_eq!(region(CROSS), (first, 0));
    }

    /// An area that is empty, as that of an outline too complex to unite, is kept as well.
    #[test]
    fn an_empty_area_is_made_once() {
        let line = "M0 0L10 0Z";
        assert_eq!(region(line), (PathData::default(), 1));
        assert_eq!(region(line), (PathData::default(), 0));
    }

    /// Threads that ask for the same area at once make it once. A thread that reads it afterward makes
    /// nothing.
    #[test]
    fn an_area_made_ahead_is_made_once() {
        let (ahead, before) = (RegionsAhead::new(usize::MAX), regions_made());
        let shape = outline("M0 10H41V14H0ZM18 0H22V30H18Z");
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    ahead.adder().adding(|| {
                        barrier.wait();
                        kept_region(&shape)
                    })
                });
            }
        });
        ahead.count_made();
        assert_eq!(regions_made() - before, 1);
        ahead.count_made();
        assert_eq!(regions_made() - before, 1, "counted once");
        let expected = craft_pathops::stroke_region(std::slice::from_ref(&shape));
        assert_eq!(expected.subpaths.len(), 1);
        // Another area takes its place in the store.
        stored_region(key_of(&shape), &outline("M0 10H46V14H0ZM18 0H22V30H18Z"));
        assert_eq!(regions_made() - before, 2);
        assert_eq!(ahead.reading(|| kept_region(&shape)), expected);
        assert_eq!(regions_made() - before, 2);
        assert_eq!(kept_region(&shape), expected);
        assert_eq!(regions_made() - before, 3, "the store let go of it");
    }

    #[test]
    fn united_keeps_each_piece_made_ahead() {
        use super::super::outline::united;

        let ahead = RegionsAhead::new(usize::MAX);
        let pieces = ["M8012 9023h6v8h-6Z", "M8051 9047h9v5h-9Z", "M8093 9084h4v7h-4Z", "M8136 9127h5v6h-5Z"].map(outline);
        let replacement = outline("M8181 9166h7v5h-7Z");
        let before = regions_made();
        let made = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let region = ahead.adder().adding(|| united(pieces.to_vec())).unwrap();
                    // Each replacement takes the place of a piece in the shared store.
                    for piece in &pieces {
                        stored_region(key_of(piece), &replacement);
                    }
                    region
                })
                .join()
                .unwrap()
        });
        ahead.count_made();
        assert_eq!(regions_made() - before, pieces.len() as u64);
        assert_eq!(ahead.locked().len(), pieces.len());
        assert_eq!(ahead.reading(|| united(pieces.to_vec())).unwrap(), made);
        ahead.count_made();
        // Reading from the areas made ahead leaves the replacements in the shared store.
        for piece in &pieces {
            stored_region(key_of(piece), &replacement);
        }
        assert_eq!(regions_made() - before, pieces.len() as u64);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn adding_threads_share_the_available_threads() {
        let ahead = RegionsAhead::new(usize::MAX);
        let mut adders: Vec<RegionAdder> = (0..3).map(|_| ahead.adder()).collect();
        let share = |adder: &RegionAdder, available| adder.adding(|| RegionLookup::capture().threads(available));
        assert_eq!([share(&adders[0], 8), share(&adders[0], 2)], [2, 1]);
        assert_eq!(ahead.reading(|| RegionLookup::capture().threads(8)), 8);
        assert_eq!(RegionLookup::capture().threads(8), 8);
        adders.pop();
        assert_eq!(share(&adders[0], 8), 4, "one thread ended");
        adders.pop();
        assert_eq!(share(&adders[0], 8), 8, "one thread is left");
    }

    /// A thread that adds areas starts on a list of work alone, because another one adds too. When the other
    /// ends, the rest of the list is worked on by two threads: its last two items wait for each other.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn work_in_progress_takes_the_processors_that_another_thread_leaves() {
        use super::super::outline::each_shared;
        use std::sync::Condvar;
        use std::time::Duration;

        let ahead = RegionsAhead::new(usize::MAX);
        let (adder, other) = (ahead.adder(), Mutex::new(Some(ahead.adder())));
        let (arrived, signal) = (Mutex::new(0), Condvar::new());
        let meet = || {
            let mut count = arrived.lock().unwrap();
            *count += 1;
            signal.notify_all();
            !signal.wait_timeout_while(count, Duration::from_secs(60), |count| *count < 2).unwrap().1.timed_out()
        };
        let work = |item: &usize| {
            if *item == 0 {
                drop(other.lock().unwrap().take());
                return Ok((0, true));
            }
            Ok((*item, meet()))
        };
        let done = adder.adding(|| {
            let lookup = RegionLookup::capture();
            assert_eq!(lookup.threads(2), 1);
            each_shared(&[0, 1, 2], &work, &lookup, || lookup.threads(2))
        });
        assert_eq!(done, Ok(vec![(0, true), (1, true), (2, true)]));
    }

    /// A panic while an item is made fails the list with the error for a stroke that is too complex, also when the
    /// thread that asks for the list makes the item itself.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_panic_in_one_item_fails_the_list() {
        use super::super::outline::{TooComplex, each_shared};

        let lookup = RegionLookup::capture();
        let work = |item: &usize| if *item == 3 { panic!("stop") } else { Ok(*item) };
        for threads in [1, 4] {
            assert_eq!(each_shared(&[0, 1, 2, 3, 4, 5], &work, &lookup, || threads), Err(TooComplex), "{threads} threads");
            assert_eq!(each_shared(&[0, 1, 2], &work, &lookup, || threads), Ok(vec![0, 1, 2]), "{threads} threads");
        }
    }

    /// The areas stay until they are cleared, and none is added once they are full. A thread that only reads
    /// adds none.
    #[test]
    fn areas_made_ahead_stay_until_cleared() {
        let ahead = RegionsAhead::new(1);
        let shapes = ["M0 10H42V14H0ZM18 0H22V30H18Z", "M0 10H43V14H0ZM18 0H22V30H18Z"].map(outline);
        assert_eq!(ahead.reading(|| kept_region(&shapes[0])), kept_region(&shapes[0]));
        assert!(ahead.locked().is_empty() && !ahead.is_full());
        ahead.adder().adding(|| shapes.iter().for_each(|shape| assert!(!kept_region(shape).is_empty())));
        assert_eq!(ahead.locked().keys().copied().collect::<Vec<_>>(), [key_of(&shapes[0])]);
        assert!(ahead.is_full());
        ahead.clear();
        assert!(ahead.locked().is_empty() && !ahead.is_full());
    }

    /// Two outlines with the same hash keep their own areas.
    #[test]
    fn outlines_with_the_same_hash_get_their_own_areas() {
        let ahead = RegionsAhead::new(usize::MAX);
        let [one, other] = ["M0 10H44V14H0ZM18 0H22V30H18Z", "M0 10H45V14H0ZM18 0H22V30H18Z"].map(outline);
        let areas = [&one, &other, &one].map(|shape| ahead.region(7, shape, true));
        assert_eq!(areas, [&one, &other, &one].map(|shape| craft_pathops::stroke_region(std::slice::from_ref(shape))));
    }

    /// A panic in the work takes the areas out of effect.
    #[test]
    fn a_panic_ends_the_use_of_areas_made_ahead() {
        let ahead = RegionsAhead::new(usize::MAX);
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ahead.adder().adding::<()>(|| panic!("stop"))));
        assert!(stopped.is_err());
        assert_eq!(ahead.adders.load(Ordering::Relaxed), 0, "the thread no longer has a share");
        assert!(AHEAD.with_borrow(Option::is_none));
    }

    /// Every coordinate, and what joins the points, is in the hash.
    #[test]
    fn the_hash_tells_outlines_apart() {
        let curve = "M0 0C1 2 3 4 5 6Z";
        let others = ["M1 0C1 2 3 4 5 6Z", "M0 0C2 2 3 4 5 6Z", "M0 0C1 2 3 5 5 6Z", "M0 0C1 2 3 4 5 7Z", "M0 0C1 2 3 4 5 6", "M0 0L1 2L3 4L5 6Z"];
        for other in others {
            assert_ne!(key_of(&outline(other)), key_of(&outline(curve)), "{other}");
        }
        assert_ne!(key_of(&outline("M0 0L1 2Z")), key_of(&outline("M0 0M1 2Z")));
        assert_eq!(key_of(&outline(curve)), key_of(&outline(curve)));
    }
}
