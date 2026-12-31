//! What panels work out once per document version or library and keep while it lasts: brush
//! definitions and stroke-preview keys, symbol thumbnail keys.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

/// How many documents and libraries a [`Memo`] remembers (the oldest goes first).
const KEPT: usize = 8;

/// Values worked out from an `Arc<A>` (a document version, a library), each kept while that
/// allocation lives: one is known by its address, which a held [`Weak`] keeps from being reused,
/// and by `stamp` (a document's revision, which also changes when it is edited in place).
pub struct Memo<A, T> {
    entries: Vec<(Weak<A>, u64, Rc<T>)>,
}

impl<A, T> Default for Memo<A, T> {
    fn default() -> Self {
        Self { entries: vec![] }
    }
}

impl<A, T> Memo<A, T> {
    /// The value for `of` at `stamp`, built by `build` the first time it is asked for.
    pub fn get(&mut self, of: &Arc<A>, stamp: u64, build: impl FnOnce() -> T) -> Rc<T> {
        let at = Arc::as_ptr(of);
        if let Some(i) = self.entries.iter().position(|(w, s, _)| w.as_ptr() == at && *s == stamp) {
            let hit = self.entries.remove(i);
            let value = hit.2.clone();
            self.entries.push(hit);
            return value;
        }
        self.entries.retain(|(w, ..)| w.strong_count() > 0 && w.as_ptr() != at);
        if self.entries.len() >= KEPT {
            self.entries.remove(0);
        }
        let value = Rc::new(build());
        self.entries.push((Arc::downgrade(of), stamp, value.clone()));
        value
    }
}

/// A number no other call gives, on any thread.
pub fn next_version() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// How many values [`Versions`] remembers before it looks for dropped ones.
const KNOWN: usize = 1024;

/// A number ([`next_version`]) for each version of shared values. A picture can be kept under the number after the value
/// is dropped, when its address can be another value's.
pub struct Versions<A> {
    /// The values by address. The held [`Weak`] keeps the address from being reused, and moves a value that is edited in
    /// place to another address.
    known: HashMap<*const A, (Weak<A>, u64)>,
    /// How many values are remembered before the dropped ones are taken out.
    room: usize,
}

impl<A> Default for Versions<A> {
    fn default() -> Self {
        Self { known: HashMap::new(), room: KNOWN }
    }
}

impl<A> Versions<A> {
    /// The number of `of`: the same one while the value lives unchanged.
    pub fn of(&mut self, of: &Arc<A>) -> u64 {
        let at = Arc::as_ptr(of);
        if let Some((_, version)) = self.known.get(&at) {
            return *version;
        }
        if self.known.len() >= self.room {
            self.known.retain(|_, (value, _)| value.strong_count() > 0);
            self.room = (self.known.len() * 2).max(KNOWN);
        }
        let version = next_version();
        self.known.insert(at, (Arc::downgrade(of), version));
        version
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Values made and dropped one after the other, which can share an address, have a number each, also past the count
    /// at which dropped values are taken out. A value that lives through it keeps its number, and an edit in place gives
    /// it another.
    #[test]
    fn each_version_of_a_value_has_a_number_of_its_own() {
        let mut versions = Versions::default();
        let mut kept = Arc::new(0);
        let first = versions.of(&kept);
        let rounds = 3 * KNOWN;
        let given: HashSet<u64> = (0..rounds).map(|n| versions.of(&Arc::new(n))).collect();
        assert_eq!(given.len(), rounds, "no number is given twice");
        assert!(versions.known.len() <= KNOWN, "dropped values are taken out");
        assert_eq!(versions.of(&kept), first, "a value that lives keeps its number");
        *Arc::make_mut(&mut kept) += 1;
        assert_ne!(versions.of(&kept), first, "an edited value gets another number");
    }
}
