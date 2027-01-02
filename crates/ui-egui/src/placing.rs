//! Placing files off the UI thread (desktop): a file the user places (the Place dialog's OK, a file
//! dropped on the canvas, the OK of the PDF, DXF and text import options Place asks for) is read and
//! decoded on a thread that reads one file at a time while the status bar shows it, and is placed in
//! the document it was placed in once it is ready, as it would be at once: the same object, undo
//! step, selection and errors. The files the Place dialog loads the place cursor with are read, and
//! their thumbnails made, the same way, and so is the file each click or drag of the place cursor
//! places. A Paste the user gives decodes another app's bitmap on the same thread, and runs once it
//! is decoded ([`adopt_for_paste`]). Embed Image and Break Link read the files of images that show their
//! preview, and convert the images Color Settings' policies change, on it too, and run once that is done
//! ([`embed`]). Relink and Replace Image read and decode the files they point images at the same way
//! ([`relink`]), and so does Update Link with the files it reads again ([`update`]). Files are read and placed
//! in the order they were started. The watch of linked files reads those that changed on disk on a thread of
//! its own for each document ([`update_changed`]), so a slow one does not hold up what the user starts or
//! the other documents. `file.place`, `file.place.queue`, `links.embed`, `links.relink`, `links.update` and
//! `edit.paste*` from MCP and scripts run at once, and so does all of that on wasm (no threads), with
//! `VECTORCRAFT_SYNC_OPEN` set, and in unit tests that do not set `off_the_ui_thread` ([`available`]).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
pub(crate) use vectorcraft_ui_dialogs::placing::Taken;

use craft::ui::dialog::{DialogId, dialog_id};
use serde_json::{Value, json};
use vectorcraft_engine::cancel::{self, CancelToken};
use vectorcraft_engine::cmd::clipboard::{Clipboard, Flavour, ImageRead, ImageWork};
use vectorcraft_engine::cmd::fileio::{self, ImagePolicies};
use vectorcraft_engine::cmd::links::{EmbedLinks, EmbedRead, EmbedShown, RelinkLinks, RelinkRead, UpdateJob, UpdateRead};
use vectorcraft_engine::cmd::place::{PlaceJob, PlaceRead, QueueRead};
use vectorcraft_engine::cmd::{check_paste, reading_saved_step};
use vectorcraft_engine::file_access::{ScopeHandle, check_read_opened};
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_engine::link_watch::{ChangedLinks, FollowLinks, FollowedLinks};
use vectorcraft_engine::{SourceFile, SourceStamp};
use vectorcraft_text::FontWait;

use crate::VectorcraftApp;
use crate::background::Lane;
use crate::dialogs::import_opens::Held;
use crate::export_progress::Shown;
use crate::sysclip::{ArtPaste, CopySource, DecodedCopy, SystemPaste};

/// What runs after a relink's files were read. It gets the objects relinked since ([`Pending::links`]).
type AfterRelink = Box<dyn FnOnce(&mut VectorcraftApp, BTreeSet<u64>) + Send>;

/// What was read: one file to place (and where new art went when it was placed), the files to load
/// the place cursor with (and whether they ask for their import options when placed), a bitmap
/// to paste, a paste whose question was answered, the images to embed (and what embeds them), the
/// files to relink objects to (and what relinks them), or the linked files to show again (and what
/// updates their objects).
enum Read {
    Place(Box<PlaceRead>, Insertion),
    Queue(QueueRead, bool),
    Embed(Box<EmbedRead>, Box<dyn FnOnce(&mut VectorcraftApp) + Send>),
    Relink(Box<RelinkRead>, AfterRelink),
    Update(Box<UpdateRead>, Box<dyn FnOnce(&mut VectorcraftApp) + Send>),
    /// The linked files that changed on disk, and where their links lead ([`Pending::changed`]).
    #[cfg(not(target_arch = "wasm32"))]
    Changed(Box<UpdateRead>, FollowedLinks),
    Paste(Box<Paste>),
    Answered(Box<AnsweredPaste>),
}

/// A paste whose question was answered after the color spaces of its document changed, with its copy
/// decoded again for them ([`decode_answered`]).
struct AnsweredPaste {
    waiting: PendingSwatch,
    /// What the paste drops.
    report: vectorcraft_engine::cmd::clipboard::Report,
    question: Question,
    /// The value of [`Taken::Answered`].
    answer: Value,
}

/// A paste whose bitmap was decoded off the UI thread ([`adopt_for_paste`]).
struct Paste {
    /// The paste command and its params.
    id: String,
    params: Value,
    /// The clipboard read result. A successful read with no data uses the saved internal clipboard.
    pasted: Result<Option<Pasted>, String>,
    /// The view's center when the paste started, which the pasted objects are centered on.
    center: Option<[f64; 2]>,
    /// The objects selected when the paste started, which Paste in Front and Paste in Back paste
    /// next to (`None`: the paste follows an earlier one of its chain, and takes the selection
    /// that one left, [`Chain::left`]).
    selection: Option<Vec<vectorcraft_doc::NodeId>>,
    /// The number of its chain in [`Placing::chains`].
    chain: u64,
    /// Where new art went when the paste started, which is where the paste goes.
    insertion: Insertion,
    /// The latest Copy or Cut when the paste started ([`crate::sysclip::Publishing::latest`]).
    copied: u64,
    forget_unwritten: bool,
    /// The internal clipboard when the paste started.
    clipboard: Clipboard,
}

/// Where new art goes in the active document: the current layer, the isolated group or object, and
/// the drawing mode with the object Draw Inside draws into. A paste and a placed file read off the
/// UI thread keep the one from when they were given, and so does a DWG drawing placed while it is
/// converted ([`crate::opening::convert_drawing`]).
#[derive(Clone, PartialEq)]
pub(crate) struct Insertion {
    layer: Option<vectorcraft_doc::NodeId>,
    isolation: Option<vectorcraft_doc::NodeId>,
    draw_mode: vectorcraft_engine::DrawMode,
    draw_inside: Option<vectorcraft_doc::NodeId>,
}

impl Insertion {
    /// Where new art goes in `app`'s active document now.
    pub(crate) fn of(app: &VectorcraftApp) -> Option<Self> {
        let st = app.session.doc().ok()?;
        Some(Self { layer: st.active_layer, isolation: st.isolation, draw_mode: app.session.draw_mode, draw_inside: app.session.draw_inside })
    }

    /// Make it where new art goes in `app`'s active document → where new art went before.
    pub(crate) fn set(self, app: &mut VectorcraftApp) -> Option<Self> {
        let st = app.session.doc_mut().ok()?;
        let (layer, isolation) = (std::mem::replace(&mut st.active_layer, self.layer), std::mem::replace(&mut st.isolation, self.isolation));
        let draw_mode = std::mem::replace(&mut app.session.draw_mode, self.draw_mode);
        let draw_inside = std::mem::replace(&mut app.session.draw_inside, self.draw_inside);
        Some(Self { layer, isolation, draw_mode, draw_inside })
    }

    /// Whether new art can still go where `self` says in `app`'s active document: the isolated group
    /// or object when it names one, else the object Draw Inside draws into when it names one and
    /// `draws_inside` (a paste draws inside it, a placed file does not), else its layer, which must
    /// still be a layer, is still there, shown and unlocked. A paste or a placed file whose layer or
    /// group was deleted, hidden or locked meanwhile goes where new art goes now.
    fn usable(&self, app: &VectorcraftApp, draws_inside: bool) -> bool {
        app.session.doc().is_ok_and(|st| {
            let inside = self.draw_inside.filter(|_| draws_inside && self.draw_mode == vectorcraft_engine::DrawMode::Inside);
            match (self.isolation, inside, self.layer) {
                (Some(target), ..) | (None, Some(target), _) => st.doc.is_editable(target),
                (None, None, Some(l)) => st.doc.node(l).is_some_and(|n| n.is_layer()) && st.doc.is_editable(l),
                (None, None, None) => true,
            }
        })
    }

    /// `self` when new art can still go there ([`Self::usable`]), else `now`: where new art went
    /// before the paste or the place selected anything again.
    pub(crate) fn or_now(self, now: Option<&Self>, app: &VectorcraftApp, draws_inside: bool) -> Self {
        match now {
            Some(now) if !self.usable(app, draws_inside) => now.clone(),
            _ => self,
        }
    }

    /// Put back each part of `self` (where new art went before [`Self::set`] set `started`) that
    /// differs from `started`, what the user changed meanwhile; a part the paste or the place
    /// itself changed stays as it left it.
    pub(crate) fn restore_changed(self, started: &Self, app: &mut VectorcraftApp) {
        if let Ok(st) = app.session.doc_mut() {
            if self.layer != started.layer {
                st.active_layer = self.layer;
            }
            if self.isolation != started.isolation {
                st.isolation = self.isolation;
            }
        }
        if self.draw_mode != started.draw_mode {
            app.session.draw_mode = self.draw_mode;
        }
        if self.draw_inside != started.draw_inside {
            app.session.draw_inside = self.draw_inside;
        }
    }
}

/// Pastes decoded off the UI thread that follow each other in one document: each was given while the
/// one before waited, with the selection and the insertion context that one started with or, once
/// it ran, left.
struct Chain {
    /// The selection and the insertion context a paste given now must have to join the chain.
    context: (Vec<vectorcraft_doc::NodeId>, Insertion),
    /// The selection the chain's latest paste left, which the next one takes.
    left: Option<Vec<vectorcraft_doc::NodeId>>,
    /// How many of its pastes wait.
    waiting: usize,
    /// The document's [`vectorcraft_engine::DocState::reverts`] when the chain started: a paste
    /// given after a File → Revert does not join it.
    reverts: u64,
}

/// What a paste whose bitmap was decoded off the UI thread pastes.
enum Pasted {
    /// The bitmap's type, the image read from it, and whether it pastes because the vector art
    /// beside it couldn't be read.
    Image(&'static str, Result<ImageRead, String>, bool),
    /// Vector art read from its bytes.
    Art(ArtPaste),
    /// Another flavour: the text that names the picture, when the picture couldn't be made.
    Flavour(Flavour),
    /// A copy decoded from VectorCraft's private flavour or the Craft apps' objects.
    Copy(DecodedCopy),
}

/// Files being read for Place.
pub struct Pending {
    /// The file's name ("photo.tif"; the names joined with ", " for the place cursor's files).
    pub(crate) name: String,
    /// What the status bar shows ("Placing photo.tif").
    pub label: String,
    /// The document they are placed in ([`vectorcraft_engine::DocState::uid`]).
    doc: u64,
    /// Its [`vectorcraft_engine::DocState::reverts`] when the read started: a read for content that
    /// File → Revert has since thrown away is dropped.
    reverts: u64,
    /// Whether the file was dropped on the canvas (its messages say so, as
    /// [`crate::place::drop_files`]'s do).
    dropped: bool,
    /// Whether it is a paste's bitmap ([`adopt_for_paste`]) rather than a file.
    pub(crate) paste: bool,
    /// Whether it is the images Embed Image or Break Link embeds ([`embed`]).
    embed: bool,
    /// Whether it is the files Relink or Replace Image points images at ([`relink`]).
    relink: bool,
    /// Whether it is the files Update Link reads again ([`update`]).
    update: bool,
    /// The linked files changed on disk that it reads again ([`update_changed`]).
    #[cfg(not(target_arch = "wasm32"))]
    changed: Option<ChangedLinks>,
    /// Whether what was read for [`Self::changed`] waited for a dialog, an interaction or a script to end. The files
    /// that the links lead to are then found again first ([`follow_again`]).
    #[cfg(not(target_arch = "wasm32"))]
    waited: bool,
    /// Whether it only tries linked files again that could not be read in the last look either. The status bar
    /// does not show it: the watch does so in every look.
    quiet: bool,
    /// The links that the objects of a [`relink`] had when it was given, or were given since by the
    /// relinks started before it.
    links: Option<RelinkLinks>,
    /// Whether Color Settings' policies can change the colors of those images.
    converts: bool,
    /// The number of the paste's chain ([`Placing::chains`]).
    chain: Option<u64>,
    done: Receiver<Result<Read, String>>,
    /// What was read, taken from [`Self::done`] while a dialog, an interaction or a held drag keeps
    /// it from being placed ([`poll`]).
    ready: Option<Result<Read, String>>,
    /// The automation roots in force when the read started, kept in force when it is placed: a
    /// DXF placed against an artboard that changed meanwhile is read again then.
    scope: ScopeHandle,
    token: CancelToken,
    pub hidden: bool,
    /// [`crate::export_progress::now`] when the read started.
    pub(crate) started: f64,
    /// The read waits for the installed fonts' first scan.
    fonts: Arc<AtomicBool>,
    /// What stays alive until this entry is removed ([`Placing::keep_next`]).
    _keep: Option<Box<dyn std::any::Any + Send>>,
    /// The selection its document gets back when the file is not placed ([`Placing::select_on_failure`]).
    select_on_failure: Option<Reselect>,
    /// What runs when the read is canceled ([`cancel_all`]) while its document is still there.
    on_cancel: Option<OnCancel>,
    /// The message with notes that the status bar shows again at its end ([`show_notes_again`]).
    notes: Option<ShownNotes>,
}

/// What a canceled read still does in the app ([`Pending::on_cancel`]).
pub(crate) type OnCancel = Box<dyn FnOnce(&mut VectorcraftApp) + Send>;

impl Pending {
    /// The busy indicator names a decoded paste that is waiting, even when another status message
    /// has replaced the one set when its read started. The status bar adds the ellipsis.
    pub(crate) fn busy_label(&self) -> &str {
        if self.paste && self.ready.as_ref().is_some_and(pastes) { WAITING.trim_end_matches('…') } else { &self.label }
    }

