//! Opening documents off the UI thread (desktop): a file the user asks to open (File › Open, Open
//! Recent, the Home screen, files handed to the app) or picks for File › New from Template… is
//! decoded on a thread of its own, which also reads its linked files and lays out its type, while the
//! status bar shows it, and opens in a new tab once it is ready, as it would at once: the same notes,
//! recent files and errors. When Color Settings changed meanwhile so that the color policies do
//! otherwise with the images of a raster image file, or with the profiles a document is tagged with,
//! they are applied again on such a thread first. An image or a drawing whose CMYK inks became RGB as
//! it was decoded is decoded again there when the working CMYK space changed, and linked files whose
//! inks did are read again. A file that takes longer than
//! [`crate::export_progress::DELAY`] shows a progress window ([`shown`]): its name, a bar (for a PDF
//! of several pages, the pages read and "Page n of N", or "Second reading: page n of N" while they are
//! read again; for a file read in parts, how much of it has been read; else a bar that moves while it
//! is read), Cancel (also Esc, `file.cancelOpen`: the file
//! doesn't open, and a PDF's import stops before its next page) and Continue in Background
//! (`file.openInBackground`: it goes on, shown in the status bar). On wasm (no threads) and in unit
//! tests it opens at once ([`available`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};

use craft::platform::open::same_file;
use serde_json::{Value, json};
use vectorcraft_doc::source::READ_STEP;
use vectorcraft_engine::cancel::{self, CancelToken, ProgressSink};
use vectorcraft_engine::cmd::fileio::{self, FileInput, ReadFile, trimmed};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_engine::{SourceFile, SourceStamp};
use vectorcraft_text::FontWait;

use crate::VectorcraftApp;
use crate::dialogs::import_opens::Held;
use crate::export_progress::Shown;
use crate::placing::ReadOrigin;

/// A file being read.
pub struct Pending {
    /// Where it is.
    pub path: String,
    /// What the status bar shows ("Opening Poster.vectorcraft").
    pub label: String,
    /// It opens as a new untitled document (File › New from Template…), not as the file at `path`.
    pub(crate) template: bool,
    done: Receiver<Result<ReadFile, String>>,
    /// The automation roots in force where the open started: the document is installed under
    /// them too (its links are read as it opens).
    scope: ScopeHandle,
    /// A request of automation opens it, so the notice about an update does not hold it back.
    automated: bool,
    /// Raised by Cancel, on the thread reading the file: an importer plug-in stops.
    token: CancelToken,
    /// Continue in Background: the progress window no longer shows it.
    pub hidden: bool,
    /// [`crate::export_progress::now`] when the read started.
    pub(crate) started: f64,
    /// Runs once the file has been read and opens ([`start_then`]); dropped when opening fails or is canceled.
    then: Option<Then>,
    /// The pages of a PDF the thread has read so far, which the progress window counts.
    pages: Arc<PageCount>,
    /// [`Reading::version`].
    version: Option<SourceStamp>,
    /// The reads of the file as it was before, which go on when this one fails.
    replaces: Outdated,
    /// It opens as a document of its own ([`crate::closed_docs::opening_apart`]).
    pub(crate) apart: bool,
}

/// How far the thread reading a file has got through a PDF's pages: the counts its import
/// reports as [`vectorcraft_pdf::PAGE_STEP`] and [`vectorcraft_pdf::PAGE_AGAIN_STEP`] steps, or
/// through a file read in parts ([`READ_STEP`]). The other steps a read reports are not counted. It
/// also tells while the read waits for the installed fonts.
#[derive(Debug, Default)]
pub(crate) struct PageCount {
    /// The last page step; `None` until an import of more than one page reports.
    last: Mutex<Option<PageStep>>,
    /// How much of a file read in parts has been read, 0 to 1; `None` once all of it has been.
    part: Mutex<Option<f32>>,
    /// The read waits for the installed fonts' first scan.
    fonts: Arc<AtomicBool>,
}

/// A page step as it was reported.
#[derive(Clone, Copy, Debug)]
struct PageStep {
    done: u64,
    total: u64,
    /// The pages are read a second time ([`vectorcraft_pdf::PAGE_AGAIN_STEP`]).
    again: bool,
}

impl PageStep {
    /// How much of the import is done, 0 to 1.
    fn fraction(self) -> f32 {
        (self.done as f64 / self.total as f64) as f32
    }

    /// The line that tells which page is being read.
    fn label(self) -> String {
        let (done, pages) = if self.again { vectorcraft_pdf::pages_read_again(self.done, self.total) } else { (self.done, self.total) };
        let template = if self.again { tl!("Second reading: page {n} of {total}") } else { tl!("Page {n} of {total}") };
        crate::i18n::fmt(template, &[("n", &(done + 1).min(pages).to_string()), ("total", &pages.to_string())])
    }
}

