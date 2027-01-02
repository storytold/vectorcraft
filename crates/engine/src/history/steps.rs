//! [`HistorySteps`]: the undo or redo steps of a history, which its clones share.

use std::ops::{Index, IndexMut, RangeBounds};

use vectorcraft_doc::Shared;

use super::HistoryEntry;

/// The undo or redo steps of a [`History`](super::History), oldest first. A clone shares the steps, so it costs the
/// same however many there are. Changing a clone copies the list, and the list goes on sharing the steps. A step is
/// copied only when it is changed or taken out while another clone holds it.
#[derive(Clone, Debug, Default)]
pub struct HistorySteps(Shared<Vec<Shared<HistoryEntry>>>);

/// Goes through [`HistorySteps`], oldest first.
type Steps<'a> = std::iter::Map<std::slice::Iter<'a, Shared<HistoryEntry>>, fn(&Shared<HistoryEntry>) -> &HistoryEntry>;

impl HistorySteps {
    /// The number of steps.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no steps.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The step at `index`, 0 being the oldest.
    pub fn get(&self, index: usize) -> Option<&HistoryEntry> {
        self.0.get(index).map(|step| &**step)
    }

    /// The oldest step.
    pub fn first(&self) -> Option<&HistoryEntry> {
        self.get(0)
    }

    /// The newest step.
    pub fn last(&self) -> Option<&HistoryEntry> {
        self.0.last().map(|step| &**step)
    }

    /// The newest step, to change it. It is copied when another clone holds it.
    pub fn last_mut(&mut self) -> Option<&mut HistoryEntry> {
        if self.is_empty() {
            return None;
        }
        self.0.last_mut().map(|step| &mut **step)
    }

    /// The newest step, to change it, when `is` is true for it. A step for which it is false is not copied.
    pub(crate) fn last_mut_if(&mut self, is: impl FnOnce(&HistoryEntry) -> bool) -> Option<&mut HistoryEntry> {
        if self.last().is_some_and(is) { self.last_mut() } else { None }
    }

    /// The newest step, which the caller then shares with this list.
    pub(crate) fn share_last(&self) -> Option<Shared<HistoryEntry>> {
        self.0.last().cloned()
    }

    /// The steps, oldest first.
    pub fn iter(&self) -> Steps<'_> {
        let step: fn(&Shared<HistoryEntry>) -> &HistoryEntry = |step| step;
        self.0.iter().map(step)
    }

    /// The steps, oldest first, to change them. Each one this goes through is copied when another clone holds it.
    pub fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut HistoryEntry> + ExactSizeIterator {
        self.0.iter_mut().map(|step| &mut **step)
    }

    /// Changes the steps for which `is` is true with `change`, oldest first. The other steps are not copied.
    pub(crate) fn change_where(&mut self, is: impl Fn(&HistoryEntry) -> bool, mut change: impl FnMut(&mut HistoryEntry)) {
        let Some(first) = self.iter().position(&is) else { return };
        for step in self.0.iter_mut().skip(first) {
            if is(step) {
                change(step);
            }
        }
    }

    /// Adds `step` as the newest one.
    pub fn push(&mut self, step: HistoryEntry) {
        self.push_shared(Shared::new(step));
    }

    /// Adds `step`, which others can share, as the newest one.
    pub(crate) fn push_shared(&mut self, step: Shared<HistoryEntry>) {
        self.0.push(step);
    }

    /// Takes out the newest step.
    pub fn pop(&mut self) -> Option<HistoryEntry> {
        if self.is_empty() {
            return None;
        }
        self.0.pop().map(Shared::into_inner)
    }

    /// Takes out the newest step when `is` is true for it.
    pub fn pop_if(&mut self, is: impl FnOnce(&HistoryEntry) -> bool) -> Option<HistoryEntry> {
        if self.last().is_some_and(is) { self.pop() } else { None }
    }

    /// Keeps the `len` oldest steps.
    pub fn truncate(&mut self, len: usize) {
        if len < self.len() {
            self.0.truncate(len);
        }
    }

    /// Removes every step.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Keeps the steps for which `keep` is true. It is asked once for each step, oldest first.
    pub fn retain(&mut self, mut keep: impl FnMut(&HistoryEntry) -> bool) {
        if !self.is_empty() {
            self.0.retain(|step| keep(step));
        }
    }

    /// Moves the steps of `newer` after these, which leaves `newer` empty.
    pub fn append(&mut self, newer: &mut Self) {
        let newer = std::mem::take(newer);
        if self.is_empty() {
            *self = newer;
        } else if !newer.is_empty() {
            self.0.extend(newer.0);
        }
    }

    /// Takes out the steps in `range`, oldest first, also those the caller does not go through. Like [`Vec::drain`],
    /// it panics when `range` ends after the newest step.
    pub fn drain(&mut self, range: impl RangeBounds<usize>) -> impl Iterator<Item = HistoryEntry> {
        self.0.drain(range).map(Shared::into_inner)
    }

    /// Takes out the `n` oldest steps, or all of them when there are fewer, without copying a step.
    pub(crate) fn take_oldest(&mut self, n: usize) -> Self {
        if n >= self.len() {
            return std::mem::take(self);
        }
        Self(Shared::new(self.0.drain(..n).collect()))
    }
}