    /// Takes what was read into [`Self::ready`] when it has arrived → whether it is there.
    fn arrived(&mut self) -> bool {
        if self.ready.is_none() {
            self.ready = match self.done.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => Some(Err(STOPPED.to_string())),
            };
        }
        true
    }
}

/// The error of a read that ended without a result.
const STOPPED: &str = "the file stopped being read (please report this bug)";

/// The user's selection, which a Replace swapped for the object it replaces ([`Placing::select_on_failure`]).
#[derive(Clone)]
pub(crate) struct Reselect {
    /// The document whose selection Replace changed.
    pub(crate) doc: u64,
    /// The selection Replace made: the object it swaps.
    pub(crate) swapped: vectorcraft_doc::Selection,
    /// The document's selection count ([`vectorcraft_engine::DocState::selections`]) after it.
    /// The user's selection comes back only while neither changed, whatever else was edited.
    pub(crate) selections: u64,
    /// The art then: the user's selection comes back only while each object it holds is as it
    /// was, so that its selected anchors and segments still name the same points.
    pub(crate) art: std::sync::Arc<vectorcraft_doc::Document>,
    /// The group or layer isolated then: the user's selection comes back only in the same isolation.
    pub(crate) isolation: Option<vectorcraft_doc::NodeId>,
    /// The user's selection before it.
    pub(crate) user: vectorcraft_doc::Selection,
}

/// Drawing and reference conversions kept until a pending Place read finishes.
pub(crate) struct ConversionHolds {
    pub(crate) _drawing: Option<vectorcraft_cad::dwg::Held>,
    pub(crate) _references: Vec<vectorcraft_cad::dwg::Held>,
}

#[cfg(test)]
impl Pending {
    /// Does this entry keep a DWG drawing's conversion?
    pub(crate) fn holds_conversion(&self) -> bool {
        self._keep.as_ref().is_some_and(|keep| {
            keep.is::<vectorcraft_cad::dwg::Held>()
                || keep.downcast_ref::<ConversionHolds>().is_some_and(|holds| holds._drawing.is_some() || !holds._references.is_empty())
        })
    }

    pub(crate) fn held_reference_count(&self) -> usize {
        self._keep.as_ref().and_then(|keep| keep.downcast_ref::<ConversionHolds>()).map_or(0, |holds| holds._references.len())
    }
}

/// What a file was when the bytes kept from it were read ([`read_to_ask`]). The default knows nothing
/// of the file.
#[derive(Clone, Debug, Default)]
pub struct ReadOrigin {
    /// The file's stamp from just before the read; `None` when it isn't known.
    pub(crate) stamp: Option<SourceStamp>,
    /// The real path of the open file the bytes were read from ([`crate::OpenedFile::real`]); `None` when it
    /// isn't known.
    real: Option<PathBuf>,
}

/// A file read before it is placed ([`Placing::bytes_next`]).
pub(crate) struct GivenFile {
    pub(crate) path: String,
    pub(crate) file: Held,
    pub(crate) origin: ReadOrigin,
}

impl GivenFile {
    /// `job` placing this file.
    pub(crate) fn given_to(self, job: PlaceJob) -> PlaceJob {
        let job = match self.file {
            Held::Bytes(bytes) => job.with_bytes(bytes),
            Held::OnDisk(file) => job.with_file(file),
        };
        job.read_when(self.origin.stamp)
    }
}

/// The files being read for Place, in the order they were started.
#[derive(Default)]
pub struct Placing {
    /// What the user started.
    pub pending: Vec<Pending>,
    /// The linked files that changed on disk ([`update_changed`]).
    updates: Vec<Pending>,
    /// Canceled paste reads retained only to process their clipboard observations on completion.
    canceled_pastes: Vec<Receiver<Result<Read, String>>>,
    /// What the next read started ([`spawn_labeled`]) keeps alive until it is placed, canceled or
    /// dropped: the conversion of a DWG drawing placed through its import options, which the read
    /// then finds without converting the drawing again.
    pub(crate) keep_next: Option<Box<dyn std::any::Any + Send>>,
    /// The selection the next read started ([`spawn_labeled`]) gives its document back when its
    /// file is not placed: the user's selection before a DWG drawing's Replace selected the object
    /// it swaps again.
    pub(crate) select_on_failure: Option<Reselect>,
    /// The next read started ([`spawn_labeled`]) shows no progress window: Continue in Background was used
    /// while the drawing was read for its import options.
    pub(crate) hidden_next: bool,
    /// The file being placed through its import options ([`crate::place::run_from_dialog`]): the next
    /// place of its path places these bytes, the ones the dialog showed, instead of reading the file
    /// again.
    pub(crate) bytes_next: Option<GivenFile>,
    /// A deferred paste awaiting its own Swatch Conflict dialog.
    swatch_paste: Option<PendingSwatch>,
    /// Set by unit tests whose app reads the files the user places off the UI thread.
    pub(crate) off_the_ui_thread: bool,
    /// Set while [`crate::menus::invoke`] runs a Paste the user gave.
    pub(crate) for_user: bool,
    /// Set while a paste whose bitmap was converted off the UI thread runs: it takes the internal
    /// clipboard as it is.
    adopted: bool,
    /// The chains of pastes decoded off the UI thread that have pastes waiting, by number.
    chains: HashMap<u64, Chain>,
    /// For each document, the number of its latest chain, which a paste given there may join.
    latest_chain: HashMap<u64, u64>,
    /// The number the next chain takes.
    next_chain: u64,
    /// Reads the files of [`Self::pending`] one at a time in the order they were started.
    lane: Lane,
    /// Reads those of [`Self::updates`] in the same way, for each document on a lane of its own.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    update_lanes: HashMap<u64, Lane>,
    /// Unit tests: how many reads run now, and the most that ran at once.
    #[cfg(test)]
    pub(crate) reading: std::sync::Arc<Reading>,
}

impl Placing {
    /// Does the paste that runs now take the internal clipboard as it is?
    pub(crate) fn takes_internal_clipboard(&self) -> bool {
        self.adopted
    }

    /// Everything being read: what the user started, then the linked files that changed on disk.
    pub(crate) fn reads(&self) -> impl Iterator<Item = &Pending> {
        self.pending.iter().chain(&self.updates)
    }

    /// The reads that show as work in progress.
    pub(crate) fn busy(&self) -> impl Iterator<Item = &Pending> {
        self.reads().filter(|p| !p.quiet)
    }

    /// Whether files that answer the questions about an opened document's linked files are being read
    /// ([`relink`] with something to do on Cancel). The next question is asked once they are in place.
    pub(crate) fn answers_link_questions(&self) -> bool {
        self.pending.iter().any(|p| p.relink && p.on_cancel.is_some())
    }

    /// Is nothing being read?
    pub(crate) fn idle(&self) -> bool {
        self.pending.is_empty() && self.updates.is_empty()
    }

    /// The lane that reads the changed linked files of document `doc`.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_lane(&mut self, doc: u64) -> Lane {
        self.update_lanes.entry(doc).or_default().clone()
    }
}

/// Unit tests: how many reads run now and the most that ran at once.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Reading {
    counts: std::sync::Mutex<[usize; 2]>,
}

#[cfg(test)]
impl Reading {
    fn counts(&self) -> std::sync::MutexGuard<'_, [usize; 2]> {
        self.counts.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn started(&self) {
        let mut counts = self.counts();
        counts[0] += 1;
        counts[1] = counts[1].max(counts[0]);
    }

    fn ended(&self) {
        self.counts()[0] -= 1;
    }

    /// The most reads that ran at once.
    pub(crate) fn most(&self) -> usize {
        self.counts()[1]
    }

    /// Waits until a read has run and none runs now. Fails if the lane stops before that happens.
    pub(crate) fn wait_ended(&self, lane: &Lane) {
        let ended = lane.wait_for(|| {
            let counts = self.counts();
            (counts[1] >= 1 && counts[0] == 0).then_some(())
        });
        assert!(ended.is_some(), "the Place worker stopped before a read completed");
    }
}

/// Unit tests: waits for the first file read for Place, or for the first update of linked files that changed on
/// disk when no other file is read, and leaves its result for [`poll`].
#[cfg(any(test, feature = "testing"))]
pub(crate) fn wait(app: &mut VectorcraftApp) {
    let Placing { pending, lane, .. } = &mut app.placing;
    match pending.first_mut() {
        Some(p) => wait_read(p, lane),
        None => wait_update(app),
    }
}

/// Unit tests: waits for the first update of linked files that changed on disk and leaves its result for [`poll`].
#[cfg(any(test, feature = "testing"))]
fn wait_update(app: &mut VectorcraftApp) {
    let Placing { updates, update_lanes, .. } = &mut app.placing;
    if let Some(p) = updates.first_mut() {
        let lane = update_lanes.entry(p.doc).or_default();
        wait_read(p, lane);
    }
}

/// Unit tests: waits for the read of `p` on `lane` and leaves its result for [`poll`].
/// A stopped lane leaves a closed result channel.
#[cfg(any(test, feature = "testing"))]
fn wait_read(p: &mut Pending, lane: &Lane) {
    if p.ready.is_some() {
        return;
    }
    let (tx, done) = channel();
    // A read that stopped without a result leaves the new channel closed too.
    if let Some(Ok(r)) = lane.wait_for(|| match p.done.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => None,
        result => Some(result),
    }) {
        let _ = tx.send(r);
    }
    p.done = done;
}

