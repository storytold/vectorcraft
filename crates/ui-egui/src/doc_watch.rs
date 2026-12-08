//! Open documents whose own file another app changes (#3282). The desktop app watches each open
//! document's file with craft's [`FileWatch`] (`Saves::watch`, which Save also asks whether the
//! file changed): a document without unsaved changes reloads in place, as File › Revert does (same
//! tab and view, history cleared), and the status bar says so; one with unsaved changes asks first,
//! once it is in front, and Cancel keeps the changes until the file changes again.
//!
//! - **VectorCraft's own reads and writes** (open, save, Revert, a reload) are recorded with the
//!   watcher (`Saves::known_now`), so they never count as a change, and a version found before
//!   them is dropped.
//! - **A version with the same contents** (`touch`, a sync tool's attributes, a checkout of
//!   identical bytes) is not a change: the watcher compares the file with the digest it keeps of
//!   the bytes VectorCraft last read or wrote ([`FileWatch::check_disk`], off the UI thread).
//! - **A version that is no longer the file's** when its turn comes (a newer one was written, or
//!   VectorCraft saved over it or to another file meanwhile) is dropped.
//! - **A half-written file** isn't read: the watcher reads a version once it has stopped changing,
//!   and an SVG must then have ended its root element and whatever follows it, a PDF (or a `.ai`
//!   that holds one) have `%%EOF` near its end, and an EPS have ended any editing data it began.
//!   The writer's next version is looked at again.
//! - **Not while busy:** nothing is applied while a dialog is open, during a drag, while a script
//!   runs, or while a save of any document is being written; the next frame after looks again.
//!   Meanwhile only the newest version of each document is kept, however often its file is written.
//! - Documents restored by Data Recovery aren't watched: their file isn't what they hold. The web
//!   build has no files, so this module is desktop only.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use craft::host::Wake;
use craft::platform::watch::{Changed, DiskCheck, FileStamp, ReadPolicy};
use serde_json::json;
use vectorcraft_engine::cmd::fileio;

use crate::{VectorcraftApp, dialogs};

/// What the app keeps for its open documents' files.
#[derive(Default)]
pub(crate) struct DocWatch {
    /// The window's context once a frame has run: the watcher's [`Wake`] repaints it.
    ctx: Arc<OnceLock<egui::Context>>,
    /// Each watched document's [`DocState::reverts`](vectorcraft_engine::DocState::reverts) when last
    /// seen: a change means its file was read again (Revert, a reload).
    reverts: HashMap<u64, u64>,
    /// New versions being compared with the bytes their document came from.
    checking: HashMap<u64, (Changed<u64>, DiskCheck)>,
    /// Changes waiting for their document, which has unsaved changes, to come to the front.
    ask: HashMap<u64, Changed<u64>>,
    /// The newest version found of each document while the app was busy (see
    /// [`VectorcraftApp::tick_doc_watch`]), for the next frame that isn't.
    held: HashMap<u64, Changed<u64>>,
}

impl DocWatch {
    /// Runs a frame when the watcher found a new version.
    pub(crate) fn wake(&self) -> Wake {
        let ctx = Arc::clone(&self.ctx);
        Wake::new(move || {
            if let Some(ctx) = ctx.get() {
                ctx.request_repaint();
            }
        })
    }

    /// VectorCraft just wrote document `uid`'s file (a save): a version found before that and
    /// kept while the app was busy is older than the document.
    pub(crate) fn saved(&mut self, uid: u64) {
        self.held.remove(&uid);
    }

    /// Tests: how many versions are kept for when the app is no longer busy.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.held.len()
    }
}

/// What the watcher reads of a changed file: the whole of it, once settled. Whether it is a whole
/// document depends on its format, which [`is_whole`] tells on the UI side.
pub(crate) fn read_policy() -> ReadPolicy {
    ReadPolicy::Whole { tail: 0, complete: Arc::new(|_| true) }
}

