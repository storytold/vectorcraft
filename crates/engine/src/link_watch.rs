//! Linked files that change while their document is open (another app saved them: PhotoCraft,
//! LightCraft, Photoshop, a placed VectorCraft document): Preferences › File Handling › Update
//! Links decides, as it does when a document opens. Automatically reads them again
//! (`links.update`, an undo step), Ask When Modified offers to, Manually leaves them modified in
//! the Links panel.
//!
//! The active document's linked files are compared by metadata and content with what they
//! were when last seen. The desktop app takes the stamps every two seconds and when its window
//! comes back to the front, on a worker thread so a file on a slow network share never holds up
//! the interface ([`Session::start_link_scan`], [`Session::poll_link_look`]), and reads the changed
//! files off the UI thread too before it updates their objects ([`ChangedLinks`]);
//! `links.updateChanged` takes them on the spot and reads the changed files again (CLI, agents).
//!
//! A file is stamped where the Links panel finds it: at the link's path, else at its relative path
//! or by name near the document. The last stamp of a place looked at before that one is kept, so a
//! file that comes back there is compared with what it was.
//!
//! Stamps are kept per document: one in the background is looked at when it comes to the front.
//! A file seen for the first time is only remembered (one modified while its document was closed
//! is handled when the document opens); one that can't be read yet (another app is still writing
//! it) keeps its old stamp, so the next look tries again. A change is acted on once: undoing an
//! update, or answering No, leaves the link modified until the file changes again. One whose
//! content the document already has is only remembered, as after `links.update` or `links.relink`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::cmd::links::{
    KeptFiles, LinkBase, LinkContents, LinkPaths, PlateChecks, PlateLink, StoredLink, UpdateJob, WatchedFile, WatchedLink, WatchedPlace,
    watched_files, watched_links, watched_links_of,
};
use crate::cmd::place::dcs::PlateFingerprints;
use crate::{Result, Session};

/// A file's last observed metadata and content.
#[derive(Clone, Copy, PartialEq)]
pub struct Stamp {
    size: u64,
    modified: u128,
    content: Option<u64>,
    #[cfg(windows)]
    hashed_at: Option<std::time::Instant>,
    #[cfg(unix)]
    change: Option<(u64, u64, i64, i64)>,
}

impl Stamp {
    fn changed_from(self, before: Self) -> bool {
        if self.size != before.size || self.modified != before.modified {
            return true;
        }
        if let (Some(new), Some(old)) = (self.content, before.content) {
            return new != old;
        }
        #[cfg(unix)]
        return self.change.zip(before.change).is_some_and(|(new, old)| new != old);
        #[cfg(not(unix))]
        false
    }

    /// Leaves out of `changes`, the changes of the file with this stamp in `doc`, the objects that a command
    /// read from the file as it is now. `kept` holds what `doc` keeps of its files once it was looked for.
    fn leave_out_shown(self, changes: &mut Vec<Change>, doc: &vectorcraft_doc::Document, kept: &mut Option<KeptFiles>) {
        let Some(content) = self.content.filter(|_| !changes.is_empty()) else { return };
        let kept = kept.get_or_insert_with(|| KeptFiles::of(doc));
        let (now, hash) = ((self.size, (self.modified / 1_000_000) as u64), format!("img{content:016x}"));
        changes.retain_mut(|change| {
            change.ids.retain(|id| !kept.has(*id, &change.place, now, &hash));
            !change.ids.is_empty()
        });
    }

    #[cfg(test)]
    pub(crate) fn metadata_only(size: u64, modified: u128) -> Self {
        Self {
            size,
            modified,
            content: None,
            #[cfg(windows)]
            hashed_at: None,
            #[cfg(unix)]
            change: None,
        }
    }
}

/// What the last look saw of a linked file.
#[derive(Clone)]
pub struct Seen {
    /// What the next look compares it with for the objects whose link's own path leads to it.
    stamp: Stamp,
    /// The links that found it away from their own path, each with what the next look compares it with
    /// for that link's objects. These differ from `stamp` when the change is tried again for only some
    /// of the objects ([`Change::try_again`]).
    away: BTreeMap<StoredLink, Stamp>,
    /// Whether the last update for its change could not read it, so that the change is still to be acted on.
    unread: bool,
}

impl Seen {
    /// The changes of `file`, this file as the next look finds it with the stamp `now`: one for the
    /// objects whose link's own path leads to it, and one for each link that found it away from that path
    /// in the last look too. A file found instead of one that is being replaced is only remembered.
    fn changes(&self, file: &WatchedFile, now: Stamp) -> Vec<Change> {
        let change = |link: Option<&StoredLink>, ids: &[u64]| Change { place: file.place.clone(), link: link.cloned(), ids: ids.to_vec() };
        let own = (!file.ids.is_empty() && now.changed_from(self.stamp)).then(|| change(None, &file.ids));
        let away = file.away.iter().filter(|(link, _)| self.away.get(*link).is_some_and(|seen| now.changed_from(*seen)));
        own.into_iter().chain(away.map(|(link, ids)| change(Some(link), ids))).collect()
    }
}

/// A change of a linked file, for objects that follow it.
struct Change {
    place: WatchedPlace,
    /// The link of the objects when it found the file away from its own path.
    link: Option<StoredLink>,
    ids: Vec<u64>,
}

