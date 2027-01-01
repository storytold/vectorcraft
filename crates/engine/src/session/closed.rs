//! The documents closed last, which File › Reopen Closed Document brings back: each with its
//! content, undo history and tab place, the newest first and at most [`MAX_CLOSED`] of them.
//!
//! A close goes on the list only inside [`Session::keep_closed`], which the frontend puts around a
//! close a person asked for. The closes of scripts, batches, saved steps and plug-ins never do.
//! The kept histories share [`Session::history_budget`] with the open documents' and are trimmed
//! before them ([`Session::trim_closed`]).

use std::collections::{BTreeMap, HashMap, HashSet};

use vectorcraft_doc::ImageBlob;

use super::{Arc, DocState, Document, Session, cmd};
use crate::history::{Holds, trim_together};

/// How many closed documents are kept. A close past them drops the oldest.
pub const MAX_CLOSED: usize = 5;

/// A closed document that can be reopened.
#[derive(Debug)]
pub struct ClosedDocument {
    /// The document's [`DocState::uid`], which it has again once it reopens from what is kept of it.
    uid: u64,
    /// The uids of the open documents when it closed, in tab order, its own among them. The new uid
    /// of a document read from its file again takes the place of the old one.
    tabs: Vec<u64>,
    title: String,
    path: Option<String>,
    dirty: bool,
    /// The document as it was, or `None` when memory ran short and only its file is left to read.
    state: Option<Box<DocState>>,
    /// The heap its content keeps without its history, as estimated when it closed.
    bytes: usize,
    /// It was drawn in fonts from its own files, which are loaded again when it reopens.
    had_fonts: bool,
    /// Its file as it was when it closed, when that was the version the document had.
    file: Option<FileState>,
    /// The Close All that closed it, and its place from the front in that one's order.
    group: Option<(u64, i64)>,
    /// How many saves to library items there had been when it closed ([`cmd::library::Libraries::saves`]);
    /// `None` when it saved to no item itself.
    item_saves: Option<u64>,
}

/// The size and modification time of a document's file.
type FileState = (u64, std::time::SystemTime);

/// The file at `path` now; `None` without one, or where files have no modification time (the web).
fn file_state(path: &str) -> Option<FileState> {
    let meta = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    Some((meta.len(), meta.modified().ok()?))
}

impl ClosedDocument {
    /// Its [`DocState::uid`] while it was open, which names it in [`Session::reopen_closed`] and the
    /// other calls that take one.
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// Its title as its tab showed it.
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// It had unsaved changes when it closed.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Its content is still kept. Otherwise it is read from [`ClosedDocument::path`] again.
    pub fn is_kept(&self) -> bool {
        self.state.is_some()
    }

    /// Its file holds all that is kept of it but its history, and is as it was when it closed.
    fn on_disk(&self) -> bool {
        !self.dirty
            && self.state.as_ref().is_some_and(|st| !st.converted && !st.recovered)
            && self.file.is_some()
            && self.path.as_deref().and_then(file_state) == self.file
    }

    /// Reading its file again gives the same document: it is a native file.
    fn reads_the_same(&self) -> bool {
        self.path.as_deref().is_some_and(vectorcraft_format::is_native_name) && self.on_disk()
    }
}

/// The documents as they were when a Close All began, so the documents it closes are listed with
/// the front one first and go back to their places, also when it closes them one by one.
#[derive(Clone, Debug)]
pub struct ClosingAll {
    id: u64,
    /// The front document first, then the one in front before it, and so on.
    order: Vec<u64>,
    /// The place of the first document of `order`, below 0 for those opened since it began.
    first: i64,
    tabs: Vec<u64>,
    /// It lists a document that a saved step closes ([`ClosingAll::before_step`]).
    lists_steps: bool,
}

impl ClosingAll {
    /// This Close All, for a close that a saved step asks for while it waits: the person asked first, so the document is
    /// listed.
    pub fn before_step(&self) -> Self {
        Self { lists_steps: true, ..self.clone() }
    }

    /// The place of document `uid` from the front, past the others when it is not one of them.
    fn place(&self, uid: u64) -> i64 {
        self.order.iter().zip(self.first..).find(|(u, _)| **u == uid).map_or(i64::MAX, |(_, place)| place)
    }
}

