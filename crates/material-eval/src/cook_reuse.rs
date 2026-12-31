use crate::{Cache, NodeResult, cache::CachedOutputs};
use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
};

/// Short-lived results shared by independent branches until the traversal commits to history.
pub(crate) struct CookReuse {
    pub(crate) history_limit: usize,
    parallel: bool,
    generation: u64,
    state: Mutex<Results>,
    ready: Condvar,
}

#[derive(Default)]
struct Results {
    produced: HashMap<u64, CachedOutputs>,
    computing: HashSet<u64>,
}

pub(crate) struct Pending<'a>(&'a CookReuse, u64);

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.state().computing.remove(&self.1);
        self.0.ready.notify_all();
    }
}

impl CookReuse {
    pub(crate) fn new(history_limit: usize, parallel: bool, generation: u64) -> Self {
        Self { history_limit, parallel, generation, state: Mutex::default(), ready: Condvar::new() }
    }

    fn state(&self) -> MutexGuard<'_, Results> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lookup(&self, key: u64, cache: &Mutex<Cache>) -> (Option<CachedOutputs>, Option<Pending<'_>>) {
        if self.history_limit == 0 {
            return (None, None);
        }
        let mut state = self.state();
        loop {
            {
                let mut history = cache.lock().unwrap_or_else(PoisonError::into_inner);
                if !history.enabled() || history.generation != self.generation {
                    return (None, None);
                }
                if let Some(hit) = state.produced.get(&key).cloned().or_else(|| history.get(key)) {
                    return (Some(hit), None);
                }
            }
            if !self.parallel {
                return (None, None);
            }
            if state.computing.insert(key) {
                return (None, Some(Pending(self, key)));
            }
            state = self.ready.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Drop the local copy when the last consumer finishes
    pub(crate) fn release(&self, key: u64) {
        if self.history_limit != 0 {
            self.state().produced.remove(&key);
        }
    }

    pub(crate) fn record(&self, result: &NodeResult) {
        if self.history_limit != 0 && !result.cached && result.error.is_none() {
            self.state().produced.insert(result.key, CachedOutputs { values: result.outputs.clone(), bases: result.output_bases.clone() });
        }
    }
}