impl Index<usize> for HistorySteps {
    type Output = HistoryEntry;

    fn index(&self, index: usize) -> &HistoryEntry {
        &self.0[index]
    }
}

impl IndexMut<usize> for HistorySteps {
    fn index_mut(&mut self, index: usize) -> &mut HistoryEntry {
        &mut self.0[index]
    }
}

impl<'a> IntoIterator for &'a HistorySteps {
    type Item = &'a HistoryEntry;
    type IntoIter = Steps<'a>;

    fn into_iter(self) -> Steps<'a> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::history::ENTRY_CLONES;
    use crate::{Arc, Document};

    fn step(label: char) -> HistoryEntry {
        let doc = Arc::new(Document::new(10.0, 10.0));
        HistoryEntry::kept(label.to_string(), doc.clone(), Arc::default(), &doc)
    }

    /// One step for each letter of `labels`, oldest first.
    fn steps(labels: &str) -> HistorySteps {
        let mut steps = HistorySteps::default();
        for label in labels.chars() {
            steps.push(step(label));
        }
        steps
    }

    fn labels(steps: &HistorySteps) -> String {
        steps.iter().map(|e| e.label.as_str()).collect()
    }

    fn upper(e: &mut HistoryEntry) {
        e.label = e.label.to_uppercase();
    }

    /// Runs `change` on `steps`, which adds the labels of the steps it gives out to its second argument. → those
    /// labels, the labels left in `steps`, and how many steps were copied.
    fn changed(steps: &mut HistorySteps, change: fn(&mut HistorySteps, &mut String)) -> (String, String, usize) {
        ENTRY_CLONES.with(|n| n.set(0));
        let mut out = String::new();
        change(steps, &mut out);
        (out, labels(steps), ENTRY_CLONES.with(Cell::get))
    }

