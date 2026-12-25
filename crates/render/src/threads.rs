use std::sync::{Mutex, PoisonError};

use super::{RenderContext, vello_cpu};

/// A render context on the calling thread. vello_cpu's `RenderContext::new` defaults to a
/// multithreaded dispatcher, which panics on filter effects (glows, shadows, blur).
pub(crate) fn single_threaded_context(w: u16, h: u16) -> RenderContext {
    RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() })
}

/// Preferred rasterizer thread count set by the app (Preferences → Performance; `None` = automatic),
/// and the number of the write that made it.
static THREADS_OVERRIDE: Mutex<(Option<u16>, u64)> = Mutex::new((None, 0));

/// The number of the last [`set_default_threads`].
static THREADS_WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The cores the process may run on, as the app read them from the system; 0 = not known.
static USABLE_CORES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Override the worker-thread count used by renderers created from now on (`None` = automatic) →
/// the number of this write, which [`put_back_default_threads`] takes.
pub fn set_default_threads(n: Option<u16>) -> u64 {
    let mut threads = THREADS_OVERRIDE.lock().unwrap_or_else(PoisonError::into_inner);
    let write = THREADS_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    *threads = (n, write);
    write
}

/// The count in force and the number of the write that made it, for [`put_back_default_threads`].
pub fn saved_default_threads() -> (Option<u16>, u64) {
    *THREADS_OVERRIDE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts the count `saved` back as the write it was ([`saved_default_threads`]), only while the write
/// numbered `write` is the one in force → whether it was; otherwise the count stays.
pub fn put_back_default_threads(saved: (Option<u16>, u64), write: u64) -> bool {
    let mut threads = THREADS_OVERRIDE.lock().unwrap_or_else(PoisonError::into_inner);
    let ours = threads.1 == write;
    if ours {
        *threads = saved;
    }
    ours
}

/// The count [`set_default_threads`] set last (`None` = automatic).
pub fn default_threads_override() -> Option<u16> {
    THREADS_OVERRIDE.lock().unwrap_or_else(PoisonError::into_inner).0
}

/// The number of cores the process may run on, when the app knows a smaller number than
/// `available_parallelism` gives (`None` = not known). On Windows `available_parallelism` counts
/// every processor in the machine, also when the process's affinity mask allows fewer.
pub fn set_usable_cores(n: Option<usize>) {
    USABLE_CORES.store(n.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
}

/// The most rasterizer worker threads a renderer gets from a count the app sets or from the automatic count.
pub const MAX_THREADS: u16 = 64;

/// Rasterizer worker threads: 0 on wasm; otherwise the count the app set, up to [`MAX_THREADS`], or
/// when it set none, [`automatic_default_threads`]: the count `VECTORCRAFT_RENDER_THREADS` holds when
/// it is set (0 when it is not a number), otherwise one per logical processor the process may run on
/// (hardware threads included), up to [`MAX_THREADS`], and none when it may run on a single
/// processor. The pixels don't depend on the count
/// (`pixels_do_not_depend_on_the_thread_count`).
///
/// Measured on 2026-12-17 with `vectorcraft-cli bench` on a 50,000-path page, on an AMD EPYC 9R14
/// host without hardware threads that other jobs were also loading, pinned to 8, 24 and 96
/// processors; each figure is the median of three runs, in ms a frame:
///
/// | Processors | Workers | 2880×1800 | 5760×3600 |
/// |---|---|---|---|
/// | 8 | 7 | 165 | 257 |
/// | 8 | 8 | 184 | 245 |
/// | 24 | 8 | 195 | 313 |
/// | 24 | 24 | 171 | 262 |
/// | 96 | 8 | 177 | 267 |
/// | 96 | 64 | 169 | 293 |
///
/// Single runs of one setting differed by up to 2×, more than these settings differ from each other.
pub fn default_threads() -> u16 {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(n) = default_threads_override() {
        return n.min(MAX_THREADS);
    }
    automatic_default_threads()
}

/// The logical processors the process may run on: `available_parallelism`, limited by the count
/// [`set_usable_cores`] gave; 1 on wasm or when the system does not say.
pub fn usable_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let usable = USABLE_CORES.load(std::sync::atomic::Ordering::Relaxed);
        std::thread::available_parallelism().map_or(1, |n| usable_of(n.get(), usable))
    }
}

/// [`default_threads`] without a count the app set: what it gives when automatic.
pub fn automatic_default_threads() -> u16 {
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if std::env::var_os("VECTORCRAFT_RENDER_THREADS").is_some() {
            return std::env::var("VECTORCRAFT_RENDER_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
        let usable = USABLE_CORES.load(std::sync::atomic::Ordering::Relaxed);
        std::thread::available_parallelism().map(|n| automatic_threads(n.get(), usable)).unwrap_or(0)
    }
}

/// The processors the process may use out of `cpus`, when it may use `usable` of them (0 = all).
#[cfg(any(test, not(target_arch = "wasm32")))]
fn usable_of(cpus: usize, usable: usize) -> usize {
    if usable == 0 { cpus } else { cpus.min(usable) }
}

/// [`default_threads`] when automatic, on `cpus` processors of which the process may use `usable`
/// (0 = all).
#[cfg(any(test, not(target_arch = "wasm32")))]
fn automatic_threads(cpus: usize, usable: usize) -> u16 {
    match usable_of(cpus, usable) {
        0 | 1 => 0,
        n => n.min(usize::from(MAX_THREADS)) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_THREADS, automatic_threads, usable_of};

    /// Automatic gives one worker per logical processor the process may use, hardware threads
    /// included, up to the cap. A process that may run on one processor renders on the calling
    /// thread: with workers, vello_cpu's flush spins on that processor while the workers it waits
    /// for get no time, and a render crawls or stalls.
    #[test]
    fn workers_follow_the_processors_the_process_may_use() {
        assert_eq!(automatic_threads(8, 0), 8);
        assert_eq!(automatic_threads(24, 0), 24);
        assert_eq!(automatic_threads(192, 0), MAX_THREADS);
        assert_eq!(automatic_threads(24, 1), 0);
        assert_eq!(automatic_threads(24, 4), 4);
        assert_eq!(automatic_threads(4, 16), 4);
        assert_eq!(automatic_threads(2, 0), 2);
        assert_eq!(automatic_threads(1, 0), 0);
    }

    /// The usable count limits the system's count only when it is known and smaller.
    #[test]
    fn usable_processors_take_the_smaller_known_count() {
        assert_eq!(usable_of(24, 0), 24);
        assert_eq!(usable_of(24, 6), 6);
        assert_eq!(usable_of(4, 16), 4);
    }
}
