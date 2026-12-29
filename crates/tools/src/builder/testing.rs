//! Channel control for the next Shape Builder map or merge, or Fill Area search, started on the
//! calling thread.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvError, Sender, channel};

/// Work of these tools on another thread that a gate can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Work {
    /// Reading the art and building its map.
    Map,
    /// Computing a Shape Builder merge.
    Merge,
    /// A Fill Area hover search.
    Search,
}

thread_local! {
    static NEXT: RefCell<Vec<(Work, WorkerGate)>> = const { RefCell::new(Vec::new()) };
}

/// Holds a worker until released. Dropping the gate also releases the worker.
pub struct MergeGate {
    id: Arc<()>,
    started: Receiver<()>,
    release: Option<Sender<()>>,
    _thread: PhantomData<Rc<()>>,
}

impl MergeGate {
    /// Waits until the worker reaches the gate.
    pub fn wait_started(&self) -> Result<(), RecvError> {
        self.started.recv()
    }

    /// Allows the worker to go on.
    pub fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }
}

impl Drop for MergeGate {
    fn drop(&mut self) {
        NEXT.with_borrow_mut(|next| next.retain(|(_, gate)| !Arc::ptr_eq(&gate.id, &self.id)));
        self.release();
    }
}

pub(super) struct WorkerGate {
    id: Arc<()>,
    started: Sender<()>,
    release: Receiver<()>,
}

impl WorkerGate {
    pub(super) fn wait(self) {
        let _ = self.started.send(());
        let _ = self.release.recv();
    }
}

pub(super) fn take(work: Work) -> Option<WorkerGate> {
    NEXT.with_borrow_mut(|next| next.iter().position(|(w, _)| *w == work).map(|at| next.remove(at).1))
}

fn pause_next(work: Work) -> Result<MergeGate, &'static str> {
    NEXT.with_borrow_mut(|next| {
        if next.iter().any(|(w, _)| *w == work) {
            return Err("a gate for this work is already waiting on this thread");
        }
        let id = Arc::new(());
        let (started_tx, started) = channel();
        let (release, release_rx) = channel();
        next.push((work, WorkerGate { id: id.clone(), started: started_tx, release: release_rx }));
        Ok(MergeGate { id, started, release: Some(release), _thread: PhantomData })
    })
}

/// Pauses the next merge started on this thread. Returns an error if a gate is already waiting.
pub fn pause_next_merge() -> Result<MergeGate, &'static str> {
    pause_next(Work::Merge)
}

/// Pauses the next map a Shape Builder or Live Paint tool builds on another thread, before that thread
/// reads the art. Returns an error if a gate is already waiting.
pub fn pause_next_map() -> Result<MergeGate, &'static str> {
    pause_next(Work::Map)
}

/// Pauses the next Fill Area hover search, before its thread reads the art. Returns an error if a gate
/// is already waiting.
pub fn pause_next_search() -> Result<MergeGate, &'static str> {
    pause_next(Work::Search)
}