impl PageCount {
    /// The last page step reported; `None` until an import of more than one page reports.
    fn step(&self) -> Option<PageStep> {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How much of a file read in parts has been read, 0 to 1; `None` once all of it has been, and for
    /// any other file.
    fn part(&self) -> Option<f32> {
        *self.part.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How the reading thread's lookups treat the installed fonts' first scan: as this thread's do,
    /// noting while they wait for it.
    fn font_wait(&self) -> FontWait {
        FontWait::current().noting(Arc::clone(&self.fonts))
    }

    /// The sink that counts the page steps and the bytes reported on the reading thread into `count`.
    fn sink(count: &Arc<Self>) -> ProgressSink {
        let count = Arc::clone(count);
        Rc::new(move |done, total, what| {
            if what == READ_STEP {
                // The document is still made of what was read, which reports nothing.
                let part = (done < total).then_some((done as f64 / total as f64) as f32);
                *count.part.lock().unwrap_or_else(PoisonError::into_inner) = part;
                return;
            }
            let again = what == vectorcraft_pdf::PAGE_AGAIN_STEP;
            if total > 0 && (again || what == vectorcraft_pdf::PAGE_STEP) {
                *count.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(PageStep { done: done.min(total), total, again });
            }
        })
    }
}

/// A read running on a job of its own ([`read_on_job`]).
struct Reading {
    done: Receiver<Result<ReadFile, String>>,
    token: CancelToken,
    pages: Arc<PageCount>,
    /// The file's stamp from just before its bytes were read, for a read that a later request for the file can
    /// replace ([`take_outdated`]). `None` for a read with import options or a completion ([`start_then`]), for a
    /// template, and when the stamp isn't known.
    version: Option<SourceStamp>,
}

/// What [`start_then`] runs once the file opens.
pub(crate) type Then = Box<dyn FnOnce(&mut VectorcraftApp) + Send>;

/// The drawing's layouts and units, with its DWG conversion if it has one.
type DrawingInfo = Result<(vectorcraft_cad::DxfInfo, Option<vectorcraft_cad::dwg::Held>), String>;

/// The drawing and the result of reading it before its import options open.
pub(crate) type Conversion = (Held, DrawingInfo);

/// A DWG drawing being converted to DXF, or a large drawing being read from disk, off the UI thread before
/// its import options open ([`convert_drawing`]).
pub struct Converting {
    /// What the status bar shows ("Converting Plan.dwg", "Opening Plan.dxf").
    pub label: String,
    /// Where it is, when it was read from a file.
    pub path: Option<String>,
    /// What that file was when it was read, for a drawing being placed.
    origin: ReadOrigin,
    /// Its name (or path).
    name: String,
    /// The `file.place` params when it is being placed, else `None` (it opens).
    place: Option<Value>,
    /// Where it is placed, when it is placed.
    placed_in: Option<Placement>,
    pub(crate) done: Receiver<Conversion>,
    /// Stops the read.
    token: CancelToken,
    /// The automation roots in force where the open or place started.
    scope: ScopeHandle,
    /// A request of automation opens it, so the notice about an update does not hold it back.
    /// Not set for a drawing being placed.
    automated: bool,
    /// Continue in Background: the progress window no longer shows it.
    hidden: bool,
    /// [`crate::export_progress::now`] when the conversion started.
    started: f64,
    /// As [`Pending::replaces`].
    replaces: Outdated,
}

impl Converting {
    /// Is this drawing being converted for opening?
    pub(crate) fn opens(&self) -> bool {
        self.place.is_none()
    }
}

/// Where a DWG drawing placed while it is converted goes, taken when Place started.
pub(crate) struct Placement {
    /// The document ([`vectorcraft_engine::DocState::uid`]) and its
    /// [`vectorcraft_engine::DocState::reverts`].
    doc: u64,
    reverts: u64,
    /// Where new art went in it.
    pub(crate) insertion: Option<crate::placing::Insertion>,
    /// With `replace`, the object selected to be replaced, as it was.
    pub(crate) replaced: Option<(vectorcraft_doc::NodeId, vectorcraft_doc::Node)>,
}

impl Placement {
    /// Is the document it was placed in still open, unreverted and active?
    pub(crate) fn check(&self, app: &VectorcraftApp) -> Result<(), String> {
        let st = app.session.documents().iter().find(|st| st.uid == self.doc).ok_or("the document it was placed in was closed")?;
        if st.reverts != self.reverts {
            return Err("the document it was placed in was reverted".into());
        }
        if !app.session.doc().is_ok_and(|st| st.uid == self.doc) {
            return Err("the document it was placed in is not the active document".into());
        }
        Ok(())
    }
}

/// The files being read.
#[derive(Default)]
pub struct Opening {
    pub pending: Vec<Pending>,
    /// DWG drawings being converted before their import options open.
    pub converting: Vec<Converting>,
    /// Open documents asked for again while the active one couldn't change: their tabs come to
    /// the front once it can ([`may_switch`]), each in the file access scope it was asked in.
    pub activate: Vec<(String, ScopeHandle)>,
    /// While [`drain_activations`] replays an activation: the replayed request comes forward at
    /// once and leaves the newer queued requests alone.
    pub(crate) replaying_activation: bool,
    /// Files picked together, waiting to open one at a time ([`open_queued`]).
    pub queued: Vec<Queued>,
    pub(crate) queued_in_background: bool,
    /// The stamps of the files being opened, by path, from just before their bytes were read
    /// ([`note_read`]): a file may wait for its import options before it is decoded.
    pub(crate) read_stamps: ReadStamps,
}

/// The stamps of files being opened, by path and by whether the file opens as a document of its own
/// ([`crate::closed_docs::opening_apart`]).
type ReadStamps = BTreeMap<(String, bool), Option<SourceStamp>>;

/// Notes the stamp of the file at `path`, whose bytes are read next to open it: a file replaced
/// from here on counts as changed ([`fileio::ReadFrom`]). A file that waits for its import options, or
/// for the conversion before them, keeps its first stamp, which is no later than any read of it.
/// The stamps of files that no longer open are dropped.
pub(crate) fn note_read(app: &mut VectorcraftApp, path: &str) {
    let mut stamps = std::mem::take(&mut app.opening.read_stamps);
    stamps.retain(|(noted, apart), _| crate::io::read_goes_on(app, noted, None, *apart));
    let apart = crate::closed_docs::is_apart(app);
    let held = !apart && app.opening.converting.iter().any(|c| c.opens() && c.path.as_deref() == Some(path))
        || crate::dialogs::import_opens::waits_for(app, apart, |waiting| waiting == path);
    let key = (path.to_string(), apart);
    if !held || !stamps.contains_key(&key) {
        stamps.insert(key, SourceFile::stamp_of(path));
    }
    app.opening.read_stamps = stamps;
}

/// The file at `path` whose bytes are decoded next to open it, with the stamp [`note_read`] noted, else
/// its stamp now.
pub(crate) fn read_from(app: &VectorcraftApp, path: Option<String>) -> fileio::ReadFrom {
    let apart = crate::closed_docs::is_apart(app);
    let noted = |path: &str| app.opening.read_stamps.get(&(path.to_string(), apart)).copied();
    let stamp = path.as_deref().and_then(|path| noted(path).unwrap_or_else(|| SourceFile::stamp_of(path)));
    fileio::ReadFrom { path, stamp }
}

/// A file picked with others that waits for the one before it ([`open_queued`]).
pub struct Queued {
    /// The file's path, or its name when `bytes` holds its contents.
    name: String,
    /// The contents the browser's picker read, else `None`: the file is read from `name`.
    bytes: Option<Vec<u8>>,
    /// The automation roots in force where the pick was asked.
    scope: ScopeHandle,
    /// Automation asked for the pick ([`VectorcraftApp::automation_asked`]): the file opens as
    /// automation's, so a plug-in among the files asks a question no one can approve.
    automated: bool,
    /// The progress window's Continue in Background was chosen while the file waited
    /// ([`hide_all`]): its read or conversion starts in the status bar only.
    background: bool,
}

/// Queues `files` (paths, or names with the contents the browser read) to open in order
/// ([`open_queued`]), in the caller's file access scope and as the caller's request (a person's or
/// automation's), and opens those that may open now.
pub(crate) fn queue(app: &mut VectorcraftApp, files: impl IntoIterator<Item = (String, Option<Vec<u8>>)>) {
    let (scope, automated) = (ScopeHandle::capture(), app.automation_asked());
    app.opening.queued.extend(files.into_iter().map(|(name, bytes)| Queued { name, bytes, scope: scope.clone(), automated, background: false }));
    open_queued(app);
}

/// Opens the queued files in order, each once the file before it has opened: no file is being
/// read or converted, no plug-in file is being checked in a worker on the web
/// ([`crate::plugin_runs::checks_started`]), and no dialog asks anything ([`may_switch`]). A
/// question an open asks (Import PDF, an importer's options, missing fonts, a plug-in's approval)
/// is answered or canceled before the next file opens, since a second question of the same kind
/// would replace it. File picker continuations also hold the queue. A closed question holds it
/// until its answer is consumed. A failure is reported for its own file, and the rest still open.
pub(crate) fn open_queued(app: &mut VectorcraftApp) {
    while !app.opening.queued.is_empty()
        && app.opening.pending.is_empty()
        && app.opening.converting.is_empty()
        && crate::plugin_runs::checks_started(app) == 0
        && app.shortcuts_dialog.is_none()
        && may_switch(app)
    {
        let Queued { name, bytes, scope, automated, background } = app.opening.queued.remove(0);
        let previous = std::mem::replace(&mut app.opening.queued_in_background, background);
        scope.run(|| {
            crate::file_asks::as_automated(app, automated, |app| match bytes {
                Some(bytes) => crate::io::open_bytes_reporting(app, &name, &fileio::share_file(bytes)),
                None => {
                    let _ = crate::io::open_reporting(app, &name);
                }
            })
        });
        app.opening.queued_in_background = previous;
        // The loop starts a file only when nothing is being read or converted, so whatever is
        // now is this file's.
        if background {
            app.opening.pending.iter_mut().for_each(|p| p.hidden = true);
            app.opening.converting.iter_mut().for_each(|c| c.hidden = true);
        }
    }
}

/// Is a long operation running that should show the busy cursor and status spinner (background
/// save/export with a label, a file opening or being read for Place off the UI thread, a heavy plug-in filter, or an
/// Image Trace)?
pub fn long_operation_busy(app: &VectorcraftApp) -> bool {
    app.background.jobs.iter().any(|j| !j.label.is_empty() && !j.cancelled())
        || !app.opening.pending.is_empty()
        || !app.opening.converting.is_empty()
        || !app.plugin_runs.running.is_empty()
        || app.placing.busy().next().is_some()
        || !app.trace_runs.running.is_empty()
        || crate::retype_runs::any_running(app)
        || app.concept_runs.busy()
}

/// Does opening happen off the UI thread here? Not on wasm (no threads), in unit tests (they look
/// at the document right after asking for it, unless one turns it on: [`tests::with_threads`]), or
/// with `VECTORCRAFT_SYNC_OPEN` set.
#[cfg(not(test))]
pub fn available() -> bool {
    !(cfg!(target_arch = "wasm32") || crate::under_test() || std::env::var_os("VECTORCRAFT_SYNC_OPEN").is_some())
}

#[cfg(test)]
pub fn available() -> bool {
    tests::threads_on()
}

/// Decode `input`, the file at `path` (its bytes, or the file on disk to read in parts), read its
/// linked files and lay out its type on a job of its own ([`fileio::read_for_open`]) →
/// `{background: true, status}`. A job that could not start leaves the result channel closed, which
/// [`poll`] reports.
pub fn start(app: &mut VectorcraftApp, path: &str, input: impl Into<FileInput>) -> Value {
    start_with(app, path, input, Value::Null)
}

/// [`start`] with the `document.open` options in `params` (`importer` and its `params`).
/// The job keeps the buffer of shared bytes unless it has much spare room at the end
/// ([`fileio::trimmed`]).
pub fn start_with(app: &mut VectorcraftApp, path: &str, input: impl Into<FileInput>, params: Value) -> Value {
    start_with_then(app, path, input.into(), params, false, None)
}

/// Start a read with its completion already attached to the pending file.
pub(crate) fn start_with_then(app: &mut VectorcraftApp, path: &str, input: FileInput, params: Value, hidden: bool, then: Option<Then>) -> Value {
    // A plug-in still loading may be the importer that reads the file.
    app.session.finish_plugin_loads();
    let name = path.to_string();
    // Update Links (Preferences › File Handling) applies there as it is set now.
    let update_links = app.session.prefs.update_links == "automatically";
    let low_res_proxy_eps = app.session.prefs.low_res_proxy_eps;
    let open_params = app.session.prefs.with_open_import_choices(&params);
    let scope = ScopeHandle::capture();
    // Another program may replace the file from its read on, also before the job starts.
    let from = read_from(app, Some(path.to_string()));
    let version = from.stamp.filter(|_| then.is_none() && !fileio::gives_import_options(&params));
    let reading = read_on_job(app, scope.clone(), move || {
        // A profile question Edit › Color Settings asks waits for the UI thread.
        fileio::read_input_for_open(&name, input, from, &open_params, update_links, low_res_proxy_eps, true)
    });
    track(app, path, Reading { version, ..reading }, scope, false, hidden, then)
}

/// Decode `input`, the file at `path` picked for File › New from Template…, read its linked files and
/// the fonts next to it and lay out its type on a job of its own ([`fileio::read_for_template`]) →
/// `{background: true, status}`. It then opens as a new untitled document, as
/// [`fileio::open_template`] opens it.
pub(crate) fn start_template(app: &mut VectorcraftApp, path: &str, input: impl Into<FileInput>) -> Value {
    let input = input.into();
    let name = path.to_string();
    // The preferences apply there as they are set now.
    let prefs = fileio::TemplatePrefs::of(&app.session.prefs);
    let scope = ScopeHandle::capture();
    let reading = read_on_job(app, scope.clone(), move || fileio::read_input_for_template(&name, input, Some(&name), &prefs));
    track(app, path, reading, scope, true, false, None)
}

/// Runs `read` on a job of its own, within the automation roots of `scope`. What `read` holds, such as
/// the file's bytes, is dropped before the document is handed over. A job that could not start leaves
/// the result channel closed, which [`poll`] reports.
fn read_on_job(app: &VectorcraftApp, scope: ScopeHandle, read: impl FnOnce() -> vectorcraft_engine::Result<ReadFile> + Send + 'static) -> Reading {
    let (tx, done) = channel();
    let token = CancelToken::new();
    let raised = token.clone();
    let pages = Arc::new(PageCount::default());
    let counted = Arc::clone(&pages);
    let fonts = pages.font_wait();
    app.jobs().spawn(
        "vectorcraft-open",
        Box::new(move || {
            let _fonts = fonts.enter();
            let r = scope
                .run(|| vectorcraft_engine::guard::catch_panic(|| cancel::scope(&raised, Some(PageCount::sink(&counted)), read)))
                .map_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")), |r| r.map_err(|e| e.to_string()));
            // The app may have quit meanwhile: nothing to hand it to.
            let _ = tx.send(r);
        }),
    );
    Reading { done, token, pages, version: None }
}

/// [`start_with`], then `then` once the file opens, after any profile question and remaining read.
/// `then` does not run when opening fails or is canceled.
pub(crate) fn start_then(
    app: &mut VectorcraftApp,
    path: &str,
    bytes: Arc<Vec<u8>>,
    params: Value,
    hidden: bool,
    then: impl FnOnce(&mut VectorcraftApp) + Send + 'static,
) -> Value {
    start_with_then(app, path, bytes.into(), params, hidden, Some(Box::new(then)))
}

/// Do what is left of the read of `file` ([`ReadFile::read_left`]) on a worker under `scope`: after an
/// open question, or once more for color policies that changed since they were applied, or for a
/// working CMYK space that changed since the inks of an image became RGB through it. The file then
/// returns to the normal open flow, which can ask its next question before installing it, and sends it
/// back here when Color Settings changed again meanwhile.
pub(crate) fn continue_read(
    app: &mut VectorcraftApp,
    path: &str,
    mut file: ReadFile,
    scope: ScopeHandle,
    hidden: bool,
    then: Option<Then>,
    read: impl FnOnce(&mut ReadFile) -> vectorcraft_engine::Result<()> + Send + 'static,
) -> Value {
    let template = file.is_template();
    let version = file.file_stamp().filter(|_| then.is_none());
    let reading = read_on_job(app, scope.clone(), move || {
        read(&mut file)?;
        Ok(file)
    });
    track(app, path, Reading { version, ..reading }, scope, template, hidden, then)
}

/// Holds reads of one previous version of a file ([`take_outdated`]). They stop when this is dropped.
#[derive(Default)]
pub(crate) struct Outdated {
    pending: Vec<Pending>,
    converting: Vec<Converting>,
    /// The entries of the conversions in [`Opening::read_stamps`].
    stamps: ReadStamps,
    /// The closed documents that these reads bring back, each with the path its file is read from
    /// ([`crate::closed_docs::follow_replacement`]).
    reopens: Vec<(u64, String)>,
}

impl Drop for Outdated {
    fn drop(&mut self) {
        self.pending.iter().map(|p| &p.token).chain(self.converting.iter().map(|c| &c.token)).for_each(CancelToken::cancel);
    }
}

impl Outdated {
    /// After the file at `path` was asked for again, with the reply `r`: these reads go on when it couldn't be opened, wait
    /// for the outcome of its new read or conversion while that runs and for the answer to its profile question, and stop
    /// when the file has opened or asks for its import options.
    pub(crate) fn end(self, app: &mut VectorcraftApp, path: &str, r: &Result<Value, String>) {
        let Ok(reply) = r else { return self.resume(app) };
        let Opening { pending, converting, .. } = &mut app.opening;
        let read = pending.iter_mut().filter(|p| !p.template && !p.apart && p.path == path).map(|p| &mut p.replaces);
        let converted = converting.iter_mut().filter(|c| c.opens() && c.path.as_deref() == Some(path)).map(|c| &mut c.replaces);
        if let Some(replaces) = read.chain(converted).next_back() {
            *replaces = self;
        } else {
            crate::dialogs::profile_mismatch::hold_replaced(app, reply, self);
        }
    }

    /// After a step in the open of the file that replaces theirs, with the reply `r`: these reads go on when it failed,
    /// wait with the rest of its read, which is entry `next` of [`Opening::pending`], or with its question, and stop when
    /// the file has opened.
    pub(crate) fn follow(self, app: &mut VectorcraftApp, r: &Result<Value, String>, next: usize) {
        match r {
            Err(_) => self.resume(app),
            Ok(reply) if reply["background"] == true => {
                if let Some(read) = app.opening.pending.get_mut(next) {
                    read.replaces = self;
                }
            }
            Ok(reply) => crate::dialogs::profile_mismatch::hold_replaced(app, reply, self),
        }
    }

    /// These reads go on, after the others.
    fn resume(mut self, app: &mut VectorcraftApp) {
        crate::closed_docs::restore_read_paths(app, std::mem::take(&mut self.reopens));
        app.opening.pending.append(&mut self.pending);
        app.opening.converting.append(&mut self.converting);
        app.opening.read_stamps.append(&mut self.stamps);
    }
}

/// Whether the file at `path` is still being read or converted to open without import options ([`Reading::version`]).
pub(crate) fn reading_to_open(app: &VectorcraftApp, path: &str) -> bool {
    app.opening.pending.iter().any(|p| !p.template && !p.apart && p.path == path && p.version.is_some())
        || app.opening.converting.iter().any(|c| c.opens() && c.path.as_deref() == Some(path))
}

/// Takes the reads and conversions that open the file at `path` (`canonical`: its resolved form) off their lists, when
/// the file has been replaced since each of them read it. `None` when one of them has the file as it is now or a
/// version that isn't known ([`Reading::version`]), and when the file waits for the answer to a question. Requests for a
/// document of their own ([`crate::closed_docs::opening_apart`]) go on and do not count.
pub(crate) fn take_outdated(app: &mut VectorcraftApp, path: &str, canonical: Option<&Path>) -> Option<Outdated> {
    let same = |open: &str| same_file(Path::new(open), Path::new(path), canonical);
    if crate::dialogs::profile_mismatch::waits_for(app, false, same) || crate::dialogs::import_opens::waits_for(app, false, same) {
        return None;
    }
    let now = SourceFile::stamp_of(path)?;
    let Opening { pending, converting, read_stamps, .. } = &mut app.opening;
    let reads = |p: &Pending| !p.template && !p.apart && same(&p.path);
    let converts = |c: &Converting| c.opens() && c.path.as_deref().is_some_and(same);
    let noted = |c: &Converting| read_stamps.get(&(c.path.clone()?, false)).copied().flatten();
    let current = |version: Option<SourceStamp>| version.is_none_or(|version| !version.differs_from(now));
    if pending.iter().any(|p| reads(p) && current(p.version)) || converting.iter().any(|c| converts(c) && current(noted(c))) {
        return None;
    }
    let pending: Vec<_> = pending
        .extract_if(.., |p| reads(p))
        .map(|mut p| {
            p.replaces = Outdated::default();
            p
        })
        .collect();
    let converting: Vec<_> = converting
        .extract_if(.., |c| converts(c))
        .map(|mut c| {
            c.replaces = Outdated::default();
            c
        })
        .collect();
    let stamps = converting.iter().filter_map(|c| Some(((c.path.clone()?, false), noted(c)))).collect();
    let read: Vec<_> = pending.iter().map(|p| p.path.as_str()).chain(converting.iter().filter_map(|c| c.path.as_deref())).collect();
    let reopens = crate::closed_docs::follow_replacement(app, path, &read);
    let outdated = Outdated { pending, converting, stamps, reopens };
    clear_status(app, outdated.pending.iter().map(|p| &p.label).chain(outdated.converting.iter().map(|c| &c.label)));
    Some(outdated)
}

/// Convert `file`, the drawing `name` (at `path`, if read from a file, with what it was when
/// it was read), to DXF when it is a DWG and read its layouts and units on a job of its own. Its DXF Import Options
/// open once that is done ([`poll`], [`crate::dialogs::dxf_import::converted`]), to place it with the
/// `file.place` params `place` in the document active now, where new art goes now and, with
/// `replace`, in place of the object selected now, or else to open it.
pub(crate) fn convert_drawing(app: &mut VectorcraftApp, name: &str, file: Held, origin: (Option<String>, ReadOrigin), place: Option<Value>) {
    convert_drawing_with(app, name, file, origin, place, read_drawing);
}

/// The layouts and units of the drawing `file`, with its DWG conversion when it `converts` one. When the
/// file changed meanwhile, the error says that, also where what it holds now can't be read.
fn read_drawing(file: &Held, converts: bool) -> DrawingInfo {
    let held = converts.then(|| vectorcraft_cad::dwg::hold_from(file.source())).transpose();
    let read = held.and_then(|held| Ok((vectorcraft_cad::info_of(file.source())?, held)));
    file.source().finish().map_err(|e| e.to_string())?;
    read
}

/// Runs the drawing reader in a background job under the conversion's cancellation token.
fn convert_drawing_with(
    app: &mut VectorcraftApp,
    name: &str,
    file: Held,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<Value>,
    read: impl FnOnce(&Held, bool) -> DrawingInfo + Send + 'static,
) {
    let replace = place.as_ref().is_some_and(|p| p.get("replace").and_then(Value::as_bool) == Some(true));
    let placed_in = match place {
        Some(_) => app.session.doc().ok().map(|st| Placement {
            doc: st.uid,
            reverts: st.reverts,
            insertion: crate::placing::Insertion::of(app),
            replaced: match &st.selection.objects[..] {
                [id] if replace => st.doc.node(*id).map(|n| (*id, n.clone())),
                _ => None,
            },
        }),
        None => None,
    };
    let (tx, done) = channel();
    // The automation roots in force here are in force there.
    let scope = ScopeHandle::capture();
    let run = scope.clone();
    let token = CancelToken::new();
    let stop = token.clone();
    let converts = crate::dialogs::dxf_import::converts(&file);
    app.jobs().spawn(
        "vectorcraft-dwg",
        Box::new(move || {
            let info = run
                .run(|| cancel::scope(&stop, None, || vectorcraft_engine::guard::catch_panic(|| read(&file, converts))))
                .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")));
            let file = match file {
                Held::Bytes(bytes) => Held::Bytes(trimmed(bytes)),
                on_disk => on_disk,
            };
            // The app may have quit meanwhile: nothing to hand it to.
            let _ = tx.send((file, info));
        }),
    );
    let name_only = fileio::file_name(name);
    // Named `{name}`, whose value `i18n::message` shows as it is, also when a file is named like a message.
    let label = if converts { format!("Converting {name}", name = name_only) } else { format!("Opening {name}", name = name_only) };
    app.status(format!("{label}…"));
    let started = crate::export_progress::now(app);
    let automated = place.is_none() && app.automation_is_acting();
    app.opening.converting.push(Converting {
        label,
        path,
        origin,
        name: name.to_string(),
        place,
        placed_in,
        done,
        token,
        scope,
        automated,
        hidden: false,
        started,
        replaces: Outdated::default(),
    });
}

/// Lists the file being read for `path`, with the token Cancel raises and the pages its thread
/// counts, and tells the status bar → `{background: true, status}`.
fn track(app: &mut VectorcraftApp, path: &str, reading: Reading, scope: ScopeHandle, template: bool, hidden: bool, then: Option<Then>) -> Value {
    let Reading { done, token, pages, version } = reading;
    // Named `{name}`, as in `convert_drawing`.
    let label = format!("Opening {name}", name = fileio::file_name(path));
    let (started, automated) = (crate::export_progress::now(app), app.automation_is_acting());
    let (path, apart) = (path.to_string(), crate::closed_docs::is_apart(app));
    app.opening.pending.push(Pending {
        path,
        label: label.clone(),
        template,
        done,
        scope,
        automated,
        token,
        hidden,
        started,
        then,
        pages,
        version,
        replaces: Outdated::default(),
        apart,
    });
    let status = format!("{label}…");
    app.status(status.clone());
    json!({ "background": true, "status": status })
}

/// May the active document change now ([`poll`])?
pub(crate) fn may_switch(app: &mut VectorcraftApp) -> bool {
    !app.asking_dialog_open() && nothing_holds_document(app)
}

/// [`may_switch`] for a command that automation sends, which the dialogs about the app's own update do not stop
/// ([`VectorcraftApp::dialog_stops_automation`]).
pub(crate) fn may_switch_for_automation(app: &mut VectorcraftApp) -> bool {
    !app.dialog_stops_automation() && nothing_holds_document(app)
}

/// Whether a file may open now: [`may_switch_for_automation`] for one that a request of automation opens (`automated`), else
/// [`may_switch`].
fn may_open(app: &mut VectorcraftApp, automated: bool) -> bool {
    if automated { may_switch_for_automation(app) } else { may_switch(app) }
}

/// Whether no question that is not shown yet, and no edit in progress, holds the active document in place.
fn nothing_holds_document(app: &mut VectorcraftApp) -> bool {
    // Deferred questions and unconsumed answers still belong to the current file, even when
    // no dialog is visibly asking.
    if app.file_asks.waiting_for_pick()
        || app.plugin_dialog.is_some()
        || app.pending_plugin_install.is_some()
        || !app.import_opens.is_empty()
        || file_question_waits(app)
    {
        return false;
    }
    !crate::canvas::edit_in_progress(app)
}

/// Whether a dialog asks something, or an opened file's question waits ([`file_question_waits`]).
fn asks_about_file(app: &mut VectorcraftApp) -> bool {
    app.asking_dialog_open() || file_question_waits(app)
}

/// Whether an opened file's question about its profile or fonts waits to be asked or for its answer to be used.
fn file_question_waits(app: &mut VectorcraftApp) -> bool {
    app.pending_profile_open.is_some() || !app.queued_profile_opens.is_empty() || crate::dialogs::missing_fonts::waiting(app)
}

/// Whether files are being read, wait their turn or have questions left to answer, so that a message about one of them
/// may still come.
pub(crate) fn under_way(app: &mut VectorcraftApp) -> bool {
    can_cancel(app) || !app.opening.activate.is_empty() || asks_about_file(app)
}

/// Takes the requests that wait to show the file at `path` off the list. `canonical` is that path with its links
/// resolved. Requests for other files stay.
pub(crate) fn drop_waiting(app: &mut VectorcraftApp, path: &str, canonical: Option<&Path>) {
    app.opening.activate.retain(|(waiting, _)| !same_file(Path::new(waiting), Path::new(path), canonical));
}

/// Replays queued activations in order and returns whether the active document may still change.
/// While a script is running, leaves the queue untouched and returns `false`.
pub(crate) fn drain_activations(app: &mut VectorcraftApp) -> bool {
    // One at a time: a document that opens again (closed meanwhile) may ask about its links or
    // fonts, and the rest wait for that dialog too.
    loop {
        if app.session.script_running() || !may_switch(app) {
            return false;
        }
        if app.opening.activate.is_empty() {
            return true;
        }
        let (path, scope) = app.opening.activate.remove(0);
        let was_replaying = std::mem::replace(&mut app.opening.replaying_activation, true);
        // Restore the flag before the frame's panic handler takes over.
        let replay = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Closed meanwhile, it opens again; a failure is reported to the user there.
            let _ = scope.run(|| crate::io::open_reporting(app, &path));
        }));
        app.opening.replaying_activation = was_replaying;
        if let Err(payload) = replay {
            std::panic::resume_unwind(payload);
        }
    }
}