/// The list, and whether the closes running now go on it.
#[derive(Debug, Default)]
pub(crate) struct Closed {
    /// The newest first.
    docs: Vec<ClosedDocument>,
    /// What is left of documents whose files were being read again when the list was emptied: their tab places.
    being_read: Vec<ClosedDocument>,
    keeping: bool,
    all: Option<ClosingAll>,
    /// The documents about to close whose files hold another version ([`Session::closing_over_changed_files`]).
    changed: Vec<u64>,
    /// How many Close Alls have begun.
    groups: u64,
}

impl Closed {
    /// Each closed document's id and whether its content is kept, for [`crate::history::HistoriesSeen`].
    pub(crate) fn seen(&self) -> Vec<(u64, bool)> {
        self.docs.iter().map(|c| (c.uid, c.is_kept())).collect()
    }

    /// The memory the kept contents take without their histories.
    pub(crate) fn content_bytes(&self) -> usize {
        self.docs.iter().filter(|c| c.is_kept()).fold(0usize, |total, c| total.saturating_add(c.bytes))
    }

    /// Lists `closed` first, or in its place among the documents its own Close All closed.
    fn list(&mut self, closed: ClosedDocument) {
        let at = closed.group.map_or(0, |(group, rank)| {
            let of_group = |c: &ClosedDocument| c.group.filter(|(g, _)| *g == group).map(|(_, r)| r);
            self.docs
                .iter()
                .position(|c| of_group(c).is_some_and(|r| r > rank))
                .or_else(|| self.docs.iter().rposition(|c| of_group(c).is_some()).map(|i| i + 1))
                .unwrap_or(0)
        });
        self.docs.insert(at, closed);
        self.docs.truncate(MAX_CLOSED);
    }

    /// `back` is open again as document `now`: the documents still listed go back beside it. One
    /// that closed after `back` was not open with it, so `now` goes into its tab order after the
    /// nearest document that stood before `back`.
    fn came_back(&mut self, back: &ClosedDocument, now: u64) {
        let before = back.tabs.split(|uid| *uid == back.uid).next().unwrap_or_default();
        for tabs in self.docs.iter_mut().chain(&mut self.being_read).map(|c| &mut c.tabs) {
            if let Some(uid) = tabs.iter_mut().find(|uid| **uid == back.uid) {
                *uid = now;
            } else {
                let at = before.iter().rev().find_map(|uid| tabs.iter().position(|t| t == uid)).map_or(0, |i| i + 1);
                tabs.insert(at, now);
            }
        }
    }
}

/// The images of some documents.
#[derive(Default)]
struct HeldImages<'a> {
    /// Their files and the previews of linked ones, by address.
    files: HashMap<*const Vec<u8>, &'a Arc<Vec<u8>>>,
    /// Their keys ([`Document::images`]).
    keys: HashSet<&'a str>,
}

impl<'a> HeldImages<'a> {
    fn add(&mut self, images: &'a BTreeMap<String, ImageBlob>) {
        for (key, blob) in images {
            self.keys.insert(key);
            for file in std::iter::once(&blob.bytes).chain(&blob.proxy) {
                self.files.insert(Arc::as_ptr(file), file);
            }
        }
    }

    /// Adds the images of the current and saved documents, their history, and any states set aside by an open undo group or
    /// a preview.
    fn add_state(&mut self, st: &'a DocState) {
        let baseline = st.interaction.as_ref().map(|it| &it.doc);
        let in_preview = st.interaction.iter().filter_map(|it| it.symbol_return.as_ref()).flat_map(|back| back.documents());
        let in_group = st.undo_group.iter().flat_map(|group| group.saved_redo().map(|e| &e.doc).chain(group.symbol_edit_return.documents()));
        let set_aside = in_group.chain(in_preview);
        let mut last: Option<&BTreeMap<String, ImageBlob>> = None;
        for doc in [&st.doc, &st.saved_doc].into_iter().chain(baseline).chain(st.history.documents()).chain(set_aside) {
            // Few steps change the images.
            if !last.is_some_and(|last| same_images(last, &doc.images)) {
                self.add(&doc.images);
            }
            last = Some(&doc.images);
        }
    }
}

/// The length of a file and some of its bytes, spread over it.
type Sample = (usize, [u8; 16]);

/// The [`Sample`] of `file`: equal files have the same.
fn sample(file: &[u8]) -> Sample {
    let step = file.len() / 16;
    (file.len(), std::array::from_fn(|i| file.get(i * step + step / 2).copied().unwrap_or(0)))
}

