//! Linux with glibc: how many arenas the allocator may keep. The desktop app and `vectorcraft-cli`
//! (exports, MCP) both install it; the CLI shares this file.
//!
//! glibc gives threads their own arenas, up to eight for each processor, and an arena keeps the free
//! memory at its end, often 33 MiB or more, after its threads have ended. Every multithreaded render
//! starts worker threads, so a session of many documents fills arena after arena. `malloc_trim`
//! returned 18 of 549 MiB and 57 of 851 MiB of that memory.
//!
//! Measured on 2026-12-29 on machines with 4 processors: resident memory after making, editing,
//! exporting and closing 50 documents, two runs each, with about 100 MiB of live heap in every run,
//! and the change in the time `vectorcraft-cli bench` takes for a frame of
//! `examples/still-life.vectorcraft` at 1280×800 with 4 workers, three machines:
//!
//! | Arenas | Resident memory, MiB | Frame time |
//! |---|---|---|
//! | glibc's limit (32) | 985, 1283 | |
//! | 8 | 712, 719 | +1 %, 0 %, +1 % |
//! | 4 | 578, 574 | −1 %, +1 %, −1 % |
//! | 3 | 555, 549 | −1 %, +3 %, +6 % |
//! | 2 | 509, 520 | +7 %, +7 %, +14 % |
//!
//! With a fixed `M_TRIM_THRESHOLD` and `M_MMAP_THRESHOLD` instead, resident memory was 439 to 507 MiB,
//! and drawing and exporting four example files took 20 to 33 % longer.
//!
//! `mallopt` is a C function with no safe binding, hence the scoped `unsafe_code` allowance.
#![allow(unsafe_code)]

use std::ffi::OsString;

/// The fewest and the most arenas [`install`] sets.
const ARENAS: std::ops::RangeInclusive<usize> = 4..=16;

/// Limits the allocator to one arena for each processor the process may run on, within [`ARENAS`].
/// Call it before any thread starts: glibc reads the limit once, when threads have made a few arenas.
pub fn install() {
    if let Some(arenas) = arena_limit(|name| std::env::var_os(name), vectorcraft_render::usable_threads()) {
        // SAFETY: `mallopt` takes two integers and locks the allocator while it stores the value.
        // An allocator that takes the place of glibc's can refuse the limit, and then it keeps its own.
        let _ = unsafe { libc::mallopt(libc::M_ARENA_MAX, arenas) };
    }
}

/// The arena limit for `processors`, or `None` when the environment sets one for glibc.
fn arena_limit(var: impl Fn(&str) -> Option<OsString>, processors: usize) -> Option<libc::c_int> {
    let in_tunables =
        var("GLIBC_TUNABLES").is_some_and(|v| v.to_string_lossy().split(':').any(|tunable| tunable.starts_with("glibc.malloc.arena_max=")));
    if in_tunables || var("MALLOC_ARENA_MAX").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    libc::c_int::try_from(processors.clamp(*ARENAS.start(), *ARENAS.end())).ok()
}

#[cfg(test)]
mod tests {
    use super::{ARENAS, arena_limit, install};
    use std::collections::HashSet;
    use std::sync::RwLock;
    use std::sync::mpsc::channel;

    #[test]
    fn the_arenas_follow_the_processors_unless_the_environment_sets_them() {
        let limit = |processors| arena_limit(|_| None, processors);
        assert_eq!(limit(1), Some(4));
        assert_eq!(limit(12), Some(12));
        assert_eq!(limit(96), Some(16));

        let with = |name: &'static str, value: &'static str| arena_limit(move |asked| (asked == name).then(|| value.into()), 12);
        assert_eq!(with("MALLOC_ARENA_MAX", "2"), None);
        assert_eq!(with("MALLOC_ARENA_MAX", ""), Some(12));
        assert_eq!(with("GLIBC_TUNABLES", "glibc.malloc.check=0:glibc.malloc.arena_max=2"), None);
        assert_eq!(with("GLIBC_TUNABLES", "glibc.malloc.check=0:not_glibc.malloc.arena_max=2"), Some(12));
    }

    /// Set in the copy of the test program that [`threads_share_the_arenas`] starts.
    const COPY: &str = "VECTORCRAFT_TEST_ARENAS";

    /// The number of separate heaps that `threads` live threads allocate from. On the 64-bit systems
    /// the app is built for, glibc aligns each heap of an arena other than the main one to 64 MiB.
    fn heaps_used(threads: usize) -> usize {
        let gate = RwLock::new(());
        std::thread::scope(|scope| {
            // The threads live until this guard is gone, which a failed start drops too.
            let closed = gate.write();
            let (send, addresses) = channel();
            for _ in 0..threads {
                let (send, gate) = (send.clone(), &gate);
                scope.spawn(move || {
                    // A size that no block freed by the thread's start has, so that it comes from the arena.
                    let block = Box::new([0u8; 1000]);
                    let _ = send.send(std::ptr::from_ref(&*block).addr());
                    drop(gate.read());
                });
            }
            let heaps: HashSet<usize> = addresses.iter().take(threads).map(|address| address >> 26).collect();
            drop(closed);
            heaps.len()
        })
    }

    /// A copy of the test program does the work, because glibc keeps the limit it had when other
    /// tests' threads made its first arenas.
    #[test]
    fn threads_share_the_arenas() {
        if std::env::var_os(COPY).is_some() {
            install();
            let used = heaps_used(3 * ARENAS.end());
            let limit = vectorcraft_render::usable_threads().clamp(*ARENAS.start(), *ARENAS.end());
            // The main arena can lie across a 64 MiB boundary.
            assert!((1..=limit + 1).contains(&used), "{used} heaps with a limit of {limit} arenas");
            return;
        }
        let (_, module) = module_path!().split_once("::").expect("a module of the program");
        let name = format!("{module}::threads_share_the_arenas");
        let copy = std::process::Command::new(std::env::current_exe().expect("the test program"))
            .args(["--exact", &name, "--nocapture"])
            .env(COPY, "1")
            .env_remove("MALLOC_ARENA_MAX")
            .env_remove("GLIBC_TUNABLES")
            .output()
            .expect("the copy runs");
        let printed = String::from_utf8_lossy(&copy.stdout);
        assert!(copy.status.success(), "{printed}{}", String::from_utf8_lossy(&copy.stderr));
        assert!(printed.contains("1 passed"), "{printed}");
    }
}
