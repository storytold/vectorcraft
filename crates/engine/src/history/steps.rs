//! The undo or redo steps of a history, with a running total of the memory they keep.

use std::ops::{Deref, DerefMut};

use super::HistoryEntry;

#[cfg(test)]
thread_local! {
    /// Tests: how many steps were read for a total on this thread.
    pub(crate) static STEPS_COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A list of undo or redo steps. It reads as a slice. The memory the steps keep is added up only for
/// those that may have changed since the running total was last brought up to date, so recording a
/// step costs the same however many steps there are.
#[derive(Clone, Debug, Default)]
pub struct HistorySteps {
    list: Vec<HistoryEntry>,
    /// How many of the oldest steps `counted_bytes` covers. No reference that could change one of them is
    /// given out without taking it from the total first.
    counted: usize,
    counted_bytes: usize,
}

impl HistorySteps {
    /// The memory the steps keep together ([`HistoryEntry::bytes`]).
    pub(crate) fn bytes(&self) -> usize {
        let bytes = self.counted_bytes + sum(self.list.get(self.counted..).unwrap_or_default());
        debug_assert_eq!(bytes, self.list.iter().map(|e| e.bytes).sum::<usize>(), "the running total of {} steps", self.list.len());
        bytes
    }

    /// The steps, oldest first for undo and the furthest ahead first for redo.
    pub fn as_slice(&self) -> &[HistoryEntry] {
        &self.list
    }

    /// Takes the steps from index `from` on out of the running total.
    fn uncount(&mut self, from: usize) {
        if let Some(steps) = self.list.get(from..self.counted) {
            self.counted_bytes -= sum(steps);
            self.counted = from;
        }
    }

    pub(crate) fn push(&mut self, step: HistoryEntry) {
        self.counted_bytes += sum(self.list.get(self.counted..).unwrap_or_default());
        self.counted = self.list.len();
        self.list.push(step);
    }

    /// Removes the newest step and returns it.
    pub fn pop(&mut self) -> Option<HistoryEntry> {
        self.uncount(self.list.len().saturating_sub(1));
        self.list.pop()
    }

    /// The newest step, to change it.
    pub fn last_mut(&mut self) -> Option<&mut HistoryEntry> {
        self.uncount(self.list.len().saturating_sub(1));
        self.list.last_mut()
    }

    /// Keeps only the first `len` steps.
    pub fn truncate(&mut self, len: usize) {
        self.uncount(len);
        self.list.truncate(len);
    }

    /// Removes every step.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Removes the first `n` steps and returns them.
    pub(crate) fn take_first(&mut self, n: usize) -> Vec<HistoryEntry> {
        let n = n.min(self.list.len());
        let counted = n.min(self.counted);
        self.counted_bytes -= sum(self.list.get(..counted).unwrap_or_default());
        self.counted -= counted;
        self.list.drain(..n).collect()
    }

    /// Removes the steps from index `at` on and returns them.
    pub(crate) fn split_off(&mut self, at: usize) -> Vec<HistoryEntry> {
        let at = at.min(self.list.len());
        self.uncount(at);
        self.list.split_off(at)
    }

    pub(crate) fn retain(&mut self, keep: impl FnMut(&HistoryEntry) -> bool) {
        self.uncount(0);
        self.list.retain(keep);
    }

    /// Moves every step of `other` to the end of this list.
    pub(crate) fn append(&mut self, other: &mut HistorySteps) {
        self.list.append(&mut std::mem::take(other).list);
    }
}

/// The memory `steps` keep together.
fn sum(steps: &[HistoryEntry]) -> usize {
    #[cfg(test)]
    STEPS_COUNTED.set(STEPS_COUNTED.get() + steps.len());
    steps.iter().map(|e| e.bytes).sum()
}

impl Deref for HistorySteps {
    type Target = [HistoryEntry];

    fn deref(&self) -> &[HistoryEntry] {
        &self.list
    }
}

impl DerefMut for HistorySteps {
    fn deref_mut(&mut self) -> &mut [HistoryEntry] {
        (self.counted, self.counted_bytes) = (0, 0);
        &mut self.list
    }
}

impl Extend<HistoryEntry> for HistorySteps {
    fn extend<I: IntoIterator<Item = HistoryEntry>>(&mut self, steps: I) {
        self.list.extend(steps);
    }
}

impl IntoIterator for HistorySteps {
    type Item = HistoryEntry;
    type IntoIter = std::vec::IntoIter<HistoryEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.into_iter()
    }
}