impl Change {
    /// Keep the objects that `is_kept` accepts, and whether any is left. The next look sees the change
    /// again when one was dropped ([`Self::try_again`]).
    fn keep(
        &mut self,
        is_kept: impl Fn(&WatchedPlace, u64) -> bool,
        stamps: &mut HashMap<(u64, WatchedPlace), Seen>,
        uid: u64,
        before: &HashMap<WatchedPlace, Seen>,
    ) -> bool {
        let count = self.ids.len();
        self.ids.retain(|id| is_kept(&self.place, *id));
        if self.ids.len() < count {
            self.try_again(stamps, uid, before);
        }
        !self.ids.is_empty()
    }

    /// What the next look compares the file with for the objects.
    fn stamp_in(&self, seen: &Seen) -> Option<Stamp> {
        self.link.as_ref().map_or(Some(seen.stamp), |link| seen.away.get(link).copied())
    }

    /// Have the next look of document `uid` see this change again: `stamps` are those of this look, and
    /// `before` those of the document in the look before it. With the stamps of this look as `before`, the
    /// next one no longer sees it.
    fn try_again(&self, stamps: &mut HashMap<(u64, WatchedPlace), Seen>, uid: u64, before: &HashMap<WatchedPlace, Seen>) {
        let (Some(seen), Some(old)) = (stamps.get_mut(&(uid, self.place.clone())), before.get(&self.place)) else { return };
        match &self.link {
            None => seen.stamp = old.stamp,
            Some(link) => {
                if let (Some(seen), Some(old)) = (seen.away.get_mut(link), old.away.get(link)) {
                    *seen = *old;
                }
            }
        }
    }
}

/// A document's linked-file scan, the condition the worker signals when it ends, and whether
/// it has. Includes missing-link marker ids when their view toggle is enabled.
pub type LinkScan = Arc<(Mutex<Option<LinkScanResult>>, Condvar, AtomicBool)>;

/// A worker's stamps and optional missing-link overlay scan of the same document snapshot.
pub struct LinkScanResult {
    uid: u64,
    stamps: Vec<(WatchedFile, Option<Stamp>)>,
    markers: Option<(Arc<vectorcraft_doc::Document>, Vec<vectorcraft_doc::NodeId>)>,
    plates: Option<PlateScan>,
    /// Whether the changed files are read again whatever Update Links says ([`Session::ask_link_update`]).
    asked: bool,
}

/// The comparison of the contents of a document's linked files with their links, for the desktop views. The
/// worker of a look makes it after it has stored the stamps, so a file that takes long to read holds up
/// neither those nor the next look.
pub(crate) struct LinkComparison {
    /// The document ([`crate::DocState::uid`]).
    uid: u64,
    /// The look, which ends after the comparison.
    look: LinkScan,
    found: Arc<Mutex<Option<LinkContents>>>,
}

/// What a look's worker needs for a [`LinkComparison`].
struct ComparisonJob {
    doc: Arc<vectorcraft_doc::Document>,
    /// What the last comparison found.
    before: Arc<LinkContents>,
    found: Arc<Mutex<Option<LinkContents>>>,
}

impl ComparisonJob {
    /// Compares the linked files (of a document looking from `base`) with their links by the hashes in
    /// `stamps`, those of the look by path. A file without one there is read, unless `before` tells of it
    /// as it is.
    fn run(&self, base: LinkBase, stamps: &HashMap<String, Stamp>) {
        let hashed = |path: &str, size: u64, modified: Option<u64>| {
            let stamp = stamps.get(path).filter(|s| s.size == size && modified == Some((s.modified / 1_000_000) as u64))?;
            stamp.content.map(|hash| format!("img{hash:016x}"))
        };
        let contents = LinkContents::read(&self.doc, base, hashed, &self.before);
        *self.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(contents);
    }
}

/// What a finished look found ([`Session::poll_link_look`]).
pub enum LinkLook {
    /// Nothing is left to read: `{updated: [], ask: [ids], modified: [ids]}`.
    Done(Value),
    /// The changed files are to be read again.
    Update(ChangedLinks),
}

/// The changed linked files of a document that are to be read again, for the objects that follow them.
/// [`Session::update_changed_links`] updates the objects. Until then, or until
/// [`Session::pass_changed_links`], every look sees the changes, so `links.updateChanged` can update the
/// objects first.
pub struct ChangedLinks {
    /// The document ([`crate::DocState::uid`]).
    uid: u64,
    changed: Vec<Change>,
    /// The document's stamps in the look before.
    before: HashMap<WatchedPlace, Seen>,
    /// The stamps of the changed files in this look.
    after: HashMap<WatchedPlace, Seen>,
    /// What the caller that opened the document may read.
    roots: Option<Arc<crate::file_access::AutomationRoots>>,
    /// Whether they are read again whatever Update Links says.
    asked: bool,
    /// Whether the last update could not read any of these files either.
    unread: bool,
}

/// What finds where the links of [`ChangedLinks`] lead now, on any thread ([`Session::follow_changed_links`]).
pub struct FollowLinks {
    doc: Arc<vectorcraft_doc::Document>,
    paths: LinkPaths,
    changed: Vec<(WatchedPlace, Vec<u64>)>,
}

impl FollowLinks {
    /// Looks for the files.
    pub fn find(self) -> FollowedLinks {
        // Links are followed only for files that are there, so that no other place is looked at for a
        // file that went away.
        let places: BTreeSet<&WatchedPlace> = self.changed.iter().map(|(place, _)| place).collect();
        let there: BTreeSet<WatchedPlace> = places.into_iter().filter(|place| place.is_there()).cloned().collect();
        let of_these = self.changed.iter().filter(|(place, _)| there.contains(place));
        let ids: Vec<NodeId> = of_these.flat_map(|(_, ids)| ids.iter().map(|id| NodeId(*id))).collect();
        let links = if ids.is_empty() { vec![] } else { watched_links_of(&self.doc, Some(&ids)) };
        let leads = objects_by_file(&links, self.paths.base());
        let mut followed = FollowedLinks { changed: self.changed, links, paths: self.paths, there, leads, objects: BTreeSet::new() };
        followed.note_objects();
        followed
    }
}