/// Whether `bytes` end as a whole file of `path`'s format does; formats without a known ending
/// are whole once the file stopped changing.
pub(crate) fn is_whole(path: &str, bytes: &[u8]) -> bool {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    match ext.as_str() {
        "svg" => svg_is_whole(bytes),
        "pdf" | "ai" | "eps" => pdf_or_postscript_is_whole(bytes),
        _ => true,
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A PDF (a `.pdf`, or a `.ai` that holds one) is whole once `%%EOF` is in its last KiB, where the
/// format puts it. PostScript has no such end: an EPS may keep editing data or a preview after
/// `%%EOF`, or have none, so it is whole once it stopped changing, unless it began editing data
/// (`%AI9_PrivateDataBegin`) that it hasn't ended.
fn pdf_or_postscript_is_whole(bytes: &[u8]) -> bool {
    let head = bytes.get(..bytes.len().min(1024)).unwrap_or(bytes);
    if find(head, b"%PDF-").is_some() {
        let tail = bytes.get(bytes.len().saturating_sub(1024)..).unwrap_or(bytes);
        return find(tail, b"%%EOF").is_some();
    }
    match find(bytes, b"%AI9_PrivateDataBegin") {
        Some(begin) => find(bytes.get(begin..).unwrap_or_default(), b"%AI9_PrivateDataEnd").is_some(),
        None => true,
    }
}

/// Whether an SVG's root element has ended, and nothing after it is cut off. The markup is walked
/// from the start, counting the elements that are open: comments, processing instructions, CDATA
/// sections, the DOCTYPE and quoted attribute values are stepped over whole, so a `<`, a `>` or a
/// tag inside one of them is not taken for markup, and a nested `<svg>` that ended is not taken
/// for the root. A file that is not well formed in another way counts as whole: reading it says why.
fn svg_is_whole(bytes: &[u8]) -> bool {
    let (mut rest, mut open, mut rooted) = (bytes, 0usize, false);
    while let Some(at) = rest.iter().position(|b| *b == b'<') {
        rest = rest.get(at..).unwrap_or_default();
        let after = |from: usize, close: &[u8]| find(rest.get(from..).unwrap_or_default(), close).map(|i| from + i + close.len());
        let (end, element) = if rest.starts_with(b"<!--") {
            (after(4, b"-->"), false)
        } else if rest.starts_with(b"<![CDATA[") {
            (after(9, b"]]>"), false)
        } else if rest.starts_with(b"<?") {
            (after(2, b"?>"), false)
        } else {
            (tag_end(rest), !rest.starts_with(b"<!"))
        };
        // Cut inside a tag, a comment, an instruction or a CDATA section.
        let Some(end) = end else { return false };
        let tag = rest.get(..end).unwrap_or_default();
        if tag.starts_with(b"</") {
            open = open.saturating_sub(1);
        } else if element {
            rooted = true;
            if !tag.ends_with(b"/>") {
                open += 1;
            }
        }
        rest = rest.get(end..).unwrap_or_default();
    }
    rooted && open == 0
}

/// Where the tag (or DOCTYPE) that `tag` starts with ends, after its `>`: a `>` in a quoted value
/// or in a DOCTYPE's internal subset (`[ … ]`, whose comments are stepped over) doesn't end it.
/// `None` when it is cut off.
fn tag_end(tag: &[u8]) -> Option<usize> {
    let (mut quote, mut subset, mut i) = (None, 0usize, 0usize);
    while let Some(b) = tag.get(i).copied() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if subset > 0 && tag.get(i..).is_some_and(|t| t.starts_with(b"<!--")) => {
                i += 4 + find(tag.get(i + 4..)?, b"-->")? + 2;
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'[' => subset += 1,
                b']' => subset = subset.saturating_sub(1),
                b'>' if subset == 0 => return Some(i + 1),
                _ => {}
            },
        }
        i += 1;
    }
    None
}

impl VectorcraftApp {
    /// Each frame: tells the watcher which files to watch and acts on the versions it found.
    pub(crate) fn tick_doc_watch(&mut self, ctx: &egui::Context) {
        let _ = self.doc_watch.ctx.get_or_init(|| ctx.clone());
        // Read again by VectorCraft (Revert, or a reload below): that version is its own.
        let reread: Vec<(u64, String)> = self
            .session
            .documents()
            .iter()
            .filter(|d| self.doc_watch.reverts.get(&d.uid).is_some_and(|r| *r != d.reverts))
            .filter_map(|d| Some((d.uid, d.path.clone()?)))
            .collect();
        for (uid, path) in reread {
            self.saves.known_now(uid, Path::new(&path));
            self.doc_watch.checking.remove(&uid);
            self.doc_watch.ask.remove(&uid);
            self.doc_watch.held.remove(&uid);
        }
        // Opened by a command that doesn't go through `io::open::opened` (Edit Original of a
        // placed document, a script): the version it was read from is recorded here, or no change
        // to its file would count as one.
        let unrecorded: Vec<(u64, String)> = self
            .session
            .documents()
            .iter()
            .filter(|d| !d.recovered && !self.saves.has_version(d.uid))
            .filter_map(|d| Some((d.uid, d.path.clone()?)))
            .collect();
        for (uid, path) in unrecorded {
            self.saves.known_now(uid, Path::new(&path));
        }
        let docs = self.session.documents();
        self.doc_watch.reverts = docs.iter().map(|d| (d.uid, d.reverts)).collect();
        let open = |uid: &u64| docs.iter().any(|d| d.uid == *uid);
        self.doc_watch.ask.retain(|uid, _| open(uid));
        self.doc_watch.checking.retain(|uid, _| open(uid));
        self.doc_watch.held.retain(|uid, _| open(uid));
        let watched: Vec<(u64, std::path::PathBuf)> =
            docs.iter().filter(|d| !d.recovered).filter_map(|d| Some((d.uid, d.path.as_deref()?.into()))).collect();
        self.saves.watch.set(watched);
        self.saves.watch.tick();
        // The watcher keeps every version it found, each with its file's bytes, until they are
        // taken. They are taken each frame, and a newer version of a document replaces the older
        // ones, compared or waiting to be asked about included: one buffer a document is kept,
        // however often its file is written while the app is busy.
        for change in self.saves.watch.take_changes() {
            self.doc_watch.checking.remove(&change.key);
            self.doc_watch.ask.remove(&change.key);
            self.doc_watch.held.insert(change.key, change);
        }
        // Not while a dialog may be working on a document, during a drag, while a script runs (it
        // goes on with the document it started with), or while a save is being written, by its
        // flow or by a background job, canceled or not, until its result is applied: the versions
        // wait in `held`, and a save's result drops the one found before it ([`DocWatch::saved`]),
        // as the watcher drops a version found before the app's own.
        if self.any_dialog_open()
            || self.session.in_interaction()
            || self.session.script_running()
            || self.saves.writing()
            || self.background.pending(crate::background::Kind::Save)
        {
            return;
        }
        for change in std::mem::take(&mut self.doc_watch.held).into_values() {
            self.file_changed(change);
        }
        // The comparisons that have answered; the watcher's wake runs a frame for the others.
        let answered: Vec<(u64, bool)> = self.doc_watch.checking.iter_mut().filter_map(|(uid, (_, check))| Some((*uid, check.answer()?))).collect();
        for (uid, differs) in answered {
            if let Some((change, _)) = self.doc_watch.checking.remove(&uid) {
                self.file_compared(change, differs);
            }
        }
        self.ask_about_changed_file();
    }