/// Whether `a` and `b` have the same keys for the same files in memory.
fn same_images(a: &BTreeMap<String, ImageBlob>, b: &BTreeMap<String, ImageBlob>) -> bool {
    let same_proxy = |a: &ImageBlob, b: &ImageBlob| a.proxy.as_ref().map(Arc::as_ptr) == b.proxy.as_ref().map(Arc::as_ptr);
    a.len() == b.len() && a.iter().zip(b).all(|((k, a), (l, b))| Arc::ptr_eq(&a.bytes, &b.bytes) && same_proxy(a, b) && k == l)
}

impl Session {
    /// The documents File › Reopen Closed Document can bring back, the one closed last first.
    pub fn closed_documents(&self) -> &[ClosedDocument] {
        &self.closed.docs
    }

    /// The image files ([`vectorcraft_doc::ImageBlob::bytes`]) that only closed documents can still show: those the listed
    /// documents and their undo steps hold, and those in files read for placed documents, without the ones an open
    /// document, its undo steps or the clipboard holds. A file that one of those holds a copy of is left out too: a tab
    /// that has not been drawn yet shows the same pixels.
    pub fn images_only_closed(&self) -> Vec<Arc<Vec<u8>>> {
        let mut closed = HeldImages::default();
        for st in self.closed.docs.iter().filter_map(|c| c.state.as_deref()) {
            closed.add_state(st);
        }
        let mut open = HeldImages::default();
        for st in &self.docs {
            open.add_state(st);
        }
        open.add(&self.clipboard.images);
        let reads = vectorcraft_doc::placed_document::images_of_reads(&open.keys);
        let mut shown: HashMap<Sample, Vec<&Arc<Vec<u8>>>> = HashMap::new();
        for file in open.files.into_values().chain(&reads.shown) {
            shown.entry(sample(file)).or_default().push(file);
        }
        // Equal samples are rare for different files, so few are compared whole.
        let is_shown = |file: &Arc<Vec<u8>>| shown.get(&sample(file)).is_some_and(|like| like.iter().any(|f| Arc::ptr_eq(f, file) || *f == file));
        closed.files.into_values().chain(&reads.unshown).filter(|file| !is_shown(file)).cloned().collect()
    }

    /// The open documents as they are now, for the closes of a Close All that begins now.
    pub fn closing_all(&mut self) -> ClosingAll {
        self.closed.groups += 1;
        let order = self.front_order().into_iter().filter_map(|i| self.docs.get(i)).map(|d| d.uid).collect();
        ClosingAll { id: self.closed.groups, order, first: 0, tabs: self.docs.iter().map(|d| d.uid).collect(), lists_steps: false }
    }

    /// The Close All `began` waited and goes on now: the documents opened since stand in front of the ones it began with,
    /// and the tabs are in the order they are in now. A document closed since stays after the tab it was beside.
    pub fn closing_all_goes_on(&self, began: &mut ClosingAll) {
        let front = self.front_order().into_iter().filter_map(|i| self.docs.get(i)).map(|d| d.uid);
        let opened: Vec<u64> = front.filter(|uid| !began.order.contains(uid)).collect();
        began.first = began.first.saturating_sub_unsigned(opened.len() as u64);
        began.order.splice(0..0, opened);
        let mut tabs: Vec<u64> = self.docs.iter().map(|d| d.uid).collect();
        let mut at = 0;
        for uid in &began.tabs {
            at = match tabs.iter().position(|u| u == uid) {
                Some(open) => open + 1,
                None => {
                    tabs.insert(at, *uid);
                    at + 1
                }
            };
        }
        began.tabs = tabs;
    }

    /// Run `close`, whose closes a person asked for: the documents it closes go on the list of
    /// closed documents. `all` is the Close All they belong to.
    pub fn keep_closed<R>(&mut self, all: Option<&ClosingAll>, close: impl FnOnce(&mut Session) -> R) -> R {
        let outer = (self.closed.keeping, self.closed.all.take());
        (self.closed.keeping, self.closed.all) = (true, all.cloned());
        let r = close(self);
        (self.closed.keeping, self.closed.all) = outer;
        self.closed.changed.clear();
        r
    }

    /// The files of the open documents `uids` have changed since these read or saved them. When the
    /// next [`Session::keep_closed`] closes one, its content is kept instead of the file.
    pub fn closing_over_changed_files(&mut self, uids: Vec<u64>) {
        self.closed.changed = uids;
    }

    /// Whether a document closed now goes on the list.
    pub(super) fn keeps_closed(&self) -> bool {
        let step = self.replaying && !self.closed.all.as_ref().is_some_and(|all| all.lists_steps);
        self.closed.keeping && self.batch_stash.is_none() && !step && !self.script_in_run && !self.plugin_events.is_dispatching()
    }