impl<'a> IntoIterator for &'a HistorySteps {
    type Item = &'a HistoryEntry;
    type IntoIter = std::slice::Iter<'a, HistoryEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}

impl<'a> IntoIterator for &'a mut HistorySteps {
    type Item = &'a mut HistoryEntry;
    type IntoIter = std::slice::IterMut<'a, HistoryEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arc, Document, Selection};

    fn step(bytes: usize) -> HistoryEntry {
        let doc = Arc::new(Document::new(10.0, 10.0));
        let mut e = HistoryEntry::kept("Step".into(), doc.clone(), Arc::new(Selection::default()), &doc);
        e.bytes = bytes;
        e
    }

    fn of(bytes: &[usize]) -> HistorySteps {
        let mut steps = HistorySteps::default();
        for b in bytes {
            steps.push(step(*b));
        }
        steps
    }

    fn kept(steps: &HistorySteps) -> Vec<usize> {
        steps.iter().map(|e| e.bytes).collect()
    }

    /// The total follows each way to change the list or a step in it.
    #[test]
    fn the_total_follows_every_change() {
        type Change = fn(&mut HistorySteps);
        let all = [1, 20, 300, 4_000, 50_000];
        let rows: [(&str, Change, &[usize]); _] = [
            ("push", |s| s.push(step(7)), &[1, 20, 300, 4_000, 50_000, 7]),
            ("pop", |s| assert_eq!(s.pop().unwrap().bytes, 50_000), &[1, 20, 300, 4_000]),
            ("last_mut", |s| s.last_mut().unwrap().bytes = 6, &[1, 20, 300, 4_000, 6]),
            ("truncate", |s| s.truncate(2), &[1, 20]),
            ("truncate past the end", |s| s.truncate(9), &[1, 20, 300, 4_000, 50_000]),
            ("clear", HistorySteps::clear, &[]),
            ("take_first", |s| assert_eq!(s.take_first(2).len(), 2), &[300, 4_000, 50_000]),
            ("split_off", |s| assert_eq!(s.split_off(1).len(), 4), &[1]),
            ("retain", |s| s.retain(|e| e.bytes != 300), &[1, 20, 4_000, 50_000]),
            ("append", |s| s.append(&mut of(&[8, 9])), &[1, 20, 300, 4_000, 50_000, 8, 9]),
            ("extend", |s| s.extend([step(5)]), &[1, 20, 300, 4_000, 50_000, 5]),
            ("index", |s| s[1].bytes = 2, &[1, 2, 300, 4_000, 50_000]),
            ("iter_mut", |s| s.iter_mut().for_each(|e| e.bytes += 1), &[2, 21, 301, 4_001, 50_001]),
        ];
        for (name, change, want) in rows {
            let mut steps = of(&all);
            assert_eq!(steps.bytes(), 54_321, "{name}");
            change(&mut steps);
            assert_eq!(kept(&steps), want, "{name}");
            assert_eq!(steps.bytes(), want.iter().sum::<usize>(), "{name}");
            // The next step brings the running total up to date.
            steps.push(step(100));
            assert_eq!(steps.bytes(), want.iter().sum::<usize>() + 100, "{name}, then a step");
            assert_eq!(steps.clone().bytes(), steps.bytes(), "{name}, copied");
        }
    }

    /// An empty list has no newest step and no memory.
    #[test]
    fn an_empty_list_changes_nothing() {
        let mut steps = HistorySteps::default();
        assert!(steps.pop().is_none());
        assert!(steps.last_mut().is_none());
        assert!(steps.take_first(3).is_empty());
        assert!(steps.split_off(3).is_empty());
        assert_eq!(steps.bytes(), 0);
    }

    /// Recording a step, changing it and dropping the oldest one read a few steps for the total,
    /// not all 1,000.
    #[test]
    fn a_new_step_does_not_count_the_others_again() {
        let mut steps = of(&[3; 1_000]);
        let before = STEPS_COUNTED.get();
        for _ in 0..50 {
            steps.push(step(4));
            steps.last_mut().unwrap().bytes = 5;
            assert_eq!(steps.take_first(1).len(), 1);
            steps.bytes();
        }
        let counted = STEPS_COUNTED.get() - before;
        assert_eq!(steps.bytes(), 950 * 3 + 50 * 5);
        assert!(counted <= 50 * 6, "{counted} steps counted for 50 new ones");
    }
}
