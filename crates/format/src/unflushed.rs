//! The writes that returned before their folder was flushed.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A write that returned before its folder was flushed: the folder did not answer in time, or could not be
/// flushed. The file is whole, but a power failure or system crash can still bring back the file that it
/// replaced.
#[derive(Clone, Debug, Default)]
pub struct Unflushed(Arc<AtomicBool>);

impl Unflushed {
    /// Whether a flush of the folder that started after the write has worked. That can be the one of a later
    /// write, which waited behind a flush that did not answer. Without such a flush it stays `false` once the
    /// write's own has failed.
    pub fn flushed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// The folder has been flushed since the write.
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    pub(crate) fn mark_flushed(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether another clone can still ask [`Self::flushed`].
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    pub(crate) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
}

thread_local! {
    /// The writes noted for the [`noting_unflushed`] that runs on this thread.
    static NOTED: RefCell<Option<Vec<Unflushed>>> = const { RefCell::new(None) };
}

/// Goes on noting for the [`noting_unflushed`] around one that ends, also by a panic.
struct Around(Option<Vec<Unflushed>>);

impl Drop for Around {
    fn drop(&mut self) {
        NOTED.set(self.0.take());
    }
}

/// Runs `write` and returns, with its result, the writes that it made on this thread and whose folder was
/// not known to be flushed when they returned. Only Unix flushes folders, so elsewhere there are none.
pub fn noting_unflushed<T>(write: impl FnOnce() -> T) -> (T, Vec<Unflushed>) {
    let _around = Around(NOTED.replace(Some(Vec::new())));
    let out = write();
    (out, NOTED.take().unwrap_or_default())
}

/// Notes `write` for the [`noting_unflushed`] that runs on this thread.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn note(write: Unflushed) {
    NOTED.with_borrow_mut(|noted| {
        if let Some(noted) = noted {
            noted.push(write);
        }
    });
}

/// Notes a write after which the folder was not found or could not be opened, so that no flush of it started.
/// It is for the [`Result::inspect_err`] of those steps.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn note_without_flush(_: &std::io::Error) {
    note(Unflushed::default());
}
