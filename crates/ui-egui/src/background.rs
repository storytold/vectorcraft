//! Background Save and Background Export (Preferences → File Handling): a save or an export encodes
//! and writes a snapshot of the document on a worker thread while editing goes on. The status bar
//! shows what is in progress; the result is applied on the UI thread when it arrives (a save marks
//! the document saved as of its snapshot, so edits made meanwhile keep it modified). Exports and
//! saves show in the progress window ([`crate::export_progress`]) with Cancel and Continue in
//! Background.
//!
//! A save or an export that has to follow the jobs in progress is put in a queue ([`queues`], [`queue`]) and starts
//! from [`poll`] once they are done, so the interface keeps drawing. A control client waits for its answer instead
//! ([`answers_client`]), and while an action records the work is done before the command returns, so its step keeps
//! its place.
//!
//! It needs a thread-safe writer from the host ([`crate::Services::write_shared`], desktop);
//! without one (the web, which downloads) the work runs at once, as with the preference off.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::{self, progress::Progress};
use vectorcraft_engine::file_access::ScopeHandle;
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_engine::font_install::Cancel;

use crate::{VectorcraftApp, export_progress};

/// Writes a file; callable from any thread.
pub type SharedWriteFn = std::sync::Arc<dyn Fn(&str, &[u8]) -> Result<(), String> + Send + Sync>;

/// Writes the file at a path with what the filler it is given writes into it (atomically, as
/// `vectorcraft_format::write_atomic_with`); callable from any thread.
pub type SharedStreamFn =
    std::sync::Arc<dyn Fn(&str, &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<(), String> + Send + Sync>;

/// A writer for the work: the host's file writer (or browser download) on the UI thread, the
/// shared one on the worker.
pub type Writer<'a> = &'a mut dyn FnMut(&str, &[u8]) -> Result<(), String>;

/// Encodes and writes a snapshot (no access to the app) → the result handed to [`Then`].
type Work = Box<dyn FnOnce(Writer) -> Result<Value, String> + Send>;

/// Applies a result on the UI thread (document state, status, recent files) → the command result.
type Then = Box<dyn FnOnce(&mut VectorcraftApp, Result<Value, String>) -> Result<Value, String>>;

/// A job's id, a moment right after its work and the work's result, back from the worker.
type Done = (u64, fileio::FileMoment, Result<Value, String>);

/// Work waiting on a [`Lane`].
type Task = Box<dyn FnOnce(&Lane) + Send>;

/// What a [`Lane`] shares with the job that drains it.
#[derive(Default)]
struct LaneState {
    queue: VecDeque<Task>,
    /// A drain job was spawned and has not found the queue empty yet.
    running: bool,
}

#[derive(Default)]
struct SharedLane {
    state: Mutex<LaneState>,
    changed: Condvar,
}

/// Work that runs one task at a time in the order it was pushed, on one job of the host's
/// [`craft::host::Jobs`]. `Jobs::spawn` runs jobs side by side and a `JobQueue` runs the newest
/// first among equals, but a save's result is applied in start order and a batch of large
/// pictures is decoded in turn.
#[derive(Clone, Default)]
pub(crate) struct Lane {
    shared: Arc<SharedLane>,
}

impl Lane {
    /// Unit tests: whether tasks pushed to `self` and to `other` wait for one another.
    #[cfg(test)]
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    /// Queues `task`; when no job drains the lane, spawns one named `name`.
    pub(crate) fn push(&self, jobs: &dyn craft::host::Jobs, name: &'static str, task: Task) {
        self.queue(jobs, name, |queue| queue.push_back(task));
    }

    /// [`Self::push`] before the tasks that wait: `task` runs after the one that runs now.
    pub(crate) fn push_first(&self, jobs: &dyn craft::host::Jobs, name: &'static str, task: Task) {
        self.queue(jobs, name, |queue| queue.push_front(task));
    }

    fn queue(&self, jobs: &dyn craft::host::Jobs, name: &'static str, add: impl FnOnce(&mut VecDeque<Task>)) {
        let spawn = {
            let mut state = self.shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            add(&mut state.queue);
            !std::mem::replace(&mut state.running, true)
        };
        if spawn {
            let drainer = Drainer { lane: Some(self.clone()) };
            jobs.spawn(name, Box::new(move || drainer.run()));
        }
    }

    /// Rechecks waiters' predicates after a task publishes a result.
    pub(crate) fn notify(&self) {
        let _state = self.shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.shared.changed.notify_all();
    }

    /// Checks for a result until one arrives or the drainer stops. A task that publishes a result
    /// calls [`Self::notify`] after publication.
    pub(crate) fn wait_for<T>(&self, mut result: impl FnMut() -> Option<T>) -> Option<T> {
        let shared = &self.shared;
        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(value) = result() {
                return Some(value);
            }
            if !state.running {
                return None;
            }
            #[cfg(any(test, feature = "testing"))]
            if let Some(waiting) = ON_WAIT.with_borrow_mut(Option::take) {
                waiting();
            }
            state = shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The job that drains a [`Lane`]. When the host drops the job without running it (a thread that could not
/// be started), the lane is drained where the job is dropped. When a task panics, the lane is marked idle, so
/// the next push starts a new drain.
struct Drainer {
    /// The lane, until the job runs.
    lane: Option<Lane>,
}

impl Drainer {
    fn run(mut self) {
        if let Some(lane) = self.lane.take() {
            drain_guarded(&lane);
        }
    }
}

impl Drop for Drainer {
    fn drop(&mut self) {
        if let Some(lane) = self.lane.take() {
            drain_guarded(&lane);
        }
    }
}

/// [`drain`], marking the lane idle when a task panics.
fn drain_guarded(lane: &Lane) {
    let mut idle = Idle { shared: &lane.shared, armed: true };
    drain(lane);
    idle.armed = false;
}

/// Marks the lane idle when a task panics out of [`drain`].
struct Idle<'a> {
    shared: &'a SharedLane,
    armed: bool,
}

impl Drop for Idle<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.running = false;
            self.shared.changed.notify_all();
        }
    }
}

/// Runs the lane's tasks until none is left; the lock is not held while one runs, so a task may push
/// another and an inline `Jobs` may run this inside `push`.
fn drain(lane: &Lane) {
    loop {
        let task = {
            let mut state = lane.shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            match state.queue.pop_front() {
                Some(task) => task,
                None => {
                    state.running = false;
                    lane.shared.changed.notify_all();
                    return;
                }
            }
        };
        task(lane);
    }
}

/// What a job that shows in the progress window does: its Cancel and Continue in Background act on
/// the jobs of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An export (Background Export): `file.cancelExport`, `file.exportInBackground`.
    Export,
    /// A save (Background Save): `file.cancelSave`, `file.saveInBackground`.
    Save,
}

