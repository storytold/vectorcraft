//! How much work this thread's panel lookups did: the names each index build added and each lookup.

use std::cell::Cell;

thread_local! {
    /// Names looked up, and names added by index builds.
    static LOOKUPS: Cell<usize> = const { Cell::new(0) };
    /// Index builds.
    static BUILDS: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn looked_up(n: usize) {
    LOOKUPS.with(|c| c.set(c.get() + n));
}

pub(super) fn built(names: usize) {
    BUILDS.with(|c| c.set(c.get() + 1));
    looked_up(names);
}

/// The lookups and the index builds since the last call, which starts the counts again.
pub fn take() -> (usize, usize) {
    (LOOKUPS.with(|c| c.replace(0)), BUILDS.with(|c| c.replace(0)))
}
