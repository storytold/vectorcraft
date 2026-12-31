use crate::{NodeOutput, ResolvedBaseParameters, cache::CachedOutputs};
use std::sync::{Arc, Weak};

/// Borrows a complete result while a preview or overlapping cook still owns it.
pub(crate) struct WeakOutputs {
    values: Weak<Vec<NodeOutput>>,
    bases: Option<Weak<[ResolvedBaseParameters]>>,
}

impl WeakOutputs {
    pub fn from_live(outputs: &CachedOutputs) -> Option<Self> {
        // Weak slice pointers keep their inline allocation. Bound all 8192 hints to 2 MiB of port data
        const MAX_PORT_BYTES: usize = 256;
        let port_bytes = outputs.bases.as_deref().map_or(0, size_of_val);
        (port_bytes <= MAX_PORT_BYTES && Arc::strong_count(&outputs.values) > 1)
            .then(|| Self { values: Arc::downgrade(&outputs.values), bases: outputs.bases.as_ref().map(Arc::downgrade) })
    }

    pub fn is_live(&self) -> bool {
        self.values.strong_count() > 0 && self.bases.as_ref().is_none_or(|bases| bases.strong_count() > 0)
    }

    pub fn upgrade(&self) -> Option<CachedOutputs> {
        let values = self.values.upgrade()?;
        let bases = match &self.bases {
            Some(bases) => Some(bases.upgrade()?),
            None => None,
        };
        Some(CachedOutputs { values, bases })
    }
}