/// A job in progress.
pub struct Job {
    id: u64,
    /// What the job does, for the progress window and its commands.
    pub kind: Kind,
    /// What the status bar and `ui.inspect` show ("Saving Poster.vectorcraft"); empty for work they
    /// don't show.
    pub label: String,
    /// The document the job reads (`DocState::uid`), if any.
    pub doc: Option<u64>,
    /// How far an export or a save has got, and its Cancel ([`crate::export_progress`] shows it).
    pub progress: Option<Arc<Progress>>,
    /// Continue in Background: the progress dialog no longer shows this job.
    pub hidden: bool,
    /// [`export_progress::now`] when the job started, which the progress window waits
    /// [`export_progress::DELAY`] from.
    pub(crate) started: f64,
    /// [`crate::state::UiState::status_sets`] before the job set its status line.
    sets: u64,
    /// The status line the job set ("<label>…"); empty when it set none.
    line: String,
    /// The status generation and text of a print refusal that replaced this job's pending line.
    failure_note_at: Option<(u64, String)>,
    /// The document whose content it writes, or the one in front when it started ([`Background::writes_for`]).
    owner: Option<u64>,
    /// The document as a save to its own file writes it ([`Background::saves_content`]).
    source: Option<Arc<Document>>,
    /// The file a save makes its document's own once it is written ([`Background::own_files`]).
    own_file: Option<String>,
    /// It runs the write of its document's save flow ([`Background::runs_flow`]).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    flow: bool,
    /// The document whose own file it writes without being a save to it ([`Background::writes_own_file`]).
    over_own: Option<u64>,
    then: Then,
}

impl Job {
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Was the job cancelled (it writes nothing more; its result is still on its way)?
    pub fn cancelled(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.cancelled())
    }
}

/// The jobs a queued save or export has to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waits {
    /// The jobs that read its own document.
    Document,
    /// Every job.
    All,
}

/// What a [`Queued`] save or export runs.
type Start = Box<dyn FnOnce(&mut VectorcraftApp) -> Result<Value, String>>;

/// A save or an export that starts once the jobs it follows are done.
struct Queued {
    waits: Waits,
    kind: Kind,
    /// What the status bar and `ui.inspect` show.
    label: String,
    /// The document it was asked for (`DocState::uid`), in front while it starts.
    doc: u64,
    /// Open the file it saves in the system viewer ([`crate::io::save::view_written`]).
    view: bool,
    /// Tells a repeated request apart from another one ([`queue_once`]); empty for work that is never the same and
    /// does not wait for a save that compares its file.
    #[cfg(not(target_arch = "wasm32"))]
    key: String,
    /// It runs the write of its document's save flow ([`Background::has_flow`]).
    #[cfg(not(target_arch = "wasm32"))]
    flow: bool,
    /// Tells it apart from the other work in the queue, wherever it moves there.
    #[cfg(not(target_arch = "wasm32"))]
    id: u64,
    /// Something follows the save it goes on with ([`Background::holds_followed`]).
    #[cfg(not(target_arch = "wasm32"))]
    followed: bool,
    /// The file-access scope of the request.
    scope: ScopeHandle,
    /// A control client asked for it.
    automated: bool,
    /// It goes on from a control request's answer, with no reply that tells what fails
    /// ([`crate::app::DialogWork::after_reply`]).
    after_reply: bool,
    /// The files a replace question allowed the request to replace.
    allowance: crate::io::save::Allowance,
    start: Start,
}

/// The lane the work runs on and the jobs it has not finished.
#[derive(Default)]
pub struct Background {
    /// The saves and exports that wait for jobs in progress, in the order they were asked for.
    queue: Vec<Queued>,
    /// The place in the queue of the save or export that is starting: it does not wait for those behind
    /// it, and what it queues itself takes this place.
    from_queue: Option<usize>,
    /// The queued work that is starting was asked for before the action that records now: the files it
    /// writes are not steps of it.
    pub(crate) unrecorded: bool,
    /// The results' channel, made with the first job.
    results: Option<(Sender<Done>, Receiver<Done>)>,
    lane: Lane,
    /// Jobs in the order they were started (the lane runs them in that order).
    pub jobs: Vec<Job>,
    next_id: u64,
    /// The [`Queued::id`] of the work asked for last that waits or waited in the queue.
    #[cfg(not(target_arch = "wasm32"))]
    last_queued: u64,
    /// How many saves and exports were put in the queue.
    #[cfg(not(target_arch = "wasm32"))]
    queued_count: u64,
    /// Work started while this is set runs at once, whatever the preferences ([`in_foreground`]).
    foreground: bool,
    /// [`crate::state::UiState::status_sets`] right after Cancel Save set its line, or after a save
    /// it reached set the line that followed it; `None` before any Cancel Save.
    pub(crate) save_cancel_line: Option<u64>,
    /// The same for Cancel Export and the exports it reached.
    pub(crate) export_cancel_line: Option<u64>,
    /// The completing job's starting generation and pending line, and the refusal's generation.
    displaced_status: Option<(u64, String, u64)>,
    /// Lookups started with [`look_up`] that have not reported.
    lookups: Vec<Pending>,
    /// Work started with [`look_up_to_the_end`] that has not reported. Quit waits for it.
    #[cfg(not(target_arch = "wasm32"))]
    awaited: Vec<Pending>,
}

/// A lookup that has not reported.
struct Pending {
    /// Where its result arrives.
    rx: Receiver<Lookup>,
    lost: Lost,
    /// [`export_progress::now`] when it started.
    #[cfg(not(target_arch = "wasm32"))]
    started: f64,
    /// Stops work started with [`look_up_to_the_end`] until it begins to write ([`Cancel::begin_commit`]).
    #[cfg(not(target_arch = "wasm32"))]
    stop: Cancel,
}

impl Pending {
    /// Waits for the result and applies it.
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn wait(self, app: &mut VectorcraftApp) {
        match self.rx.recv() {
            Ok(found) => found(app),
            Err(_) => (self.lost)(app),
        }
    }
}

/// What a [`look_up`] found, applied to the app on the UI thread.
pub(crate) type Lookup = Box<dyn FnOnce(&mut VectorcraftApp) + Send>;

/// Applied on the UI thread in place of a [`look_up`]'s result when it gives none.
pub(crate) type Lost = Box<dyn FnOnce(&mut VectorcraftApp)>;

impl Background {
    /// Is a job reading document `uid` still running, or a save or an export of it queued?
    pub fn busy_with(&self, uid: u64) -> bool {
        self.running_for(uid) || self.queue.iter().any(|q| q.doc == uid)
    }

    /// Is a file of document `uid`, an export's or a package's too, still being written or queued?
    pub(crate) fn writes_for(&self, uid: u64) -> bool {
        self.busy_with(uid) || self.jobs.iter().any(|j| j.owner == Some(uid))
    }

