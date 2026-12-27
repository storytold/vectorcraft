//! Keys for the presets of a list that finds them by name.
//!
//! A preset row's name prompt and its open list name a preset by its key. [`PresetKeys`] gives each name a number that
//! a rename keeps, so a prompt opened for one preset never renames another one that has taken its name since.

use std::sync::atomic::{AtomicU64, Ordering};

/// The last key given, in any list: a key stands for one preset only. 0 stands for none.
static LAST: AtomicU64 = AtomicU64::new(0);

/// The keys of the presets listed last, in the order listed, each with the preset's name.
#[derive(Clone, Debug, Default)]
pub struct PresetKeys(Vec<(u64, String)>);

impl PresetKeys {
    /// Takes the names listed now: a name listed before keeps its key, and any other gets a new one.
    pub fn list<'a>(&mut self, names: impl Iterator<Item = &'a str> + Clone) {
        if self.0.iter().map(|(_, name)| name.as_str()).eq(names.clone()) {
            return;
        }
        let mut before = std::mem::take(&mut self.0);
        self.0 = names
            .map(|name| match before.iter().position(|(_, listed)| listed == name) {
                Some(at) => before.remove(at),
                None => (LAST.fetch_add(1, Ordering::Relaxed) + 1, name.to_owned()),
            })
            .collect();
    }

    /// The keys, in the order the names were listed.
    pub fn keys(&self) -> impl Iterator<Item = u64> + '_ {
        self.0.iter().map(|(key, _)| *key)
    }

    /// The key of the preset named `name`.
    pub fn key(&self, name: &str) -> Option<u64> {
        self.0.iter().find(|(_, listed)| listed == name).map(|(key, _)| *key)
    }

    /// The name the preset `key` has now, `None` once it is gone.
    pub fn name(&self, key: u64) -> Option<&str> {
        self.0.iter().find(|(listed, _)| *listed == key).map(|(_, name)| name.as_str())
    }

    /// The place of the preset `key` in the order listed, `None` once it is gone.
    pub fn position(&self, key: u64) -> Option<usize> {
        self.keys().position(|listed| listed == key)
    }

    /// The preset listed at `i` is named `to` now, also while another one has the name it had.
    pub fn renamed_at(&mut self, i: usize, to: &str) {
        if let Some((_, name)) = self.0.get_mut(i) {
            to.clone_into(name);
        }
    }

    /// The preset `from` is named `to` now.
    pub fn renamed(&mut self, from: &str, to: &str) {
        if let Some((_, name)) = self.0.iter_mut().find(|(_, listed)| listed == from) {
            to.clone_into(name);
        }
    }

    /// The preset `name` was deleted: another one that takes its name gets a key of its own.
    pub fn removed(&mut self, name: &str) {
        self.0.retain(|(_, listed)| listed != name);
    }

    /// The preset listed at `i` was deleted: another one of its name keeps its own key.
    pub fn removed_at(&mut self, i: usize) {
        if i < self.0.len() {
            self.0.remove(i);
        }
    }
}

#[cfg(test)]
mod tests;