/// The changed files that are there, and the objects whose links lead to each file.
pub struct FollowedLinks {
    /// The changed files with the objects that follow each.
    changed: Vec<(WatchedPlace, Vec<u64>)>,
    /// The links of the objects of the files that were there first.
    links: Vec<WatchedLink>,
    paths: LinkPaths,
    there: BTreeSet<WatchedPlace>,
    leads: HashMap<String, HashSet<u64>>,
    objects: BTreeSet<u64>,
}

impl FollowedLinks {
    /// Looks for the files again and leaves out the objects whose links no longer lead to them, as when the
    /// file at a link's own path came back while the one found instead was read. The next look sees the
    /// changes of those objects again.
    pub fn find_again(&mut self) {
        self.there.retain(WatchedPlace::is_there);
        let of_these = self.changed.iter().filter(|(place, _)| self.there.contains(place));
        let ids: HashSet<u64> = of_these.flat_map(|(_, ids)| ids.iter().copied()).collect();
        self.links.retain(|link| link.is_of(&ids));
        let now = objects_by_file(&self.links, self.paths.base());
        for (main, objects) in &mut self.leads {
            objects.retain(|id| now.get(main).is_some_and(|now| now.contains(id)));
        }
        self.note_objects();
    }

    fn note_objects(&mut self) {
        let of_change = |(place, ids): &(WatchedPlace, Vec<u64>)| ids.iter().copied().filter(|id| self.leads(place, *id)).collect::<Vec<_>>();
        self.objects = self.changed.iter().flat_map(of_change).collect();
    }

    /// The objects whose links lead to one of the changed files.
    pub fn objects(&self) -> &BTreeSet<u64> {
        &self.objects
    }

    /// Leaves out these objects so the next look sees their changes again.
    pub fn leave_out(&mut self, objects: &BTreeSet<u64>) {
        self.objects.retain(|id| !objects.contains(id));
        for ids in self.leads.values_mut() {
            ids.retain(|id| !objects.contains(id));
        }
    }

    /// Whether the link of object `id` leads to `place`, which is there.
    fn leads(&self, place: &WatchedPlace, id: u64) -> bool {
        self.there.contains(place) && self.leads.get(&place.main).is_some_and(|objects| objects.contains(&id))
    }
}

impl ChangedLinks {
    /// The objects, each once: a DCS file and its plate files list the same ones.
    fn ids(&self) -> Vec<u64> {
        let mut seen = HashSet::new();
        self.changed.iter().flat_map(|change| change.ids.iter().copied()).filter(|id| seen.insert(*id)).collect()
    }

    /// The params of the `links.update` that reads the files.
    pub fn params(&self) -> Value {
        json!({ "ids": self.ids() })
    }

    /// Whether this only tries files again that the last update could not read, without anyone asking for it.
    /// The watch does so in every look until the files can be read.
    pub fn tries_unread_again(&self) -> bool {
        self.unread && !self.asked
    }

    /// Runs `f`, which reads the files, with the access that the document's caller has.
    pub fn within<T>(&self, f: impl FnOnce() -> T) -> T {
        crate::file_access::confine(self.roots.as_ref(), f)
    }
}

/// What a look or an update gives when nothing changed.
fn no_changes() -> Value {
    json!({"updated": [], "ask": [], "modified": []})
}

/// The worker's content check, tied to the exact document snapshot used to locate its plate files.
pub(crate) struct PlateScan {
    uid: u64,
    document: std::sync::Weak<vectorcraft_doc::Document>,
    path: Option<String>,
    links_from: Option<String>,
    /// When the contents were last checked, preserved when the scan reuses them.
    checked_at: Instant,
    content: Arc<PlateContent>,
}

/// The fingerprint result can be reused across snapshots with identical external links.
struct PlateContent {
    links: Vec<PlateLink>,
    checks: PlateChecks,
    read_bytes: u64,
    fingerprints: PlateFingerprints,
}

impl PlateScan {
    fn same_origin(&self, state: &crate::DocState) -> bool {
        self.uid == state.uid && self.path == state.path && self.links_from == state.links_from
    }

    fn matches(&self, state: &crate::DocState) -> bool {
        self.same_origin(state) && std::ptr::eq(self.document.as_ptr(), Arc::as_ptr(&state.doc))
    }
}

impl PlateContent {
    fn due(&self, age: Duration) -> bool {
        !self.checks.pending.is_empty() || (!self.links.is_empty() && !self.in_cooldown(age))
    }

    fn in_cooldown(&self, age: Duration) -> bool {
        self.read_bytes >= 8 * 1024 * 1024 && age < Duration::from_secs(30)
    }

    fn reusable(&self, links: &[PlateLink], age: Duration) -> bool {
        self.links.as_slice() == links && self.in_cooldown(age)
    }

    fn read(links: Vec<PlateLink>, base: LinkBase, mut fingerprints: PlateFingerprints) -> Arc<Self> {
        let read_bytes = crate::cmd::links::plate_bytes(&links, base);
        let checks = crate::cmd::links::check_plate_links(&links, base, (read_bytes >= 8 * 1024 * 1024).then_some(&mut fingerprints));
        Arc::new(Self { links, checks, read_bytes, fingerprints })
    }
}

