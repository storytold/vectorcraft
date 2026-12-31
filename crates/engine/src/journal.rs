//! The session's journal of executed commands: what the Actions panel records an action from
//! (and what a replay runs), kept within a memory bound.
//!
//! Entries are numbered from the session's first command on, and a number keeps naming the same
//! entry when older ones are let go: [`Journal::len`] counts every entry ever journaled, so a
//! recording that remembers where it started finds its steps by that number. Only the most recent
//! entries are kept (at most [`Journal::MAX_ENTRIES`] and about [`Journal::MAX_BYTES`], always the
//! last [`Journal::MIN_ENTRIES`]): a long session of select-alls on a large document no longer
//! grows the journal by a copy of every id list forever. A recording that must keep everything
//! from its start holds the journal there ([`Journal::hold`]).

use std::sync::OnceLock;

use serde_json::Value;

use crate::action_art::EntryArt;

/// One journaled command: its id and params (with the values it noted, see
/// [`crate::Session::note_journal`]).
pub type JournalEntry = (String, Value);

/// Action Studio take-back target for one journal entry: the exact document version and
/// recorded-entry state to undo if that provisional journal entry is popped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveTakeBack {
    pub doc_uid: u64,
    pub reverts: u64,
    pub recorded: vectorcraft_doc::RecordedEntry,
    /// The pending stroke this entry replaced, if this entry was itself a stroke.
    pub previous_stroke: Option<crate::cmd::actionstudio::PendingStroke>,
}

