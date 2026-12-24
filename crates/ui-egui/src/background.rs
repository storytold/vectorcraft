//! Background Save and Background Export (Preferences → File Handling): a save or an export encodes
//! and writes a snapshot of the document on a worker thread while editing goes on. The status bar
//! shows what is in progress; the result is applied on the UI thread when it arrives (a save marks
//! the document saved as of its snapshot, so edits made meanwhile keep it modified). Exports and
//! saves show in the progress window ([`crate::export_progress`]) with Cancel and Continue in
//! Background.
//!
//! It needs a thread-safe writer from the host ([`crate::Services::write_shared`], desktop);
//! without one (the web, which downloads) the work runs at once, as with the preference off.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::progress::Progress;
use vectorcraft_engine::file_access::ScopeHandle;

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

/// A job's id and the work's result, back from the worker.
type Done = (u64, Result<Value, String>);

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
            #[cfg(test)]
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

/// The lane the work runs on and the jobs it has not finished.
#[derive(Default)]
pub struct Background {
    /// The results' channel, made with the first job.
    results: Option<(Sender<Done>, Receiver<Done>)>,
    lane: Lane,
    /// Jobs in the order they were started (the lane runs them in that order).
    pub jobs: Vec<Job>,
    next_id: u64,
    /// Work started while this is set runs at once, whatever the preferences ([`in_foreground`]).
    foreground: bool,
    /// [`crate::state::UiState::status_sets`] right after Cancel Save set its line, or after a save
    /// it reached set the line that followed it; `None` before any Cancel Save.
    pub(crate) save_cancel_line: Option<u64>,
    /// The completing job's starting generation and pending line, and the refusal's generation.
    displaced_status: Option<(u64, String, u64)>,
    /// Lookups started with [`look_up`] that have not reported.
    lookups: Vec<(Receiver<Lookup>, Lost)>,
    /// Work started with [`look_up_to_the_end`] that has not reported. [`wait_all`] waits for it.
    #[cfg(not(target_arch = "wasm32"))]
    awaited: Vec<(Receiver<Lookup>, Lost)>,
}

/// What a [`look_up`] found, applied to the app on the UI thread.
pub(crate) type Lookup = Box<dyn FnOnce(&mut VectorcraftApp) + Send>;

/// Applied on the UI thread in place of a [`look_up`]'s result when it gives none.
pub(crate) type Lost = Box<dyn FnOnce(&mut VectorcraftApp)>;

impl Background {
    /// Is a job reading document `uid` still running?
    pub fn busy_with(&self, uid: u64) -> bool {
        self.jobs.iter().any(|j| j.doc == Some(uid))
    }