struct PendingSwatch {
    clipboard: Clipboard,
    /// What `clipboard` was decoded from, when its colors were converted for the document.
    source: Option<CopySource>,
    /// What `clipboard` was when its question was asked, once it is decoded again ([`decode_again`]):
    /// while the internal clipboard is still that copy, `clipboard` replaces it when the paste runs.
    replaced: Option<Clipboard>,
    insertion: Insertion,
    selection: Vec<vectorcraft_doc::NodeId>,
    doc: u64,
    /// The document's [`vectorcraft_engine::DocState::reverts`] when the dialog opened.
    reverts: u64,
    chain: u64,
    /// The question the paste waits on, on the dialog host.
    asked: DialogId,
}

/// Does `app` read a file the user places off the UI thread? Where documents open off it
/// ([`crate::opening::available`]), and in the unit tests that set `off_the_ui_thread`.
pub fn available(app: &VectorcraftApp) -> bool {
    app.placing.off_the_ui_thread || crate::opening::available()
}

/// `file.place` with `p` for the active document, its file read and decoded off the UI thread
/// ([`vectorcraft_engine::Session::prepare_place`], [`vectorcraft_engine::cmd::place::PlaceJob::read`])
/// → `{background: true, status}`; `dropped` when it was dropped on the canvas. The params are
/// checked here first, so a bad one is an error at once.
pub fn start(app: &mut VectorcraftApp, p: &Value, dropped: bool) -> Result<Value, String> {
    // The edit the tool computes on another thread comes first: the object Replace swaps is the
    // one selected after it.
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
    let given = given_file(app, p);
    let mut job = app.session.prepare_place(p).map_err(|e| e.to_string())?;
    if let Some(file) = given {
        job = file.given_to(job);
    }
    let name = job.name();
    let insertion = Insertion::of(app).ok_or("no document")?;
    spawn(app, name.clone(), name, dropped, move || job.read().map(|r| Read::Place(Box::new(r), insertion)).map_err(|e| e.to_string()))
}

/// The file [`Placing::bytes_next`] holds when `p`'s `path` names it, taken; `None` (and the file
/// dropped) for any other place.
pub(crate) fn given_file(app: &mut VectorcraftApp, p: &Value) -> Option<GivenFile> {
    let path = p.get("path").and_then(Value::as_str);
    app.placing.bytes_next.take().filter(|file| path == Some(file.path.as_str()))
}

/// Whether the caller may read the file whose bytes [`Placing::bytes_next`] holds, where it was when
/// they were read: its path may lead to another file by now. Passes when no bytes are held.
pub(crate) fn check_given(app: &VectorcraftApp) -> Result<(), String> {
    app.placing.bytes_next.as_ref().map_or(Ok(()), |file| check_read_opened(file.origin.real.as_deref()))
}

/// The bytes of the file at `path` that a place asks about before it starts, and what the file was when
/// they were read: those of [`Placing::bytes_next`] when it holds that file, else read through the
/// app's services. A file read by its path alone, not through `open_reader`, has no known real path.
pub(crate) fn read_to_ask(app: &VectorcraftApp, path: &str) -> Result<(Arc<Vec<u8>>, ReadOrigin), String> {
    if let Some(GivenFile { path: held, file: Held::Bytes(bytes), origin }) = &app.placing.bytes_next
        && held == path
    {
        return Ok((Arc::clone(bytes), origin.clone()));
    }
    let stamp = SourceFile::stamp_of(path);
    let (bytes, real) = if let Some(open) = &app.services.open_reader {
        let mut file = open(path)?;
        let mut bytes = vec![];
        file.reader.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        (bytes, file.real)
    } else {
        let read = app.services.read.as_ref().ok_or("no file reader")?;
        (read(path)?, None)
    };
    Ok((fileio::share_file(bytes), ReadOrigin { stamp, real }))
}

/// The most bytes of a file that the import options asked for hold in memory when its reader takes parts of
/// it, and of a text file that Text Import Options does: a larger one stays on disk.
pub(crate) const MAX_HELD: u64 = if cfg!(test) { 64 << 10 } else { fileio::MAX_HELD_DRAWING };

/// The file that the `path` of `file.place`'s params `p` names, opened to stay on disk while its import options
/// are asked for: its path, the file and what it was then. `takes` tells from its path and first bytes whether
/// the options are for it. `None` for one of at most [`MAX_HELD`] bytes, for one that an importer plug-in named
/// in `p` reads, and for one that can't be opened, which the read of the whole file reports.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_disk_to_ask(app: &VectorcraftApp, p: &Value, takes: impl Fn(&str, &[u8]) -> bool) -> Option<(String, Held, ReadOrigin)> {
    let path = p.get("path").and_then(Value::as_str).filter(|_| p.get("importer").is_none_or(Value::is_null))?;
    let open = app.services.open_source.as_ref()?;
    let stamp = SourceFile::stamp_of(path);
    let file = open(path).ok().filter(|file| file.len() > MAX_HELD && takes(path, file.head()))?;
    let real = vectorcraft_plugins::registry::opened_path(file.file(), std::path::Path::new(path)).ok();
    check_read_opened(real.as_deref()).ok()?;
    Some((path.to_string(), Held::OnDisk(Arc::new(file)), ReadOrigin { stamp, real }))
}

/// `None`: the browser hands over whole files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn on_disk_to_ask(_: &VectorcraftApp, _: &Value, _: impl Fn(&str, &[u8]) -> bool) -> Option<(String, Held, ReadOrigin)> {
    None
}

/// `file.place.queue` with `p` for the active document, its files read and their thumbnails made off
/// the UI thread → `{background: true, status}`; the place cursor is loaded once they are ready.
/// `asks`: the cursor's files ask for their import options when placed ([`crate::place::show_thumbnails`]).
pub fn start_queue(app: &mut VectorcraftApp, p: &Value, asks: bool) -> Result<Value, String> {
    let job = app.session.prepare_place_queue(p).map_err(|e| e.to_string())?;
    let names = job.names().join(", ");
    spawn(app, names.clone(), names, false, move || job.read().map(|r| Read::Queue(r, asks)).map_err(|e| e.to_string()))
}

/// Runs `run`, which embeds the images `p` (the params of `links.embed`) names, with the params to
/// embed them with. Where placed files are read off the UI thread ([`available`]), the files of images
/// that show their preview are read there first, and the images Color Settings' policies change are
/// converted there. `run` then runs in the document they were embedded in, for the same objects
/// ([`vectorcraft_engine::Session::prepare_embed`]) → `{background: true, status}` then, and null when
/// it ran at once.
pub(crate) fn embed(app: &mut VectorcraftApp, p: Value, run: impl FnOnce(&mut VectorcraftApp, Value) + Send + 'static) -> Value {
    if !available(app) {
        run(app, p);
        return Value::Null;
    }
    // The objects selected are those after the edit the tool computes on another thread.
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
    let Some(job) = app.session.prepare_embed(&p) else {
        run(app, p);
        return Value::Null;
    };
    let (name, ids, links) = (job.name().to_string(), job.ids(), job.links().clone());
    let (label, converts) = (format!("Embedding {name}"), job.converts());
    let read = move || {
        let read = job.read().map_err(|e| e.to_string())?;
        // While `p` still names the same objects with the same links, a recorded action takes the
        // command as it was given. Otherwise the links that are left are embedded. Nothing runs with
        // none left: the objects were deleted or relinked to other files, or an embed started
        // earlier took them.
        let run = move |app: &mut VectorcraftApp| {
            let left = app.session.still_linked(&links);
            if left.is_empty() {
                return;
            }
            let same = left.len() == links.count() && app.session.embed_targets(&p).as_ref() == Some(&ids);
            run(app, if same { p } else { json!({ "ids": left }) });
        };
        Ok(Read::Embed(Box::new(read), Box::new(run)))
    };
    match spawn_labeled(app, name, label, false, None, read) {
        Ok(reply) => {
            if let Some(started) = app.placing.pending.last_mut() {
                (started.embed, started.converts) = (true, converts);
            }
            reply
        }
        Err(e) => {
            app.status(e);
            Value::Null
        }
    }
}

/// Runs `run`, which runs `links.relink` with each of `calls`, the commands' params, in order. Where
/// placed files are read off the UI thread ([`available`]), the files they point objects at are read and
/// decoded there first ([`vectorcraft_engine::Session::prepare_relink`]). `run` then runs in the document
/// they were given in, with the params for the objects that are left of each call, `None` for a call
/// without any ([`vectorcraft_engine::Session::relink_left`]), and the ids whose links changed since `links`
/// was recorded, or during the read. An object linked to another file during the read keeps that link,
/// unless a relink started before this one gave it. The status bar shows a deferred error. `on_cancel` runs instead of `run` when the read is canceled.
/// An error when the commands ran at once and failed.
pub(crate) fn relink(
    app: &mut VectorcraftApp,
    calls: Vec<Value>,
    links: Option<EmbedLinks>,
    on_cancel: Option<OnCancel>,
    run: impl FnOnce(&mut VectorcraftApp, Vec<Option<Value>>, &BTreeSet<u64>) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    if !available(app) {
        return run(app, calls.into_iter().map(Some).collect(), &Default::default());
    }
    // The objects selected are those after the edit the tool computes on another thread.
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
    let Some(job) = app.session.prepare_relink(&calls) else { return run(app, calls.into_iter().map(Some).collect(), &Default::default()) };
    let name = job.name();
    let label = format!("Relinking {name}");
    let calls = job.calls().to_vec();
    let mut given = job.links().clone();
    // What `links` says was relinked before now stays so, whatever the relinks started before this one do.
    let before = links.as_ref().map_or_else(BTreeSet::new, |links| {
        app.session.watch_links(&mut given, links);
        app.session.links_lost(links)
    });
    let read = move || {
        let read = job.read().map_err(|e| e.to_string())?;
        let run = move |app: &mut VectorcraftApp, mut lost: BTreeSet<u64>| {
            lost.extend(before);
            let left: Vec<Option<Value>> = calls.iter().map(|call| app.session.relink_left(call, &lost)).collect();
            if let Err(e) = run(app, left, &lost) {
                app.status(e);
            }
        };
        Ok(Read::Relink(Box::new(read), Box::new(run)))
    };
    spawn_labeled(app, name, label, false, None, read)?;
    if let Some(started) = app.placing.pending.last_mut() {
        (started.relink, started.links, started.on_cancel) = (true, Some(given), on_cancel);
    }
    Ok(())
}

/// [`relink`] for one `links.relink` with `p`. When none of its objects is left, the status bar says that
/// nothing was relinked. It says how many were left out when only some are left.
pub(crate) fn relink_one(
    app: &mut VectorcraftApp,
    p: Value,
    run: impl FnOnce(&mut VectorcraftApp, Value) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    relink(app, vec![p], None, None, |app, left, lost| {
        let Some(p) = left.into_iter().flatten().next() else {
            return Err("Nothing was relinked: the objects were deleted or linked to other files while the file was read".into());
        };
        run(app, p)?;
        if !lost.is_empty() {
            let left_out = crate::i18n::msg_n(
                lost.len() as u64,
                "{n} object was left out: it was deleted or linked to another file while the file was read",
                "{n} objects were left out: they were deleted or linked to other files while the file was read",
                &[],
            );
            crate::panels::links::add_to_status(app, &left_out);
        }
        Ok(())
    })
}

