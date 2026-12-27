//! Tests lower limits for their thread and read what the import counted on it. The program runs on
//! a thread of its own ([`super::run_program`]): the limits go there, and the counts come back.

use super::data::{MEASURED, SPLIT, max_data, with_data_limit};
use super::graphics::TILINGS_COMPARED;
use super::interp::{max_live, max_ops, with_live_limit, with_ops_limit};
use super::obj::ARRAYS_LEFT;

thread_local! {
    /// How many times what a program drew was made into a document ([`super::finish`]) on this thread.
    pub(super) static FINISHED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The limits in force on a thread.
pub(super) struct Limits {
    data: usize,
    live: usize,
    ops: u64,
}

impl Limits {
    /// The limits of this thread.
    pub fn here() -> Self {
        Self { data: max_data(), live: max_live(), ops: max_ops() }
    }

    /// Run `f` within these limits, and give what it counted too. Counting starts at zero, so the
    /// counts are `f`'s own also when it runs on the thread that counted before.
    pub fn count<T>(&self, f: impl FnOnce() -> T) -> (T, Counts) {
        let before = Counts::take();
        let done = with_ops_limit(self.ops, || with_live_limit(self.live, || with_data_limit(self.data, f)));
        let counts = Counts::take();
        before.add();
        (done, counts)
    }
}

/// What a thread counted.
pub(super) struct Counts {
    measured: u64,
    split: Option<(usize, usize)>,
    tilings: u64,
    arrays_left: usize,
    finished: u64,
}

impl Counts {
    /// The counts of this thread, which start again.
    fn take() -> Self {
        Self {
            measured: MEASURED.take(),
            split: SPLIT.take(),
            tilings: TILINGS_COMPARED.take(),
            arrays_left: ARRAYS_LEFT.take(),
            finished: FINISHED.take(),
        }
    }

    /// Add these to the counts of this thread. The last split and the arrays left are the latest.
    pub fn add(self) {
        MEASURED.set(MEASURED.get() + self.measured);
        TILINGS_COMPARED.set(TILINGS_COMPARED.get() + self.tilings);
        FINISHED.set(FINISHED.get() + self.finished);
        if self.split.is_some() {
            SPLIT.set(self.split);
        }
        ARRAYS_LEFT.set(self.arrays_left);
    }
}