impl LiveTakeBack {
    /// Take back this entry and restore any pending stroke it replaced.
    pub(crate) fn undo(self, st: &mut crate::DocState) {
        let id = self.recorded.id;
        if st.pending_stroke.as_ref().is_some_and(|stroke| Some(stroke.entry) == id) {
            st.pending_stroke = self.previous_stroke;
        }
        std::sync::Arc::make_mut(&mut st.action_studio).undo_tracked(&self.recorded);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Journal {
    /// How many entries were let go from the front; the first kept one has this number.
    dropped: usize,
    entries: Vec<JournalEntry>,
    /// Per-entry Action Studio take-back info, aligned with `entries` (only kept for the
    /// most recent [`Journal::MIN_ENTRIES`] slots and those of open undo groups).
    live: Vec<Option<LiveTakeBack>>,
    /// What each entry made while an action recorded, aligned with `entries`.
    art: Vec<Option<EntryArt>>,
    /// Gives each step whose art a later step names a mark of its own ([`Journal::mark`]).
    marks: OnceLock<Option<u64>>,
    /// Each kept entry's estimated size, and their sum.
    sizes: Vec<usize>,
    bytes: usize,
    /// Keep every entry from this number on ([`Journal::hold`]).
    held: Option<usize>,
    /// Whether this is the journal of a run during a recording ([`Journal::of_run`]).
    run_recorded: bool,
    /// Keep entries and take-back info on a provisional push ([`Journal::defer_trim`]).
    trim_deferred: bool,
    /// How many times kept entries were changed, dropped or renumbered ([`Journal::rewrites`]).
    rewrites: u64,
    /// The value of `rewrites` after a change and the number of the first entry it touched, for
    /// [`Journal::changed_since`]. Both grow from item to item: a later change that begins at or before
    /// an earlier one takes its place.
    changes: Vec<(u64, usize)>,
}

/// Journals with the same entries (by number) are equal, whatever their history.
impl PartialEq for Journal {
    fn eq(&self, other: &Self) -> bool {
        self.dropped == other.dropped && self.entries == other.entries
    }
}

impl Journal {
    /// Most entries kept (the oldest go first).
    pub const MAX_ENTRIES: usize = 10_000;
    /// About the most memory the kept entries take.
    pub const MAX_BYTES: usize = 32 << 20;
    /// The most recent entries are kept whatever they take.
    pub const MIN_ENTRIES: usize = 64;

    /// Every entry ever journaled, kept or let go: the number the next one gets.
    pub fn len(&self) -> usize {
        self.dropped + self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The number of the oldest entry kept.
    pub fn first_kept(&self) -> usize {
        self.dropped
    }
    /// The kept entries, oldest first.
    pub fn iter(&self) -> std::slice::Iter<'_, JournalEntry> {
        self.entries.iter()
    }
    /// The kept entries from number `start` on (all kept ones when older ones were let go).
    pub fn since(&self, start: usize) -> &[JournalEntry] {
        self.entries.get(start.saturating_sub(self.dropped)..).unwrap_or_default()
    }
    /// Entry number `i`, if kept.
    pub fn get(&self, i: usize) -> Option<&JournalEntry> {
        self.entries.get(i.checked_sub(self.dropped)?)
    }
    pub fn get_mut(&mut self, i: usize) -> Option<&mut JournalEntry> {
        self.note_change(i);
        self.entries.get_mut(i.checked_sub(self.dropped)?)
    }
    pub fn last(&self) -> Option<&JournalEntry> {
        self.entries.last()
    }
    pub fn last_mut(&mut self) -> Option<&mut JournalEntry> {
        self.note_change(self.len().saturating_sub(1));
        self.entries.last_mut()
    }
    /// A number that grows whenever a kept entry may have changed, gone or been renumbered
    /// ([`Journal::truncate`], [`Journal::remove`], [`Journal::replace`], [`Journal::get_mut`],
    /// [`Journal::last_mut`], a failed batch putting back canceled entries), and that [`Journal::push`] and letting old entries go leave as it
    /// is. Taking back a provisional entry also leaves it unchanged. While it stays the same,
    /// the entries from a held number on are the ones counted before, with the new ones after them.
    pub fn rewrites(&self) -> u64 {
        self.rewrites
    }
    /// The number of the first entry that may have changed, gone or been renumbered since
    /// [`Journal::rewrites`] was `rewrites`, or [`Journal::len`] when there is none. The entries before
    /// it are the ones counted then. `rewrites` is a count noted between commands: the changes that a
    /// failed batch made and took back are left out.
    pub fn changed_since(&self, rewrites: u64) -> usize {
        let later = self.changes.partition_point(|&(at, _)| at <= rewrites);
        self.changes.get(later).map_or(self.len(), |&(_, first)| first.min(self.len()))
    }
    /// Counts a change to the entries from number `first` on.
    fn note_change(&mut self, first: usize) {
        self.rewrites += 1;
        self.changes.truncate(self.changes.partition_point(|&(_, earlier)| earlier < first));
        self.changes.push((self.rewrites, first));
    }
    pub fn push(&mut self, e: JournalEntry) {
        let size = entry_bytes(&e);
        self.entries.push(e);
        self.live.push(None);
        self.art.push(None);
        self.sizes.push(size);
        self.bytes += size;
        if !self.trim_deferred {
            self.trim();
        }
    }
    /// Defer trimming entries on push and take-back info ([`Journal::trim_live`]), or resume and trim
    /// the entries now.
    pub(crate) fn defer_trim(&mut self, defer: bool) {
        self.trim_deferred = defer;
        if !defer {
            self.trim();
        }
    }
    /// Attach Action Studio take-back info to entry number `i`, if kept.
    pub(crate) fn set_live(&mut self, i: usize, rec: Option<LiveTakeBack>) {
        if let Some(slot) = i.checked_sub(self.dropped).and_then(|k| self.live.get_mut(k)) {
            *slot = rec;
        }
    }
    /// Take Action Studio take-back info from entry number `i`, leaving `None` in its slot.
    pub(crate) fn take_live(&mut self, i: usize) -> Option<LiveTakeBack> {
        i.checked_sub(self.dropped).and_then(|k| self.live.get_mut(k)).and_then(Option::take)
    }
    /// What entry number `i` made while an action recorded, if kept.
    pub(crate) fn art(&self, i: usize) -> Option<&EntryArt> {
        self.art.get(i.checked_sub(self.dropped)?)?.as_ref()
    }
    /// Notes what entry number `i` made, if kept, and counts it in the entry's size.
    pub(crate) fn set_art(&mut self, i: usize, art: EntryArt) {
        let Some(k) = i.checked_sub(self.dropped) else { return };
        if let (Some(slot), Some(size)) = (self.art.get_mut(k), self.sizes.get_mut(k)) {
            let (old, new) = (slot.as_ref().map_or(0, EntryArt::heap_bytes), art.heap_bytes());
            *size = *size - old + new;
            self.bytes = self.bytes - old + new;
            *slot = Some(art);
        }
    }
    /// The mark of the step `(command, params)` at `place`, an entry's number and the place of a step
    /// in its batch: 16 hex digits, other ones for another step or in another session. None when the
    /// system gives no random numbers.
    pub(crate) fn mark(&self, place: (usize, usize), command: &str, params: &Value) -> Option<String> {
        let key = (*self.marks.get_or_init(|| getrandom::u64().ok()))?;
        Some(crate::action_art::mark_of(key, &(place, command, params.to_string())))
    }
    /// Take back the last entry before callers can observe it, preserving the rewrite count.
    pub(crate) fn pop_provisional(&mut self) -> Option<(JournalEntry, Option<LiveTakeBack>)> {
        let entry = self.entries.pop()?;
        let live = self.live.pop().flatten();
        self.art.pop();
        self.bytes -= self.sizes.pop().unwrap_or_default();
        Some((entry, live))
    }
    /// Drop the entries from number `len` on.
    pub fn truncate(&mut self, len: usize) {
        self.note_change(len);
        let keep = len.saturating_sub(self.dropped);
        self.entries.truncate(keep);
        self.live.truncate(keep);
        self.art.truncate(keep);
        self.sizes.truncate(keep);
        self.bytes = self.sizes.iter().sum();
        self.dropped = self.dropped.min(len);
    }
    /// Go back to `before`, including its hold and whether trimming was deferred. The entries are the ones
    /// a reader counted before the changes that this takes back.
    pub(crate) fn put_back(&mut self, before: Journal) {
        let rewrites = self.rewrites;
        *self = Journal { rewrites, ..before };
        self.note_change(self.len());
    }
    /// Drop the entries numbered `numbers` (sorted, a number may repeat; the entries of canceled undo
    /// groups). The entries after them are numbered down to close the gaps.
    pub fn remove(&mut self, numbers: &[usize]) {
        self.note_change(numbers.first().copied().unwrap_or(self.len()));
        let dropped = self.dropped;
        let gone = |i: usize| numbers.binary_search(&(dropped + i)).is_ok();
        let mut i = 0;
        self.entries.retain(|_| {
            i += 1;
            !gone(i - 1)
        });
        let mut i = 0;
        self.live.retain(|_| {
            i += 1;
            !gone(i - 1)
        });
        let mut i = 0;
        self.art.retain(|_| {
            i += 1;
            !gone(i - 1)
        });
        let mut i = 0;
        self.sizes.retain(|_| {
            i += 1;
            !gone(i - 1)
        });
        self.bytes = self.sizes.iter().sum();
        // How many of the numbers are below `n`, each counted once.
        let below = |n: usize| {
            let mut last = None;
            numbers.iter().take_while(|&&m| m < n).filter(|&&m| last.replace(m) != Some(m)).count()
        };
        self.held = self.held.map(|h| h.saturating_sub(below(h)));
        self.dropped = dropped.saturating_sub(below(dropped));
    }
    /// Put `e` in place of entry number `i`, if kept.
    pub fn replace(&mut self, i: usize, e: JournalEntry) {
        self.note_change(i);
        let Some(k) = i.checked_sub(self.dropped) else { return };
        if let (Some(old), Some(size)) = (self.entries.get_mut(k), self.sizes.get_mut(k)) {
            *size = entry_bytes(&e);
            *old = e;
            if let Some(slot) = self.live.get_mut(k) {
                *slot = None;
            }
            if let Some(slot) = self.art.get_mut(k) {
                *slot = None;
            }
            self.bytes = self.sizes.iter().sum();
        }
    }
    /// Put `e`, the batch at entry number `i` without some of its steps, in its place ([`Journal::replace`]),
    /// keeping what its other steps made.
    pub(crate) fn replace_batch(&mut self, i: usize, e: JournalEntry) {
        let art = self.art(i).map(|art| art.of_kept_steps(&e.1));
        self.replace(i, e);
        if let Some(art) = art {
            self.set_art(i, art);
        }
    }
    /// Keep every entry from number `from` on (a recording in progress), or stop (`None`).
    pub fn hold(&mut self, from: Option<usize>) {
        self.held = from;
        self.trim();
    }
    /// The number the entries are kept from ([`Journal::hold`]). [`Journal::remove`] moves it down
    /// with the entries it numbers down.
    pub fn held(&self) -> Option<usize> {
        self.held
    }
    /// An empty journal for a script's run, whose entries this one gets when the run ends.
    pub(crate) fn of_run(&self) -> Self {
        Self { run_recorded: self.notes_art(), ..Self::default() }
    }
    /// Adds the entries of `run` ([`Journal::of_run`]) after these, with the art they made.
    pub(crate) fn append_run(&mut self, run: Self) {
        for (entry, art) in run.entries.into_iter().zip(run.art) {
            self.push(entry);
            if let Some(art) = art {
                self.set_art(self.len() - 1, art);
            }
        }
    }
    /// Whether an action records these entries, so each notes the art it made ([`Journal::set_art`]).
    pub(crate) fn notes_art(&self) -> bool {
        self.held.is_some() || self.run_recorded
    }

    /// Let the oldest entries go while over the bounds (in batches: a quarter of the entry bound
    /// at a time, so a push doesn't shift the whole list every time).
    fn trim(&mut self) {
        let over_count = self.entries.len() > Self::MAX_ENTRIES + Self::MAX_ENTRIES / 4;
        if !over_count && self.bytes <= Self::MAX_BYTES {
            return;
        }
        // The entries that may go: not the last few, nor any a hold keeps.
        let mut may = self.entries.len().saturating_sub(Self::MIN_ENTRIES);
        if let Some(h) = self.held {
            may = may.min(h.saturating_sub(self.dropped));
        }
        let mut n = 0;
        let mut bytes = self.bytes;
        while n < may && (self.entries.len() - n > Self::MAX_ENTRIES || bytes > Self::MAX_BYTES) {
            bytes -= self.sizes.get(n).copied().unwrap_or(0);
            n += 1;
        }
        if n > 0 {
            self.entries.drain(..n);
            self.live.drain(..n);
            self.art.drain(..n);
            self.sizes.drain(..n);
            self.bytes = bytes;
            self.dropped += n;
            // Changes that begin before the first kept entry all begin there now: the last one stands for them.
            let gone = self.changes.partition_point(|&(_, first)| first <= self.dropped);
            self.changes.drain(..gone.saturating_sub(1));
        }
    }

    /// Clear Action Studio take-back info older than the last [`Journal::MIN_ENTRIES`] entries, so it
    /// does not accumulate over a long session. Entries from number `open` on, the first one an open
    /// undo group can still cancel, keep theirs.
    pub(crate) fn trim_live(&mut self, open: Option<usize>) {
        if self.trim_deferred {
            return;
        }
        let tail = self.live.len().saturating_sub(Self::MIN_ENTRIES);
        let drop_before = open.map_or(tail, |n| tail.min(n.saturating_sub(self.dropped)));
        for slot in &mut self.live[..drop_before] {
            *slot = None;
        }
    }
}

impl<'a> IntoIterator for &'a Journal {
    type Item = &'a JournalEntry;
    type IntoIter = std::slice::Iter<'a, JournalEntry>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

/// Roughly the heap an entry takes: its id, and its params as `serde_json` holds them.
fn entry_bytes((id, p): &JournalEntry) -> usize {
    std::mem::size_of::<JournalEntry>() + id.capacity() + json_heap_bytes(p)
}

/// The journal's estimated heap cost of one object member, excluding the value's own heap.
pub(crate) fn json_member_overhead(key_capacity: usize) -> usize {
    48 + key_capacity + std::mem::size_of::<Value>()
}

/// The journal's estimated heap cost of a JSON value, excluding the value itself.
pub(crate) fn json_heap_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.capacity(),
        Value::Array(a) => 16 + a.capacity() * std::mem::size_of::<Value>() + a.iter().map(json_heap_bytes).sum::<usize>(),
        Value::Object(m) => m.iter().map(|(k, v)| json_member_overhead(k.capacity()) + json_heap_bytes(v)).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    include!("tests/support/journal/tests.rs");

    #[test]
    fn the_art_an_entry_made_counts_in_its_size() {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.journal.hold(Some(s.journal.len()));
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let art = s.journal.art.last().unwrap().as_ref().unwrap().heap_bytes();
        assert!(art > 0);
        assert_eq!(s.journal.sizes.last().copied(), s.journal.last().map(|entry| entry_bytes(entry) + art));
        assert_eq!(s.journal.bytes, s.journal.sizes.iter().sum::<usize>());
    }

    #[test]
    fn removed_entries_leave_no_gap_in_the_numbers() {
        let mut j = Journal::default();
        for i in 0..30_000 {
            j.push(("object.move".into(), json!({"dx": i})));
        }
        let first = j.first_kept();
        // A recording from entry 29,500 on: the entries removed before it move its start down.
        j.hold(Some(29_500));
        // One entry that was let go already and two kept ones, two of them given twice.
        j.remove(&[first - 1, first - 1, 29_000, 29_000, 29_998]);
        assert_eq!((j.len(), j.first_kept(), j.held()), (29_997, first - 1, Some(29_498)));
        let dx = |j: &Journal, i: usize| j.get(i).map(|e| e.1["dx"].clone());
        assert_eq!((dx(&j, 28_998), dx(&j, 28_999)), (Some(json!(28_999)), Some(json!(29_001))));
        assert_eq!(j.last().map(|e| e.1["dx"].clone()), Some(json!(29_999)));
        assert_eq!(j.bytes, j.sizes.iter().sum::<usize>());
        // A replaced entry is counted at its new size.
        j.replace(29_000, big(0));
        assert_eq!(j.bytes, j.iter().map(entry_bytes).sum::<usize>());
    }
}