/// Open the files that are ready (each frame). Not while a dialog is open: a document that opens
/// becomes the active one, and the dialog's OK acts on the active document (#1694: Save As
/// options confirmed after another file had finished opening saved that file's art under the
/// first one's name). The files wait, their status line too, until the dialog is closed. Nor while
/// an interaction is open (a drag, a slider's preview, or a tool's preview between its clicks) or
/// a tool is busy with a drag of its own while the pointer button is held: a document that opens
/// cancels it. A tool that is busy while the button is not held and no interaction is open is
/// waiting between its clicks (the Dimension tool after its first point): the file opens, and the
/// tool starts afresh, as when the user switches documents. A file sent back to a job
/// ([`continue_read`]) opens in a later frame, even when that job has ended by now. While the notice about an
/// update is the only dialog, the files that a request of automation opens go ahead and the others wait ([`may_open`]).
pub fn poll(app: &mut VectorcraftApp) {
    let all = drain_activations(app);
    if !all && (app.session.script_running() || !may_switch_for_automation(app)) {
        return;
    }
    // A drawing that has been converted or read asks for its import options. This returned above while
    // another file asks for its own or waits to, so no open dialog is replaced.
    let mut i = 0;
    while let Some(c) = app.opening.converting.get(i) {
        if !all && !c.automated {
            i += 1;
            continue;
        }
        let r = match c.done.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => {
                i += 1;
                continue;
            }
            Err(TryRecvError::Disconnected) => {
                (Held::Bytes(Arc::default()), Err("the drawing stopped being converted (please report this bug)".to_string()))
            }
        };
        let c = app.opening.converting.remove(i);
        // The status bar no longer says it is converting.
        if app.ui.status == format!("{}…", c.label) {
            app.ui.status.clear();
        }
        // A drawing being placed is placed in the document it was placed in, which becomes the
        // active one again, as [`crate::placing`] places files read off the UI thread; it is not
        // placed when that document was closed or reverted meanwhile.
        if let Some(placement) = &c.placed_in {
            let name = fileio::file_name(&c.name);
            if let Some(d) = app.session.documents().iter().position(|st| st.uid == placement.doc && st.reverts == placement.reverts) {
                app.session.set_active(d);
            }
            if let Err(e) = placement.check(app) {
                app.status(format!("Couldn't place {name}: {e}"));
                continue;
            }
        }
        let failed = r.1.is_err();
        c.scope.run(|| crate::dialogs::dxf_import::converted(app, &c.name, r, (c.path, c.origin), c.place.as_ref(), c.placed_in, c.hidden));
        if failed {
            c.replaces.resume(app);
        }
        if !may_open(app, c.automated) {
            return;
        }
    }
    let mut i = 0;
    // The reads at the end of the list past this many were sent back to a job below.
    let mut listed = app.opening.pending.len();
    while i < listed
        && let Some(p) = app.opening.pending.get(i)
    {
        if !all && !p.automated {
            i += 1;
            continue;
        }
        let r = match p.done.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => {
                i += 1;
                continue;
            }
            Err(TryRecvError::Disconnected) => Err("the file stopped being read (please report this bug)".to_string()),
        };
        let p = app.opening.pending.remove(i);
        listed -= 1;
        let automated = p.automated;
        finish_pending(app, p, r);
        // A file that opened and asks about its links or fonts holds back the others too.
        if !may_open(app, automated) {
            return;
        }
    }
    // The next of the files picked together, once the one before it has opened.
    open_queued(app);
}