    /// Is a job reading document `uid` still running?
    pub(crate) fn running_for(&self, uid: u64) -> bool {
        self.jobs.iter().any(|j| j.doc == Some(uid))
    }

    /// Is the write of document `uid`'s save flow running?
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn runs_flow(&self, uid: u64) -> bool {
        self.jobs.iter().any(|j| j.doc == Some(uid) && j.flow)
    }

    /// Notes what the last job started writes: `source` when it saves the content of its document to
    /// the document's own file, that file (`own_file`), and whether it runs the write of the document's save `flow`.
    pub(crate) fn note_save(&mut self, source: Option<Arc<Document>>, own_file: Option<String>, flow: bool) {
        if let Some(job) = self.jobs.last_mut() {
            job.source = source;
            job.own_file = own_file;
            job.flow = flow;
        }
    }

    /// Notes that the last job started, a copy or an export, writes the own file of document `uid`.
    pub(crate) fn note_over_own(&mut self, uid: u64) {
        if let Some(job) = self.jobs.last_mut() {
            job.over_own = Some(uid);
        }
    }

    /// Is a job running that writes the own file of document `uid`: a save to it, or a copy or an export
    /// over it?
    pub(crate) fn writes_own_file(&self, uid: u64) -> bool {
        self.jobs.iter().any(|j| j.over_own == Some(uid) || j.doc == Some(uid) && j.source.is_some())
    }

    /// The files that the running saves make their documents' own once they are written, each with its document's uid.
    pub(crate) fn own_files(&self) -> impl Iterator<Item = (u64, &str)> {
        self.jobs.iter().filter_map(|j| j.doc.zip(j.own_file.as_deref()))
    }

    /// Is a save or an export of document `uid` queued before one asked for now?
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queued_for(&self, uid: u64) -> bool {
        self.from_queue.is_none() && self.queue.iter().any(|q| q.doc == uid)
    }

    /// Is the request `key` for document `uid` queued by a person ([`queue_once`])?
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queued_once(&self, uid: u64, key: &str) -> bool {
        self.queue.iter().any(|q| q.doc == uid && q.key == key && !q.automated)
    }

    /// Is a save that can give document `uid` another file, or make its content the saved one, running,
    /// or queued before one asked for now? `canceled` counts one that was canceled and has not ended.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn saves(&self, uid: u64, canceled: bool) -> bool {
        self.jobs.iter().any(|j| j.doc == Some(uid) && j.source.is_some() && (canceled || !j.cancelled()))
            || self.from_queue.is_none() && self.queue.iter().any(|q| q.doc == uid && q.kind == Kind::Save && q.key != "copy")
    }

    /// Is the write of document `uid`'s save flow running or queued?
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_flow(&self, uid: u64) -> bool {
        self.runs_flow(uid) || self.queue.iter().any(|q| q.doc == uid && q.flow)
    }

    /// Notes that the save just queued runs the write of its document's save flow, which goes before the work that waited
    /// for that flow ([`Self::goes_first`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queued_flow(&mut self) {
        if let Some(queued) = self.just_queued() {
            queued.flow = true;
        }
        self.goes_first();
    }

    /// Moves the document's queued saves and packages that waited for its save flow ([`ready`]) behind the save or export
    /// just queued, which goes on with that flow: they were asked for later, and each may start a flow of its own. A copy
    /// keeps its turn, since it holds the document as it was when it was asked for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn goes_first(&mut self) {
        let next = self.from_queue.unwrap_or(self.queue.len()).min(self.queue.len());
        let mut before = std::mem::take(&mut self.queue);
        let behind = before.split_off(next);
        let queued = before.pop();
        let doc = queued.as_ref().map(|q| q.doc);
        let (waiting, before): (Vec<Queued>, Vec<Queued>) =
            before.into_iter().partition(|q| Some(q.doc) == doc && !q.key.is_empty() && q.key != "copy");
        self.from_queue = self.from_queue.map(|at| at.saturating_sub(waiting.len()));
        self.queue = before.into_iter().chain(queued).chain(waiting).chain(behind).collect();
    }

    /// Notes that something follows the save asked for last, which waits in the queue ([`Self::holds_followed`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn follow_queued(&mut self) {
        let last = self.last_queued;
        if let Some(queued) = self.queue.iter_mut().find(|q| q.id == last) {
            queued.followed = true;
        }
    }

    /// Does a save of document `uid` that something follows still wait in the queue? Another save of the document that
    /// ends or fails to start meanwhile is not the one it follows.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn holds_followed(&self, uid: u64) -> bool {
        self.queue.iter().any(|q| q.doc == uid && q.followed)
    }

    /// Notes that the copy just queued also waits while a save before it compares its file or asks about it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queued_copy(&mut self) {
        if let Some(queued) = self.just_queued() {
            queued.key = "copy".into();
        }
    }

    /// The save or export [`queue_for`] put in the queue last.
    #[cfg(not(target_arch = "wasm32"))]
    fn just_queued(&mut self) -> Option<&mut Queued> {
        let next = self.from_queue.unwrap_or(self.queue.len());
        self.queue.get_mut(next.checked_sub(1)?)
    }

    /// Is `st` being saved to its own file as it is now, with no edits since the save started?
    pub(crate) fn saves_content(&self, st: &DocState) -> bool {
        self.jobs.iter().any(|j| j.doc == Some(st.uid) && !j.cancelled() && j.source.as_ref().is_some_and(|doc| st.same_content(doc)))
    }

    /// Has the save of document `uid` queued last open its file in the system viewer once it is written.
    pub(crate) fn view_queued(&mut self, uid: u64) {
        if let Some(queued) = self.queue.iter_mut().rfind(|q| q.doc == uid && q.kind == Kind::Save) {
            queued.view = true;
        }
    }

    /// When the oldest job in progress started ([`export_progress::now`]). With no job and nothing queued, when the
    /// oldest work that Quit also waits for ([`look_up_to_the_end`]) did.
    pub(crate) fn oldest(&self) -> Option<f64> {
        let oldest = self.jobs.iter().map(|j| j.started).reduce(f64::min);
        #[cfg(not(target_arch = "wasm32"))]
        if self.queue.is_empty() {
            return oldest.or_else(|| self.awaited.iter().map(|lookup| lookup.started).reduce(f64::min));
        }
        oldest
    }

    /// Is no job running, nothing queued and no work started with [`look_up_to_the_end`] running?
    pub(crate) fn idle(&self) -> bool {
        self.jobs.is_empty() && self.queue.is_empty() && !self.awaits()
    }

    /// Is work started with [`look_up_to_the_end`] running?
    #[cfg(not(target_arch = "wasm32"))]
    fn awaits(&self) -> bool {
        !self.awaited.is_empty()
    }

    /// The web build has no such work.
    #[cfg(target_arch = "wasm32")]
    fn awaits(&self) -> bool {
        false
    }

    /// Is work started with [`look_up_to_the_end`] all that Quit still waits for?
    pub(crate) fn only_awaits(&self) -> bool {
        self.jobs.is_empty() && self.queue.is_empty() && self.awaits()
    }

    /// The labels of the saves and exports that wait in the queue.
    pub(crate) fn queued_labels(&self) -> impl Iterator<Item = &str> {
        self.queue.iter().map(|q| q.label.as_str())
    }

    /// Takes the queued work of `kind` out of the queue → the documents it was asked for.
    pub(crate) fn drop_queued(&mut self, kind: Kind) -> Vec<u64> {
        let (dropped, kept): (Vec<Queued>, Vec<Queued>) = std::mem::take(&mut self.queue).into_iter().partition(|q| q.kind == kind);
        self.queue = kept;
        dropped.iter().map(|q| q.doc).collect()
    }

    /// Cancel every export in progress or queued → how many there were.
    pub fn cancel_exports(&mut self) -> usize {
        self.cancel(Kind::Export) + self.drop_queued(Kind::Export).len()
    }

    /// Hide the exports in progress from the progress dialog (they go on) → how many there were.
    pub fn hide_exports(&mut self) -> usize {
        self.hide(Kind::Export)
    }

    /// Cancel every save in progress that the progress window can show → how many there were.
    pub fn cancel_saves(&mut self) -> usize {
        self.cancel(Kind::Save)
    }

    /// Hide the saves in progress from the progress window (they go on) → how many there were.
    pub fn hide_saves(&mut self) -> usize {
        self.hide(Kind::Save)
    }

    /// Hides document `uid`'s saves in progress from the progress window (they go on).
    pub(crate) fn hide_saves_of(&mut self, uid: u64) {
        for j in self.jobs.iter_mut().filter(|j| j.kind == Kind::Save && j.doc == Some(uid)) {
            j.hidden = true;
        }
    }

    /// Has a [`look_up`] not reported yet?
    pub(crate) fn looking_up(&self) -> bool {
        self.awaits() || !self.lookups.is_empty()
    }

    /// Is a job of `kind` in progress that can still be canceled, or one queued?
    pub fn running(&self, kind: Kind) -> bool {
        self.jobs.iter().any(|j| j.kind == kind && j.progress.is_some() && !j.cancelled()) || self.queue.iter().any(|q| q.kind == kind)
    }

    fn cancel(&mut self, kind: Kind) -> usize {
        let mut n = 0;
        for p in self.jobs.iter().filter(|j| j.kind == kind && !j.cancelled()).filter_map(|j| j.progress.as_ref()) {
            p.cancel();
            n += 1;
        }
        n
    }

    fn hide(&mut self, kind: Kind) -> usize {
        let mut n = 0;
        for j in self.jobs.iter_mut().filter(|j| j.kind == kind && j.progress.is_some() && !j.hidden && !j.cancelled()) {
            j.hidden = true;
            n += 1;
        }
        n
    }
}

