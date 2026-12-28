//! The bytes the process asks its allocator for. Only this module of the test has unsafe code: the
//! trait of an allocator is unsafe.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use vectorcraft_doc::Node;

/// The bytes in use, the most in use at once, and all that were asked for in successful requests.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
/// The blocks of [`OBJECT`] bytes asked for in successful requests.
static OBJECTS: AtomicUsize = AtomicUsize::new(0);

/// The size of the block that holds an object of a document: an `Arc` keeps its two counts before it.
const OBJECT: usize = size_of::<(AtomicUsize, AtomicUsize, Node)>();

/// The counts at the start of a read.
pub struct Counts {
    live: usize,
    total: usize,
    objects: usize,
}

impl Counts {
    /// Starts to count: the most in use at once is what is in use now.
    pub fn start() -> Self {
        let live = LIVE.load(Relaxed);
        PEAK.store(live, Relaxed);
        Self { live, total: TOTAL.load(Relaxed), objects: OBJECTS.load(Relaxed) }
    }

    /// About how many objects of documents were made since the start, copies included: the blocks of the
    /// size of one. An object that a list holds is not among them, and another block of that size is.
    pub fn objects(&self) -> usize {
        OBJECTS.load(Relaxed) - self.objects
    }

    /// The most bytes in use at once since the start, less those in use then.
    pub fn peak(&self) -> usize {
        PEAK.load(Relaxed) - self.live
    }

    /// All the bytes asked for in successful requests since the start.
    pub fn total(&self) -> usize {
        TOTAL.load(Relaxed) - self.total
    }
}

struct Counting;

fn counted(p: *mut u8, old: usize, new: usize) -> *mut u8 {
    if !p.is_null() {
        // Change the live count in one step, even when the block shrinks.
        let change = new.wrapping_sub(old);
        let live = LIVE.fetch_add(change, Relaxed).wrapping_add(change);
        PEAK.fetch_max(live, Relaxed);
        TOTAL.fetch_add(new, Relaxed);
        OBJECTS.fetch_add(usize::from(new == OBJECT), Relaxed);
    }
    p
}

// SAFETY: every call is forwarded to the system allocator unchanged, and counting neither
// allocates nor panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller keeps to `GlobalAlloc::alloc`'s contract, which is the system's.
        let block = unsafe { System.alloc(l) };
        counted(block, 0, l.size())
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller keeps to `GlobalAlloc::alloc_zeroed`'s contract, which is the system's.
        let block = unsafe { System.alloc_zeroed(l) };
        counted(block, 0, l.size())
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        // SAFETY: `p` came from the system allocator with the layout `l`: every block here does.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        // SAFETY: `p` came from the system allocator with the layout `l`, and the caller gives a
        // `new` size that `GlobalAlloc::realloc` allows.
        let block = unsafe { System.realloc(p, l, new) };
        counted(block, l.size(), new)
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;
