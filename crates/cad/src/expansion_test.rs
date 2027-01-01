use std::cell::Cell;

thread_local! {
    static USED: Cell<u64> = const { Cell::new(0) };
    /// The objects of brush art past the nesting limit that exports on this thread looked at.
    static LOOKED_AT: Cell<usize> = const { Cell::new(0) };
}

/// Count one more object of brush art looked at for symbols.
pub(crate) fn look_at() {
    LOOKED_AT.set(LOOKED_AT.get() + 1);
}

/// How many objects of brush art `action` looks at for symbols, with what it gives.
pub(crate) fn counting_looked_at<T>(action: impl FnOnce() -> T) -> (usize, T) {
    let before = LOOKED_AT.get();
    let out = action();
    (LOOKED_AT.get() - before, out)
}

pub(crate) fn initial_used() -> u64 {
    USED.with(Cell::get)
}

pub(crate) fn with_used<T>(used: u64, action: impl FnOnce() -> T) -> T {
    struct Reset<'a>(&'a Cell<u64>, u64);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    USED.with(|value| {
        let _reset = Reset(value, value.replace(used));
        action()
    })
}