    /// What is done, the change, the labels it gives out and leaves, and how many steps it copies while another
    /// clone holds them.
    type Case = (&'static str, fn(&mut HistorySteps, &mut String), &'static str, &'static str, usize);

    #[test]
    fn a_change_to_a_clone_copies_only_the_steps_it_changes_or_takes_out() {
        let cases: &[Case] = &[
            ("nothing", |_, _| {}, "", "abcd", 0),
            ("push", |s, _| s.push(step('e')), "", "abcde", 0),
            ("pop", |s, out| out.push_str(&s.pop().unwrap().label), "d", "abc", 1),
            ("pop_if", |s, out| out.extend(s.pop_if(|e| e.label == "d").map(|e| e.label)), "d", "abc", 1),
            ("pop_if without a match", |s, out| out.extend(s.pop_if(|e| e.label == "c").map(|e| e.label)), "", "abcd", 0),
            ("last_mut", |s, _| upper(s.last_mut().unwrap()), "", "abcD", 1),
            ("last_mut_if", |s, _| s.last_mut_if(|e| e.label == "d").into_iter().for_each(upper), "", "abcD", 1),
            ("last_mut_if without a match", |s, _| s.last_mut_if(|e| e.label == "c").into_iter().for_each(upper), "", "abcd", 0),
            ("share_last", |s, out| out.push_str(&s.share_last().unwrap().label), "d", "abcd", 0),
            ("push_shared", |s, _| s.push_shared(steps("e").share_last().unwrap()), "", "abcde", 0),
            ("index_mut", |s, _| upper(&mut s[1]), "", "aBcd", 1),
            ("iter_mut", |s, _| s.iter_mut().rev().take(2).for_each(upper), "", "abCD", 2),
            ("change_where", |s, _| s.change_where(|e| "bd".contains(&e.label), upper), "", "aBcD", 2),
            ("change_where without a match", |s, _| s.change_where(|e| e.label == "x", upper), "", "abcd", 0),
            ("truncate", |s, _| s.truncate(1), "", "a", 0),
            ("truncate to more than there are", |s, _| s.truncate(9), "", "abcd", 0),
            ("retain", |s, _| s.retain(|e| e.label != "b"), "", "acd", 0),
            ("clear", |s, _| s.clear(), "", "", 0),
            ("append", |s, _| s.append(&mut steps("ef")), "", "abcdef", 0),
            ("drain", |s, out| out.extend(s.drain(1..3).map(|e| e.label)), "bc", "ad", 2),
            ("drain from the end", |s, out| out.extend(s.drain(4..).map(|e| e.label)), "", "abcd", 0),
            ("take_oldest", |s, out| out.push_str(&labels(&s.take_oldest(3))), "abc", "d", 0),
            ("take_oldest of none", |s, out| out.push_str(&labels(&s.take_oldest(0))), "", "abcd", 0),
            ("take_oldest of more than there are", |s, out| out.push_str(&labels(&s.take_oldest(9))), "abcd", "", 0),
        ];
        for &(what, change, out, left, copies) in cases {
            let other = steps("abcd");
            assert_eq!(changed(&mut other.clone(), change), (out.into(), left.into(), copies), "{what}");
            assert_eq!(labels(&other), "abcd", "{what} on the other clone");
            assert_eq!(changed(&mut steps("abcd"), change), (out.into(), left.into(), 0), "{what} without another clone");
        }
    }

    #[test]
    fn steps_read_from_the_oldest_to_the_newest() {
        let s = steps("abcb");
        assert_eq!((s.len(), s.is_empty()), (4, false));
        assert_eq!([s.first(), s.get(2), s.last(), s.get(4)].map(|e| e.map(|e| e.label.as_str())), [Some("a"), Some("c"), Some("b"), None]);
        assert_eq!(s[1].label, "b");
        assert_eq!(s.iter().rposition(|e| e.label == "b"), Some(3));
        let mut seen = String::new();
        for e in &s {
            seen.push_str(&e.label);
        }
        assert_eq!(seen, "abcb");
    }

    #[test]
    fn steps_without_any_give_out_none_and_take_those_of_another_list() {
        let mut s = HistorySteps::default();
        assert_eq!((s.len(), s.is_empty(), s.iter_mut().len()), (0, true, 0));
        assert_eq!([s.first().is_some(), s.last().is_some(), s.share_last().is_some()], [false; 3]);
        assert_eq!([s.last_mut().is_some(), s.last_mut_if(|_| true).is_some()], [false; 2]);
        assert_eq!([s.pop().is_some(), s.pop_if(|_| true).is_some()], [false; 2]);
        s.truncate(0);
        s.retain(|_| true);
        s.append(&mut HistorySteps::default());
        assert_eq!((labels(&s.take_oldest(1)), labels(&s)), (String::new(), String::new()));
        let mut newer = steps("ab");
        s.append(&mut newer);
        assert_eq!((labels(&s), labels(&newer)), ("ab".into(), String::new()));
    }
}
