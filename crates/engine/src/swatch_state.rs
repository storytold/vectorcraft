//! Reversible swatch identity edits committed by history, without document snapshots.

use std::collections::{HashSet, VecDeque};

use vectorcraft_doc::{Document, Shared};

#[cfg(test)]
thread_local! {
    /// Per-edit size reads, for checking that retained prefixes are not rescanned.
    pub(crate) static HEAP_BYTE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One identity edit. Presence tokens distinguish restoring a swatch from reusing its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwatchEdit {
    Rename { from: String, to: String },
    Presence { name: String, token: u64, present: bool },
}

impl SwatchEdit {
    pub(crate) fn presence(name: String, present: bool) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self::Presence { name, token: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), present }
    }

    pub(crate) fn reversed(&self) -> Self {
        match self {
            Self::Rename { from, to } => Self::Rename { from: to.clone(), to: from.clone() },
            Self::Presence { name, token, present } => Self::Presence { name: name.clone(), token: *token, present: !present },
        }
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        #[cfg(test)]
        HEAP_BYTE_READS.with(|n| n.set(n.get() + 1));
        match self {
            Self::Rename { from, to } => from.capacity() + to.capacity(),
            Self::Presence { name, .. } => name.capacity(),
        }
    }
}

/// An identity edit delivered in execution order, including Undo, Redo and cancellations.
#[derive(Clone, Debug)]
pub struct SwatchChange {
    pub document: u64,
    pub edit: SwatchEdit,
    /// A history restore rather than a newly committed edit.
    pub history: bool,
}

/// Which direction delivers an identity edit, including canceled groups and interactions.
#[derive(Clone, Copy)]
pub(crate) enum Delivery {
    Commit,
    Undo,
    Redo,
}

/// Compare a successful edit's boundaries, using the rename supplied by Swatch Options.
/// Moving swatches between collections does not change their identities.
pub(crate) fn changes(before: &Document, after: &Document, rename: Option<(&str, &str)>) -> Vec<SwatchEdit> {
    if Shared::ptr_eq(&before.swatches, &after.swatches) && Shared::ptr_eq(&before.swatch_groups, &after.swatch_groups) {
        return vec![];
    }
    let old: HashSet<_> = before.swatches_iter().map(|w| w.name.as_str()).collect();
    let new: HashSet<_> = after.swatches_iter().map(|w| w.name.as_str()).collect();
    let rename = rename.filter(|(from, to)| from != to && old.contains(from) && new.contains(to));
    let mut edits = vec![];
    if let Some((from, to)) = rename {
        edits.push(SwatchEdit::Rename { from: from.to_owned(), to: to.to_owned() });
    }
    for (doc, present) in [(before, false), (after, true)] {
        for w in doc.swatches_iter() {
            let name = w.name.as_str();
            let kept = if present {
                old.contains(name) || rename.is_some_and(|(_, to)| to == name)
            } else {
                new.contains(name) || rename.is_some_and(|(from, _)| from == name)
            };
            if kept {
                continue;
            }
            edits.push(SwatchEdit::presence(name.to_owned(), present));
        }
    }
    edits
}

/// Bounded frontend delivery, separate from the rename-only compatibility record.
#[derive(Clone, Default)]
pub(crate) struct Notifications {
    changes: VecDeque<SwatchChange>,
    renames: VecDeque<(u64, String, String)>,
    subscribed: bool,
    lost: bool,
}

impl Notifications {
    pub(crate) fn subscribe(&mut self) {
        self.subscribed = true;
    }

    pub(crate) fn working(&self) -> Self {
        Self { subscribed: self.subscribed, ..Self::default() }
    }

    pub(crate) fn push(&mut self, change: SwatchChange) {
        if let SwatchEdit::Rename { from, to } = &change.edit {
            self.renames.push_back((change.document, from.clone(), to.clone()));
            if self.renames.len() > crate::MAX_SWATCH_RENAMES {
                self.renames.pop_front();
            }
        }
        // A new creation cannot be the identity an already-open picker remembered.
        if !self.subscribed || (!change.history && matches!(change.edit, SwatchEdit::Presence { present: true, .. })) {
            return;
        }
        if self.changes.len() == crate::MAX_SWATCH_NOTIFICATIONS {
            self.changes.pop_front();
            self.lost = true;
        }
        self.changes.push_back(change);
    }

    pub(crate) fn append(&mut self, other: Self) {
        // Script notifications become visible only when the script commits.
        self.renames.extend(other.renames);
        self.renames.drain(..self.renames.len().saturating_sub(crate::MAX_SWATCH_RENAMES));
        self.lost |= other.lost;
        for change in other.changes {
            if self.changes.len() == crate::MAX_SWATCH_NOTIFICATIONS {
                self.changes.pop_front();
                self.lost = true;
            }
            self.changes.push_back(change);
        }
    }

    pub(crate) fn take(&mut self) -> (Vec<SwatchChange>, bool) {
        self.renames.clear();
        (std::mem::take(&mut self.changes).into_iter().collect(), std::mem::take(&mut self.lost))
    }

    pub(crate) fn take_renames(&mut self) -> Vec<(u64, String, String)> {
        self.changes.clear();
        self.lost = false;
        std::mem::take(&mut self.renames).into_iter().collect()
    }
}