#[cfg(test)]
impl LinkScanResult {
    /// A look's stamps of document `uid`'s linked files, with no missing-link scan.
    pub(crate) fn stamps(uid: u64, stamps: Vec<(WatchedFile, Option<Stamp>)>) -> Self {
        Self { uid, stamps, markers: None, plates: None, asked: false }
    }
}

/// Held by a look's worker: marks the look as ended and wakes [`Session::wait_link_scan`] when
/// dropped, whether the worker returned or unwound.
pub(crate) struct Ended(pub(crate) LinkScan);

impl Drop for Ended {
    fn drop(&mut self) {
        let (done, finished, ended) = &*self.0;
        let _held = done.lock().unwrap_or_else(PoisonError::into_inner);
        ended.store(true, Ordering::SeqCst);
        finished.notify_all();
    }
}

/// Whether a look's worker ended without storing stamps, with `read_ended` reading the flag. The
/// worker stores its stamps and marks the look as ended under the slot's lock, and this holds that
/// lock across both reads, so a look whose worker is storing its stamps never counts as ended without them.
pub(crate) fn ended_without_stamps(scan: &LinkScan, read_ended: impl FnOnce(&AtomicBool) -> bool) -> bool {
    let stamps = scan.0.lock().unwrap_or_else(PoisonError::into_inner);
    stamps.is_none() && read_ended(&scan.2)
}

/// The stamp of the linked file found at `path`; `None` when there is no file or automation may not
/// read it.
#[cfg(not(target_arch = "wasm32"))]
fn stamp(path: &str, previous: Option<Stamp>, force: bool) -> Option<Stamp> {
    const HASH_LIMIT: u64 = 1 << 30;
    let meta = crate::cmd::fileio::file_metadata(path).filter(|m| m.is_file())?;
    let size = meta.len();
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    #[cfg(unix)]
    let change = {
        use std::os::unix::fs::MetadataExt as _;
        Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(unix)]
    if let Some(old) = previous.filter(|o| o.size == size && o.modified == modified && o.change == change && o.content.is_some()) {
        return Some(old);
    }
    #[cfg(windows)]
    if let Some(old) = previous.filter(|o| {
        // Windows timestamps alone miss in-place rewrites. Rehash large, apparently unchanged resources less
        // often so that polling a large linked image on a network share does not keep it continuously busy.
        o.size == size
            && o.modified == modified
            && size >= 8 * 1024 * 1024
            && !force
            && o.hashed_at.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30))
    }) {
        return Some(old);
    }
    #[cfg(not(windows))]
    let _ = force;
    #[cfg(not(any(unix, windows)))]
    let _ = previous;
    let content = if size <= HASH_LIMIT && crate::cmd::fileio::hash_read_allowed(size) {
        let hash = crate::cmd::fileio::hash_file_from_metadata(path, &meta)?;
        hash.strip_prefix("img").and_then(|value| u64::from_str_radix(value, 16).ok())
    } else {
        None
    };
    Some(Stamp {
        size,
        modified,
        content,
        #[cfg(windows)]
        hashed_at: content.map(|_| std::time::Instant::now()),
        #[cfg(unix)]
        change,
    })
}

#[cfg(target_arch = "wasm32")]
fn stamp(_: &str, _: Option<Stamp>, _: bool) -> Option<Stamp> {
    None
}

/// The paths watched for the links of the open document `st`: each link's file where it is found now,
/// and beside it the plate files of an image placed from a DCS file, whether or not they are there.
/// A plate file that two DCS files name is listed for each.
pub fn linked_files(st: &crate::DocState) -> Vec<String> {
    watched_files(&watched_links(&st.doc), LinkBase::of(st)).found.into_iter().map(|file| file.place.path).collect()
}

/// `links.updateChanged`: stamp the active document's linked files now and read the changed
/// ones again, whatever Update Links says.
pub(crate) fn update_changed(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let uid = st.uid;
    let now = collect_stamps(&watched_links(&st.doc), LinkBase::of(st), &document_stamps(s, uid), true);
    match s.apply_link_stamps(uid, now, true) {
        LinkLook::Done(found) => Ok(found),
        LinkLook::Update(changed) => s.update_changed_links_now(changed),
    }
}

fn document_stamps(session: &Session, uid: u64) -> HashMap<WatchedPlace, Stamp> {
    session.link_stamps.iter().filter(|((doc, _), _)| *doc == uid).map(|((_, place), seen)| (place.clone(), seen.stamp)).collect()
}

/// The stamps of the files `links` (of a document looking from `base`) lead to, by the place each is
/// found at. A place looked at before the file was found has no stamp, so the last one of a file
/// that is away for a moment is kept ([`Session::apply_link_stamps`]).
fn collect_stamps(links: &[WatchedLink], base: LinkBase, previous: &HashMap<WatchedPlace, Stamp>, force: bool) -> Vec<(WatchedFile, Option<Stamp>)> {
    let files = watched_files(links, base);
    // A plate file that several DCS files name is read once.
    let mut read: HashMap<String, Option<Stamp>> = HashMap::new();
    let found = files.found.into_iter().map(|file| {
        let place = &file.place;
        let now = *read.entry(place.path.clone()).or_insert_with(|| stamp(&place.path, previous.get(place).copied(), force));
        (file, now)
    });
    let passed = files.passed.into_iter().map(|place| (WatchedFile { place, ids: vec![], away: BTreeMap::new() }, None));
    found.chain(passed).collect()
}

/// The objects of `links` (of a document looking from `base`) by the file their link leads to now.
fn objects_by_file(links: &[WatchedLink], base: LinkBase) -> HashMap<String, HashSet<u64>> {
    let mut out: HashMap<String, HashSet<u64>> = HashMap::new();
    for file in watched_files(links, base).found {
        out.entry(file.place.main).or_default().extend(file.ids.into_iter().chain(file.away.into_values().flatten()));
    }
    out
}