/// [`finish`] of the read `p`, which gave `r`. The reads that it replaces go on when the file couldn't be opened, and wait
/// for the rest of its read when that goes on in a job, and for the answer when it asks about its profile.
fn finish_pending(app: &mut VectorcraftApp, p: Pending, r: Result<ReadFile, String>) {
    clear_status(app, std::iter::once(&p.label));
    let remaining = app.opening.pending.len();
    let result = p.scope.run(|| crate::closed_docs::opening_apart(app, p.apart, |app| finish(app, &p.path, r, p.hidden, p.then)));
    // A read sent back to a job keeps its origin.
    for next in app.opening.pending.iter_mut().skip(remaining) {
        next.automated = p.automated;
    }
    p.replaces.follow(app, &result, remaining);
}

/// The progress window's Cancel: the files being read, the files picked with them that wait their
/// turn ([`queue`]) and the files that wait to ask for their import options don't open, and the
/// drawings being converted or read don't open or place.
/// A PDF page import stops before its next page, reading linked files and drawings stops, and converting
/// the colors of an image file stops. An importer plug-in stops between two slices of its budget. Other
/// built-in readers and conversions run to completion, and their results are dropped. Returns
/// `{cancelled: n}`.
pub fn cancel_all(app: &mut VectorcraftApp) -> Value {
    let unanswered = cancel_unanswered(app);
    let cancelled = std::mem::take(&mut app.opening.pending);
    let placing = std::mem::take(&mut app.opening.converting);
    for token in cancelled.iter().map(|p| &p.token).chain(placing.iter().map(|c| &c.token)) {
        token.cancel();
    }
    clear_status(app, cancelled.iter().map(|p| &p.label).chain(placing.iter().map(|c| &c.label)));
    let read: Vec<&str> = cancelled.iter().filter(|p| !p.apart).map(|p| p.path.as_str()).collect();
    crate::closed_docs::reads_canceled(app, &read);
    json!({ "cancelled": cancelled.len() + placing.len() + unanswered })
}