    /// Cancel every export in progress → how many there were.
    pub fn cancel_exports(&mut self) -> usize {
        self.cancel(Kind::Export)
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

    /// Has a [`look_up`] not reported yet?
    pub(crate) fn looking_up(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.awaited.is_empty() {
            return true;
        }
        !self.lookups.is_empty()
    }

    /// Is a job of `kind` in progress that can still be canceled?
    pub fn running(&self, kind: Kind) -> bool {
        self.jobs.iter().any(|j| j.kind == kind && j.progress.is_some() && !j.cancelled())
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
    let shared = app.services.write_shared.clone().filter(|_| enabled && !app.background.foreground && app.services.download.is_none());
    if let Some(write) = shared {
        let id = app.background.next_id;
        let jobs = app.jobs();
        let (sets, status) = (app.ui.status_sets, if label.is_empty() { String::new() } else { format!("{label}…") });
        let started = export_progress::now(app);
        let bg = &mut app.background;
        bg.next_id += 1;
        let tx = bg.results.get_or_insert_with(channel).0.clone();
        // The automation roots in force here are in force there.
        let scope = ScopeHandle::capture();
        bg.lane.push(
            &*jobs,
            "vectorcraft-save",
            Box::new(move |lane| {
                let r = scope
                    .run(|| vectorcraft_engine::guard::catch_panic(|| work(&mut |p: &str, b: &[u8]| write(p, b))))
                    .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")));
                // The app may have quit meanwhile: nothing to hand it to.
                let _ = tx.send((id, r));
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
            then: Box::new(then),
        });
        if label.is_empty() {
            return Ok(json!({ "background": true }));
        }
        app.status(status.clone());
        return Ok(json!({ "background": true, "status": status }));
    }
    let services = &mut app.services;
    let r = work(&mut |p: &str, b: &[u8]| crate::io::write_to(services, p, b));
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
    wait_all(app);
    let was = std::mem::replace(&mut app.background.foreground, true);
    // A panic caught further up (a control request's guard) still turns the setting back.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.background.foreground = was;
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Run `work`, a lookup on disk, on a job of its own under the automation roots in force now; what it
/// returns is applied on the UI thread by the first [`poll`] after it ends. [`wait_all`] does not wait
/// for it. When it panics, or the host drops its job without running it, `lost` is applied instead.
pub(crate) fn look_up(app: &mut VectorcraftApp, name: &'static str, lost: Lost, work: impl FnOnce() -> Lookup + Send + 'static) {
    let rx = spawn_lookup(app, name, work);
    app.background.lookups.push((rx, lost));
}

/// [`look_up`] for work the user asked for, which quitting must not cut short: [`wait_all`] waits for it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn look_up_to_the_end(app: &mut VectorcraftApp, name: &'static str, lost: Lost, work: impl FnOnce() -> Lookup + Send + 'static) {
    let rx = spawn_lookup(app, name, work);
    app.background.awaited.push((rx, lost));
}

/// Starts `work` on a job of its own → where its result arrives.
fn spawn_lookup(app: &VectorcraftApp, name: &'static str, work: impl FnOnce() -> Lookup + Send + 'static) -> Receiver<Lookup> {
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
    rx
}

/// Takes the results that arrived out of `pending`.
fn arrived(pending: &mut Vec<(Receiver<Lookup>, Lost)>, ended: &mut Vec<Lost>) {
    for (rx, lost) in std::mem::take(pending) {
        match rx.try_recv() {
            Ok(found) => ended.push(found),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ended.push(lost),
            Err(std::sync::mpsc::TryRecvError::Empty) => pending.push((rx, lost)),
        }
    }
}

/// Apply the results that arrived (each frame).
pub fn poll(app: &mut VectorcraftApp) {
    while let Some(done) = app.background.results.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
        finish(app, done);
    }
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
        let (rx, lost) = app.background.lookups.remove(0);
        match rx.recv() {
            Ok(found) => found(app),
            Err(_) => lost(app),
        }
    }
}

/// Wait for every job and apply its result (before quitting, closing a document, or another save
/// of a document a job is reading).
pub fn wait_all(app: &mut VectorcraftApp) {
    wait_until(app, |_| false);
    #[cfg(not(target_arch = "wasm32"))]
    wait_awaited(app);
}

/// Applies the result of all work started with [`look_up_to_the_end`], waiting for what still runs.
#[cfg(not(target_arch = "wasm32"))]
fn wait_awaited(app: &mut VectorcraftApp) {
    while !app.background.awaited.is_empty() {
        let (rx, lost) = app.background.awaited.remove(0);
        match rx.recv() {
            Ok(found) => found(app),
            Err(_) => lost(app),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Runs once with the lane locked, immediately before [`Lane::wait_for`] first blocks.
    /// The hook can signal a held job to proceed.
    pub(crate) static ON_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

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
                apply(app, job, Err("the background worker stopped".into()));
            }
            return;
        };
        finish(app, done);
    }
}

fn finish(app: &mut VectorcraftApp, (id, r): Done) {
    let Some(i) = app.background.jobs.iter().position(|j| j.id == id) else { return };
    let job = app.background.jobs.remove(i);
    apply(app, job, r);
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
/// goes in the refusal's notes.
fn apply(app: &mut VectorcraftApp, job: Job, r: Result<Value, String>) {
    let Job { label, sets, line, failure_note_at, then, .. } = job;
    let shown = status_unchanged(app, sets, &line);
    let before = app.ui.status_sets;
    let refusal = failure_note_at.filter(|(at, status)| *at == before && *status == app.ui.status);
    let displaced = refusal.as_ref().map(|_| (sets, line, before));
    let previous = std::mem::replace(&mut app.background.displaced_status, displaced);
    let result = then(app, r);
    app.background.displaced_status = previous;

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
    let more = live.iter().filter(|j| j.kind == first.kind).count().saturating_sub(1) as u64;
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
                let step = if progress.counts_files() { tl!("File {n} of {total}") } else { tl!("Artboard {n} of {total}") };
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
        title: format!("{}…", crate::i18n::msg(&first.label)),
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