/// Run `work` on a worker thread when `enabled` and the host can write from one, else now; `then`
/// gets its result on the UI thread. → `then`'s result, or `{background: true, status}` while the
/// work runs (the status bar shows `label`). With an empty `label` neither the status bar nor
/// `ui.inspect` shows the work, and the reply has no `status`.
pub fn run(
    app: &mut VectorcraftApp,
    enabled: bool,
    label: String,
    doc: Option<u64>,
    work: impl FnOnce(Writer) -> Result<Value, String> + Send + 'static,
    then: impl FnOnce(&mut VectorcraftApp, Result<Value, String>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    run_with_progress(app, enabled, label, doc, None, work, then)
}

/// [`run`] for work that reports to `progress` (an export): the progress dialog shows it while it
/// runs in the background, with Cancel.
pub fn run_with_progress(
    app: &mut VectorcraftApp,
    enabled: bool,
    label: String,
    doc: Option<u64>,
    progress: Option<Arc<Progress>>,
    work: impl FnOnce(Writer) -> Result<Value, String> + Send + 'static,
    then: impl FnOnce(&mut VectorcraftApp, Result<Value, String>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    start(app, enabled, label, doc, progress, Kind::Export, work, then)
}

/// [`run_with_progress`] for a save of document `doc`: the progress window shows it as a save, and
/// its Cancel is `file.cancelSave`.
pub fn run_saving(
    app: &mut VectorcraftApp,
    enabled: bool,
    label: String,
    doc: u64,
    progress: Arc<Progress>,
    work: impl FnOnce(Writer) -> Result<Value, String> + Send + 'static,
    then: impl FnOnce(&mut VectorcraftApp, Result<Value, String>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    start(app, enabled, label, Some(doc), Some(progress), Kind::Save, work, then)
}

/// Whether an enabled job goes to the worker now: false on the web, in tests without a shared
/// writer and in [`in_foreground`], where [`run`] does the work at once.
pub(crate) fn has_worker(app: &VectorcraftApp) -> bool {
    app.services.write_shared.is_some() && !app.background.foreground && app.services.download.is_none()
}

#[allow(clippy::too_many_arguments)]
fn start(
    app: &mut VectorcraftApp,
    enabled: bool,
    label: String,
    doc: Option<u64>,
    progress: Option<Arc<Progress>>,
    kind: Kind,
    work: impl FnOnce(Writer) -> Result<Value, String> + Send + 'static,
    then: impl FnOnce(&mut VectorcraftApp, Result<Value, String>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let work: Work = Box::new(work);
    let shared = app.services.write_shared.clone().filter(|_| enabled && has_worker(app));
    if let Some(write) = shared {
        let id = app.background.next_id;
        let jobs = app.jobs();
        let (sets, status) = (app.ui.status_sets, if label.is_empty() { String::new() } else { format!("{label}…") });
        let started = export_progress::now(app);
        let owner = doc.or_else(|| app.session.active().map(|st| st.uid));
        let bg = &mut app.background;
        bg.next_id += 1;
        let tx = bg.results.get_or_insert_with(channel).0.clone();
        // The automation roots in force here are in force there.
        let scope = ScopeHandle::capture();
        bg.lane.push(
            &*jobs,
            "vectorcraft-save",
            Box::new(move |lane| {
                let mut write = |p: &str, b: &[u8]| write(p, b).inspect(|()| fileio::settle_new(p));
                let work = || fileio::NewNames::default().run(|| work(&mut write));
                let r = scope
                    .run(|| vectorcraft_engine::guard::catch_panic(work))
                    .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")));
                // The next job can write the same file before the app takes this result.
                let ended = fileio::FileMoment::now();
                // The app may have quit meanwhile: nothing to hand it to.
                let _ = tx.send((id, ended, r));
                lane.notify();
            }),
        );
        let line = status.clone();
        bg.jobs.push(Job {
            id,
            kind,
            label: label.clone(),
            doc,
            progress,
            hidden: false,
            started,
            sets,
            line,
            failure_note_at: None,
            owner,
            source: None,
            own_file: None,
            flow: false,
            over_own: None,
            then: Box::new(then),
        });
        if label.is_empty() {
            return Ok(json!({ "background": true }));
        }
        app.status(status.clone());
        return Ok(json!({ "background": true, "status": status }));
    }
    let services = &mut app.services;
    let r = fileio::NewNames::default().run(|| work(&mut |p: &str, b: &[u8]| crate::io::write_to(services, p, b)));
    then(app, r)
}

/// Run `f` on the UI thread once job `id` has finished, right after the job's own result is
/// applied, with that applied result (an error when the work failed). Nothing runs when no job
/// `id` is in progress.
pub fn after(app: &mut VectorcraftApp, id: u64, f: impl FnOnce(&mut VectorcraftApp, &Result<Value, String>) + 'static) {
    let Some(job) = app.background.jobs.iter_mut().find(|j| j.id == id) else { return };
    let then = std::mem::replace(&mut job.then, Box::new(|_, r| r));
    job.then = Box::new(move |app, r| {
        let r = then(app, r);
        f(app, &r);
        r
    });
}

/// Run `f` with every save and export it starts written at once, as with the preferences off, so
/// its result is the written file or the error (a control client's `wait: true`). The jobs already
/// running finish first, so none of them writes over its files afterwards.
pub fn in_foreground<T>(app: &mut VectorcraftApp, f: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    wait_all_behind(app);
    let was = std::mem::replace(&mut app.background.foreground, true);
    // A panic caught further up (a control request's guard) still turns the setting back.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.background.foreground = was;
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Whether a control client asked for what runs now, and waits for its answer: the work that has to
/// follow the jobs in progress blocks until they are done instead of being queued. No client waits for what a
/// dialog pump runs after a request ([`crate::app::DialogWork::after_reply`]).
pub(crate) fn answers_client(app: &VectorcraftApp) -> bool {
    app.background.foreground || (app.automation_asked() && !app.dialog_work.after_reply())
}

/// Whether a save or an export of the document in front has to be queued ([`queue`]) behind the jobs
/// `waits` names. For a control client, and while an action records, the jobs finish first, and only
/// work queued before it that can't start yet makes it wait its turn.
pub(crate) fn queues(app: &mut VectorcraftApp, waits: Waits) -> bool {
    let Some(doc) = app.session.active().map(|st| st.uid) else { return false };
    let bg = &app.background;
    let busy = match waits {
        Waits::Document if bg.from_queue.is_some() => bg.running_for(doc),
        Waits::Document => bg.busy_with(doc),
        Waits::All => !bg.jobs.is_empty() || (bg.from_queue.is_none() && !bg.queue.is_empty()),
    };
    // The file of a recorded step is written before the command returns, as `write_plan` does without earlier jobs.
    if busy && (answers_client(app) || app.ui.recording.is_some()) {
        wait_all_behind(app);
        // Queued work that a dialog or a drag holds keeps its turn.
        let bg = &app.background;
        return bg.from_queue.is_none()
            && match waits {
                Waits::Document => bg.busy_with(doc),
                Waits::All => !bg.queue.is_empty(),
            };
    }
    busy
}

/// Queue `start`, a save or an export of the document in front: [`poll`] runs it once the jobs
/// `waits` names, and the work queued before it that it has to follow, are done. It runs with its
/// document in front, under the file-access scope in force now, and an error goes to the status bar
/// → `{background: true, queued: true}`.
pub(crate) fn queue(
    app: &mut VectorcraftApp,
    waits: Waits,
    kind: Kind,
    label: String,
    start: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let doc = app.session.active().ok_or("no document")?.uid;
    may_queue(app)?;
    queue_for(app, doc, waits, kind, label, start);
    Ok(queued_reply())
}

/// Runs `f` ahead of the queued work: what it starts does not wait for that work, and what it queues comes before it.
pub(crate) fn ahead<T>(app: &mut VectorcraftApp, f: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    if app.background.from_queue.is_some() {
        return f(app);
    }
    app.background.from_queue = Some(0);
    // After a panic that is caught further up, later work waits behind the queued work again.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.background.from_queue = None;
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Work that has to be done before the command returns ([`in_foreground`]) can't be queued.
fn may_queue(app: &VectorcraftApp) -> Result<(), String> {
    if app.background.foreground {
        return Err("a dialog or a drag in the app holds back an earlier save or export: finish it, then try again".into());
    }
    Ok(())
}

/// [`queue`], unless the same request (`key`) for the document in front is already queued. The queued save
/// takes any replace allowance from the repeat. Control requests queue separately under their own file access.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn queue_once(
    app: &mut VectorcraftApp,
    waits: Waits,
    kind: Kind,
    label: String,
    key: String,
    start: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let doc = app.session.active().ok_or("no document")?.uid;
    may_queue(app)?;
    if !app.automation_asked()
        && let Some(at) = app.background.queue.iter().position(|q| q.doc == doc && q.key == key && !q.automated)
    {
        app.background.last_queued = app.background.queue[at].id;
        if !app.saves.replace_files_ok.is_empty() {
            let allowance = crate::io::save::take_allowance(app);
            app.background.queue[at].allowance.join(allowance);
        }
        return Ok(queued_reply());
    }
    queue_for(app, doc, waits, kind, label, start);
    if let Some(added) = app.background.just_queued() {
        added.key = key;
    }
    Ok(queued_reply())
}

/// [`queue`] for document `doc`, which need not be in front. Work queued by queued work that is starting
/// comes before the work that was queued behind it.
pub(crate) fn queue_for(
    app: &mut VectorcraftApp,
    doc: u64,
    waits: Waits,
    kind: Kind,
    label: String,
    start: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + 'static,
) {
    let allowance = crate::io::save::take_allowance(app);
    let scope = ScopeHandle::capture();
    let automated = app.automation_asked();
    let after_reply = automated && !app.file_asks.automated() && app.dialog_work.after_reply();
    #[cfg(not(target_arch = "wasm32"))]
    let id = {
        app.background.queued_count += 1;
        app.background.last_queued = app.background.queued_count;
        app.background.queued_count
    };
    let queued = Queued {
        waits,
        kind,
        label,
        doc,
        view: false,
        #[cfg(not(target_arch = "wasm32"))]
        key: String::new(),
        #[cfg(not(target_arch = "wasm32"))]
        flow: false,
        #[cfg(not(target_arch = "wasm32"))]
        id,
        #[cfg(not(target_arch = "wasm32"))]
        followed: false,
        scope,
        automated,
        after_reply,
        allowance,
        start: Box::new(start),
    };
    let bg = &mut app.background;
    let at = bg.from_queue.unwrap_or(bg.queue.len()).min(bg.queue.len());
    bg.queue.insert(at, queued);
    if bg.from_queue.is_some() {
        bg.from_queue = Some(at + 1);
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

fn queued_reply() -> Value {
    json!({ "background": true, "queued": true })
}

/// Start the queued work whose jobs are done, in order → whether any started. Work whose document
/// shows an uncommitted drag, or would come to the front under a dialog or a drag, stays queued
/// ([`crate::io::save::held`]).
fn start_queued(app: &mut VectorcraftApp) -> bool {
    let mut started = false;
    while let Some(i) = (0..app.background.queue.len()).find(|i| ready(app, *i)) {
        let queued = app.background.queue.remove(i);
        run_queued(app, i, queued);
        started = true;
    }
    started
}

/// Whether the queued work at `i` can start now.
fn ready(app: &VectorcraftApp, i: usize) -> bool {
    let bg = &app.background;
    let (Some(queued), Some(before)) = (bg.queue.get(i), bg.queue.get(..i)) else { return false };
    let busy = match queued.waits {
        Waits::All => !bg.jobs.is_empty() || !before.is_empty(),
        Waits::Document => bg.running_for(queued.doc) || before.iter().any(|q| q.doc == queued.doc),
    };
    // A save that starts a flow, or a copy, follows the save that still compares its file or asks about it, and one
    // whose question a package waits for.
    #[cfg(not(target_arch = "wasm32"))]
    let busy = busy
        || !queued.key.is_empty()
            && (crate::io::save::flow_asks(app, queued.doc) || crate::io::save::asked(app, queued.doc) || app.file_asks.holds_save(queued.doc));
    !busy && !crate::io::save::held(app, queued.doc)
}

/// Run queued work, taken from place `at` of the queue, with its document in front. The document that was
/// in front comes back unless the work asks a question first. The work was asked for before the request
/// being answered and the action that records now, so neither takes it for its own.
fn run_queued(app: &mut VectorcraftApp, at: usize, queued: Queued) {
    let Queued { doc, scope, automated, after_reply, allowance, start, view, .. } = queued;
    let position = |app: &VectorcraftApp, uid: u64| app.session.documents().iter().position(|d| d.uid == uid);
    let Some(index) = position(app, doc) else {
        app.status(crate::file_asks::closed());
        return;
    };
    let front = app.session.active().map(|d| d.uid).filter(|front| *front != doc);
    let was = app.background.from_queue.replace(at);
    let answering = std::mem::take(&mut app.ui.answering_control);
    let foreground = std::mem::take(&mut app.background.foreground);
    let allowed = crate::io::save::take_allowance(app);
    let recording = app.ui.recording.take();
    app.background.unrecorded = recording.is_some();
    if front.is_some() {
        app.session.set_active(index);
    }
    // A panic caught further up still leaves this state as it was.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scope.run(|| {
            let start = |app: &mut VectorcraftApp| {
                crate::io::save::give_allowance(app, allowance);
                let r = start(app)?;
                if view {
                    crate::io::save::view_written(app, &r);
                }
                Ok::<_, String>(r)
            };
            app.after_reply(after_reply, |app| crate::file_asks::as_automated(app, automated && !after_reply, start))
        })
    }));
    app.ui.recording = recording;
    app.background.unrecorded = false;
    app.background.foreground = foreground;
    // What it may replace without asking ends with it.
    crate::io::save::give_allowance(app, allowed);
    app.ui.answering_control = answering;
    app.background.from_queue = was;
    // A save that compares its file first asks nothing yet.
    let asks = matches!(&r, Ok(Ok(r)) if r.get("pending").is_some_and(|p| p != "checkingFile"));
    if !asks
        && app.session.active().is_some_and(|d| d.uid == doc)
        && let Some(index) = front.and_then(|front| position(app, front))
    {
        app.session.set_active(index);
    }
    if let Err(e) = r.unwrap_or_else(|e| std::panic::resume_unwind(e))
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// Run `work`, a lookup on disk, on a job of its own under the automation roots in force now; what it
/// returns is applied on the UI thread by the first [`poll`] after it ends. [`wait_all`] does not wait
/// for it. When it panics, or the host drops its job without running it, `lost` is applied instead.
pub(crate) fn look_up(app: &mut VectorcraftApp, name: &'static str, lost: Lost, work: impl FnOnce() -> Lookup + Send + 'static) {
    let pending = spawn_lookup(app, name, lost, work);
    app.background.lookups.push(pending);
}

/// [`look_up`] for work the user asked for, which quitting must not cut short: Quit waits for it, as for a file
/// that is still being written ([`Background::idle`]). The work asks [`Cancel::begin_commit`] of `stop`, a flag from
/// [`Cancel::with_commit_notification`], right before it writes: a Quit that no longer waits stops it until then
/// ([`wait_awaited_within`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn look_up_to_the_end(
    app: &mut VectorcraftApp,
    name: &'static str,
    lost: Lost,
    stop: Cancel,
    work: impl FnOnce() -> Lookup + Send + 'static,
) {
    let pending = Pending { stop, ..spawn_lookup(app, name, lost, work) };
    app.background.awaited.push(pending);
}

/// Starts `work` on a job of its own.
fn spawn_lookup(app: &VectorcraftApp, name: &'static str, lost: Lost, work: impl FnOnce() -> Lookup + Send + 'static) -> Pending {
    #[cfg(not(target_arch = "wasm32"))]
    let started = export_progress::now(app);
    let (tx, rx) = channel();
    let scope = ScopeHandle::capture();
    app.jobs().spawn(
        name,
        Box::new(move || {
            if let Ok(found) = scope.run(|| vectorcraft_engine::guard::catch_panic(work)) {
                // The app may have quit meanwhile: nothing to hand it to.
                let _ = tx.send(found);
            }
        }),
    );
    Pending {
        rx,
        lost,
        #[cfg(not(target_arch = "wasm32"))]
        started,
        #[cfg(not(target_arch = "wasm32"))]
        stop: Cancel::new(),
    }
}

/// Takes the results that arrived out of `pending`.
fn arrived(pending: &mut Vec<Pending>, ended: &mut Vec<Lost>) {
    for lookup in std::mem::take(pending) {
        match lookup.rx.try_recv() {
            Ok(found) => ended.push(found),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ended.push(lookup.lost),
            Err(std::sync::mpsc::TryRecvError::Empty) => pending.push(lookup),
        }
    }
}

/// Apply the results that arrived, then start the queued work that no longer has to wait (each frame).
pub fn poll(app: &mut VectorcraftApp) {
    while let Some(done) = app.background.results.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
        finish(app, done);
    }
    start_queued(app);
    let mut ended: Vec<Lost> = vec![];
    arrived(&mut app.background.lookups, &mut ended);
    #[cfg(not(target_arch = "wasm32"))]
    arrived(&mut app.background.awaited, &mut ended);
    for f in ended {
        f(app);
    }
}

/// Apply every [`look_up`]'s result, waiting for those still running.
#[cfg(test)]
pub(crate) fn wait_lookups(app: &mut VectorcraftApp) {
    #[cfg(not(target_arch = "wasm32"))]
    wait_awaited(app);
    while !app.background.lookups.is_empty() {
        app.background.lookups.remove(0).wait(app);
    }
}

/// Wait for every job and apply its result, the queued work that can start included (before a
/// control client's request that has to follow them). This blocks the interface.
pub fn wait_all(app: &mut VectorcraftApp) {
    loop {
        wait_until(app, |_| false);
        if !start_queued(app) {
            return;
        }
    }
}

/// [`wait_all`] that ends once no file of document `uid` is being written or queued: jobs started later
/// may still run. A queued file waits for the running jobs and the queued work that can start, those of
/// other documents too. Without a file of `uid` it does nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn wait_for_files_of(app: &mut VectorcraftApp, uid: u64) {
    while app.background.writes_for(uid) {
        wait_until(app, |app| !app.background.writes_for(uid));
        if app.background.writes_for(uid) && !start_queued(app) {
            return;
        }
    }
}