/// Drops the files that wait ([`files_wait`]) and returns how many there were. The files being read
/// still open, and the drawings being placed are still placed.
pub(crate) fn cancel_unanswered(app: &mut VectorcraftApp) -> usize {
    let (opening, placing): (Vec<_>, Vec<_>) = std::mem::take(&mut app.opening.converting).into_iter().partition(Converting::opens);
    app.opening.converting = placing;
    opening.iter().for_each(|c| c.token.cancel());
    clear_status(app, opening.iter().map(|c| &c.label));
    let asking = app.import_opens.cancel_waiting();
    let read: Vec<&str> = opening.iter().map(|c| c.path.as_deref()).chain(asking.iter().map(Option::as_deref)).flatten().collect();
    crate::closed_docs::reads_canceled(app, &read);
    opening.len() + std::mem::take(&mut app.opening.queued).len() + asking.len()
}

/// The status bar no longer says that a file with one of the `labels` is opening or converting.
fn clear_status<'a>(app: &mut VectorcraftApp, mut labels: impl Iterator<Item = &'a String>) {
    if labels.any(|label| app.ui.status == format!("{label}…")) {
        app.ui.status.clear();
    }
}

/// Can a pending read, conversion, or waiting file ([`files_wait`]) be canceled?
pub fn can_cancel(app: &VectorcraftApp) -> bool {
    !app.opening.pending.is_empty() || !app.opening.converting.is_empty() || files_wait(app)
}

