//! How many logical processors the process may run on.

use std::sync::atomic::{AtomicUsize, Ordering};

/// The cores the process may run on, as the app read them from the system; 0 = not known.
static USABLE_CORES: AtomicUsize = AtomicUsize::new(0);

/// The number of cores the process may run on, when the app knows a smaller number than
/// `available_parallelism` gives (`None` = not known). On Windows `available_parallelism` counts
/// every processor in the machine, also when the process's affinity mask allows fewer.
pub fn set_usable_cores(n: Option<usize>) {
    USABLE_CORES.store(n.unwrap_or(0), Ordering::Relaxed);
}

/// The logical processors the process may run on: `available_parallelism`, limited by the count
/// [`set_usable_cores`] gave; 1 on wasm or when the system does not say.
#[must_use]
pub fn usable_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let usable = USABLE_CORES.load(Ordering::Relaxed);
        std::thread::available_parallelism().map_or(1, |n| usable_of(n.get(), usable))
    }
}

/// The processors the process may use out of `cpus`, when it may use `usable` of them (0 = all).
#[cfg(any(test, not(target_arch = "wasm32")))]
fn usable_of(cpus: usize, usable: usize) -> usize {
    if usable == 0 { cpus } else { cpus.min(usable) }
}

#[cfg(test)]
mod tests {
    use super::usable_of;

    /// The usable count limits the system's count only when it is known and smaller.
    #[test]
    fn usable_processors_take_the_smaller_known_count() {
        assert_eq!(usable_of(24, 0), 24);
        assert_eq!(usable_of(24, 6), 6);
        assert_eq!(usable_of(24, 1), 1);
        assert_eq!(usable_of(4, 16), 4);
    }
}