/// [`wait_all`] for work of the document in front, which is in front again afterwards, also when the
/// queued work of another document asks something → that document, which had come to the front.
pub(crate) fn wait_all_behind(app: &mut VectorcraftApp) -> Option<u64> {
    let front = app.session.active().map(|d| d.uid);
    wait_all(app);
    let asks = app.session.active().map(|d| d.uid).filter(|asks| Some(*asks) != front);
    if let Some(front) = front {
        bring_to_front(app, front);
    }
    asks
}

/// Bring document `uid` to the front, when it is still open.
pub(crate) fn bring_to_front(app: &mut VectorcraftApp, uid: u64) {
    if app.session.active().is_none_or(|d| d.uid != uid)
        && let Some(index) = app.session.documents().iter().position(|d| d.uid == uid)
    {
        app.session.set_active(index);
    }
}

/// [`wait_all`], and for the work started with [`look_up_to_the_end`] too (before a control client's Quit).
pub(crate) fn wait_before_quit(app: &mut VectorcraftApp) {
    wait_all(app);
    #[cfg(not(target_arch = "wasm32"))]
    wait_awaited(app);
}

/// How long [`wait_awaited_within`] waits for work that writes already, so that a disk that does not answer can't keep the
/// app from quitting.
#[cfg(not(target_arch = "wasm32"))]
const WRITE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Gives the work started with [`look_up_to_the_end`] `limit` to end before the app quits without waiting for it. Then it
/// stops the work that has not begun to write, which writes nothing any more, and waits for the rest up to [`WRITE_WAIT`],
/// so that the end of the process does not cut a change to the font store short. The results of work that was not stopped
/// are dropped: applying one scans the fonts again, which has no limit, and nothing shows it any more.
pub(crate) fn wait_awaited_within(app: &mut VectorcraftApp, limit: std::time::Duration) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::mpsc::RecvTimeoutError;
        let runs = |lookup: &Pending, end: std::time::Instant| {
            let left = end.saturating_duration_since(std::time::Instant::now());
            matches!(lookup.rx.recv_timeout(left), Err(RecvTimeoutError::Timeout))
        };
        let awaited = &mut app.background.awaited;
        let end = std::time::Instant::now() + limit;
        awaited.retain(|lookup| runs(lookup, end));
        for lookup in awaited.iter() {
            lookup.stop.cancel();
        }
        #[cfg(any(test, feature = "testing"))]
        if awaited.iter().any(|lookup| !lookup.stop.is_cancelled())
            && let Some(waiting) = ON_WAIT.with_borrow_mut(Option::take)
        {
            waiting();
        }
        let end = std::time::Instant::now() + WRITE_WAIT;
        for lookup in awaited.iter().filter(|lookup| !lookup.stop.is_cancelled()) {
            let _ = runs(lookup, end);
        }
        // Work that was stopped changed nothing, so its result scans no fonts.
        awaited.retain(|lookup| lookup.stop.is_cancelled());
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, limit);
}