    /// Put `st`, just closed, on the list. `tabs` are the uids of the documents that were open with
    /// it, in tab order.
    pub(super) fn list_closed(&mut self, mut st: DocState, tabs: Vec<u64>) {
        // A preview in progress is not part of the document.
        if let Some(it) = st.interaction.take() {
            st.doc = it.doc;
            st.selection = Arc::unwrap_or_clone(it.selection);
        }
        st.undo_group = None;
        st.recovery = None;
        st.draw_inside_left = None;
        st.measured_in_own = None;
        // A closed document keeps no fonts registered.
        let had_fonts = st.document_fonts.take().is_some();
        st.looked_for_document_fonts = None;
        let content = st.doc.retained_bytes(&Document::new(1.0, 1.0));
        // The version last saved can hold images that were replaced since.
        let blobs = st.doc.images.values().chain(st.saved_doc.images.values());
        let files: HashMap<_, _> = blobs.flat_map(|i| [Some(&i.bytes), i.proxy.as_ref()]).flatten().map(|f| (Arc::as_ptr(f), f.len())).collect();
        let images = files.values().fold(0usize, |n, len| n.saturating_add(*len));
        let bytes = content.saturating_add(st.saved_doc.retained_bytes(&st.doc)).saturating_add(images);
        let all = self.closed.all.as_ref().filter(|all| all.tabs.contains(&st.uid));
        self.closed.list(ClosedDocument {
            uid: st.uid,
            tabs: all.map_or(tabs, |all| all.tabs.clone()),
            title: st.title(),
            path: st.path.clone(),
            dirty: st.is_dirty(),
            bytes,
            had_fonts,
            file: st.path.as_deref().filter(|_| !self.closed.changed.contains(&st.uid)).and_then(file_state),
            group: all.map(|all| (all.id, all.place(st.uid))),
            item_saves: self.libraries.edited_in(&st).map(|_| self.libraries.saves()),
            state: Some(Box::new(st)),
        });
    }

    /// Whether the closed document `uid` saved to a library item and can't any more once it reopens:
    /// the item was deleted, or another document has it open for editing or saved to it since. A save
    /// of this one would write over that document's art, so [`Session::reopen_closed`] ends its link.
    pub fn closed_item_lost(&self, uid: u64) -> bool {
        let Some(closed) = self.closed.docs.iter().find(|c| c.uid == uid) else { return false };
        closed.state.as_ref().zip(closed.item_saves).is_some_and(|(st, saves)| self.libraries.lost(st, saves, &self.docs))
    }

    /// Open the closed document `uid` again from what is kept of it: in its old tab place, current,
    /// with its undo steps, and modified when it was. One that lost its library item
    /// ([`Session::closed_item_lost`]) comes back as one that was never saved. → its tab.
    /// `None` when `uid` is not on the list, or when only its file is left to read
    /// ([`ClosedDocument::is_kept`]).
    pub fn reopen_closed(&mut self, uid: u64) -> Option<usize> {
        let kept = |s: &Session| s.closed.docs.iter().position(|c| c.uid == uid && c.is_kept());
        kept(self)?;
        self.reset_tool_for_doc_switch();
        // The step a pending edit just made may have left no memory for the closed document.
        let i = kept(self)?;
        let item_lost = self.closed_item_lost(uid);
        let mut closed = self.closed.docs.remove(i);
        let mut st = *closed.state.take()?;
        if item_lost {
            self.libraries.end_edit(uid);
            // What it holds may be saved nowhere else.
            st.mark_unsaved();
        }
        let at = self.closed_place(&closed);
        self.closed.came_back(&closed, uid);
        st.opened_as_tab = self.prefs.open_documents_as_tabs;
        st.history.limit = self.prefs.history_states as usize;
        st.history.trim(Holds::new(&st.doc, None, None));
        // Where a document that opens looks for fonts of its own, one that had none may have some by now.
        if closed.had_fonts || self.prefs.load_document_fonts {
            let beside = st.path.as_deref().or(st.links_from.as_deref());
            if let Some((fonts, looked, _)) = cmd::documentfonts::load(&st.doc, beside) {
                (st.document_fonts, st.looked_for_document_fonts) = (fonts, looked);
            }
        }
        self.docs.insert(at, st);
        self.active = Some(at);
        self.stamp_activated(at);
        self.sync_opened_composite_fonts(at);
        self.sync_front_profiles();
        self.evaluate_plugin_art(at);
        if self.depth == 0
            && let Some(label) = self.explicit_undo_group.clone()
        {
            self.begin_named_undo_group(label);
        }
        self.plugin_events_see_new_documents();
        Some(at)
    }