/// Runs `run`, which runs `links.update` with `p`, the command's params. Where placed files are read
/// off the UI thread ([`available`]), the linked files are found, read and decoded there first
/// ([`vectorcraft_engine::Session::prepare_update`]). `run` then runs in the document it was given in,
/// for the objects of `p` that were neither deleted nor linked to other files meanwhile, and not at all
/// when none is left. The status bar shows a deferred error. With `keeps_notes` it shows its message with
/// notes again once the read is canceled, or done without a message of its own. An error when the
/// command ran at once and failed.
pub(crate) fn update(
    app: &mut VectorcraftApp,
    p: Value,
    keeps_notes: bool,
    run: impl FnOnce(&mut VectorcraftApp, Value) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    if !available(app) {
        return run(app, p);
    }
    // The links are those after the edit the tool computes on another thread.
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
    let Some(job) = app.session.prepare_update(&p) else { return run(app, p) };
    let name = job.name();
    let label = format!("Updating {name}");
    let notes = app.ui.status_notes.clone().filter(|(status, _)| keeps_notes && *status == app.ui.status);
    let notes = notes.map(|(status, notes)| ShownNotes {
        status,
        notes,
        startup_text: app.ui.status_startup_note_text.clone(),
        sets: app.ui.status_sets,
        dropped: Arc::default(),
    });
    let (notes_on_cancel, kept) = (notes.clone(), notes.clone());
    let read = move || {
        let read = job.read().map_err(|e| e.to_string())?;
        let links = read.links().cloned();
        let run = move |app: &mut VectorcraftApp| {
            let lost: BTreeSet<u64> = links.as_ref().map_or_else(Default::default, |links| app.session.links_lost(links));
            let mut p = p;
            if let Some(ids) = p.get_mut("ids").and_then(Value::as_array_mut).filter(|_| !lost.is_empty()) {
                ids.retain(|id| id.as_u64().is_none_or(|id| !lost.contains(&id)));
            }
            if let Err(e) = run(app, p) {
                app.status(e);
            }
            show_notes_again(app, notes);
        };
        Ok(Read::Update(Box::new(read), Box::new(run)))
    };
    spawn_labeled(app, name, label, false, None, read)?;
    if let Some(started) = app.placing.pending.last_mut() {
        started.update = true;
        started.notes = kept;
        started.on_cancel = Some(Box::new(move |app| show_notes_again(app, notes_on_cancel)));
    }
    Ok(())
}

/// Reads the linked files of `changed` again, which changed on disk, for the active document. Where placed
/// files are read off the UI thread ([`available`]), they are found, read and decoded first on a thread that
/// only reads those of this document, and the status bar's progress names them, without a message or a
/// progress window: nobody asked for them just now. The progress leaves out files that could not be read in
/// the last look either. The objects are updated once the files are read, while their document is in front
/// ([`finish_changed`]). When `file.cancelPlace` cancels them ([`cancel_all`]), they stay modified until their
/// files change again. The UI thread checks files only when background reads are unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn update_changed(app: &mut VectorcraftApp, mut changed: ChangedLinks) {
    if !available(app) {
        let r = app.session.update_changed_links_now(changed);
        report_changed(app, r);
        return;
    }
    if let Some((job, follow)) = app.session.read_changed_links(&changed) {
        let name = job.name();
        let label = format!("Updating {name}");
        let read = move || read_followed(follow, |objects| job.only(|id| objects.contains(&id)).read());
        app.placing.update_lanes.retain(|doc, _| app.session.documents().iter().any(|st| st.uid == *doc));
        let lane = app.session.active().map(|st| app.placing.update_lane(st.uid)).unwrap_or_default();
        match changed.within(|| new_read(app, &lane, name, label, read)) {
            Ok(mut started) => {
                (started.update, started.quiet) = (true, changed.tries_unread_again());
                started.changed = Some(changed);
                app.placing.updates.push(started);
            }
            Err(e) => app.status(e),
        }
        return;
    }
    app.session.pass_changed_links(&mut changed);
}

/// Finds the changed files that `follow` looks for and reads them with `read`, which gets the objects whose links
/// lead to them.
#[cfg(not(target_arch = "wasm32"))]
fn read_followed(follow: FollowLinks, read: impl FnOnce(&BTreeSet<u64>) -> vectorcraft_engine::Result<UpdateRead>) -> Result<Read, String> {
    let mut followed = follow.find();
    let read = read(followed.objects()).map_err(|e| e.to_string())?;
    // The own file of a link can be back by now, and was not read then.
    followed.find_again();
    Ok(Read::Changed(Box::new(read), followed))
}

/// Whether files of the active document that changed on disk are being read ([`update_changed`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn updates_changed(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| app.placing.updates.iter().any(|p| p.doc == st.uid))
}

/// The status bar shows what became of an [`update_changed`].
#[cfg(not(target_arch = "wasm32"))]
fn report_changed(app: &mut VectorcraftApp, r: vectorcraft_engine::Result<Value>) {
    match r {
        Ok(r) => app.report_link_look(&r),
        Err(e) => app.status(e.to_string()),
    }
}

/// Updates the objects of `changed` with their files, which `p` read ([`update_changed`]). A document that is
/// not in front, or was closed, is left as it is: a look at it sees the changes again. So does a look at one
/// whose links or color settings the files were not read for, as after Save As. If Update Links no longer
/// calls for an automatic update, the next look acts on the changes under the new setting. File → Revert
/// drops what was read. Objects whose files a command read meanwhile stay as they are, whoever ran it. The
/// next look reads their files again only if those changed since.
#[cfg(not(target_arch = "wasm32"))]
fn finish_changed(app: &mut VectorcraftApp, p: &Pending, mut changed: ChangedLinks, r: Result<Read, String>) {
    let newer = app.session.take_newer_updates(&changed);
    if app.session.documents().iter().any(|st| st.uid == p.doc && st.reverts != p.reverts) {
        app.session.pass_changed_links(&mut changed);
        return;
    }
    let front = app.session.active().filter(|st| st.uid == p.doc);
    let outdated = |st: &vectorcraft_engine::DocState| matches!(&r, Ok(Read::Changed(read, _)) if read.again_except(st, &newer).is_some());
    if !app.session.should_read_changed_links(&changed) || front.is_none_or(outdated) {
        app.session.look_again(&changed);
        return;
    }
    match r {
        Ok(Read::Changed(mut read, mut followed)) => {
            let lost = read.links().map_or_else(BTreeSet::new, |links| app.session.links_lost(links));
            if !newer.is_disjoint(followed.objects()) {
                app.session.look_again(&changed);
                followed.leave_out(&newer);
            }
            // Nor through another object that shows the same file.
            read.leave_out(newer);
            app.session.hand_in_update(Some(*read));
            let r = app.session.update_changed_links(changed, &followed, &lost);
            app.session.hand_in_update(None);
            report_changed(app, r);
        }
        Ok(_) => {}
        Err(e) => {
            app.session.pass_changed_links(&mut changed);
            app.status(e);
        }
    }
}

/// A message of the status bar with its notes, to show again ([`show_notes_again`]).
#[derive(Clone)]
struct ShownNotes {
    status: String,
    notes: Vec<String>,
    /// [`crate::state::UiState::status_startup_note_text`] of the notes.
    startup_text: Vec<Option<crate::script_runs::StartupNoteText>>,
    /// [`crate::state::UiState::status_sets`] from when they were shown: what clears the message once it is out of date
    /// looks for it ([`crate::io::clear_notes_left`]).
    sets: u64,
    /// Whether the message is out of date ([`drop_notes`]). The copies of these notes share it.
    dropped: Arc<AtomicBool>,
}

/// No pending update shows the message `status` again, which is out of date. `sets` is
/// [`crate::state::UiState::status_sets`] from when it was shown.
pub(crate) fn drop_notes(app: &VectorcraftApp, status: &str, sets: u64) {
    for notes in app.placing.pending.iter().filter_map(|p| p.notes.as_ref()) {
        if notes.sets == sets && notes.status == status {
            notes.dropped.store(true, Ordering::Release);
        }
    }
}

/// The status bar shows the message and notes of `notes` again, unless it shows another message or they are out of date
/// ([`drop_notes`]).
fn show_notes_again(app: &mut VectorcraftApp, notes: Option<ShownNotes>) {
    let notes = notes.filter(|notes| app.ui.status.is_empty() && !notes.dropped.load(Ordering::Acquire));
    if let Some(ShownNotes { status, notes, startup_text, sets, .. }) = notes {
        crate::io::show_with_notes(app, status, notes);
        app.ui.status_startup_note_text = startup_text;
        app.ui.status_sets = sets;
    }
}

/// Whether `clipboard` holds a bitmap another app copied that is still to be converted for the active
/// document.
fn converts_image(app: &VectorcraftApp, clipboard: &Clipboard) -> bool {
    app.session.doc().is_ok_and(|st| clipboard.imported.as_ref().is_some_and(|imported| imported.work(&st.doc).is_some()))
}

