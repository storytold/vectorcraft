use crate::{Cache, NodeResult, cache::CachedOutputs};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

/// Short-lived results shared by the nodes of one graph until the cook commits to history.
pub(crate) struct CookReuse {
    pub(crate) history_limit: usize,
    produced: RefCell<HashMap<u64, CachedOutputs>>,
}

impl CookReuse {
    pub(crate) fn new(history_limit: usize) -> Self {
        Self { history_limit, produced: RefCell::default() }
    }

    pub(crate) fn lookup(&self, key: u64, cache: &Mutex<Cache>) -> Option<CachedOutputs> {
        if self.history_limit == 0 {
            return None;
        }
        let produced = self.produced.borrow().get(&key).cloned();
        produced.or_else(|| cache.lock().unwrap_or_else(PoisonError::into_inner).get(key))
    }

    /// Drop the local copy when the last consumer finishes
    pub(crate) fn release(&self, key: u64) {
        self.produced.borrow_mut().remove(&key);
    }

    pub(crate) fn record(&self, result: &NodeResult) {
        if self.history_limit != 0 && !result.cached && result.error.is_none() {
            self.produced.borrow_mut().insert(result.key, CachedOutputs { values: result.outputs.clone(), bases: result.output_bases.clone() });
        }
    }
}