    /// A watched file has a new version: once it is whole, it is compared with the bytes its
    /// document came from. An older version still being compared, or waiting to be asked about,
    /// is no longer the file's.
    fn file_changed(&mut self, change: Changed<u64>) {
        self.doc_watch.checking.remove(&change.key);
        self.doc_watch.ask.remove(&change.key);
        let Some(st) = self.session.documents().iter().find(|d| d.uid == change.key) else { return };
        let Some(path) = st.path.as_deref() else { return };
        // Still being written (a writer that paused): its next version is looked at.
        if !change.bytes.as_deref().is_some_and(|bytes| is_whole(path, bytes)) {
            return;
        }
        let check = self.saves.watch.check_disk(&change.key, &change.path, None);
        self.doc_watch.checking.insert(change.key, (change, check));
    }

    /// Whether `change` is still the version of its document's file: the document still uses that
    /// file (no Save As since), and the file hasn't been written since, by another app (the
    /// watcher reports that version next) or by a save of VectorCraft's.
    fn still_the_files(&self, change: &Changed<u64>) -> bool {
        let uses = self.session.documents().iter().any(|d| d.uid == change.key && d.path.as_deref().map(Path::new) == Some(change.path.as_path()));
        uses && FileStamp::at(&change.path) == Some(change.stamp)
    }

    /// The comparison of a new version answered: reload its document, or ask first when it has
    /// unsaved changes.
    fn file_compared(&mut self, change: Changed<u64>, differs: bool) {
        // The bytes the document was read from or saved as (a `touch`, a sync tool): no change.
        if !differs || !self.still_the_files(&change) {
            return;
        }
        let Some(st) = self.session.documents().iter().find(|d| d.uid == change.key) else { return };
        if st.is_dirty() {
            self.doc_watch.ask.insert(change.key, change);
            return;
        }
        self.reload_changed(change);
    }

    /// Replaces the document with the version `change` of its file.
    fn reload_changed(&mut self, change: Changed<u64>) {
        let docs = self.session.documents();
        let Some(index) = docs.iter().position(|d| d.uid == change.key) else { return };
        let Some(bytes) = change.bytes.as_deref() else { return };
        let name = docs.get(index).map(|d| d.title()).unwrap_or_default();
        match fileio::reload_with(&mut self.session, index, bytes) {
            Ok(_) => {
                // This version is the document's own now (Save no longer asks about it).
                self.saves.watch.known_as(change.key, &change.path, Some(change.stamp));
                if let Some(st) = self.session.document_mut(change.key) {
                    self.doc_watch.reverts.insert(change.key, st.reverts);
                }
                self.sync_views();
                self.status(crate::i18n::fmt(tl!("Reloaded “{name}”: it changed on disk"), &[("name", &name)]));
            }
            // Can't be read (broken, or a format whose end can't tell an unfinished write): the
            // document stays as it is until the file changes again.
            Err(e) => self.status(e.to_string()),
        }
    }

    /// The document in front has unsaved changes and its file changed: ask whether to read it
    /// again; OK runs `file.revert`, Cancel keeps the changes. A document whose changes were undone
    /// meanwhile just reloads.
    fn ask_about_changed_file(&mut self) {
        let Some(st) = self.session.active() else { return };
        let (uid, dirty, name) = (st.uid, st.is_dirty(), st.title());
        let Some(change) = self.doc_watch.ask.remove(&uid) else { return };
        if !self.still_the_files(&change) {
            return;
        }
        if !dirty {
            self.reload_changed(change);
            return;
        }
        let message = crate::i18n::fmt(tl!("“{name}” changed on disk. Reload it?"), &[("name", &name)]);
        dialogs::confirm::ask_in_document(
            self,
            &message,
            tl!("Changes made since it was last saved will be lost."),
            "file.revert",
            json!({ "confirmed": true }),
        );
    }
}