/// Do files wait their turn: files picked together ([`queue`]), files that ask for their import
/// options once another one's dialog closes, or DWG drawings being converted to open, which ask after
/// that?
pub(crate) fn files_wait(app: &VectorcraftApp) -> bool {
    !app.opening.queued.is_empty() || !app.import_opens.is_empty() || app.opening.converting.iter().any(Converting::opens)
}

/// The progress window's Continue in Background: the files go on being read, and the drawings
/// converted, shown in the status bar only, and the files picked with them that wait their turn
/// ([`queue`]) are read in the status bar only too → `{hidden: n}`.
pub fn hide_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for background in app.opening.queued.iter_mut().map(|q| &mut q.background) {
        if !*background {
            *background = true;
            n += 1;
        }
    }
    for hidden in app.opening.pending.iter_mut().map(|p| &mut p.hidden).chain(app.opening.converting.iter_mut().map(|c| &mut c.hidden)) {
        if !*hidden {
            *hidden = true;
            n += 1;
        }
    }
    json!({ "hidden": n })
}

/// Is a file being read, or a DWG drawing being converted, that the progress window shows?
pub fn any_shown(app: &VectorcraftApp) -> bool {
    app.opening.pending.iter().any(|p| !p.hidden) || app.opening.converting.iter().any(|c| !c.hidden)
}

