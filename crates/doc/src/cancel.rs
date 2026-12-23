//! Cooperative cancellation and progress for long-running work (exports, flattening, baking).
//!
//! A host that wants to be able to stop a call (the MCP server, on `notifications/cancelled`)
//! runs it inside [`scope`] with a [`CancelToken`]. Code deep below, which has no handle on the
//! host, calls [`check`] (or [`is_cancelled`] where it can't return an error) at points where
//! stopping is safe, and returns [`Cancelled`] up through the same `Result`s it already has. The
//! scope ties the token to its work, including work handed off by [`crate::depth::with_deep_stack`].
//! Concurrent sessions and tests have independent scopes.
//!
//! Callers discard unfinished work when they observe cancellation. A batch may have already
//! committed some items at earlier checkpoints.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A flag one thread raises and another polls. Cloning shares the flag.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask for the work holding this token to stop.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The error of work that stopped because it was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Receives progress: `(done, total, what is being done)`. `total` is 0 when it isn't known.
pub type ProgressSink = Rc<dyn Fn(u64, u64, &str)>;

enum Progress {
    Counted { done: u64, total: u64 },
    Step,
}

type ReportSink = Rc<dyn Fn(Progress, &str)>;

struct Scope {
    token: CancelToken,
    sink: Option<ReportSink>,
}

thread_local! {
    static CURRENT: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Puts the previous scope back, also when the work inside unwinds.
struct Restore(Option<Scope>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        // `try_with`: during thread teardown the slot may be gone; nothing to restore then.
        let _ = CURRENT.try_with(|c| *c.borrow_mut() = previous);
    }
}

/// Run `f` with `token` (and an optional progress `sink`) in effect on this thread.
pub fn scope<T>(token: &CancelToken, sink: Option<ProgressSink>, f: impl FnOnce() -> T) -> T {
    let sink = sink.map(|sink| -> ReportSink {
        // Apply the count here so relayed reports share the same count as local reports.
        let counts = Cell::new((0_u64, 0_u64));
        Rc::new(move |progress, what| {
            let (previous, offset) = counts.get();
            let (done, total) = match progress {
                Progress::Counted { done, total } => {
                    let done = offset.saturating_add(done);
                    let total = if total == 0 { 0 } else { offset.saturating_add(total) };
                    counts.set((previous.max(done), offset));
                    (done, total)
                }
                Progress::Step => {
                    let done = previous.saturating_add(1);
                    counts.set((done, done));
                    (done, 0)
                }
            };
            sink(done, total, what);
        })
    });
    report_scope(token, sink, f)
}

fn report_scope<T>(token: &CancelToken, sink: Option<ReportSink>, f: impl FnOnce() -> T) -> T {
    let previous = CURRENT.with(|c| c.borrow_mut().replace(Scope { token: token.clone(), sink }));
    let _restore = Restore(previous);
    f()
}

/// The token of the [`scope`] in effect on this thread, for other threads that do part of its work:
/// each runs its part in a [`scope`] of its own with it.
pub fn current() -> Option<CancelToken> {
    CURRENT.with(|c| c.borrow().as_ref().map(|s| s.token.clone()))
}

/// What [`scope`] has in effect on this thread, to carry to another thread that does part of the
/// work ([`crate::depth::with_deep_stack`]): its token, and whether it has a sink.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn carried() -> Option<(CancelToken, bool)> {
    CURRENT.with(|c| c.borrow().as_ref().map(|s| (s.token.clone(), s.sink.is_some())))
}

/// The worker's end of a [`relay`]: its reports go out, and each waits for the reply that the
/// thread that handed the work over has passed it to its sink.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Relay {
    reports: std::sync::mpsc::Sender<(Progress, String)>,
    handled: std::sync::mpsc::Receiver<()>,
}

/// The other end of a [`Relay`]: [`Handover::pass_on`] gives each report to this thread's sink.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Handover {
    reports: std::sync::mpsc::Receiver<(Progress, String)>,
    handled: std::sync::mpsc::Sender<()>,
}

/// A [`Relay`] for a worker thread and the [`Handover`] that stays on this thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn relay() -> (Relay, Handover) {
    let (reports, received) = std::sync::mpsc::channel();
    let (handled, wait) = std::sync::mpsc::channel();
    (Relay { reports, handled: wait }, Handover { reports: received, handled })
}

#[cfg(not(target_arch = "wasm32"))]
impl Handover {
    /// Pass each report to this thread's scope before replying to the worker.
    pub(crate) fn pass_on(self) {
        for (progress, what) in self.reports {
            report(progress, &what);
            let _ = self.handled.send(());
        }
    }
}

/// Run `f` on the worker thread under what [`carried`] took from the thread that handed the work
/// over: the same token, and its progress sent through `relay`. Each report waits until that
/// thread's sink has had it, so a cancel the sink raises is seen before the work goes on.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_carried<T>(carried: Option<(CancelToken, bool)>, relay: Relay, f: impl FnOnce() -> T) -> T {
    let Some((token, has_sink)) = carried else { return f() };
    let sink = has_sink.then(|| -> ReportSink {
        Rc::new(move |progress, what| {
            // The other thread receives until this one ends; a failed send or reply means it is gone.
            if relay.reports.send((progress, what.to_string())).is_ok() {
                let _ = relay.handled.recv();
            }
        })
    });
    report_scope(&token, sink, f)
}

/// Has the work running on this thread been cancelled? Always false outside a [`scope`].
pub fn is_cancelled() -> bool {
    CURRENT.with(|c| c.borrow().as_ref().is_some_and(|s| s.token.is_cancelled()))
}