impl Session {
    /// Whether the active document shows missing links but has no marker scan yet (the overlay
    /// was just turned on, or its first scan saw art that has since changed): the desktop app
    /// then starts a look at once instead of waiting for the next periodic one.
    pub fn missing_link_scan_due(&self) -> bool {
        self.link_scan.is_none() && self.active().is_some_and(|st| st.show_missing_links && st.missing_link_markers.is_none())
    }

    /// Find the active document's missing links again, here and now, when it shows them and its art
    /// changed since they were last found (or they never were); returns whether it did. This reads
    /// linked files on the calling thread, so only the web app calls it: it has no files to read,
    /// so every linked file is missing there, and no link watch worker to scan in the background.
    /// Artwork restored or placed while the overlay is on is then marked too. The desktop app
    /// scans on the worker instead ([`Session::start_link_scan`]).
    pub fn mark_missing_links_in_place(&mut self) -> bool {
        let Some(st) = self.active_mut() else { return false };
        if !st.show_missing_links || st.missing_link_markers.as_ref().is_some_and(|(seen, _)| Arc::ptr_eq(seen, &st.doc)) {
            return false;
        }
        let ids = crate::cmd::links::missing_markers(&st.doc, crate::cmd::links::LinkBase::of(st));
        st.missing_link_markers = Some((st.doc.clone(), ids));
        true
    }

    /// Start stamping the active document's linked files on a worker thread, unless a look is
    /// still running, a script is running (or the build has no files to look at: the web app).
    pub fn start_link_scan(&mut self) {
        if self.link_scan.is_some() || self.script_key.is_some() || cfg!(target_arch = "wasm32") {
            return;
        }
        self.take_link_comparison();
        let Some(st) = self.active() else { return };
        let (uid, links, doc_path) = (st.uid, watched_links(&st.doc), st.path.clone());
        let asked = self.link_update_asked.contains(&uid);
        // A confined caller's roots, else what the caller that opened the document may read (the
        // desktop frame is unconfined).
        let opened_by = st.opened_by.clone();
        let marker_doc = st.show_missing_links.then(|| st.doc.clone());
        let links_from = st.links_from.clone();
        let requested = self.link_checks_requested;
        let comparison = (requested && self.link_comparison.is_none()).then(|| ComparisonJob {
            doc: Arc::clone(&st.doc),
            before: Arc::clone(&st.link_contents),
            found: Arc::default(),
        });
        let plate_doc = (requested && self.plate_scan.as_ref().is_none_or(|scan| !scan.matches(st) || scan.content.due(scan.checked_at.elapsed())))
            .then(|| {
                let previous = self.plate_scan.as_ref().filter(|scan| scan.same_origin(st)).map(|scan| (Arc::clone(&scan.content), scan.checked_at));
                (Arc::clone(&st.doc), previous)
            });
        // While an earlier comparison runs, the request stays for a look after it.
        self.link_checks_requested = requested && comparison.is_none();
        self.link_update_asked.remove(&uid);
        let previous = document_stamps(self, uid);
        if links.is_empty() {
            // Nothing linked, so nothing missing: an empty scan, which also ends
            // [`Session::missing_link_scan_due`] without starting a worker.
            if let Some(st) = self.docs.iter_mut().find(|st| st.uid == uid) {
                st.missing_link_markers = st.show_missing_links.then(|| (st.doc.clone(), vec![]));
            }
            return;
        }
        let slot: LinkScan = Arc::default();
        let out = slot.clone();
        let comparing = comparison.as_ref().map(|job| LinkComparison { uid, look: Arc::clone(&slot), found: Arc::clone(&job.found) });
        let scope = crate::file_access::ScopeHandle::capture();
        let spawned = std::thread::Builder::new().name("link-watch".into()).spawn(move || {
            // Marks the look as ended when the worker returns or unwinds.
            let _ended = Ended(out.clone());
            scope.run(|| {
                let result = crate::file_access::confine(crate::file_access::current().or(opened_by).as_ref(), || {
                    let base = LinkBase::of_files(doc_path.as_deref(), links_from.as_deref());
                    let stamps = collect_stamps(&links, base, &previous, asked);
                    let markers = marker_doc.map(|doc| {
                        let ids = crate::cmd::links::missing_markers(&doc, base);
                        (doc, ids)
                    });
                    let plates = plate_doc.map(|(document, previous)| {
                        let links = crate::cmd::links::plate_links(&document);
                        let (content, checked_at) = match previous {
                            Some((previous, checked_at)) if previous.reusable(&links, checked_at.elapsed()) => {
                                let content = if previous.checks.pending.is_empty() {
                                    previous
                                } else {
                                    PlateContent::read(links, base, previous.fingerprints.clone())
                                };
                                (content, checked_at)
                            }
                            _ => (PlateContent::read(links, base, PlateFingerprints::new()), Instant::now()),
                        };
                        PlateScan {
                            uid,
                            document: Arc::downgrade(&document),
                            path: doc_path.clone(),
                            links_from: links_from.clone(),
                            checked_at,
                            content,
                        }
                    });
                    LinkScanResult { uid, stamps, markers, plates, asked }
                });
                let comparison = comparison.map(|job| {
                    let stamps = result.stamps.iter().filter_map(|(file, stamp)| Some((file.place.path.clone(), (*stamp)?)));
                    (job, stamps.collect::<HashMap<_, _>>())
                });
                *out.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
                // The views that show the comparison look for the files with the access of whoever asks, not of
                // the caller that opened the document.
                if let Some((job, stamps)) = comparison {
                    job.run(LinkBase::of_files(doc_path.as_deref(), links_from.as_deref()), &stamps);
                }
            });
        });
        if spawned.is_ok() && comparing.is_some() {
            self.link_comparison = comparing;
        }
        self.scan_started(uid, spawned.is_ok().then_some(slot), asked, requested);
    }

