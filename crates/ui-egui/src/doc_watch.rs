//! Open documents whose own file another app changes (#3282). The desktop app watches each open
//! document's file with craft's [`FileWatch`] (`Saves::watch`, which Save also asks whether the
//! file changed): a document without unsaved changes reloads in place, as File › Revert does (same
//! tab and view, history cleared), and the status bar says so; one with unsaved changes asks first,
//! once it is in front, and Cancel keeps the changes until the file changes again.
//!
//! - **VectorCraft's own reads and writes** (open, save, Revert, a reload) are recorded with the
//!   watcher ([`FileWatch::known_now`]), so they never count as a change, and a version found before
//!   them is dropped.
//! - **A version with the same contents** (`touch`, a sync tool's attributes, a checkout of
//!   identical bytes) is not a change: the hash of the contents VectorCraft last read or wrote is
//!   kept, taken off the UI thread.
//! - **A half-written file** isn't read: the watcher reads a version once it has stopped changing,
//!   and an SVG must then end its root element (comments and processing instructions may follow),
//!   a PDF (or a `.ai` that holds one) have `%%EOF` near its end, and an EPS have ended any editing
//!   data it began. The writer's next version is looked at again.
//! - **Not while busy:** nothing is applied while a dialog is open, during a drag, while a script
//!   runs, or while a save of any document is being written; the next frame after looks again.
//! - Documents restored by Data Recovery aren't watched: their file isn't what they hold. The web
//!   build has no files, so this module is desktop only.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use craft::host::Wake;
use craft::platform::watch::{Changed, FileStamp, ReadPolicy};
use serde_json::json;
use vectorcraft_engine::cmd::fileio;

use crate::{VectorcraftApp, dialogs};

/// The hash of a version of a document's file: what VectorCraft last read or wrote there.
type Contents = Arc<Mutex<HashMap<u64, (FileStamp, u64)>>>;

/// What the app keeps for its open documents' files.
#[derive(Default)]
pub(crate) struct DocWatch {
    /// The window's context once a frame has run: the watcher's [`Wake`] repaints it.
    ctx: Arc<OnceLock<egui::Context>>,
    /// Each watched document's [`DocState::reverts`](vectorcraft_engine::DocState::reverts) when last
    /// seen: a change means its file was read again (Revert, a reload).
    reverts: HashMap<u64, u64>,
    contents: Contents,
    /// Changes waiting for their document, which has unsaved changes, to come to the front.
    ask: HashMap<u64, Changed<u64>>,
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

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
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

/// Whether an SVG's last tag, after any whitespace, comments and processing instructions, ends
/// its root: `</svg>` (or a prefixed `</x:svg>`), or a root `<svg …/>` with no content. A nested
/// `<svg/>` that a writer paused after looks the same; its reload then fails and is reported, and
/// the writer's next version reloads.
fn svg_is_whole(bytes: &[u8]) -> bool {
    let mut end = bytes.trim_ascii_end();
    loop {
        let start = if end.ends_with(b"-->") {
            rfind(end, b"<!--")
        } else if end.ends_with(b"?>") {
            // An instruction's content may hold `<?` but no `?>`: it starts at the first `<?`
            // after the `?>` before it.
            let body = end.get(..end.len() - 2).unwrap_or_default();
            let after = rfind(body, b"?>").map_or(0, |i| i + 2);
            find(body.get(after..).unwrap_or_default(), b"<?").map(|i| after + i)
        } else {
            break;
        };
        let Some(start) = start else { return false };
        end = end.get(..start).unwrap_or_default().trim_ascii_end();
    }
    let Some(start) = end.iter().rposition(|b| *b == b'<') else { return false };
    let tag = end.get(start + 1..).unwrap_or_default();
    let (name, closing) = match tag.strip_prefix(b"/") {
        Some(name) => (name, true),
        None => (tag, false),
    };
    let name = name.split(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>').next().unwrap_or_default();
    let is_svg = name == b"svg" || name.ends_with(b":svg");
    is_svg && end.ends_with(b">") && (closing || end.ends_with(b"/>"))
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// VectorCraft just read or wrote `uid`'s file at `path`: keep the hash of its contents, so a later
/// version with the same bytes isn't taken for a change. Read off the UI thread (in tests on it);
/// a file that changes meanwhile gets no hash, and its next version counts as a change.
pub(crate) fn note_contents(app: &VectorcraftApp, uid: u64, path: &Path) {
    let Some(stamp) = FileStamp::at(path) else { return };
    let (contents, path) = (Arc::clone(&app.doc_watch.contents), path.to_path_buf());
    let read = move || {
        let Ok(bytes) = std::fs::read(&path) else { return };
        if FileStamp::at(&path) == Some(stamp) {
            contents.lock().unwrap_or_else(PoisonError::into_inner).insert(uid, (stamp, hash(&bytes)));
        }
    };
    if cfg!(test) {
        read();
    } else if std::thread::Builder::new().name("vectorcraft-doc-hash".into()).spawn(read).is_err() {
        log::debug!("doc watch: no thread to hash the document's file");
    }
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
            self.saves.watch.known_now(uid, Path::new(&path));
            note_contents(self, uid, Path::new(&path));
            self.doc_watch.ask.remove(&uid);
        }
        let docs = self.session.documents();
        self.doc_watch.reverts = docs.iter().map(|d| (d.uid, d.reverts)).collect();
        let open = |uid: &u64| docs.iter().any(|d| d.uid == *uid);
        self.doc_watch.ask.retain(|uid, _| open(uid));
        self.doc_watch.contents.lock().unwrap_or_else(PoisonError::into_inner).retain(|uid, _| open(uid));
        let watched: Vec<(u64, std::path::PathBuf)> =
            docs.iter().filter(|d| !d.recovered).filter_map(|d| Some((d.uid, d.path.as_deref()?.into()))).collect();
        self.saves.watch.set(watched);
        self.saves.watch.tick();
        // Not while a dialog may be working on a document, during a drag, while a script runs (it
        // goes on with the document it started with), or while a save is being written (the
        // watcher then learns of the new version first); the changes wait in the watcher.
        if self.any_dialog_open() || self.session.in_interaction() || self.session.script_running() || self.saves.writing() {
            return;
        }
        for change in self.saves.watch.take_changes() {
            self.file_changed(change);
        }
        self.ask_about_changed_file();
    }

    /// A watched file has a new version: reload its document, or ask first when it has unsaved
    /// changes.
    fn file_changed(&mut self, change: Changed<u64>) {
        let Some(st) = self.session.documents().iter().find(|d| d.uid == change.key) else { return };
        let Some(path) = st.path.clone() else { return };
        let Some(bytes) = change.bytes.as_deref() else { return };
        // Still being written (a writer that paused): its next version is looked at.
        if !is_whole(&path, bytes) {
            return;
        }
        let new = hash(bytes);
        {
            let mut contents = self.doc_watch.contents.lock().unwrap_or_else(PoisonError::into_inner);
            let same = contents.get(&change.key).is_some_and(|(_, h)| *h == new);
            contents.insert(change.key, (change.stamp, new));
            if same {
                return;
            }
        }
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