/// Applies the result of all work started with [`look_up_to_the_end`], waiting for what still runs.
#[cfg(not(target_arch = "wasm32"))]
fn wait_awaited(app: &mut VectorcraftApp) {
    while !app.background.awaited.is_empty() {
        app.background.awaited.remove(0).wait(app);
    }
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// Runs once with the lane locked, immediately before [`Lane::wait_for`] first blocks, or before
    /// [`wait_awaited_within`] waits for work that writes already.
    /// The hook can signal a held job to proceed.
    pub static ON_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Why a job failed whose worker ended without a result.
pub(crate) const WORKER_STOPPED: &str = "the background worker stopped";

/// Apply the jobs' results as they arrive (in the order the jobs were started) until `ready` holds
/// or no job is left. If the drainer stops, fail jobs that gave no result.
pub fn wait_until(app: &mut VectorcraftApp, ready: impl Fn(&VectorcraftApp) -> bool) {
    while !ready(app) && !app.background.jobs.is_empty() {
        let done = app.background.results.as_ref().and_then(|(_, rx)| app.background.lane.wait_for(|| rx.try_recv().ok()));
        let Some(done) = done else {
            // No result can arrive: the jobs can't finish. Their tasks still queued on the stopped
            // lane are dropped with it, so a later push does not run work already reported failed.
            app.background.lane = Lane::default();
            app.background.results = None;
            for job in std::mem::take(&mut app.background.jobs) {
                apply(app, job, fileio::FileMoment::now(), Err(WORKER_STOPPED.into()));
            }
            return;
        };
        finish(app, done);
    }
}

/// Sends the job's result. Dropping the reply releases the sender and then wakes the interface if there is a UI context.
/// This also wakes the interface when the job panics or is dropped before sending a result.
pub(crate) struct JobReply<T> {
    sender: Option<Sender<T>>,
    ctx: Option<egui::Context>,
}

impl<T> JobReply<T> {
    /// Creates a reply with an optional UI context to wake.
    pub fn new(sender: Sender<T>, ctx: Option<egui::Context>) -> Self {
        JobReply { sender: Some(sender), ctx }
    }

    /// Sends the result and wakes the interface if there is a UI context. It ignores a dropped receiver.
    pub fn send(self, result: T) {
        if let Some(sender) = &self.sender {
            // The receiver is gone when nothing waits for the result anymore.
            let _ = sender.send(result);
        }
    }
}

impl<T> Drop for JobReply<T> {
    fn drop(&mut self) {
        // Drop the sender before requesting a frame so it can see a missing result.
        drop(self.sender.take());
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
}

fn finish(app: &mut VectorcraftApp, (id, ended, r): Done) {
    let Some(i) = app.background.jobs.iter().position(|j| j.id == id) else { return };
    let job = app.background.jobs.remove(i);
    apply(app, job, ended, r);
}

/// Does the status bar still show what a job left there? No line has been set since `sets`
/// ([`crate::state::UiState::status_sets`] when the job started), or the one line set since is
/// the job's own `line` ("<label>…"; empty for a job that set none) and it is still shown. A job's
/// result goes to the status bar only then: a line set since (by another command or another job)
/// stays, also when it has the same text as an earlier one.
/// A print refusal stands in for the pending line it replaced during that job's completion.
pub(crate) fn status_unchanged(app: &VectorcraftApp, sets: u64, line: &str) -> bool {
    let now = app.ui.status_sets;
    now == sets
        || (!line.is_empty() && now == sets.wrapping_add(1) && app.ui.status == line)
        || app.background.displaced_status.as_ref().is_some_and(|(start, pending, refusal)| *start == sets && pending == line && *refusal == now)
}

/// Show a print refusal and record which pending line it replaced.
pub(crate) fn show_print_failure(app: &mut VectorcraftApp, show: impl FnOnce(&mut VectorcraftApp)) {
    let id = app
        .background
        .jobs
        .iter()
        .find(|job| {
            (!job.line.is_empty() && status_unchanged(app, job.sets, &job.line))
                || job.failure_note_at.as_ref().is_some_and(|(sets, line)| *sets == app.ui.status_sets && *line == app.ui.status)
        })
        .map(|job| job.id);
    show(app);
    if let Some(id) = id
        && let Some(job) = app.background.jobs.iter_mut().find(|job| job.id == id)
    {
        job.failure_note_at = Some((app.ui.status_sets, app.ui.status.clone()));
    }
}

/// Hand a job its result; a failure goes to the status bar (the call that started it returned)
/// while the status bar still shows the job's own line ([`status_unchanged`]) and the job's
/// callback set no line of its own. If a print refusal is still shown in place of the pending line,
/// the callback can report a new line with the refusal in its notes. A failure without a new line
/// goes in the refusal's notes. The job's work was done at `ended`.
fn apply(app: &mut VectorcraftApp, job: Job, ended: fileio::FileMoment, r: Result<Value, String>) {
    // The job is off the list: a file it was saving to is no longer kept for its document.
    if job.own_file.is_some() {
        crate::io::save::tell_saving_files(app);
    }
    // The line an export sets in place of Cancel Export's is replaced by the next export it reached.
    let cancel_line = job.kind == Kind::Export && job.cancelled() && app.background.export_cancel_line == Some(app.ui.status_sets);
    let Job { label, sets, line, failure_note_at, owner, then, .. } = job;
    let shown = status_unchanged(app, sets, &line);
    let before = app.ui.status_sets;
    let refusal = failure_note_at.filter(|(at, status)| *at == before && *status == app.ui.status);
    let displaced = refusal.as_ref().map(|_| (sets, line, before));
    let previous = std::mem::replace(&mut app.background.displaced_status, displaced);
    let result = then(app, r);
    app.background.displaced_status = previous;
    // File › Revert can have read the file that the job wrote meanwhile.
    if let Some(uid) = owner {
        app.session.settle_own_file(uid, ended);
    }
    if cancel_line {
        app.background.export_cancel_line = Some(app.ui.status_sets);
    }

    let Some((_, refusal)) = refusal else {
        if let Err(e) = result
            && shown
            && app.ui.status_sets == before
        {
            app.status(format!("{label} failed: {e}"));
        }
        return;
    };
    let note = if app.ui.status_sets != before {
        refusal
    } else if let Err(e) = result {
        format!("{label} failed: {e}")
    } else {
        return;
    };
    let status = app.ui.status.clone();
    let mut notes = app
        .ui
        .status_notes
        .take()
        .filter(|(noted, _)| *noted == status || !app.ui.script_print_failure_notes.is_empty())
        .map(|(_, notes)| notes)
        .unwrap_or_else(|| {
            app.ui.status_startup_note_text.clear();
            Vec::new()
        });
    let prepend_status = notes.first() != Some(&status);
    if prepend_status {
        notes.insert(0, status.clone());
        app.ui.insert_note_slot(0);
    }
    notes.insert(1, note);
    app.ui.insert_note_slot(1);
    for (_, index) in &mut app.ui.script_print_failure_notes {
        if prepend_status {
            *index += 2;
        } else if *index >= 1 {
            *index += 1;
        }
    }
    app.ui.status_notes = Some((status, notes));
}

/// The progress window's entry for the first export or save it shows.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<export_progress::Shown> {
    let live: Vec<&Job> = app.background.jobs.iter().filter(|j| !j.hidden && !j.cancelled() && j.progress.is_some()).collect();
    let first = *live.first()?;
    let progress = first.progress.as_ref()?;
    let queued = app.background.queue.iter().filter(|q| q.kind == first.kind).count();
    let more = (live.iter().filter(|j| j.kind == first.kind).count().saturating_sub(1) + queued) as u64;
    let (done, total) = progress.counts();
    let share = progress.fraction().unwrap_or(0.0) as f32;
    let (fraction, counts, queued, cancel, hide) = match first.kind {
        // A save counts no steps: a moving bar.
        Kind::Save => (
            None,
            None,
            (more > 0).then(|| crate::i18n::tn(more, "{n} more save waiting", "{n} more saves waiting").to_string()),
            "file.cancelSave",
            "file.saveInBackground",
        ),
        Kind::Export => {
            let (fraction, counts) = if progress.counts_share() && total > 0 {
                (Some(share), None)
            } else if total > 1 {
                // One step says nothing a spinner doesn't: the bar would sit at 0 % until the file is written.
                let step = if progress.counts_assets() {
                    tl!("Asset {n} of {total}")
                } else if progress.counts_files() {
                    tl!("File {n} of {total}")
                } else {
                    tl!("Artboard {n} of {total}")
                };
                let counts = crate::i18n::fmt(step, &[("n", &(done + 1).min(total).to_string()), ("total", &total.to_string())]);
                (Some(share), Some(counts.to_string()))
            } else {
                (None, None)
            };
            (
                fraction,
                counts,
                (more > 0).then(|| crate::i18n::tn(more, "{n} more export waiting", "{n} more exports waiting").to_string()),
                "file.cancelExport",
                "file.exportInBackground",
            )
        }
    };
    Some(export_progress::Shown {
        title: format!("{}…", crate::i18n::msg_job(&first.label)),
        step: tl!("Encoding and writing the file…").to_string(),
        fraction,
        counts,
        queued,
        started: first.started,
        cancel,
        hide: Some(hide),
    })
}

#[cfg(test)]
mod tests;
