use std::sync::{Mutex, MutexGuard, PoisonError};

use vectorcraft_doc::process_setting::{ProcessSetting, SavedSetting, Setter};
pub use vectorcraft_doc::processors::{set_usable_cores, usable_threads};

use super::{RenderContext, vello_cpu};

/// A render context on the calling thread. vello_cpu's `RenderContext::new` defaults to a
/// multithreaded dispatcher, which panics on filter effects (glows, shadows, blur).
pub(crate) fn single_threaded_context(w: u16, h: u16) -> RenderContext {
    RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() })
}

/// Preferred rasterizer thread count set by the app (Preferences → Performance; `None` = automatic).
static THREADS_OVERRIDE: Mutex<ProcessSetting<Option<u16>>> = Mutex::new(ProcessSetting::new(None));

/// [`THREADS_OVERRIDE`], locked.
fn threads_override() -> MutexGuard<'static, ProcessSetting<Option<u16>>> {
    THREADS_OVERRIDE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Override the worker-thread count used by renderers created from now on (`None` = automatic).
pub fn set_default_threads(n: Option<u16>) {
    threads_override().set(n, None);
}

/// [`set_default_threads`] by `setter`, which can take it back ([`take_back_default_threads`]).
pub fn set_default_threads_by(n: Option<u16>, setter: Setter) {
    threads_override().set(n, Some(setter));
}

/// This time, for [`take_back_default_threads`] of the counts that `setter` sets from now on.
pub fn save_default_threads(setter: Setter) -> SavedSetting {
    threads_override().save(setter, |saved| threads_override().close(saved))
}

/// Takes back the counts that the setter of `saved` set since ([`ProcessSetting::take_back`]).
pub fn take_back_default_threads(saved: &SavedSetting) {
    threads_override().take_back(saved);
}

/// The count set last ([`set_default_threads`]) and not taken back (`None` = automatic).
pub fn default_threads_override() -> Option<u16> {
    *threads_override().get()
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
        automatic_threads(usable_threads())
    }
}

/// [`default_threads`] when automatic, for a process that may use `usable` processors.
#[cfg(any(test, not(target_arch = "wasm32")))]
fn automatic_threads(usable: usize) -> u16 {
    match usable {
        0 | 1 => 0,
        n => n.min(usize::from(MAX_THREADS)) as u16,
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Affine;
    use vectorcraft_doc::Document;

    use super::{MAX_THREADS, automatic_threads};
    use crate::{RenderOptions, Renderer};

    /// Automatic gives one worker per logical processor the process may use, hardware threads
    /// included, up to the cap. A process that may run on one processor renders on the calling
    /// thread: with workers, vello_cpu's flush spins on that processor while the workers it waits
    /// for get no time, and a render crawls or stalls.
    #[test]
    fn workers_follow_the_processors_the_process_may_use() {
        assert_eq!(automatic_threads(1), 0);
        assert_eq!(automatic_threads(2), 2);
        assert_eq!(automatic_threads(4), 4);
        assert_eq!(automatic_threads(8), 8);
        assert_eq!(automatic_threads(24), 24);
        assert_eq!(automatic_threads(192), MAX_THREADS);
    }

    /// Only a renderer for pictures rasterizes its small frames on the calling thread, and it still does
    /// after a release. A supersampled frame counts with all its pixels.
    #[test]
    fn small_pictures_are_rasterized_on_the_calling_thread() {
        let doc = Document::new(100.0, 100.0);
        let plain = RenderOptions::default();
        let supersampled = RenderOptions { supersample: true, ..Default::default() };
        let mut r = Renderer::for_pictures();
        r.threads = 2;
        for (w, h, opts, threads) in
            [(64, 32, &plain, 0), (1024, 1024, &plain, 0), (1025, 1024, &plain, 2), (32, 64, &plain, 0), (600, 600, &supersampled, 2)]
        {
            r.render(&doc, w, h, Affine::IDENTITY, opts);
            assert_eq!(r.stats.threads, threads, "{w} × {h}");
        }
        r.release();
        r.render(&doc, 64, 64, Affine::IDENTITY, &plain);
        assert_eq!((r.threads, r.stats.threads), (2, 0));

        let mut r = Renderer::new();
        r.threads = 2;
        r.render(&doc, 64, 64, Affine::IDENTITY, &plain);
        assert_eq!(r.stats.threads, 2);
        // The calling thread draws an object by itself.
        let object = vectorcraft_doc::Node::group(vectorcraft_doc::NodeId(9), vec![]);
        r.render_node(&doc, &std::sync::Arc::new(object), 64, 64, Affine::IDENTITY).unwrap();
        assert_eq!(r.stats.threads, 0);
    }
}