/// Before paste command `id` with `p`: what another app put on the system clipboard replaces the
/// internal clipboard ([`VectorcraftApp::adopt_system_clipboard`]) → `None`, and the paste runs at
/// once. For a Paste the user gives ([`crate::menus::invoke`]) where placed files are read off the
/// UI thread ([`available`]), the bitmap's bytes are copied off the system clipboard at once and
/// decoded on the thread that reads placed files, after the files started before it →
/// `{background: true, status}`: a bitmap the host converts to PNG is converted there
/// ([`crate::SystemClipboard::read_deferred`]), and the bitmap is read as `clipboard.importImage`
/// reads it ([`crate::sysclip::read_bitmap`]: a raw bitmap's pixels are taken as they are). The paste runs once it is decoded, in the document it was given in,
/// as it would at once ([`poll`]). A Paste the user gives while such a paste waits waits behind it,
/// also when it has no bitmap to read. Before replacing the internal clipboard, [`check_paste`]
/// checks `swatchConflict` and `profileMismatch`, plus `center`, `artboardsAt`, `dx`, and `dy` for
/// Paste and Paste without Formatting.
pub fn adopt_for_paste(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Option<Value>, String> {
    if std::mem::take(&mut app.placing.adopted) {
        return Ok(None);
    }
    reading_saved_step(app.session.replaying(), || check_paste(id, p)).map_err(|e| e.to_string())?;
    if !(app.placing.for_user && available(app)) {
        return app.adopt_system_clipboard().map(|()| None);
    }
    let center = app.view().map(|v| [v.center.x, v.center.y]);
    let make = app.adopt_system_clipboard_or_defer(true)?;
    // A paste that takes the internal clipboard as it is (what another app put there was loaded
    // at once, or nothing was) runs at once, unless a paste whose bitmap is read waits: then it
    // waits behind that one, with the internal clipboard as it is now. One whose bitmap is still to
    // be converted for this document waits until it is ([`decode_again`]).
    if make.is_none() && !app.placing.pending.iter().any(|p| p.paste) && !converts_image(app, &app.session.clipboard) {
        return Ok(None);
    }
    let copied = app.clipboard_publishing.latest();
    let (doc, reverts, objects) = app.session.doc().map(|st| (st.uid, st.reverts, st.selection.objects.clone())).map_err(|e| e.to_string())?;
    let insertion = Insertion::of(app).ok_or("no document")?;
    // A paste given while one of the document's latest chain waits, with the selection and the
    // insertion context that chain expects, joins it: it goes next to what the paste before it
    // leaves selected, as at once. Otherwise (also when the document was reverted since the chain
    // started) it starts a chain.
    let context = (objects, insertion.clone());
    let joins = app
        .placing
        .latest_chain
        .get(&doc)
        .copied()
        .filter(|c| app.placing.chains.get(c).is_some_and(|ch| ch.waiting > 0 && ch.reverts == reverts && ch.context == context));
    let (chain, selection) = match joins {
        Some(chain) => (chain, None),
        None => (app.placing.next_chain, Some(context.0.clone())),
    };
    let clipboard = app.session.clipboard.clone();
    let (id, params) = (id.to_string(), p.clone());
    let started = spawn_labeled(app, "clipboard".into(), "Pasting".into(), false, Some(chain), move || {
        let (flavour, forget_unwritten) = make.map_or((Ok(None), false), |make| make());
        let pasted = flavour.map(|flavour| {
            flavour.map(|f| match f {
                SystemPaste::Copy(copy) => Pasted::Copy(copy),
                SystemPaste::Art(art) => Pasted::Art(art),
                SystemPaste::Picture(f) => {
                    let (mime, read) = crate::sysclip::read_bitmap(f);
                    Pasted::Image(mime, read, true)
                }
                SystemPaste::Flavour(f) if crate::sysclip::imports_as_image(f.mime) => {
                    let (mime, read) = crate::sysclip::read_bitmap(f);
                    Pasted::Image(mime, read, false)
                }
                SystemPaste::Flavour(f) => Pasted::Flavour(f),
            })
        });
        Ok(Read::Paste(Box::new(Paste { id, params, pasted, center, selection, chain, insertion, copied, forget_unwritten, clipboard })))
    })?;
    if joins.is_none() {
        app.placing.next_chain += 1;
        app.placing.chains.insert(chain, Chain { context, left: None, waiting: 0, reverts });
        app.placing.latest_chain.insert(doc, chain);
    }
    if let Some(ch) = app.placing.chains.get_mut(&chain) {
        ch.waiting += 1;
    }
    Ok(Some(started))
}

/// Run `read` for the active document on the place lane, after the reads started before it (so a
/// batch of large pictures is decoded one at a time, as at once) → `{background: true, status}`.
fn spawn(
    app: &mut VectorcraftApp,
    name: String,
    shown: String,
    dropped: bool,
    read: impl FnOnce() -> Result<Read, String> + Send + 'static,
) -> Result<Value, String> {
    spawn_labeled(app, name, format!("Placing {shown}"), dropped, None, read)
}

/// [`spawn`] with the status bar's `label`; `chain` for a paste's bitmap, its chain's number.
fn spawn_labeled(
    app: &mut VectorcraftApp,
    name: String,
    label: String,
    dropped: bool,
    chain: Option<u64>,
    read: impl FnOnce() -> Result<Read, String> + Send + 'static,
) -> Result<Value, String> {
    let status = format!("{label}…");
    let started = new_read(app, &app.placing.lane, name, label, read)?;
    let keep = app.placing.keep_next.take();
    let select_on_failure = app.placing.select_on_failure.take();
    let hidden = std::mem::take(&mut app.placing.hidden_next);
    app.placing.pending.push(Pending { dropped, paste: chain.is_some(), chain, hidden, _keep: keep, select_on_failure, ..started });
    app.status(status.clone());
    Ok(json!({ "background": true, "status": status }))
}

/// Runs `read` for the active document on `lane`, after the reads that wait there → what to add to the list of
/// that lane's reads.
fn new_read(
    app: &VectorcraftApp,
    lane: &Lane,
    name: String,
    label: String,
    read: impl FnOnce() -> Result<Read, String> + Send + 'static,
) -> Result<Pending, String> {
    let (doc, reverts) = app.session.doc().map(|st| (st.uid, st.reverts)).map_err(|e| e.to_string())?;
    // The automation roots in force here are in force there.
    let scope = ScopeHandle::capture();
    let token = CancelToken::new();
    // What is placed keeps the type its import makes: it is set in the installed fonts.
    let fonts = Arc::<AtomicBool>::default();
    let wait = FontWait::current().waiting().noting(Arc::clone(&fonts));
    let done = read_on_lane(app, lane, false, scope.clone(), token.clone(), move || wait.run(read));
    Ok(Pending {
        name,
        label,
        doc,
        reverts,
        dropped: false,
        paste: false,
        embed: false,
        relink: false,
        update: false,
        #[cfg(not(target_arch = "wasm32"))]
        changed: None,
        #[cfg(not(target_arch = "wasm32"))]
        waited: false,
        quiet: false,
        links: None,
        converts: false,
        chain: None,
        done,
        ready: None,
        scope,
        token,
        hidden: false,
        started: crate::export_progress::now(app),
        fonts,
        _keep: None,
        select_on_failure: None,
        on_cancel: None,
        notes: None,
    })
}

/// Runs `read` on `lane`, after the reads that wait there or, with `first`, before them, within
/// the automation roots of `scope` and until `token` is canceled → where its result arrives.
fn read_on_lane(
    app: &VectorcraftApp,
    lane: &Lane,
    first: bool,
    scope: ScopeHandle,
    token: CancelToken,
    read: impl FnOnce() -> Result<Read, String> + Send + 'static,
) -> Receiver<Result<Read, String>> {
    let (tx, done) = channel();
    #[cfg(test)]
    let reading = app.placing.reading.clone();
    let job = Box::new(move |lane: &Lane| {
        #[cfg(test)]
        reading.started();
        let r = scope
            .run(|| vectorcraft_engine::guard::catch_panic(|| cancel::scope(&token, None, read)))
            .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")));
        #[cfg(test)]
        reading.ended();
        // The app may have quit meanwhile: nothing to hand it to.
        let _ = tx.send(r);
        lane.notify();
    });
    let jobs = app.jobs();
    if first {
        lane.push_first(&*jobs, "vectorcraft-place", job);
    } else {
        lane.push(&*jobs, "vectorcraft-place", job);
    }
    done
}

/// Place the files that are ready (each frame), in the order they were started: a file read
/// sooner than one started before it waits for that one. Not while a dialog is open, an
/// interaction is open, or a tool is busy with a drag of its own (the place cursor's) while the
/// pointer button is held, as [`crate::opening::poll`]: a placed file's document becomes the
/// active one and the dialog's OK acts on the active document; a drag in another document is
/// canceled when the active document changes, and a drag or preview in the same one previews from
/// the document as it was before it began, without the placed art. A tool that is busy while the
/// button is not held is waiting between its clicks (the Dimension tool after its first point):
/// the file is placed unless the tool has a preview open (the Flare tool after its center drag).
/// A paste whose bitmap was read and has to wait shows [`WAITING`] through the busy indicator.
/// Its stored "Pasting…" status also becomes [`WAITING`]; a newer message is preserved. A failed
/// read keeps "Pasting…" until it reports the failure. The changed linked files that are ready come last
/// ([`poll_updates`]), so that an Update Link that is ready too uses what it read.
pub fn poll(app: &mut VectorcraftApp) {
    for done in std::mem::take(&mut app.placing.canceled_pastes) {
        match done.try_recv() {
            Ok(r) => forget_unwritten(app, &r),
            Err(TryRecvError::Empty) => app.placing.canceled_pastes.push(done),
            Err(TryRecvError::Disconnected) => {}
        }
    }
    if !app.placing.canceled_pastes.is_empty()
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    settle_swatch_paste(app);
    poll_pending(app);
    #[cfg(not(target_arch = "wasm32"))]
    poll_updates(app);
}

/// [`poll`] for what the user started.
fn poll_pending(app: &mut VectorcraftApp) {
    while let Some(p) = app.placing.pending.first_mut() {
        if !p.arrived() {
            return;
        }
        if app.asking_dialog_open() || crate::canvas::edit_in_progress(app) {
            let paste = app.placing.pending.first().filter(|p| p.paste && p.ready.as_ref().is_some_and(pastes)).map(|p| format!("{}…", p.label));
            if paste.is_some_and(|label| app.ui.status == label) {
                app.status(WAITING);
            }
            return;
        }
        if decode_again(app) {
            continue;
        }
        let mut p = app.placing.pending.remove(0);
        let r = p.ready.take().unwrap_or_else(|| Err(STOPPED.to_string()));
        // The status bar no longer says it is placing.
        clear_status(app, &p);
        if app.session.documents().iter().any(|st| st.uid == p.doc && st.reverts == p.reverts && !has_targets(&r, st)) {
            // The objects were deleted or linked to other files: the document stays where it is.
            if let Some(on_cancel) = p.on_cancel.take() {
                on_cancel(app);
            }
            continue;
        }
        // A file placed into the document the Home screen covers shows the document again.
        let covered = crate::menus::covered_document(app);
        // An answered paste leaves its chain itself when it runs ([`confirm_swatch_paste`]).
        let answered = matches!(r, Ok(Read::Answered(_))) && app.session.documents().iter().any(|st| st.uid == p.doc && st.reverts == p.reverts);
        p.scope.clone().run(|| finish(app, &p, r));
        crate::menus::reveal_changed(app, covered);
        if let Some(chain) = p.chain.filter(|_| !answered)
            && !app.placing.swatch_paste.as_ref().is_some_and(|waiting| waiting.chain == chain)
        {
            finish_chain(app, chain);
        }
    }
}

/// Updates the objects of the changed linked files that are ready ([`finish_changed`]), whatever the user's
/// reads and the files of other documents wait for. They wait for dialogs and interactions as [`poll`] says.
#[cfg(not(target_arch = "wasm32"))]
fn poll_updates(app: &mut VectorcraftApp) {
    while let Some(i) = app.placing.updates.iter_mut().position(Pending::arrived) {
        if app.asking_dialog_open() || crate::canvas::edit_in_progress(app) {
            note_waiting_updates(app);
            return;
        }
        let mut p = app.placing.updates.remove(i);
        let r = match p.ready.take().unwrap_or_else(|| Err(STOPPED.to_string())) {
            Ok(Read::Changed(read, followed)) if std::mem::take(&mut p.waited) => {
                p.done = follow_again(app, &p, read, followed);
                app.placing.updates.insert(i, p);
                continue;
            }
            r => r,
        };
        if let Some(changed) = p.changed.take() {
            p.scope.clone().run(|| finish_changed(app, &p, changed, r));
        }
    }
}

/// Notes that the changed linked files that are ready wait, for a dialog, an interaction or a script
/// ([`Pending::waited`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn note_waiting_updates(app: &mut VectorcraftApp) {
    for p in &mut app.placing.updates {
        p.waited |= p.arrived();
    }
}

/// Finds the files again that the links of `read`, what `p` read of changed linked files, lead to, on the
/// thread that read them → where `read` arrives with them.
#[cfg(not(target_arch = "wasm32"))]
fn follow_again(app: &mut VectorcraftApp, p: &Pending, read: Box<UpdateRead>, mut followed: FollowedLinks) -> Receiver<Result<Read, String>> {
    let lane = app.placing.update_lane(p.doc);
    read_on_lane(app, &lane, false, p.scope.clone(), p.token.clone(), move || {
        followed.find_again();
        Ok(Read::Changed(read, followed))
    })
}

/// Whether an embed or an update that was read as `r` still changes something in the document of `st`. Other
/// reads always count.
fn has_targets(r: &Result<Read, String>, st: &vectorcraft_engine::DocState) -> bool {
    match r {
        Ok(Read::Embed(read, _)) => read.has_targets(st),
        Ok(Read::Update(read, _)) => read.has_targets(st),
        _ => true,
    }
}

/// What is made again of a read for the color settings its document has now ([`decode_again`]).
enum Again {
    /// The copy a paste brings, decoded for these settings.
    Copy(CopySource, std::sync::Arc<vectorcraft_color::cms::Cms>),
    /// The bitmap a paste brings.
    Image(ImageWork),
    /// The images a place takes in, or the files a relink reads.
    Policies(ImagePolicies),
    /// The images an embed takes in, as the document shows them now.
    Images(ImagePolicies, EmbedShown),
    /// The files Update Link reads again for the links it still targets.
    Update(Box<UpdateJob>),
}

