//! The time and memory a file reader takes grow in proportion to the file.
//!
//! `cases.rs` lists files made of repeated parts for the readers. `cargo xtask reader-growth`
//! (`xtask/src/reader_growth.rs`) reads each of them at several sizes in release mode, with the
//! ignored test `row` in a process of its own for each read, and compares the times and the memory.
//!
//! A time says nothing in a test run beside others, so the test here compares only what doesn't
//! depend on the machine: the bytes each reader allocates for a file and for one four times as
//! large.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// A counting allocator forwards to the system one.
#![allow(unsafe_code)]

#[path = "../support/affinity_docs.rs"]
mod affinity_docs;
mod cases;
mod files;
#[path = "../../../affinity/tests/support/text_fixture.rs"]
mod text_fixture;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cases::{CASES, Case, Output};
use serde_json::json;

/// The bytes in use, the most in use at once, and all that were ever asked for.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

struct Counting;

fn grew(n: usize) {
    PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
    TOTAL.fetch_add(n, Relaxed);
}

// SAFETY: every call is forwarded to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        LIVE.fetch_sub(l.size(), Relaxed);
        grew(new);
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The time the process has spent on the processor, all its threads together. Other programs that
/// keep the machine busy hardly change it, unlike the time on the clock.
#[cfg(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64"))]
fn processor_time() -> Duration {
    #[repr(C)]
    struct Timespec {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
    }
    const CLOCK_PROCESS_CPUTIME_ID: i32 = if cfg!(target_os = "macos") { 12 } else { 2 };
    let mut t = Timespec { seconds: 0, nanoseconds: 0 };
    // SAFETY: the call writes one `timespec`, which is two 64-bit numbers on these systems.
    let failed = unsafe { clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &raw mut t) };
    assert_eq!(failed, 0, "the process has a clock");
    Duration::new(t.seconds as u64, t.nanoseconds as u32)
}

/// The time on the clock, where the process's own isn't asked for.
#[cfg(not(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64")))]
fn processor_time() -> Duration {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed()
}

/// The counts are the process's: one test measures at a time.
static MEASURING: Mutex<()> = Mutex::new(());

/// Waits until no other test measures. One that failed before doesn't fail this one too.
fn measuring() -> MutexGuard<'static, ()> {
    MEASURING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one read took.
struct Read<T = Output> {
    output: Result<T, String>,
    file_bytes: usize,
    /// The time on the processor ([`processor_time`]).
    ms: f64,
    /// The most bytes held at once, less those held before the read (the file's own among them).
    peak: usize,
    /// All the bytes asked for.
    total: usize,
}

/// Runs `read` of a file of `file_bytes`.
fn measure<T>(file_bytes: usize, read: impl FnOnce() -> Result<T, String>) -> Read<T> {
    let (live, total) = (LIVE.load(Relaxed), TOTAL.load(Relaxed));
    PEAK.store(live, Relaxed);
    let start = processor_time();
    let output = read();
    let ms = (processor_time() - start).as_secs_f64() * 1000.0;
    Read { output, file_bytes, ms, peak: PEAK.load(Relaxed) - live, total: TOTAL.load(Relaxed) - total }
}

/// Reads the file of `case` with `parts` parts.
fn read(case: &Case, parts: usize) -> Read {
    let bytes = (case.file)(parts);
    measure(bytes.len(), case.reader.prepare(bytes))
}

/// Uses only the fonts the program holds, so a machine's own fonts change nothing, and reads DWG
/// files in this process, whose memory is counted.
fn set_up() {
    vectorcraft_text::FontDb::global().set_system_fallback(false);
    vectorcraft_engine::dwg::allow_in_process();
}

#[test]
#[ignore = "cargo xtask reader-growth runs it for the list of cases and once for each read"]
fn row() {
    // test-lint: allow env-gate-unset cargo xtask reader-growth sets it for each read it starts
    let Ok(name) = std::env::var("VECTORCRAFT_READER_GROWTH_CASE") else {
        let cases = CASES.iter().map(|c| json!({"name": c.name, "start": c.start, "most": c.most, "memory": c.memory, "limit": c.limit}));
        println!("reader-growth-row {}", cases.collect::<serde_json::Value>());
        return;
    };
    // test-lint: allow env-gate-unset cargo xtask reader-growth sets it for each read it starts
    let parts = std::env::var("VECTORCRAFT_READER_GROWTH_PARTS").unwrap().parse().unwrap();
    let case = CASES.iter().find(|c| c.name == name).unwrap();
    set_up();
    // What the process makes once (tables, fonts, the thread pool) isn't part of a read. No size
    // compared has two parts, so nothing kept from this file serves the next one.
    drop(read(case, 2));
    let r = read(case, parts);
    let line = json!({"ms": r.ms, "bytes": r.file_bytes, "peak": r.peak, "total": r.total, "error": r.output.err()});
    println!("reader-growth-row {line}");
}

/// How many times as large `large` is as `small`, each less `once`: what a file of one part takes.
fn growth(once: usize, small: usize, large: usize) -> f64 {
    large.saturating_sub(once) as f64 / small.saturating_sub(once).max(1) as f64
}

/// Reads `case` at its smallest size and at four times that: why it fails, if it does. The larger
/// file must give more, or its parts weren't read, may ask for at most 8 times the bytes (in
/// proportion is 4, a square 16), and may hold at once what the case allows.
fn problem(case: &Case) -> Option<String> {
    // What the process makes once isn't part of a read.
    drop(read(case, 2));
    let (one, small, large) = (read(case, 1), read(case, case.start), read(case, case.start * 4));
    let (less, more) = match (&small.output, &large.output) {
        (Ok(a), Ok(b)) => (a.size(), b.size()),
        (Err(e), _) | (_, Err(e)) => return Some(format!("not read: {e}")),
    };
    if more <= less {
        return Some(format!("the smaller file gave {less} bytes and the larger one {more}"));
    }
    let total = growth(one.total, small.total, large.total);
    let held = large.peak.saturating_sub(one.peak) as f64 / large.file_bytes as f64;
    (total > 8.0 || held > case.memory as f64)
        .then(|| format!("four times the file asked for {total:.1} times the memory; {held:.1} bytes were held for each byte of the file"))
}

#[test]
fn readers_allocate_in_proportion_to_the_file() {
    let _one = measuring();
    set_up();
    let failed: Vec<String> = CASES.iter().filter_map(|c| problem(c).map(|why| format!("{}: {why}", c.name))).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The counts show a reader that copies all it has read for each part.
#[test]
fn copying_what_was_read_for_each_part_shows_as_a_square() {
    let _one = measuring();
    let copying = |parts: usize| {
        let r = measure(parts, || {
            let copied = (0..parts).fold(Vec::new(), |held, i| [&held[..], &[i as u8; 16]].concat());
            Ok(copied)
        });
        r.total
    };
    let grew = growth(0, copying(500), copying(2000));
    assert!(grew > 15.0, "{grew}");
}
