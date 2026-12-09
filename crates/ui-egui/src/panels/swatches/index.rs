//! The Swatches panel's name lookups: the document's swatches and color groups by name, built for one version of the
//! document's swatch lists and kept in the panel's [`Model`](super::Model) from pass to pass.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use vectorcraft_color::swatch::{REGISTRATION, registration};
use vectorcraft_color::{Swatch, SwatchGroup};
use vectorcraft_doc::{Document, Shared};

/// The swatches and color groups of one version of a document's swatch lists, by name. A name that several swatches
/// hold finds the swatch [`Document::swatch`] finds: the first in [`Document::swatches_iter`] order.
#[derive(Debug, Default)]
pub(crate) struct SwatchIndex {
    /// The identity of the document's ungrouped swatch list, without keeping its contents.
    listed: Weak<Vec<Swatch>>,
    /// The identity of the document's color group list, without keeping its contents.
    grouped: Weak<Vec<SwatchGroup>>,
    /// Each swatch name: the color group that holds it (`None` outside any group) and its position there.
    swatches: HashMap<String, (Option<usize>, usize)>,
    /// Each color group name: the positions of the groups of that name, in document order.
    groups: HashMap<String, Vec<usize>>,
}

impl SwatchIndex {
    /// The names of `d`'s swatches and color groups.
    pub(crate) fn new(d: &Document) -> Self {
        #[cfg(test)]
        counts::built(d.swatches_iter().count() + d.swatch_groups.len());
        let mut swatches = HashMap::new();
        for (i, s) in d.swatches.iter().enumerate() {
            swatches.entry(s.name.clone()).or_insert((None, i));
        }
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (g, group) in d.swatch_groups.iter().enumerate() {
            groups.entry(group.name.clone()).or_default().push(g);
            for (i, s) in group.swatches.iter().enumerate() {
                swatches.entry(s.name.clone()).or_insert((Some(g), i));
            }
        }
        SwatchIndex { listed: Shared::downgrade(&d.swatches), grouped: Shared::downgrade(&d.swatch_groups), swatches, groups }
    }

    /// Whether the index holds the names of `d`: `d` has the swatch lists the index was built from.
    pub(super) fn of(&self, d: &Document) -> bool {
        std::ptr::eq(Weak::as_ptr(&self.listed), &*d.swatches) && std::ptr::eq(Weak::as_ptr(&self.grouped), &*d.swatch_groups)
    }

    /// Swatch `name` of `d`, a document with the lists the index was built from, as [`Document::swatch`] finds it: the
    /// built-in Registration swatch when no swatch of the document has its name.
    pub(crate) fn swatch<'d>(&self, d: &'d Document, name: &str) -> Option<&'d Swatch> {
        #[cfg(test)]
        counts::looked_up(1);
        let found = self.swatches.get(name).and_then(|&(group, i)| match group {
            None => d.swatches.get(i),
            Some(g) => d.swatch_groups.get(g)?.swatches.get(i),
        });
        found.filter(|s| s.name == name).or_else(|| (name == REGISTRATION).then(registration))
    }

    /// The color groups of `d` named `name`, in document order.
    pub(crate) fn groups<'a>(&'a self, d: &'a Document, name: &'a str) -> impl Iterator<Item = &'a SwatchGroup> {
        #[cfg(test)]
        counts::looked_up(1);
        self.groups.get(name).into_iter().flatten().filter_map(|&g| d.swatch_groups.get(g)).filter(move |g| g.name == name)
    }

    /// Whether `name` is a color group of `d`.
    pub(crate) fn is_group(&self, d: &Document, name: &str) -> bool {
        self.groups(d, name).next().is_some()
    }

    /// Whether a swatch or a color group of `d` uses `name`, as [`Document::swatch_name_taken`] tells.
    pub(crate) fn name_taken(&self, d: &Document, name: &str) -> bool {
        self.swatch(d, name).is_some() || self.is_group(d, name)
    }
}

/// The index of the last document asked for, shared by the panel's passes and by the menu states, which read it
/// whether or not the panel is shown.
#[derive(Debug, Default)]
pub(crate) struct IndexCache(Mutex<Option<Arc<SwatchIndex>>>);

impl IndexCache {
    /// The names of `d`: the kept index when `d` still has the swatch lists it was built from, otherwise a new one,
    /// kept for the calls that follow. Edits that leave the swatches and color groups alone keep the index.
    pub(crate) fn get(&self, d: &Document) -> Arc<SwatchIndex> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &*kept {
            Some(index) if index.of(d) => Arc::clone(index),
            _ => Arc::clone(kept.insert(Arc::new(SwatchIndex::new(d)))),
        }
    }
}

impl Clone for IndexCache {
    fn clone(&self) -> Self {
        IndexCache(Mutex::new(self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()))
    }
}

/// How much work this thread's panel lookups did: the names each index build added and each lookup.
#[cfg(test)]
pub(crate) mod counts {
    use std::cell::Cell;

    thread_local! {
        /// Names looked up, and names added by index builds.
        static LOOKUPS: Cell<usize> = const { Cell::new(0) };
        /// Index builds.
        static BUILDS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn looked_up(n: usize) {
        LOOKUPS.with(|c| c.set(c.get() + n));
    }

    pub(super) fn built(names: usize) {
        BUILDS.with(|c| c.set(c.get() + 1));
        looked_up(names);
    }

    /// The lookups and the index builds since the last call, which starts the counts again.
    pub(crate) fn take() -> (usize, usize) {
        (LOOKUPS.with(|c| c.replace(0)), BUILDS.with(|c| c.replace(0)))
    }
}