/// What the progress window says the read of a file does: with `fonts`, it waits for the installed
/// fonts' first scan.
pub(crate) fn reading_step(fonts: bool) -> String {
    if fonts { tl!("Loading fonts…") } else { tl!("Reading the file…") }.to_string()
}

/// The progress window's entry for the first file being read, or drawing being converted, it
/// shows.
pub(crate) fn shown(app: &mut VectorcraftApp) -> Option<Shown> {
    // These questions hold pending reads in `may_switch`. Give them the dialog slot even
    // while another read is pending, or progress and the question wait for each other.
    if !app.queued_profile_opens.is_empty() || !app.import_opens.is_empty() || crate::dialogs::missing_fonts::waiting(app) {
        return None;
    }
    let pending = app.opening.pending.iter().filter(|p| !p.hidden).map(|p| (&p.label, p.started, Some(&p.pages)));
    let converting = app.opening.converting.iter().filter(|c| !c.hidden).map(|c| (&c.label, c.started, None));
    let waiting: Vec<_> = pending.chain(converting).collect();
    let &(label, started, read) = waiting.first()?;
    // A PDF of several pages counts them, and a file read in parts fills the bar as it is read; any
    // other file shows a moving bar. The bar and the count are of one report.
    let pages = read.and_then(|p| p.step());
    let fraction = pages.map(PageStep::fraction).or_else(|| read.and_then(|p| p.part()));
    let fonts = read.is_some_and(|p| p.fonts.load(Ordering::Acquire));
    // The files picked with it that wait their turn are counted too.
    let more = waiting.len() - 1 + app.opening.queued.len();
    Some(Shown {
        title: format!("{}…", crate::i18n::msg(label)),
        step: reading_step(fonts),
        fraction,
        counts: pages.map(PageStep::label),
        queued: (more > 0).then(|| crate::i18n::tn(more as u64, "{n} more file waiting", "{n} more files waiting").to_string()),
        started,
        cancel: "file.cancelOpen",
        hide: Some("file.openInBackground"),
    })
}

