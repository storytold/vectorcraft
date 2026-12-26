//! The bytes the process asks its allocator for. Only this module of the test has unsafe code: the
//! trait of an allocator is unsafe.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The bytes in use, the most in use at once, and all that were ever asked for.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

/// The counts at the start of a read.
pub struct Counts {
    live: usize,
    total: usize,
}

impl Counts {
    /// Starts to count: the most in use at once is what is in use now.
    pub fn start() -> Self {
        let live = LIVE.load(Relaxed);
        PEAK.store(live, Relaxed);
        Self { live, total: TOTAL.load(Relaxed) }
    }

    /// The most bytes in use at once since the start, less those in use then.
    pub fn peak(&self) -> usize {
        PEAK.load(Relaxed) - self.live
    }

    /// All the bytes asked for since the start.
    pub fn total(&self) -> usize {
        TOTAL.load(Relaxed) - self.total
    }
}

struct Counting;

fn grew(n: usize) {
    PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
    TOTAL.fetch_add(n, Relaxed);
}

// SAFETY: every call is forwarded to the system allocator unchanged, and counting neither
// allocates nor panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        // SAFETY: the caller keeps to `GlobalAlloc::alloc`'s contract, which is the system's.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        // SAFETY: the caller keeps to `GlobalAlloc::alloc_zeroed`'s contract, which is the system's.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        // SAFETY: `p` came from the system allocator with the layout `l`: every block here does.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        LIVE.fetch_sub(l.size(), Relaxed);
        grew(new);
        // SAFETY: `p` came from the system allocator with the layout `l`, and the caller gives a
        // `new` size that `GlobalAlloc::realloc` allows.
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;