/// When the color settings of the first read's document have changed since it was read, makes again
/// what follows them (the copy or bitmap of a paste, the images of a placed file, an embed or a relink) off
/// the UI thread, from what was read → whether it does. It also makes the images of an embed whose
/// files Update Link or a data set read again meanwhile, and reads again the files of those that show
/// their preview since an undo. Update Link reads again when its earlier reads no longer fit. It skips
/// explicit targets that lose their links. The read keeps its place: what was started after
/// it is placed after it. The work runs on the thread that reads placed files, before the reads that wait there.
fn decode_again(app: &mut VectorcraftApp) -> bool {
    let Some(p) = app.placing.pending.first_mut() else { return false };
    let Some(st) = app.session.documents().iter().find(|st| st.uid == p.doc && st.reverts == p.reverts) else { return false };
    let copy = |source: &mut Option<CopySource>| {
        let now = vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc);
        source.take_if(|source| !source.converted_for(&now)).map(|source| Again::Copy(source, now))
    };
    let again = match &mut p.ready {
        Some(Ok(Read::Paste(paste))) => match &mut paste.pasted {
            Ok(Some(Pasted::Copy(decoded))) => copy(&mut decoded.source),
            Ok(Some(Pasted::Image(_, Ok(read), _))) => read.imported().and_then(|imported| imported.work(&st.doc)).map(Again::Image),
            Ok(None) => paste.clipboard.imported.as_ref().and_then(|imported| imported.work(&st.doc)).map(Again::Image),
            _ => None,
        },
        Some(Ok(Read::Answered(paste))) => copy(&mut paste.waiting.source),
        Some(Ok(Read::Place(read, _))) => Some(ImagePolicies::of(&st.doc)).filter(|now| !read.follows(now)).map(Again::Policies),
        Some(Ok(Read::Embed(read, _))) => {
            let (now, shown) = (ImagePolicies::of(&st.doc), read.shown_in(st));
            (!read.covers(&shown) || !read.follows(&now)).then_some(Again::Images(now, shown))
        }
        Some(Ok(Read::Relink(read, _))) => Some(ImagePolicies::of(&st.doc)).filter(|now| !read.follows(now)).map(Again::Policies),
        Some(Ok(Read::Update(read, _))) => read.again(st).map(|job| Again::Update(Box::new(job))),
        _ => None,
    };
    let Some(again) = again else { return false };
    let Some(r) = p.ready.take() else { return false };
    let (scope, token) = (p.scope.clone(), p.token.clone());
    let converts = matches!(&again, Again::Images(now, _) if !now.keep_all());
    let done = read_on_lane(app, &app.placing.lane, true, scope, token, move || {
        let read = r?;
        if cancel::is_cancelled() {
            return Ok(read);
        }
        made_again(read, again)
    });
    if let Some(p) = app.placing.pending.first_mut() {
        (p.done, p.converts) = (done, converts);
    }
    true
}

/// `read` with `again` done.
fn made_again(read: Read, again: Again) -> Result<Read, String> {
    Ok(match (read, again) {
        (Read::Paste(mut paste), Again::Copy(source, now)) => {
            // The earlier copy is dropped before the new one is made: both can hold large images.
            paste.pasted = Ok(None);
            paste.pasted = source.decode(&now).map(|copy| Some(Pasted::Copy(copy)));
            Read::Paste(paste)
        }
        (Read::Answered(mut paste), Again::Copy(source, now)) => {
            // The copy its question was asked about is kept: it shares its images with the internal
            // clipboard. A later one is dropped before the new one is made.
            let earlier = std::mem::take(&mut paste.waiting.clipboard);
            paste.waiting.replaced.get_or_insert(earlier);
            let copy = source.decode(&now)?;
            paste.waiting.clipboard = *copy.clip;
            paste.waiting.source = copy.source;
            paste.report = copy.report;
            Read::Answered(paste)
        }
        (Read::Paste(mut paste), Again::Image(work)) => {
            if let Err(e) = work() {
                paste.pasted = Err(e.to_string());
            }
            Read::Paste(paste)
        }
        (Read::Place(read, insertion), Again::Policies(now)) => Read::Place(Box::new(read.with_policies(now).map_err(|e| e.to_string())?), insertion),
        (Read::Relink(read, run), Again::Policies(now)) => Read::Relink(Box::new(read.with_policies(now).map_err(|e| e.to_string())?), run),
        (Read::Update(earlier, run), Again::Update(job)) => {
            // The earlier files are dropped before they are read again: both can hold large images.
            drop(earlier);
            Read::Update(Box::new(job.read().map_err(|e| e.to_string())?), run)
        }
        (Read::Embed(read, run), Again::Images(now, shown)) => Read::Embed(Box::new(read.with_shown(now, shown).map_err(|e| e.to_string())?), run),
        (read, _) => read,
    })
}

/// What the status bar shows while a paste whose bitmap is ready waits for a dialog to close or for
/// the drag in progress to end ([`poll`]).
pub(crate) const WAITING: &str = "Pasting when the dialog closes or the drag ends…";

/// Whether the paste read completed without a clipboard or bitmap error.
fn pastes(r: &Result<Read, String>) -> bool {
    match r {
        Ok(Read::Paste(paste)) => {
            matches!(
                paste.pasted,
                Ok(None | Some(Pasted::Image(_, Ok(_), _) | Pasted::Art(ArtPaste { read: Ok(_), .. }) | Pasted::Flavour(_) | Pasted::Copy(_)))
            )
        }
        Ok(Read::Answered(_)) => true,
        _ => false,
    }
}

/// Clears the status bar when it still shows that `p` is being read, or that its paste waits.
fn clear_status(app: &mut VectorcraftApp, p: &Pending) {
    if app.ui.status == format!("{}…", p.label) || (p.paste && app.ui.status == WAITING) {
        app.ui.status.clear();
    }
}

/// A completed clipboard read can invalidate a failed Copy even when its paste is canceled.
fn forget_unwritten(app: &mut VectorcraftApp, r: &Result<Read, String>) {
    if let Ok(Read::Paste(paste)) = r
        && paste.forget_unwritten
    {
        app.clipboard_publishing.forget_unwritten(paste.copied);
    }
}

/// Place files read off the UI thread in their document, which becomes the active one again, as
/// [`crate::place::run`] and [`crate::place::queue`] place files read at once; an error shows in
/// the status bar as it does then.
fn finish(app: &mut VectorcraftApp, p: &Pending, r: Result<Read, String>) {
    forget_unwritten(app, &r);
    let Some(i) = app.session.documents().iter().position(|st| st.uid == p.doc) else {
        let name = &p.name;
        if p.paste {
            app.status("Couldn't paste: the document it was pasted in was closed");
        } else if p.embed {
            app.status(format!("Couldn't embed {name}: the document was closed"));
        } else if p.relink {
            app.status(format!("Couldn't relink to {name}: the document was closed"));
        } else if p.update {
            app.status(format!("Couldn't update {name}: the document was closed"));
        } else if p.dropped {
            app.status(format!("Couldn't place {name}: the document it was dropped on was closed"));
        } else {
            app.status(format!("Couldn't place {name}: the document it was placed in was closed"));
        }
        return;
    };
    // File → Revert threw away the content the read was started for: what was read is dropped,
    // with the document, its selection, the clipboard and the tools as they are.
    if app.session.documents().get(i).is_some_and(|st| st.reverts != p.reverts) {
        let name = &p.name;
        if p.paste {
            app.status("Couldn't paste: the document it was pasted in was reverted");
        } else if p.embed {
            app.status(format!("Couldn't embed {name}: the document was reverted"));
        } else if p.relink {
            app.status(format!("Couldn't relink to {name}: the document was reverted"));
        } else if p.update {
            app.status(format!("Couldn't update {name}: the document was reverted"));
        } else if p.dropped {
            app.status(format!("Couldn't place {name}: the document it was dropped on was reverted"));
        } else {
            app.status(format!("Couldn't place {name}: the document it was placed in was reverted"));
        }
        return;
    }
    if p.paste {
        let error = match &r {
            Ok(Read::Paste(paste)) => match &paste.pasted {
                Err(e) | Ok(Some(Pasted::Image(_, Err(e), _) | Pasted::Art(ArtPaste { read: Err(e), .. }))) => Some(e.as_str()),
                _ => None,
            },
            Err(e) => Some(e.as_str()),
            _ => None,
        };
        if let Some(e) = error {
            if let Some(ch) = p.chain.and_then(|chain| app.placing.chains.get_mut(&chain))
                && ch.left.is_none()
            {
                let selection = match &r {
                    Ok(Read::Paste(paste)) if paste.pasted.is_ok() => paste.selection.clone(),
                    _ => None,
                };
                ch.left = Some(selection.unwrap_or_else(|| ch.context.0.clone()));
            }
            app.status(format!("Couldn't paste from the clipboard: {e}"));
            return;
        }
    }
    app.session.set_active(i);
    let r = match r {
        Ok(Read::Place(read, insertion)) => {
            // The file goes where new art went when it was placed (the current layer, the isolated
            // group), as a paste does, and what the user changed meanwhile is kept. Where new art
            // goes now is taken before Replace selects the object it swaps again.
            let current = Insertion::of(app);
            let insertion = insertion.or_now(current.as_ref(), app, false);
            insertion.clone().set(app);
            let r = app.session.place_read(*read).map(|r| Some(Placed::of(app, &r))).map_err(|e| e.to_string());
            if let Some(current) = current {
                current.restore_changed(&insertion, app);
            }
            r
        }
        Ok(Read::Queue(read, asks)) => app
            .session
            .place_queue_read(read)
            .map(|r| {
                crate::place::show_thumbnails(app, &r, asks);
                crate::place::report_thumbnails(app, &r);
                None
            })
            .map_err(|e| e.to_string()),
        Ok(Read::Embed(read, run)) => {
            app.sync_views();
            app.session.hand_in_embed(Some(*read));
            run(app);
            app.session.hand_in_embed(None);
            return;
        }
        Ok(Read::Relink(read, run)) => {
            app.sync_views();
            let since = |links: Option<&RelinkLinks>| links.map_or_else(BTreeSet::new, |links| app.session.relinked_since(links));
            let relinked = since(p.links.as_ref());
            // The relinks given after this one replace the links it makes.
            let later: Vec<_> = app.placing.pending.iter().map(|next| since(next.links.as_ref().filter(|_| next.doc == p.doc))).collect();
            app.session.hand_in_relink(Some(*read));
            run(app, relinked);
            app.session.hand_in_relink(None);
            if app.session.active().is_some_and(|st| st.uid == p.doc) {
                for (next, relinked) in app.placing.pending.iter_mut().zip(&later).filter(|(next, _)| next.doc == p.doc) {
                    if let Some(links) = &mut next.links {
                        app.session.follow_links(links, relinked);
                    }
                }
            }
            return;
        }
        Ok(Read::Update(read, run)) => {
            app.sync_views();
            app.session.hand_in_update(Some(*read));
            run(app);
            app.session.hand_in_update(None);
            return;
        }
        // [`finish_changed`] takes these.
        #[cfg(not(target_arch = "wasm32"))]
        Ok(Read::Changed(..)) => return,
        Ok(Read::Paste(paste)) => return finish_paste(app, *paste),
        Ok(Read::Answered(paste)) => {
            app.show_paste_losses(&paste.report);
            app.placing.swatch_paste = Some(paste.waiting);
            return run_answer(app, paste.question, paste.answer);
        }
        Err(e) => Err(e),
    };
    if r.is_err()
        && let Some(back) = &p.select_on_failure
    {
        reselect(app, back);
    }
    app.sync_views();
    let name = &p.name;
    match r {
        Err(e) if p.dropped => app.status(format!("Couldn't place {name}: {e}")),
        Err(e) => app.status(e),
        // What didn't come in (a referenced drawing that went missing after its preview).
        Ok(Some(placed)) => placed.report(app),
        Ok(None) => {}
    }
}

/// What the status bar says about a place: its warnings, and whether the art went into an editable
/// clip group.
pub(crate) struct Placed {
    /// The `warnings` of the `file.place` reply.
    warnings: Vec<String>,
    /// The art is an editable clip group ([`in_clip_group`]).
    clip_group: bool,
}