    /// Keeps the look at document `uid` that runs into `slot`. Without one, as its worker did not start, the
    /// next look has the requests of this one: an update that was `asked` for, and the checks of the contents
    /// of linked files and plate files (`checks_requested`).
    fn scan_started(&mut self, uid: u64, slot: Option<LinkScan>, asked: bool, checks_requested: bool) {
        if slot.is_none() {
            if asked {
                self.link_update_asked.insert(uid);
            }
            self.link_checks_requested |= checks_requested;
        }
        self.link_scan = slot;
    }

    /// Gives a comparison that ended to its document, for the desktop views. One whose worker stopped without
    /// a result is cleared, so the next look can start another.
    fn take_link_comparison(&mut self) {
        let Some(ended) = self.link_comparison.take_if(|comparison| comparison.look.2.load(Ordering::SeqCst)) else { return };
        let found = ended.found.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(contents) = found
            && let Some(st) = self.docs.iter_mut().find(|st| st.uid == ended.uid)
        {
            st.link_contents = Arc::new(contents);
        }
    }

    /// Apply a finished look (`None` while there is none, it is still running, or a script is
    /// running): the changed files are acted on as Update Links says, with the result
    /// `{updated: [ids], ask: [ids], modified: [ids]}`. The files to read again are read here, on the
    /// calling thread; [`Self::poll_link_look`] leaves them to the caller.
    pub fn poll_link_scan(&mut self) -> Option<Result<Value>> {
        Some(match self.poll_link_look()? {
            LinkLook::Done(found) => Ok(found),
            LinkLook::Update(changed) => self.update_changed_links_now(changed),
        })
    }

    /// Asks for a look at the active document that reads its changed linked files again whatever Update
    /// Links says, as `links.updateChanged` does. [`Self::start_link_scan`] starts it.
    pub fn ask_link_update(&mut self) {
        if let Some(uid) = self.active().map(|st| st.uid) {
            self.link_update_asked.insert(uid);
        }
    }

    /// Whether a look requested by [`Self::ask_link_update`] can start for the active document.
    /// The request waits while an interaction is in progress.
    pub fn link_update_due(&self) -> bool {
        !self.in_interaction() && self.link_scan.is_none() && self.active().is_some_and(|st| self.link_update_asked.contains(&st.uid))
    }

    /// Takes a finished look (`None` while there is none, it is still running, or a script is running)
    /// without reading the changed files. A look whose worker ended without stamps is cleared, also with
    /// `None`, so the next one can start.
    pub fn poll_link_look(&mut self) -> Option<LinkLook> {
        if self.script_key.is_some() {
            return None;
        }
        self.take_link_comparison();
        self.link_scan.take_if(|scan| ended_without_stamps(scan, |ended| ended.load(Ordering::SeqCst)));
        let result = self.link_scan.as_ref()?.0.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        let LinkScanResult { uid, stamps, markers, plates, asked } = result;
        self.link_scan = None;
        if let Some(st) = self.docs.iter_mut().find(|st| st.uid == uid)
            && st.show_missing_links
            && let Some((doc, ids)) = markers
            && Arc::ptr_eq(&st.doc, &doc)
        {
            st.missing_link_markers = Some((doc, ids));
        }
        if let Some(plates) = plates
            && self.active().is_some_and(|st| plates.matches(st))
        {
            self.link_checks_requested |= !plates.content.checks.pending.is_empty();
            self.plate_scan = Some(plates);
        }
        if asked && (self.in_interaction() || self.active().is_none_or(|st| st.uid != uid)) {
            // The stamps are left alone during a drag and behind another document: the look is asked for again.
            self.link_update_asked.insert(uid);
        }
        // This look records the changes, so it also acts on them for a look that was asked for meanwhile,
        // which still follows it.
        let asked = asked || self.link_update_asked.contains(&uid);
        Some(self.apply_link_stamps(uid, stamps, asked))
    }

    /// What finds where the links of `changed` lead in the active document, which is theirs. No file is
    /// looked for here.
    pub fn follow_changed_links(&self, changed: &ChangedLinks) -> Option<FollowLinks> {
        let st = self.active()?;
        let places = changed.changed.iter().map(|change| (change.place.clone(), change.ids.clone())).collect();
        Some(FollowLinks { doc: Arc::clone(&st.doc), paths: LinkPaths::of(st), changed: places })
    }

    /// What reads the files of `changed` ahead of [`Self::update_changed_links`], and what finds where their
    /// links lead, both on any thread. From now on the session notes which objects of the active document,
    /// which is theirs, a command updates ([`Self::take_newer_updates`]). `None` when no object links to
    /// these files any more.
    pub fn read_changed_links(&mut self, changed: &ChangedLinks) -> Option<(UpdateJob, FollowLinks)> {
        let ahead = (self.prepare_update(&changed.params())?, self.follow_changed_links(changed)?);
        self.newer_link_updates.insert(changed.uid, BTreeSet::new());
        Some(ahead)
    }

    /// The objects that `links.update` or `links.relink` read since [`Self::read_changed_links`] gave out
    /// `changed`. What was read for `changed` can be older. The session stops noting them.
    pub fn take_newer_updates(&mut self, changed: &ChangedLinks) -> BTreeSet<u64> {
        self.newer_link_updates.remove(&changed.uid).unwrap_or_default()
    }