/// Open a file read off the UI thread, as [`crate::io::open_reporting`] opens one read at once,
/// after the profile question Edit › Color Settings asks about it, if any
/// ([`crate::dialogs::profile_mismatch::open_or_ask_then`]).
/// `then` runs once it has opened; when the rest of its read goes on off the UI thread, it waits for that. → the reply of
/// the open, also when the file waits for an answer or for the rest of its read; an error is reported.
fn finish(app: &mut VectorcraftApp, path: &str, r: Result<ReadFile, String>, hidden: bool, then: Option<Then>) -> Result<Value, String> {
    use crate::dialogs::profile_mismatch::{OpenRead, open_or_ask_then};
    r.and_then(|file| open_or_ask_then(app, file, Some(path.to_string()), OpenRead::Background { hidden }, then))
        .inspect_err(|e| crate::io::report_open_error(app, &fileio::file_name(path), e))
}

/// Wait until every file being opened has been read, keeping each result for [`poll`].
#[cfg(any(test, feature = "testing"))]
pub(crate) fn wait_read(app: &mut VectorcraftApp) {
    for p in &mut app.opening.pending {
        let (tx, done) = std::sync::mpsc::channel();
        // A reader that stopped without a result leaves the new channel closed too.
        if let Ok(r) = p.done.recv() {
            let _ = tx.send(r);
        }
        p.done = done;
    }
}

#[cfg(test)]
pub(crate) mod tests;