impl Placed {
    /// The status of `file.place` reply `r`, read right after the place.
    pub(crate) fn of(app: &VectorcraftApp, r: &Value) -> Self {
        Placed { warnings: warnings(r), clip_group: in_clip_group(app, r) }
    }

    /// Show it in the status bar: the first warning, with how many there are, and all of them in the
    /// status bar's hover ([`crate::io::show_with_notes`]). Art placed in a clip group also says how
    /// to edit its contents or release it. A place without warnings outside a clip group shows nothing.
    pub(crate) fn report(self, app: &mut VectorcraftApp) {
        let Placed { warnings, clip_group } = self;
        let Some(first) = warnings.first() else {
            if clip_group {
                app.status(PLACED_CLIP_GROUP);
            }
            return;
        };
        let (one, other) = if clip_group {
            (
                "Placed in a clip group (double-click it to edit its contents, or use Object › Clipping Mask › Release) with {n} note: {first}",
                "Placed in a clip group (double-click it to edit its contents, or use Object › Clipping Mask › Release) with {n} notes: {first}",
            )
        } else {
            ("Placed with {n} note: {first}", "Placed with {n} notes: {first}")
        };
        let status = crate::i18n::msg_n(warnings.len() as u64, one, other, &[("first", first)]);
        crate::io::show_with_notes(app, status, warnings);
    }
}

/// The status after a place puts vector art in a clip group: a single click selects the whole
/// group, so it says how to reach the art inside.
pub(crate) const PLACED_CLIP_GROUP: &str = "Placed in a clip group: double-click it to edit its contents, or use Object › Clipping Mask › Release";

/// Does `file.place` reply `r` name an editable clip group in the active document: vector art from
/// a PDF, `.ai`, EPS or VectorCraft file placed without a link? An image clipped by its file's
/// clipping path (the reply names its `image`), a group without a clipping path (SVG), a linked file
/// and template art (on a locked layer) are not.
pub(crate) fn in_clip_group(app: &VectorcraftApp, r: &Value) -> bool {
    if r.get("image").is_some() {
        return false;
    }
    let Some(id) = r["ids"].as_array().and_then(|ids| ids.first()).and_then(Value::as_u64).map(vectorcraft_doc::NodeId) else { return false };
    app.session.active().is_some_and(|st| editable_clip_group(&st.doc, id))
}

/// Is object `id` of `doc` a clip group the user can edit ([`vectorcraft_doc::Document::is_editable`]):
/// visible and unlocked, its layer and groups too, and not on a locked artboard?
pub(crate) fn editable_clip_group(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> bool {
    doc.node(id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Group { clip: true, .. })) && doc.is_editable(id)
}

/// The `warnings` of a `file.place` result.
pub(crate) fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

/// Restore the user's selection while the selection Replace made is unchanged and the user's objects
/// are still there as they were. The whole selection, guides, slices and new art included, goes through the selection filters as
/// they are now, and the current layer and active document stay current.
pub(crate) fn reselect(app: &mut VectorcraftApp, back: &Reselect) {
    let Some(st) = app.session.documents().iter().find(|st| st.uid == back.doc) else { return };
    // Type laid out again in other fonts is no edit of the objects it changes. The anchors and segments selected in one can
    // name other points after it.
    let unedited = st.same_content(&back.art);
    let whole = |id: &vectorcraft_doc::NodeId| !back.user.anchors.contains_key(id) && !back.user.segments.contains_key(id);
    let kept = |id: &vectorcraft_doc::NodeId| st.doc.node(*id).is_some_and(|n| back.art.node(*id) == Some(n) || (unedited && whole(id)));
    // A symbol part names a child of the symbol's art, which an edit to the symbol can change.
    let part_kept = back.user.symbol_part.is_none() || std::sync::Arc::ptr_eq(&st.doc, &back.art);
    if st.selections != back.selections
        || st.selection != back.swapped
        || st.isolation != back.isolation
        || !part_kept
        || !back.user.objects.iter().all(kept)
    {
        return;
    }
    let layer = st.active_layer;
    if let Err(e) = app.session.restore_selection(back.doc, back.user.clone()) {
        app.status(e.to_string());
        return;
    }
    if let Some(st) = app.session.document_mut(back.doc) {
        st.active_layer = layer;
    }
}

/// Run a paste whose bitmap was decoded off the UI thread, in its document, which is the active one:
/// the image replaces the internal clipboard, the objects selected when the paste started are
/// selected again, and the paste command runs as it runs at once ([`VectorcraftApp::run`]), into
/// the layer that was current when it started, with its errors in the status bar. A Copy or Cut
/// made since the paste started keeps the internal clipboard it made, and so does a
/// `clipboard.import*` command.
fn finish_paste(app: &mut VectorcraftApp, paste: Paste) {
    let import = app.session.clipboard.import.number();
    let imported = import.is_some() && import != paste.clipboard.import.number();
    let kept = (imported || app.clipboard_publishing.latest() != paste.copied).then(|| app.session.clipboard.clone());
    let mut source = None;
    // What another app copied replaces the internal clipboard; the formats of the app's last copy then
    // belong to a Copy or Cut made since the paste started, when there is one.
    let adopted = match paste.pasted {
        Ok(Some(Pasted::Image(mime, read, instead))) => app.adopt_image_read(mime, paste.center, read).inspect(|()| {
            if instead {
                app.show_picture_instead(Vec::new());
            }
        }),
        Ok(Some(Pasted::Art(art))) => app.adopt_art(art, paste.center),
        Ok(Some(Pasted::Flavour(f))) => app.adopt_flavour(&f, paste.center),
        Ok(Some(Pasted::Copy(copy))) => {
            app.adopt_copy(*copy.clip, &copy.report);
            source = copy.source;
            Ok(())
        }
        Ok(None) => {
            app.session.clipboard = paste.clipboard;
            Ok(())
        }
        Err(e) => Err(e),
    };
    let chain = paste.chain;
    let selection = paste.selection.or_else(|| app.placing.chains.get_mut(&chain).and_then(|ch| ch.left.take()));
    let mut deferred = false;
    let left = match adopted {
        Err(e) => {
            app.status(e);
            selection
        }
        Ok(()) => {
            // Where new art goes now, before a selection changes the current layer.
            let current = Insertion::of(app);
            // The objects selected when the paste started (or that the paste it follows left) are
            // selected again (those that are left), as `Session::place_read` selects the object
            // Replace swaps.
            let now = app.session.doc().map(|st| st.selection.objects.clone()).unwrap_or_default();
            if let Some(selection) = selection.filter(|s| *s != now) {
                let left: Vec<u64> =
                    selection.iter().filter(|id| app.session.doc().is_ok_and(|st| st.doc.node(**id).is_some())).map(|id| id.0).collect();
                let _ = app.session.execute("select.set", &json!({ "ids": left }));
            }
            // The paste goes where new art went when it started (the current layer, the isolated
            // group, the object Draw Inside draws into), and what the user changed meanwhile is
            // kept.
            let insertion = paste.insertion.or_now(current.as_ref(), app, pastes_inside(&paste.id));
            insertion.clone().set(app);
            let requested_selection = app.session.doc().map(|st| st.selection.objects.clone()).unwrap_or_default();
            app.placing.adopted = true;
            // `run` shows an error in the status bar.
            let _ = app.run(&paste.id, paste.params);
            // Also when the paste did not reach the clipboard (the Type tool took it).
            app.placing.adopted = false;
            deferred = defer_question(app, chain, &insertion, requested_selection, source);
            if let Some(current) = current {
                current.restore_changed(&insertion, app);
            }
            app.session.doc().ok().map(|st| st.selection.objects.clone())
        }
    };
    // The chain's next paste takes the selection this one left, and a paste given with it and the
    // insertion context joins the chain while a paste of it waits ([`poll`] drops the chain).
    let context = app.session.doc().ok().map(|st| st.selection.objects.clone()).zip(Insertion::of(app));
    if !deferred && let Some(ch) = app.placing.chains.get_mut(&chain) {
        ch.left = left;
        if let Some(context) = context {
            ch.context = context;
        }
    }
    if let Some(kept) = kept {
        app.session.clipboard = kept;
    }
}

fn finish_chain(app: &mut VectorcraftApp, chain: u64) {
    if let Some(ch) = app.placing.chains.get_mut(&chain) {
        ch.waiting = ch.waiting.saturating_sub(1);
        if ch.waiting == 0 {
            app.placing.chains.remove(&chain);
            app.placing.latest_chain.retain(|_, c| *c != chain);
        }
    }
}

/// Release a deferred paste when its Swatch Conflict dialog is canceled or replaced.
pub(crate) fn cancel_swatch_paste(app: &mut VectorcraftApp) {
    if let Some(waiting) = app.placing.swatch_paste.take() {
        if let Some(ch) = app.placing.chains.get_mut(&waiting.chain) {
            ch.left = Some(waiting.selection);
        }
        finish_chain(app, waiting.chain);
    }
}

/// The questions a paste asks before it runs, which differ in the param that holds the answer and
/// in how the changed question is told.
#[derive(Clone, Copy)]
enum Question {
    SwatchConflict,
    ProfileMismatch,
}

/// The answer of question `id`, whichever of the two it is.
fn take_question(app: &mut VectorcraftApp, id: DialogId) -> (Question, Taken) {
    match crate::dialogs::swatch_conflict::take(app, id) {
        Taken::Open => (Question::ProfileMismatch, crate::dialogs::profile_mismatch::take_paste(app, id)),
        taken => (Question::SwatchConflict, taken),
    }
}

/// Marks the question the paste just asked as the one chain `chain` waits on, and keeps the
/// paste's context for its answer, with what the internal clipboard was decoded from (`source`) →
/// whether a question is open.
fn defer_question(
    app: &mut VectorcraftApp,
    chain: u64,
    insertion: &Insertion,
    selection: Vec<vectorcraft_doc::NodeId>,
    source: Option<CopySource>,
) -> bool {
    let Ok((doc, reverts)) = app.session.doc().map(|st| (st.uid, st.reverts)) else { return false };
    let asked = if let Some(id) = crate::dialogs::swatch_conflict::id(app) {
        crate::dialogs::swatch_conflict::defer(app, chain);
        id
    } else if let Some(id) = crate::dialogs::profile_mismatch::paste_id(app) {
        crate::dialogs::profile_mismatch::defer_paste(app, chain);
        id
    } else {
        return false;
    };
    let clipboard = app.session.clipboard.clone();
    app.placing.swatch_paste =
        Some(PendingSwatch { clipboard, source, replaced: None, insertion: insertion.clone(), selection, doc, reverts, chain, asked });
    true
}

/// Runs a deferred paste whose question was answered, and releases it when the question closed
/// without an answer or another dialog took the window over it.
pub(crate) fn settle_swatch_paste(app: &mut VectorcraftApp) {
    let asked = app.placing.swatch_paste.as_ref().map(|waiting| waiting.asked);
    let (question, taken) = match asked {
        Some(asked) => take_question(app, asked),
        // A paste that ran at once (automation's) waits on nothing deferred: its Swatch Conflict answer runs it.
        None => (Question::SwatchConflict, crate::dialogs::swatch_conflict::take(app, dialog_id(crate::dialogs::swatch_conflict::KIND))),
    };
    let answer = match taken {
        Taken::Open => {
            // The question is the window's one dialog: another dialog opened over it replaces it.
            if let Some(asked) = asked
                && crate::dialogs::host::top_dialog(app).is_some_and(|top| top != asked)
            {
                if let (Some(host), Some(ctx)) = (app.dialogs(), app.ui_ctx.clone()) {
                    host.with(|h| h.cancel_by_id(&ctx, asked));
                }
                cancel_swatch_paste(app);
            }
            return;
        }
        Taken::Cancelled => return cancel_swatch_paste(app),
        Taken::Answered(answer) => answer,
    };
    run_answer(app, question, answer);
}