    /// Whether [`Self::note_newer_updates`] keeps ids of the active document.
    pub(crate) fn notes_newer_updates(&self) -> bool {
        self.active().is_some_and(|st| self.newer_link_updates.contains_key(&st.uid))
    }

    /// Notes that a command read the files of objects `ids` of the active document
    /// ([`Self::take_newer_updates`]).
    pub(crate) fn note_newer_updates(&mut self, ids: impl Iterator<Item = u64>) {
        if let Some(uid) = self.active().map(|st| st.uid)
            && let Some(newer) = self.newer_link_updates.get_mut(&uid)
        {
            newer.extend(ids);
        }
    }

    /// [`Self::update_changed_links`] with the files looked for and read here, on the calling thread.
    pub fn update_changed_links_now(&mut self, changed: ChangedLinks) -> Result<Value> {
        let Some(follow) = self.follow_changed_links(&changed) else { return Ok(no_changes()) };
        let followed = changed.within(|| follow.find());
        self.update_changed_links(changed, &followed, &BTreeSet::new())
    }

    /// Reads the files of `changed` again for their objects except those in `lost`, with what
    /// [`Self::hand_in_update`] gave, in the active document, which is theirs. Returns
    /// `{updated: [ids], ask: [], modified: [], warnings?}`. The next look tries the files again that
    /// can't be read yet. It also tries those again that went away since the look, and those of objects
    /// whose links lead to another file by now, as to one that came back to their own path: these
    /// objects would be read from that other file. `followed` tells which those are. A change that
    /// another look took in since is left out.
    pub fn update_changed_links(&mut self, mut changed: ChangedLinks, followed: &FollowedLinks, lost: &BTreeSet<u64>) -> Result<Value> {
        self.pass_changed_links(&mut changed);
        let ChangedLinks { uid, changed: changes, before, .. } = &mut changed;
        changes.retain_mut(|change| change.keep(|place, id| followed.leads(place, id), &mut self.link_stamps, *uid, before));
        let mut ids = changed.ids();
        ids.retain(|id| !lost.contains(id));
        if ids.is_empty() {
            return Ok(no_changes());
        }
        self.updating_changed_links = changed.asked;
        let r = changed.within(|| self.execute("links.update", &json!({ "ids": ids })));
        self.updating_changed_links = false;
        let r = r?;
        // Not readable yet (still being written): the next look tries again.
        let unread: BTreeSet<u64> = r["missing"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        for change in changed.changed.iter().filter(|change| change.ids.iter().any(|i| unread.contains(i))) {
            change.try_again(&mut self.link_stamps, changed.uid, &changed.before);
            if let Some(seen) = self.link_stamps.get_mut(&(changed.uid, change.place.clone())) {
                seen.unread = true;
            }
        }
        let mut out = json!({"updated": r["updated"], "ask": [], "modified": []});
        if let Some(warnings) = r.get("warnings") {
            out["warnings"] = warnings.clone();
        }
        Ok(out)
    }

    /// Has the next look no longer see the changes of `changed`, and takes those out of it that another
    /// look took in since. The objects stay as they are.
    pub fn pass_changed_links(&mut self, changed: &mut ChangedLinks) {
        let ChangedLinks { uid, changed: changes, before, after, .. } = changed;
        let uid = *uid;
        changes.retain(|change| {
            let seen = self.link_stamps.get(&(uid, change.place.clone())).and_then(|seen| change.stamp_in(seen));
            let is_new = seen.is_some() && seen == before.get(&change.place).and_then(|seen| change.stamp_in(seen));
            if is_new {
                change.try_again(&mut self.link_stamps, uid, after);
                if let Some(seen) = self.link_stamps.get_mut(&(uid, change.place.clone())) {
                    seen.unread = false;
                }
            }
            is_new
        });
    }

    /// Whether the files of `changed` are still to be read again under Update Links or by request.
    pub fn should_read_changed_links(&self, changed: &ChangedLinks) -> bool {
        changed.asked || self.prefs.update_links == "automatically"
    }

    /// Drops what was read for `changed`. The next look of its document sees the changes again, and
    /// reads the files again if that was asked for.
    pub fn look_again(&mut self, changed: &ChangedLinks) {
        if changed.asked {
            self.link_update_asked.insert(changed.uid);
        }
    }

    /// A completed DCS check is reusable only for the document that supplied its link paths and plate hashes.
    pub(crate) fn scanned_plate_links(&self) -> Option<&PlateChecks> {
        let scan = self.plate_scan.as_ref()?;
        self.active().filter(|st| scan.matches(st)).map(|_| &scan.content.checks)
    }

    /// Reuse the last result across edits that leave the external plate links unchanged.
    pub(crate) fn scanned_plate_links_after_edit(&self, links: &[PlateLink]) -> Option<&PlateChecks> {
        let scan = self.plate_scan.as_ref()?;
        self.active().filter(|st| scan.same_origin(st) && scan.content.links.as_slice() == links).map(|_| &scan.content.checks)
    }

    /// Block until the look in flight has ended (at once when none is running), so that the next
    /// [`Session::poll_link_scan`] applies its stamps and what it compared. A look whose stamps were applied
    /// is still in flight while it compares. A look whose worker stopped without stamps
    /// ends too, and the poll then clears it and returns `None`. For tests that drive the look step
    /// by step.
    pub fn wait_link_scan(&self) {
        let Some(scan) = self.link_scan.as_ref().or(self.link_comparison.as_ref().map(|comparison| &comparison.look)) else { return };
        let (done, finished, ended) = &**scan;
        let guard = done.lock().unwrap_or_else(PoisonError::into_inner);
        drop(finished.wait_while(guard, |_| !ended.load(Ordering::SeqCst)).unwrap_or_else(PoisonError::into_inner));
    }

    /// Compare the stamps of document `uid`'s linked files with the ones last seen and act on
    /// the changed ones as Update Links says (`update`: read them again regardless): the files to read
    /// again, or `{updated: [], ask: [ids], modified: [ids]}`: to offer (Ask When Modified), or left
    /// modified (Manually).
    fn apply_link_stamps(&mut self, uid: u64, now: Vec<(WatchedFile, Option<Stamp>)>, update: bool) -> LinkLook {
        // The document went to the back meanwhile: it's looked at when it's in front again.
        let Some(doc) = self.active().filter(|st| st.uid == uid).map(|st| Arc::clone(&st.doc)) else {
            return LinkLook::Done(no_changes());
        };
        // A drag is in progress: its next preview or cancel would throw an update away while the new
        // stamp stayed recorded. Leave the stamps alone; the first look after the drag sees the change.
        if self.in_interaction() {
            return LinkLook::Done(no_changes());
        }
        // This document's last stamps; those of documents closed for good are dropped. One that can
        // be reopened keeps its own, so a file changed meanwhile is noticed once it is open again.
        let open = self.documents().iter().map(|d| d.uid);
        let open: HashSet<u64> = open.chain(self.closed_documents().iter().map(crate::ClosedDocument::uid)).collect();
        let mut before: HashMap<WatchedPlace, Seen> = HashMap::new();
        self.link_stamps.retain(|(u, p), s| {
            if *u == uid {
                before.insert(p.clone(), s.clone());
                false
            } else {
                open.contains(u)
            }
        });
        self.newer_link_updates.retain(|doc, _| open.contains(doc));
        let mut kept = None;
        let mut changed: Vec<Change> = Vec::new();
        for (file, stamp) in now {
            match (before.get(&file.place), stamp) {
                // Not there right now (an app saving by delete and rename): keep the last stamp.
                (Some(old), None) => {
                    self.link_stamps.insert((uid, file.place), old.clone());
                }
                (old, Some(new)) => {
                    let mut changes = old.map(|o| o.changes(&file, new)).unwrap_or_default();
                    new.leave_out_shown(&mut changes, &doc, &mut kept);
                    // A file that is what it was before the change, or that a command read since, has nothing
                    // left to read.
                    let unread = !changes.is_empty() && old.is_some_and(|o| o.unread);
                    changed.extend(changes);
                    let away = file.away.into_keys().map(|link| (link, new)).collect();
                    self.link_stamps.insert((uid, file.place), Seen { stamp: new, away, unread });
                }
                (None, None) => {}
            }
        }
        let roots = crate::file_access::current().or_else(|| self.active().and_then(|d| d.opened_by.clone()));
        let unread = changed.iter().all(|change| self.link_stamps.get(&(uid, change.place.clone())).is_some_and(|seen| seen.unread));
        let after =
            changed.iter().filter_map(|change| Some((change.place.clone(), self.link_stamps.get(&(uid, change.place.clone()))?.clone()))).collect();
        let changed = ChangedLinks { uid, changed, before, after, roots, asked: update, unread };
        if changed.changed.is_empty() {
            return LinkLook::Done(no_changes());
        }
        if self.should_read_changed_links(&changed) {
            for change in &changed.changed {
                change.try_again(&mut self.link_stamps, uid, &changed.before);
            }
            return LinkLook::Update(changed);
        }
        let mut found = no_changes();
        let kind = if self.prefs.update_links == "askWhenModified" { "ask" } else { "modified" };
        found[kind] = json!(changed.ids());
        LinkLook::Done(found)
    }
}

#[cfg(test)]
mod plate_cache_tests {
    use super::*;
    use vectorcraft_doc::{links::LinkInfo, separated::PlateFile};