    /// The document in tab `index` was read from the file of the closed document `closed`: move it to
    /// that one's old tab place and take the entry off the list. → its tab now.
    pub fn place_reopened(&mut self, closed: u64, index: usize) -> usize {
        let Some(now) = self.docs.get(index).map(|d| d.uid) else { return index };
        let take = |list: &mut Vec<ClosedDocument>| list.iter().position(|c| c.uid == closed).map(|i| list.remove(i));
        let Some(entry) = take(&mut self.closed.docs).or_else(|| take(&mut self.closed.being_read)) else { return index };
        let at = self.closed_place(&entry);
        // The document leaves its own tab first.
        let to = if index < at { at - 1 } else { at };
        self.move_document(index, to);
        self.closed.came_back(&entry, now);
        to
    }

    /// Take the closed document `uid` off the list.
    pub fn forget_closed(&mut self, uid: u64) {
        self.closed.docs.retain(|c| c.uid != uid);
    }

    /// Empty the list of closed documents. The files of the documents `being_read` are being read again: their tab places
    /// are kept for [`Session::place_reopened`], and nothing else of them.
    pub fn clear_closed(&mut self, being_read: &[u64]) {
        let docs = std::mem::take(&mut self.closed.docs);
        let left = docs.into_iter().filter(|c| being_read.contains(&c.uid));
        self.closed.being_read.extend(left.map(|c| ClosedDocument { state: None, ..c }));
    }

    /// Only the files of the closed documents `being_read` are still being read: forget the tab places that
    /// [`Session::clear_closed`] kept for the others.
    pub fn closed_reads_left(&mut self, being_read: &[u64]) {
        self.closed.being_read.retain(|c| being_read.contains(&c.uid));
    }

    /// Whether [`Session::place_reopened`] has a tab place for the closed document `uid`.
    pub fn has_closed_place(&self, uid: u64) -> bool {
        self.closed.docs.iter().chain(&self.closed.being_read).any(|c| c.uid == uid)
    }

    /// The tab `closed` goes to: after the nearest document before it that is open, else before the
    /// nearest one after it, else as far along as it was.
    fn closed_place(&self, closed: &ClosedDocument) -> usize {
        let open = |uid: &u64| self.docs.iter().position(|d| d.uid == *uid);
        let own = closed.tabs.iter().position(|u| *u == closed.uid).unwrap_or(closed.tabs.len());
        let (before, after) = closed.tabs.split_at(own);
        before.iter().rev().find_map(open).map(|i| i + 1).or_else(|| after.iter().find_map(open)).unwrap_or(own.min(self.docs.len()))
    }

    /// Bring the closed documents within the memory [`Session::history_budget`] leaves beside the
    /// open documents' histories. Their undo steps go first, all of them if need be. Then unchanged
    /// native files are left to be read again, the oldest first. Other contents go only when the
    /// closed documents alone take more than the budget, the oldest first and never the newest: an
    /// unchanged file is read again, and anything else leaves the list.
    pub(crate) fn trim_closed(&mut self) {
        let budget = self.history_budget;
        let open = self.docs.iter().fold(0usize, |total, d| total.saturating_add(d.history.bytes()));
        let closed = &mut self.closed;
        let left = budget.saturating_sub(open).saturating_sub(closed.content_bytes());
        let histories = closed.docs.iter_mut().filter_map(|c| c.state.as_deref_mut()).map(|d| (&mut d.history, Holds::new(&d.doc, None, None)));
        trim_together(histories, left, 0);
        for i in (0..closed.docs.len()).rev() {
            if open.saturating_add(closed.content_bytes()) <= budget {
                return;
            }
            if let Some(c) = closed.docs.get_mut(i).filter(|c| c.reads_the_same()) {
                c.state = None;
            }
        }
        while closed.content_bytes() > budget {
            let mut kept = closed.docs.iter().enumerate().filter(|(_, c)| c.is_kept()).map(|(i, _)| i);
            let (Some(_), Some(oldest)) = (kept.next(), kept.next_back()) else { return };
            match closed.docs.get_mut(oldest) {
                Some(c) if c.on_disk() => c.state = None,
                _ => {
                    closed.docs.remove(oldest);
                }
            }
        }
    }
}