/// Runs the paste that `answer` answered `question` for ([`Taken::Answered`]), once its copy is decoded
/// again when the color spaces of its document have changed since it was decoded ([`decode_answered`]).
fn run_answer(app: &mut VectorcraftApp, question: Question, answer: Value) {
    let Some(answer) = decode_answered(app, question, answer) else { return };
    let command = answer["command"].as_str().unwrap_or_default().to_string();
    let seen = answer["asked"].clone();
    let changed = |app: &mut VectorcraftApp, command: &str, params: &Value| match question {
        Question::SwatchConflict => crate::dialogs::swatch_conflict::changed(app, command, params, &seen),
        Question::ProfileMismatch => {
            crate::dialogs::profile_mismatch::paste_changed(app, command, params, seen.as_array().map_or(&[], Vec::as_slice))
        }
    };
    let key = match question {
        Question::SwatchConflict => "swatchConflict",
        Question::ProfileMismatch => "profileMismatch",
    };
    let recheck = Recheck { key, changed: &changed };
    if let Err(e) = confirm_swatch_paste(app, &command, answer["params"].clone(), answer["deferred"].as_u64(), Some(&recheck)) {
        app.status(e);
    }
}

/// When the color spaces of the answered paste's document have changed since its copy was decoded, puts
/// the paste before everything being read for Place, for [`poll`] to have its copy decoded again
/// ([`decode_again`]) and then run it with `answer`, which is checked against the new colors → `None`.
/// Any other paste takes its answer at once → `answer`.
fn decode_answered(app: &mut VectorcraftApp, question: Question, answer: Value) -> Option<Value> {
    let documents = app.session.documents();
    let stale = |waiting: &mut PendingSwatch| {
        answer["deferred"].as_u64() == Some(waiting.chain)
            && documents.iter().find(|st| st.uid == waiting.doc && st.reverts == waiting.reverts).is_some_and(|st| {
                let now = vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc);
                waiting.source.as_ref().is_some_and(|source| !source.converted_for(&now))
            })
    };
    let Some(waiting) = app.placing.swatch_paste.take_if(stale) else { return Some(answer) };
    let (doc, reverts, chain) = (waiting.doc, waiting.reverts, waiting.chain);
    let label = "Pasting".to_string();
    let started = crate::export_progress::now(app);
    app.status(format!("{label}…"));
    let pending = Pending {
        name: "clipboard".into(),
        label,
        doc,
        reverts,
        dropped: false,
        paste: true,
        embed: false,
        relink: false,
        update: false,
        #[cfg(not(target_arch = "wasm32"))]
        changed: None,
        #[cfg(not(target_arch = "wasm32"))]
        waited: false,
        quiet: false,
        links: None,
        converts: false,
        chain: Some(chain),
        done: channel().1,
        ready: Some(Ok(Read::Answered(Box::new(AnsweredPaste { waiting, report: Default::default(), question, answer })))),
        scope: ScopeHandle::capture(),
        token: CancelToken::new(),
        hidden: false,
        started,
        fonts: Arc::default(),
        _keep: None,
        select_on_failure: None,
        on_cancel: None,
        notes: None,
    };
    app.placing.pending.insert(0, pending);
    None
}

/// Does the paste command `id` paste inside the object Draw Inside draws into? Paste in Front and
/// Paste in Back keep their own places.
fn pastes_inside(id: &str) -> bool {
    !matches!(id, "edit.pasteInFront" | "edit.pasteInBack")
}

/// The answer a paste question gave, checked again where the paste runs (in the document and with
/// the clipboard it was given with): `key` is the param that holds the answer, and `changed` tells
/// whether the question the paste command `id` with those params would ask now differs from the one
/// answered. The paste then runs without the answer, and so asks again.
pub(crate) struct Recheck<'a> {
    pub key: &'static str,
    pub changed: &'a dyn Fn(&mut VectorcraftApp, &str, &Value) -> bool,
}

/// `params` without the answer `recheck` names when the question it answered has changed.
fn rechecked(app: &mut VectorcraftApp, id: &str, mut params: Value, recheck: Option<&Recheck<'_>>) -> Value {
    if let Some(r) = recheck
        && (r.changed)(app, id, &params)
        && let Some(o) = params.as_object_mut()
    {
        o.remove(r.key);
    }
    params
}

/// Runs paste `id` with the answered `params`: a paste into type goes on in the Type tool.
fn run_confirmed(app: &mut VectorcraftApp, id: &str, params: Value) -> Result<Value, String> {
    if id == crate::panels::character::TYPE_PASTE {
        return crate::panels::character::answered_type_paste(app, &params);
    }
    app.run(id, params)
}

/// Run the command confirmed by the deferred paste's Swatch Conflict or Paste Profile Mismatch
/// dialog, asking again first when `recheck` finds that the question has changed.
pub(crate) fn confirm_swatch_paste(
    app: &mut VectorcraftApp,
    id: &str,
    params: Value,
    token: Option<u64>,
    recheck: Option<&Recheck<'_>>,
) -> Result<Value, String> {
    if !app.placing.swatch_paste.as_ref().is_some_and(|waiting| Some(waiting.chain) == token) {
        if token.is_some() || app.placing.swatch_paste.is_some() {
            cancel_swatch_paste(app);
            return Err("the deferred paste is no longer available".into());
        }
        let params = rechecked(app, id, params, recheck);
        return run_confirmed(app, id, params);
    }
    let Some(waiting) = app.placing.swatch_paste.take() else { return app.run(id, params) };
    let Some(index) = app.session.documents().iter().position(|st| st.uid == waiting.doc) else {
        finish_chain(app, waiting.chain);
        return Err("Couldn't paste: the document it was pasted in was closed".into());
    };
    // File → Revert threw away the content the paste was given in: nothing is pasted, and the
    // clipboard, selection and insertion context stay as they are.
    if app.session.documents().get(index).is_some_and(|st| st.reverts != waiting.reverts) {
        finish_chain(app, waiting.chain);
        return Err("Couldn't paste: the document it was pasted in was reverted".into());
    }
    app.session.set_active(index);
    app.sync_views();
    let current = std::mem::replace(&mut app.session.clipboard, waiting.clipboard);
    // The internal clipboard gets back what it holds now, unless that is the copy this paste put there
    // and has decoded again: the new one then stays, as it does for a paste that asks nothing.
    let kept = (waiting.replaced.as_ref() != Some(&current)).then_some(current);
    let changed = Insertion::of(app);
    let now = app.session.doc().map(|st| st.selection.objects.clone()).unwrap_or_default();
    let selected: Vec<u64> =
        waiting.selection.iter().filter(|id| app.session.doc().is_ok_and(|st| st.doc.node(**id).is_some())).map(|id| id.0).collect();
    if selected != now.iter().map(|id| id.0).collect::<Vec<_>>() {
        let _ = app.session.execute("select.set", &json!({"ids": selected}));
    }
    let insertion = waiting.insertion.clone().or_now(changed.as_ref(), app, pastes_inside(id));
    insertion.clone().set(app);
    // The question checked again with the clipboard and document the paste runs with.
    let params = rechecked(app, id, params, recheck);
    app.placing.adopted = true;
    let result = run_confirmed(app, id, params);
    app.placing.adopted = false;
    // The paste asked again (Swatch Conflict after Paste Profile Mismatch, or the same question
    // about what changed): it stays deferred, in the context it was given in.
    if defer_question(app, waiting.chain, &insertion, waiting.selection.clone(), waiting.source) {
        if let Some(changed) = changed {
            changed.restore_changed(&insertion, app);
        }
        if let Some(kept) = kept {
            app.session.clipboard = kept;
        }
        return result;
    }
    if let Some(changed) = changed {
        changed.restore_changed(&insertion, app);
    }
    if let Some(kept) = kept {
        app.session.clipboard = kept;
    }
    let left = if result.is_ok() { app.session.doc().ok().map(|st| st.selection.objects.clone()) } else { Some(waiting.selection) };
    let context = app.session.doc().ok().map(|st| st.selection.objects.clone()).zip(Insertion::of(app));
    if let Some(ch) = app.placing.chains.get_mut(&waiting.chain) {
        ch.left = left;
        if let Some(context) = context {
            ch.context = context;
        }
    }
    finish_chain(app, waiting.chain);
    result
}

/// The progress window's Cancel: the files being read for Place aren't placed, and the queued pastes
/// (waiting for their bitmap, or for a dialog or a drag to end) aren't pasted. Nothing changes in
/// the documents, so no undo step is recorded. Clipboard observations from canceled reads still
/// invalidate a failed Copy. A paste that waits on its own Swatch Conflict or
/// Paste Profile Mismatch question is not queued: that question's answer or Cancel decides it. Linked files that
/// changed on disk ([`update_changed`]) are read on: they are canceled only when nothing else is being read.
pub fn cancel_all(app: &mut VectorcraftApp) -> Value {
    let Placing { pending, updates, .. } = &mut app.placing;
    let pending = std::mem::take(if pending.is_empty() { updates } else { pending });
    let cancelled = pending.len();
    for mut p in pending {
        p.token.cancel();
        // Later entries may have finished without poll caching their result yet.
        let reading = match p.ready.take().map(Ok).unwrap_or_else(|| p.done.try_recv()) {
            Ok(r) => {
                forget_unwritten(app, &r);
                false
            }
            Err(TryRecvError::Empty) => p.paste,
            Err(TryRecvError::Disconnected) => false,
        };
        let there = app.session.documents().iter().any(|st| st.uid == p.doc && st.reverts == p.reverts);
        if let Some(back) = p.select_on_failure.as_ref().filter(|_| there) {
            reselect(app, back);
        }
        clear_status(app, &p);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(mut changed) = p.changed.take() {
            app.session.take_newer_updates(&changed);
            app.session.pass_changed_links(&mut changed);
        }
        if let Some(on_cancel) = p.on_cancel.take().filter(|_| there) {
            on_cancel(app);
        }
        // Each canceled paste leaves its chain; a paste of the chain that waits on its question still holds its own
        // place there until the question is answered.
        if let Some(chain) = p.chain {
            finish_chain(app, chain);
        }
        if reading {
            app.placing.canceled_pastes.push(p.done);
        }
    }
    json!({ "cancelled": cancelled })
}

/// Can any file being read, or any queued paste, be canceled?
pub fn can_cancel(app: &VectorcraftApp) -> bool {
    !app.placing.idle()
}

/// Whether a pending Place waits for the installed font scan.
#[doc(hidden)]
pub fn waiting_for_fonts(app: &VectorcraftApp) -> bool {
    app.placing.pending.iter().any(|p| !p.paste && p.fonts.load(Ordering::Acquire))
}

/// Is a placed file being read that the progress window shows?
pub fn any_shown(app: &VectorcraftApp) -> bool {
    app.placing.pending.iter().any(|p| !p.paste && !p.hidden)
}

/// The progress window's entry for the first file being read for Place; it can only be cancelled.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<Shown> {
    let waiting: Vec<&Pending> = app.placing.pending.iter().filter(|p| !p.paste && !p.hidden).collect();
    let first = *waiting.first()?;
    let more = waiting.len() - 1;
    Some(Shown {
        title: format!("{}…", crate::i18n::msg(&first.label)),
        step: if first.converts {
            tl!("Converting colors…").to_string()
        } else {
            crate::opening::reading_step(first.fonts.load(Ordering::Acquire))
        },
        fraction: None,
        counts: None,
        queued: (more > 0).then(|| crate::i18n::tn(more as u64, "{n} more file waiting", "{n} more files waiting").to_string()),
        started: first.started,
        cancel: "file.cancelPlace",
        hide: None,
    })
}

#[cfg(test)]
pub(crate) mod tests;