    /// A look whose worker does not start leaves its requests to the next look.
    #[test]
    fn a_look_that_does_not_start_keeps_the_requested_update() {
        for (started, asked, checks_requested) in [(false, true, true), (false, true, false), (false, false, true), (true, true, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let uid = s.active().unwrap().uid;
            s.scan_started(uid, started.then(LinkScan::default), asked, checks_requested);
            let case = format!("started {started}, asked {asked}, checks {checks_requested}");
            assert_eq!(s.link_scan.is_some(), started, "{case}");
            assert_eq!(s.link_update_due(), asked && !started, "{case}");
            assert_eq!(s.link_checks_requested, checks_requested && !started, "{case}");
        }
    }

    #[test]
    fn large_plate_scan_reuse_depends_on_links_and_scan_age() {
        let links = |hash: &str| {
            vec![PlateLink {
                ids: vec![NodeId(1)],
                link: LinkInfo::new("drawing.eps"),
                files: vec![PlateFile { name: "plate.C".into(), size: 8 * 1024 * 1024, modified: 0, hash: Some(hash.into()) }],
            }]
        };
        let cached = PlateContent {
            links: links("img0000000000000001"),
            checks: PlateChecks::default(),
            read_bytes: 8 * 1024 * 1024,
            fingerprints: PlateFingerprints::new(),
        };
        let during_cooldown = Duration::from_secs(29);
        assert!(cached.reusable(&links("img0000000000000001"), during_cooldown));
        assert!(!cached.reusable(&links("img0000000000000002"), during_cooldown));
        assert!(!cached.reusable(&links("img0000000000000001"), Duration::from_secs(30)));
    }
}