/// Is this thread running inside a [`scope`], so that a cancel can reach it?
pub fn is_cancellable() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}

/// `Err(Cancelled)` when the work running on this thread has been cancelled.
pub fn check() -> Result<(), Cancelled> {
    if is_cancelled() { Err(Cancelled) } else { Ok(()) }
}

/// Run `f` with this thread's token still in effect and its progress reports dropped: for work
/// that reports its own steps around calls that report theirs (each file of a batch export).
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    match CURRENT.with(|c| c.borrow().as_ref().map(|s| s.token.clone())) {
        Some(token) => scope(&token, None, f),
        None => f(),
    }
}

/// Report that `done` of `total` steps (0: unknown) are finished. A no-op outside a [`scope`]
/// that has a sink.
pub fn progress(done: u64, total: u64, what: &str) {
    report(Progress::Counted { done, total }, what);
}

/// Report one completed step when the total is unknown. The count is shared across the scope.
pub fn progress_step(what: &str) {
    report(Progress::Step, what);
}

fn report(progress: Progress, what: &str) {
    // The sink runs outside the borrow, so it may itself call back into this module.
    let sink = CURRENT.with(|c| c.borrow().as_ref().and_then(|scope| scope.sink.clone()));
    if let Some(sink) = sink {
        sink(progress, what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncounted_steps_and_counted_progress_share_one_sequence() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let reports = seen.clone();
        let sink: ProgressSink = Rc::new(move |done, total, _| reports.borrow_mut().push((done, total)));
        scope(&CancelToken::new(), Some(sink), || {
            progress(2, 2, "Writing pages");
            progress_step("Reading image plates");
            progress_step("Reading image plates");
            progress(0, 0, "Flattening transparency");
            progress(1, 2, "Writing pages");
            progress(2, 2, "Writing pages");
        });
        assert_eq!(*seen.borrow(), [(2, 2), (3, 0), (4, 0), (4, 0), (5, 6), (6, 6)]);
    }

    #[test]
    fn only_work_inside_the_scope_is_cancelled() {
        let t = CancelToken::new();
        assert_eq!(check(), Ok(()));
        scope(&t, None, || {
            assert_eq!(check(), Ok(()));
            t.cancel();
            assert_eq!(check(), Err(Cancelled));
            // A nested scope with its own token shadows, then restores.
            scope(&CancelToken::new(), None, || assert_eq!(check(), Ok(())));
            assert!(is_cancelled());
        });
        assert!(!is_cancelled(), "the scope ended");
    }

    /// Work moved to a thread with a deep stack keeps the token, and its reports reach the sink
    /// of the thread that moved it.
    #[test]
    fn a_deep_stack_thread_keeps_the_token_and_reports_to_the_caller_s_sink() {
        let seen = Rc::new(RefCell::new(vec![]));
        let sink: ProgressSink = {
            let seen = seen.clone();
            Rc::new(move |d, t, w| seen.borrow_mut().push((d, t, w.to_string())))
        };
        let t = CancelToken::new();
        let on_thread = scope(&t, Some(sink), || {
            crate::depth::with_deep_stack(|| {
                progress(1, 2, "page");
                t.cancel();
                check()
            })
        });
        assert_eq!(on_thread, Err(Cancelled));
        assert_eq!(*seen.borrow(), vec![(1, 2, "page".to_string())]);
        // Outside a scope, the thread has none either.
        assert_eq!(crate::depth::with_deep_stack(check), Ok(()));
    }

    #[test]
    fn deep_stack_steps_continue_the_callers_progress_count() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let reports = seen.clone();
        let sink: ProgressSink = Rc::new(move |done, total, _| reports.borrow_mut().push((done, total)));
        scope(&CancelToken::new(), Some(sink), || {
            progress_step("Reading image plates");
            progress(2, 2, "Writing pages");
            crate::depth::with_deep_stack(|| {
                progress_step("Reading image plates");
                progress(1, 2, "Writing pages");
            });
            progress(2, 2, "Writing pages");
        });
        assert_eq!(*seen.borrow(), [(1, 0), (3, 3), (4, 0), (5, 6), (6, 6)]);
    }

    #[test]
    fn progress_reaches_the_sink_and_the_scope_survives_a_panic() {
        let seen = Rc::new(RefCell::new(vec![]));
        let sink: ProgressSink = {
            let seen = seen.clone();
            Rc::new(move |d, t, w| seen.borrow_mut().push((d, t, w.to_string())))
        };
        let t = CancelToken::new();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scope(&t, Some(sink), || {
                progress(1, 3, "page");
                panic!("boom");
            })
        }));
        assert!(r.is_err());
        progress(2, 3, "after");
        assert_eq!(*seen.borrow(), vec![(1, 3, "page".to_string())]);
    }

    #[test]
    fn quiet_work_reports_nothing_and_can_still_be_cancelled() {
        let seen = Rc::new(RefCell::new(vec![]));
        let sink: ProgressSink = {
            let seen = seen.clone();
            Rc::new(move |d, t, w| seen.borrow_mut().push((d, t, w.to_string())))
        };
        let t = CancelToken::new();
        scope(&t, Some(sink), || {
            progress(0, 2, "file");
            quiet(|| {
                progress(0, 1, "artboard");
                t.cancel();
                assert_eq!(check(), Err(Cancelled));
            });
            progress(1, 2, "file");
        });
        assert_eq!(*seen.borrow(), vec![(0, 2, "file".to_string()), (1, 2, "file".to_string())]);
        assert_eq!(quiet(check), Ok(()), "outside a scope nothing is cancelled");
    }
}
