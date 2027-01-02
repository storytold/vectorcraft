//! Heavy plug-in filters, run off the UI thread. A filter whose manifest asks for a heavy budget
//! (`Budget::Heavy`: minutes rather than a minute, for routing, packing or simulation) would freeze
//! the app while it computes, so the app runs it on a thread of its own ([`start`]) while editing
//! goes on: the status bar shows it, and after the export progress window's delay a progress window with Cancel (also Esc,
//! `plugin.cancelRuns`) and Continue in Background (`plugin.hideRuns`). A thread of its own, not
//! the background worker's queue ([`crate::background`]), so saves and exports don't wait behind it.
//!
//! When it is done its output is handed to `plugin.run` with the same parameters and objects
//! ([`FilterRun::hand_in`]), so the edit is one undo step like any run, unless the document or the
//! plug-in changed meanwhile: then nothing changes and the status bar says to run it again.
//!
//! A filter started on a document with type while the installed fonts are still being read waits for
//! them first ([`WaitingRun`]), and the progress window says so. The frames ([`poll`]) start its thread
//! once the type is laid out in them, so the plug-in is given the document as it then is. An edit,
//! another selection or Cancel ends the wait, and the plug-in does not run.
//!
//! A filter of plug-in API level 2 may report how far it has got (`vc_progress`): the progress
//! window then shows a bar with the share done. Its Cancel also makes the filter's `vc_cancelled`
//! return 1, so a filter that checks it stops at once; one that doesn't stops at the next slice of
//! its budget. A light filter that may report its progress (the `progress` permission) and calls
//! no commands runs here too, under its light budget, so its progress and Cancel show while it
//! computes.
//!
//! A filter that a person chose files for ([`crate::dialogs::plugin_files`]) runs here under any budget:
//! the system can hold up a read of a file, for example on a network share that does not answer. Cancel
//! ends such a run at once, also while a read is held up. Its thread ends only once the system answers, so
//! at most [`MAX_WITH_FILES`] of these runs are there at once, canceled ones whose thread has not ended
//! included. When the filter calls commands, the session holds its undo step and refuses other edits while
//! it runs ([`FilterRun::begin_calls`]). Its thread sends each command call and waits, and the frames make
//! the call and send the answer ([`poll`]). The progress window then shows without its delay, with Cancel
//! only. While another dialog is open, that window does not show, and the calls and the output wait.
//!
//! The web build has no threads. There the app runs every filter it starts here in a Web Worker
//! of its own ([`Workers`], [`vectorcraft_plugins::worker`]), and it checks a module being installed
//! in one too ([`check_install`]), so neither runs plug-in code on the page. The page posts the module,
//! the input, the parameters and the limits, and reads the replies each frame ([`poll`]) from a
//! bounded inbox ([`Inbox`]). Cancel terminates the worker at once, and so does a run past its
//! time budget ([`GRACE_MS`] after the worker should have ended it) and a run whose document or
//! plug-in changes meanwhile. A filter that calls commands runs there too: the session holds its
//! undo step and refuses other edits while it runs ([`FilterRun::begin_calls`]), the page makes
//! each command call the worker sends and posts the answer, and the progress window shows at once,
//! with Cancel only. Without [`Workers`] a filter runs at once on the page, as before.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use craft::platform::clock::monotonic_ms;
use serde_json::{Value, json};
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::fileio::progress::{self, Progress};
use vectorcraft_engine::cmd::plugin::{self, FilterJob, FilterRun, Ready, WaitingRun};
use vectorcraft_plugins::host::{CALL_NO_CONTEXT, CallFailure};
use vectorcraft_plugins::worker::{FromWorker, PROTOCOL, ToWorker, unexpected};
use vectorcraft_plugins::{TIME_BUDGET, permissions, registry};

use crate::VectorcraftApp;
use crate::dialogs::missing_fonts;
use crate::export_progress;
use crate::panels::svg_source;

/// What a run's thread hands back: the run, and its output or why it has none.
type Done = (FilterRun, Result<Vec<u8>, String>);

/// The session's answer to a command call: the command's result, or why it did not run.
type Answer = Result<Value, CallFailure>;

/// Why a run whose thread ended without a result has none.
const THREAD_STOPPED: &str = "internal error: its thread stopped (please report this bug)";

/// How long one [`poll`] goes on making the command calls of a run on a thread, in milliseconds.
const CALLS_MS: f64 = 8.0;

/// How long past a run's time budget, or a check's, the page waits for the worker before it
/// terminates it, in milliseconds. The worker ends a run at its budget itself; this covers one
/// that doesn't answer, and a run on a thread that holds the documents while the system holds up a
/// read of its file.
pub const GRACE_MS: f64 = 5_000.0;

/// The most worker runs and install checks at once; one more is refused until one of them ends.
pub const MAX_WORKERS: usize = 4;

/// Why a run or an install check is refused while [`MAX_WORKERS`] of them run. Install checks alone can be all of
/// them, and `plugin.cancelRuns` does not end those.
pub const WORKERS_BUSY: &str = "too many plug-ins are running or being checked: wait for one to finish";

/// The most runs at once that were given files which a person chose; one more is refused until one of them ends. A
/// canceled run counts until its thread ends, which the system can hold up at a read.
pub const MAX_WITH_FILES: usize = 4;

/// Why a run with chosen files is refused while [`MAX_WITH_FILES`] of them have not ended.
pub const FILES_BUSY: &str = "too many plug-ins are running with chosen files: wait for one to finish";

/// The most messages besides progress a worker's [`Inbox`] holds between two frames. A worker sends
/// one or two (ready, then a command call or its end); more ends what it is doing.
pub const MAX_QUEUED: usize = 8;

/// What a worker posted that the page hasn't read yet: its messages but progress, at most
/// [`MAX_QUEUED`], its latest progress report, and why it failed (its error event, a message the
/// page can't read, or too many messages).
#[derive(Default)]
pub struct Inbox {
    messages: VecDeque<FromWorker>,
    progress: Option<(u64, u64)>,
    error: Option<String>,
}

impl Inbox {
    /// Takes message `msg` that the worker posted.
    pub fn push(&mut self, msg: &[u8]) {
        match FromWorker::decode(msg) {
            Some(FromWorker::Progress { done, total }) => self.progress = Some((done, total)),
            Some(m) if self.messages.len() < MAX_QUEUED => self.messages.push_back(m),
            _ => self.fail(unexpected()),
        }
    }

    /// The worker failed, as its error event `why` says.
    pub fn fail(&mut self, why: String) {
        self.error.get_or_insert(why);
    }

    /// Has the worker failed?
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// The messages the page hasn't read yet.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> &VecDeque<FromWorker> {
        &self.messages
    }
}

/// A worker's inbox, which its message and error handlers fill.
pub type SharedInbox = Rc<RefCell<Inbox>>;

/// One worker: what the page posts to it, and its end.
pub trait WorkerLink {
    /// Posts message `msg` to it.
    fn post(&mut self, msg: Vec<u8>) -> Result<(), String>;
    /// Ends it at once, whatever it is running.
    fn terminate(&mut self);
}

/// Starts the plug-in workers of the web build ([`crate::Services::plugin_workers`]).
pub trait Workers {
    /// A new worker whose messages and errors go to `inbox`, or why none can start.
    fn start(&self, inbox: SharedInbox) -> Result<Box<dyn WorkerLink>, String>;
    /// The page's clock in milliseconds, which budgets are measured on.
    fn now_ms(&self) -> f64;
}

/// [`crate::Services::plugin_workers`] for `workers`. The plug-ins installed from now on keep their
/// module's bytes, which a worker is given ([`vectorcraft_plugins::keep_modules`]).
pub fn workers(workers: Box<dyn Workers>) -> Option<Box<dyn Workers>> {
    vectorcraft_plugins::keep_modules(true);
    Some(workers)
}

/// A worker the page runs something in.
struct InWorker {
    link: Box<dyn WorkerLink>,
    inbox: SharedInbox,
    /// The request it gets once it is ready.
    request: Option<Vec<u8>>,
    /// When it must have answered, on [`Workers::now_ms`]'s clock.
    deadline: f64,
    /// Its run's output, waiting while another run holds the documents or a tool press is held.
    held: Option<Vec<u8>>,
}

impl InWorker {
    /// Starts a worker for `request`, which must be answered within `budget_ms`.
    fn start(app: &VectorcraftApp, request: Vec<u8>, budget_ms: u64) -> Result<InWorker, String> {
        let workers = app.services.plugin_workers.as_ref().ok_or_else(unexpected)?;
        let inbox = SharedInbox::default();
        let link = workers.start(Rc::clone(&inbox))?;
        let deadline = workers.now_ms() + budget_ms as f64 + GRACE_MS;
        Ok(InWorker { link, inbox, request: Some(request), deadline, held: None })
    }

    /// Its next message, posting its request once it is ready, before the deadline → the message, or
    /// why it can't go on. A message waiting in its inbox is read even past the deadline.
    fn next(&mut self, now: f64) -> Result<Option<FromWorker>, String> {
        let mut inbox = self.inbox.borrow_mut();
        if let Some(e) = inbox.error.take() {
            return Err(e);
        }
        let late = now >= self.deadline;
        if late && inbox.messages.is_empty() {
            return Err(past_budget());
        }
        match inbox.messages.pop_front() {
            // Past the deadline the request is not posted: the run would end before it answers.
            Some(FromWorker::Ready { protocol }) if protocol == PROTOCOL && late => Err(past_budget()),
            Some(FromWorker::Ready { protocol }) if protocol == PROTOCOL => {
                drop(inbox);
                let request = self.request.take().ok_or_else(unexpected)?;
                self.link.post(request)?;
                Ok(None)
            }
            Some(FromWorker::Ready { .. }) => Err(unexpected()),
            m => Ok(m),
        }
    }

    /// While a dialog is open, its answer waits in its inbox: this posts its request once it is
    /// ready, before the deadline → why it must end now (it failed, or its deadline passed with no
    /// final answer waiting), if it must. A command call waiting is not answered then, so it doesn't
    /// keep the run past its deadline.
    fn watch(&mut self, now: f64) -> Option<String> {
        while matches!(self.inbox.borrow().messages.front(), Some(FromWorker::Ready { .. })) {
            if let Err(e) = self.next(now) {
                return Some(e);
            }
        }
        let mut inbox = self.inbox.borrow_mut();
        if let Some(e) = inbox.error.take() {
            return Some(e);
        }
        let answered = inbox.messages.iter().any(|m| matches!(m, FromWorker::Done(..) | FromWorker::Checked(_)));
        (now >= self.deadline && !answered).then(past_budget)
    }
}

impl Drop for InWorker {
    fn drop(&mut self) {
        self.link.terminate();
    }
}

/// Why a run or a check that is past its time budget ends.
fn past_budget() -> String {
    vectorcraft_plugins::Error::Limit(TIME_BUDGET.into()).to_string()
}

/// What the thread of a filter that calls commands sends.
#[derive(Debug, PartialEq)]
enum FromThread {
    /// A command call, whose answer the plug-in waits for.
    Call { command: String, args: Value },
    /// The run ended: its output, or why it has none.
    Done(Result<Vec<u8>, String>),
}

/// The thread of a filter that calls commands. Dropping it ends the thread's wait for an answer.
struct CallingThread {
    sent: Receiver<FromThread>,
    answers: Sender<Answer>,
    /// A message read while a dialog was open or a script ran, which the frames act on afterwards.
    kept: Option<FromThread>,
    /// When it must have sent its result, on [`monotonic_ms`]'s clock.
    deadline: f64,
}

impl CallingThread {
    /// The thread's last message, for which it waits at most `wait`. An earlier command call is dropped: the
    /// run stopped waiting for its answer. A thread that ended without a result failed, and so did one that
    /// sent no result by its deadline.
    fn next(&mut self, wait: Duration) -> Option<FromThread> {
        let mut last = self.kept.take();
        let mut wait = if last.is_some() { Duration::ZERO } else { wait };
        let why = loop {
            match self.sent.recv_timeout(wait) {
                Ok(message) => last = Some(message),
                Err(RecvTimeoutError::Timeout) if monotonic_ms() < self.deadline => return last,
                Err(RecvTimeoutError::Timeout) => break past_budget(),
                Err(RecvTimeoutError::Disconnected) => break THREAD_STOPPED.to_string(),
            }
            wait = Duration::ZERO;
        };
        match last {
            Some(FromThread::Done(_)) => last,
            _ => Some(FromThread::Done(Err(why))),
        }
    }
}

/// The thread of a filter that calls no commands.
struct FilterThread {
    done: Receiver<Done>,
    /// What it handed back, waiting while a tool press is held or another run holds the documents.
    kept: Option<Box<Done>>,
    /// The run was given files that a person chose: Cancel ends it without its thread, which the system can hold up.
    reads_files: bool,
}

/// Where a filter runs.
enum Backend {
    /// Nowhere yet: it waits for its document to be laid out in the installed fonts (desktop).
    Waiting(Box<WaitingRun>),
    /// On a thread of its own (desktop).
    Thread(FilterThread),
    /// On a thread of its own (desktop), for a filter that calls commands, whose run the session holds.
    Calling(CallingThread),
    /// In a worker (web): the run, unless the session holds it (a filter that calls commands).
    Worker(Box<InWorker>, Option<Box<FilterRun>>),
}

/// A filter running, or waiting for the fonts first.
pub struct Running {
    /// What the status bar and the progress window say: `Running “Route Paths”…`.
    pub label: String,
    /// The filter's name, quoted.
    who: String,
    /// What the message of its failure starts with ([`failure_start`]).
    failed: String,
    /// The plug-in's id, which the lines it logs in a worker carry.
    plugin: String,
    /// The command that applies its output (`plugin.run` or a plug-in command), and its params: the
    /// objects the run was given as `ids`.
    command: String,
    params: Value,
    /// How far it has got, as it reports it, and its Cancel.
    pub progress: Arc<Progress>,
    /// Continue in Background: the progress window no longer shows it, unless it starts to hold the documents later.
    pub hidden: bool,
    /// [`export_progress::now`] when it started: the progress window's age.
    started: f64,
    backend: Backend,
}

impl Running {
    /// Does the progress window show it: neither hidden (Continue in Background) nor cancelled?
    fn shown(&self) -> bool {
        !self.hidden && !self.progress.cancelled()
    }

    /// Does it run a filter that calls commands, whose run the session holds?
    fn holds(&self) -> bool {
        matches!(self.backend, Backend::Calling(_) | Backend::Worker(_, None))
    }

    /// Does it still wait for the fonts, with nothing given to the plug-in yet?
    fn waits(&self) -> bool {
        matches!(self.backend, Backend::Waiting(_))
    }

    /// What the status bar says once it stopped without changing anything: that it was canceled, that it
    /// failed (`why`), or that its document or its plug-in changed (`None`).
    fn stopped(&self, why: Option<String>) -> String {
        match why {
            _ if self.progress.cancelled() => EngineError::Cancelled.to_string(),
            Some(e) => failure(&self.failed, &e),
            None => document_or_plugin_changed(&self.who),
        }
    }
}

/// What the message of `run`'s failure starts with: for a plug-in command as the engine words it
/// ([`FilterRun::command_failure`]), and for `plugin.run` with the plug-in's quoted name `who`.
fn failure_start(run: &FilterRun, who: &str) -> String {
    run.command_failure("").unwrap_or_else(|| format!("{who} failed: "))
}

/// The message for a run that failed with `why`, which starts with `start` ([`failure_start`]). A `why` that the
/// engine has worded already stays as it is.
fn failure(start: &str, why: &str) -> String {
    if why.starts_with(start) { why.to_string() } else { format!("{start}{why}") }
}

/// The message for a run whose document or plug-in changed.
fn document_or_plugin_changed(who: &str) -> String {
    format!("{who} stopped: the document or the plug-in changed meanwhile: run it again")
}

/// An install a worker checks first ([`check_install`]).
struct Check {
    worker: InWorker,
    /// `ui.installPlugin`'s params, to install with once it is checked.
    module: Value,
    hash: String,
    automated: bool,
    /// The name of the file the user opened that holds the module: a failure is reported as File ›
    /// Open reports one ([`crate::io::report_open_error`]).
    opened: Option<String>,
    /// Why the check failed, reported once the held tool press is released.
    failed: Option<String>,
}

/// The filters running, and the installs being checked.
#[derive(Default)]
pub struct PluginRuns {
    pub running: Vec<Running>,
    checks: Vec<Check>,
    /// Is the app running the command that applies a worker run's output ([`routes`])?
    applying: bool,
    /// Each thread whose run was given files has a clone of it until the plug-in returns, also once the run was canceled.
    reading: Arc<()>,
}

impl PluginRuns {
    /// How many runs that were given files have not ended ([`MAX_WITH_FILES`]): those on a thread, canceled or not, and
    /// those that wait for the fonts.
    fn with_files(&self) -> usize {
        let waiting = self.running.iter().filter(|r| matches!(&r.backend, Backend::Waiting(waiting) if waiting.run().has_files())).count();
        Arc::strong_count(&self.reading) - 1 + waiting
    }

    /// How many workers run ([`MAX_WORKERS`]). The worker of a check whose failure waits to be reported has ended.
    fn in_workers(&self) -> usize {
        self.checks.iter().filter(|c| c.failed.is_none()).count() + self.running.iter().filter(|r| matches!(r.backend, Backend::Worker(..))).count()
    }

    /// Do as many workers run as may, so that no other can start ([`WORKERS_BUSY`])?
    fn workers_taken(&self) -> bool {
        self.in_workers() >= MAX_WORKERS
    }
}

/// Do filters run on threads of their own here? Not on wasm (no threads).
pub fn available() -> bool {
    !cfg!(target_arch = "wasm32")
}

/// Does every filter run in a worker here ([`crate::Services::plugin_workers`], the web build)?
pub fn in_workers(app: &VectorcraftApp) -> bool {
    app.services.plugin_workers.is_some()
}

/// [`start_command`] for `plugin.run` with params `p`.
pub fn start(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    start_command(app, "plugin.run", p)
}

/// Runs the filter that command `c` (`plugin.run` or a plug-in command, `plugin.<id>.<command>`) runs with
/// params `p` on a thread of its own, or in a worker on the web → `{background: true, status}`; where neither
/// can run it, at once (the command's result). Its output applies as the command, as one undo step. Its thread
/// starts later when the document is not laid out in the installed fonts yet
/// ([`vectorcraft_engine::Session::try_finish_fonts`]). The plug-in is given the files that a person chose for
/// the run ([`vectorcraft_engine::Session::hand_plugin_files`]). A run with files and one that calls commands are
/// refused while a script or another run has the documents.
pub fn start_command(app: &mut VectorcraftApp, c: &str, p: Value) -> Result<Value, String> {
    // The plug-in is given the artboard that is active now, as the command that applies its output finds it.
    if !app.addon_dialogs.using_opening_artboard {
        crate::io::remember_active_artboard(app);
    }
    if in_workers(app) {
        return start_in_worker(app, c, p);
    }
    if !available() {
        return app.run(c, p);
    }
    // Bad parameters and a missing document fail here, before anything runs.
    let mut waiting = WaitingRun::new_for(&app.session, c, p.clone()).map_err(|e| e.to_string())?;
    let (calls, files) = (waiting.run().calls(), waiting.run().has_files());
    let settled = if calls || files {
        if app.session.script_running() {
            return Err(EngineError::Busy.to_string());
        }
        if app.session.plugin_calls_open() {
            return Err(EngineError::PluginBusy.to_string());
        }
        if files && app.plugin_runs.with_files() >= MAX_WITH_FILES {
            return Err(FILES_BUSY.into());
        }
        // A job that runs inside `spawn` would wait there for an answer to its first call.
        if calls && app.host.jobs().runs_inline() {
            return app.run(c, p);
        }
        // The edit in progress is an undo step of its own, as it is for a run in a worker.
        app.session.settle_for_plugin_run()
    } else {
        // Keep typing that is still in progress so the plug-in is given it.
        plugin::keep_unapplied_typing(&mut app.session)
    };
    if settled.map_err(|e| e.to_string())? || !waiting.current(&app.session) {
        waiting = WaitingRun::new_for(&app.session, c, p.clone()).map_err(|e| e.to_string())?;
    }
    let ready = waiting.prepare(&mut app.session).map_err(|e| e.to_string())?;
    let (who, params) = named(c, waiting.run(), p);
    let failed = failure_start(waiting.run(), &who);
    let plugin = waiting.run().plugin().id().to_string();
    let progress = Progress::new();
    let backend = match ready {
        Ready::Now => launch(app, waiting, &params, &progress)?,
        Ready::NotYet => Backend::Waiting(Box::new(waiting)),
        Ready::Never => return Err(document_or_plugin_changed(&who)),
    };
    Ok(push(app, Started { who, failed, plugin, command: c.to_string(), params, progress, backend }))
}

/// Starts `waiting`, whose document is laid out in the installed fonts, on a thread of its own, which reports to
/// `shown` and stops at its Cancel → where it runs. The session holds the undo step of a filter that calls
/// commands from now on, until its command is run with `params` to apply the output.
fn launch(app: &mut VectorcraftApp, waiting: WaitingRun, params: &Value, shown: &Arc<Progress>) -> Result<Backend, String> {
    if !waiting.run().calls() {
        return Ok(Backend::Thread(spawn(app, waiting.into_run(), shown)));
    }
    let job = waiting.begin_calls(&mut app.session, params).map_err(|e| e.to_string())?;
    Ok(Backend::Calling(spawn_calling(app, job, shown)))
}

/// Runs `run` on a thread of its own, which reports to `shown` and stops at its Cancel → its thread.
fn spawn(app: &VectorcraftApp, run: FilterRun, shown: &Arc<Progress>) -> FilterThread {
    let (tx, done) = channel();
    let (reporting, reads_files) = (Arc::clone(shown), run.has_files());
    let reading = reads_files.then(|| Arc::clone(&app.plugin_runs.reading));
    let job = move || {
        let output = output_of(&reporting, || run.run());
        drop(reading);
        // The run may have ended at its Cancel, or the app may have quit: nothing reads the result then.
        let _ = tx.send((run, output));
    };
    app.host.jobs().spawn("vectorcraft-plugin", Box::new(job));
    FilterThread { done, kept: None, reads_files }
}

/// Runs `job`, a filter that calls commands, as [`spawn`] does → its thread. [`poll_calling`] makes its command calls.
fn spawn_calling(app: &VectorcraftApp, job: FilterJob, shown: &Arc<Progress>) -> CallingThread {
    let (tx, sent) = channel();
    let (answers, answered) = channel();
    let (reporting, window) = (Arc::clone(shown), app.ui_ctx.clone());
    let reading = job.has_files().then(|| Arc::clone(&app.plugin_runs.reading));
    let deadline = monotonic_ms() + job.limits.wall_time_ms as f64 + GRACE_MS;
    let work = move || {
        // The run may have been canceled meanwhile, or the app may have quit: nothing reads the message then.
        let send = |message: FromThread| {
            let _ = tx.send(message);
            if let Some(ctx) = &window {
                ctx.request_repaint();
            }
        };
        let limit = Duration::from_millis(job.limits.wall_time_ms);
        let mut bridge = |command: &str, args: &Value| {
            send(FromThread::Call { command: command.to_string(), args: args.clone() });
            answer_within(&answered, limit)
        };
        let output = output_of(&reporting, || job.run_calling(&mut bridge));
        drop(reading);
        send(FromThread::Done(output));
    };
    app.host.jobs().spawn("vectorcraft-plugin", Box::new(work));
    CallingThread { sent, answers, kept: None, deadline }
}

/// The answer to a command call, for which the plug-in waits at most `limit`, its time budget. The call fails when
/// none comes by then, and when the run was ended.
fn answer_within(answers: &Receiver<Answer>, limit: Duration) -> Answer {
    answers.recv_timeout(limit).unwrap_or_else(|e| {
        let why = match e {
            RecvTimeoutError::Timeout => past_budget(),
            RecvTimeoutError::Disconnected => EngineError::Cancelled.to_string(),
        };
        Err(CallFailure { code: CALL_NO_CONTEXT, why })
    })
}

/// What `run` returns, or why it has no output. It reports to `shown` and stops at its Cancel. A panic is a failure.
fn output_of(shown: &Arc<Progress>, run: impl FnOnce() -> Result<Vec<u8>, EngineError>) -> Result<Vec<u8>, String> {
    vectorcraft_engine::guard::catch_panic(|| progress::scope(shown, run))
        .map_err(|msg| format!("internal error: {msg} (please report this bug)"))
        .and_then(|r| r.map_err(|e| e.to_string()))
}

/// The quoted name of `run`'s filter, and command params `p` that apply its output.
fn named(command: &str, run: &FilterRun, p: Value) -> (String, Value) {
    let who = format!("“{}”", run.plugin().manifest().name.trim_end_matches('…'));
    let mut params = p;
    if !run.has_scoped_input() {
        let selection =
            command == "plugin.run" && params.get("params").is_some() && params.get("useSelection").and_then(Value::as_bool) == Some(true);
        let key = if selection && params.get("ids").is_none() { plugin::RESOLVED_SELECTION_IDS } else { "ids" };
        params[key] = json!(run.inputs().iter().map(|i| i.0).collect::<Vec<_>>());
    }
    (who, params)
}

/// A run being added ([`push`]): the quoted name of its plug-in, what the message of its failure starts
/// with, the plug-in's id, the command and params that apply its output, its progress and where it runs.
struct Started {
    who: String,
    failed: String,
    plugin: String,
    command: String,
    params: Value,
    progress: Arc<Progress>,
    backend: Backend,
}

/// Adds the run, says so in the status bar → `start`'s result.
fn push(app: &mut VectorcraftApp, s: Started) -> Value {
    let Started { who, failed, plugin, command, params, progress, backend } = s;
    let label = format!("Running {who}…");
    let started = export_progress::now(app);
    let runs = &mut app.plugin_runs;
    runs.running.push(Running { label: label.clone(), who, failed, plugin, command, params, progress, hidden: false, started, backend });
    app.status(label.clone());
    json!({ "background": true, "status": label })
}

/// Does command `id` go to a worker here: a plug-in command, on the web, that the app doesn't run
/// to apply a worker's output ([`start_command`])? A command automation runs directly runs where
/// it is called and returns its result, as `plugin.run` does.
pub fn routes(app: &VectorcraftApp, id: &str) -> bool {
    in_workers(app) && vectorcraft_engine::cmd::plugin::is_command_id(id) && !app.plugin_runs.applying && !app.automation_asked()
}

/// [`start_command`] on the web: the run of command `c` (`plugin.run`, or a plug-in command) goes to a
/// worker of its own. A filter that calls commands holds the documents until it ends
/// ([`FilterRun::begin_calls`]).
fn start_in_worker(app: &mut VectorcraftApp, c: &str, p: Value) -> Result<Value, String> {
    // Its output could not apply before the script ends.
    if app.session.script_running() {
        return Err(EngineError::Busy.to_string());
    }
    if app.session.plugin_calls_open() {
        return Err(EngineError::PluginBusy.to_string());
    }
    if app.plugin_runs.workers_taken() {
        return Err(WORKERS_BUSY.into());
    }
    vectorcraft_plugins::safe_mode::check().map_err(|e| e.to_string())?;
    // Bad parameters fail first; then the edit in progress is its own undo step, so the run applies
    // as one of its own, given the document with that edit.
    let mut waiting = WaitingRun::new_for(&app.session, c, p.clone()).map_err(|e| e.to_string())?;
    if app.session.settle_for_plugin_run().map_err(|e| e.to_string())? || !waiting.current(&app.session) {
        waiting = WaitingRun::new_for(&app.session, c, p.clone()).map_err(|e| e.to_string())?;
    }
    // Type whose layout a tool holds is given as it is drawn now.
    let ready = waiting.prepare(&mut app.session).map_err(|e| e.to_string())?;
    let (who, params) = named(c, waiting.run(), p);
    if ready == Ready::Never {
        return Err(document_or_plugin_changed(&who));
    }
    let failed = failure_start(waiting.run(), &who);
    let run = waiting.into_run();
    let calls = run.calls();
    let (job, run) = match calls {
        true => (FilterRun::begin_calls(&mut app.session, c, &params).map_err(|e| e.to_string())?, None),
        false => (run.job(), Some(run)),
    };
    let started = job.plugin.module_bytes().ok_or_else(unexpected).and_then(|module| {
        let request = ToWorker::Run {
            module: module.to_vec(),
            manifest: job.plugin.manifest_text().to_vec(),
            input: job.input,
            params: job.params,
            limits: job.limits.clone(),
            calls,
        };
        InWorker::start(app, request.encode(), job.limits.wall_time_ms)
    });
    let worker = match started {
        Ok(w) => w,
        Err(e) => {
            if calls {
                app.session.end_plugin_calls();
            }
            return Err(e);
        }
    };
    let plugin = job.plugin.id().to_string();
    let backend = Backend::Worker(Box::new(worker), run.map(Box::new));
    Ok(push(app, Started { who, failed, plugin, command: c.to_string(), params, progress: Progress::new(), backend }))
}

/// On the web, checks the module that `ui.installPlugin`'s params `module` give (`dataBase64`) in a
/// worker before the page loads it, when no worker has checked these bytes yet → `{pending: true}`
/// while it checks: once it has, the install goes on as it would have ([`crate::io::open`]), and the
/// page loads the module without running any of its code. `None`: nothing to check here (no
/// workers, bytes already checked, or a module the page refuses before it runs anything).
pub fn check_install(app: &mut VectorcraftApp, module: &Value, automated: bool) -> Option<Result<Value, String>> {
    if !in_workers(app) {
        return None;
    }
    let data = module.get("dataBase64")?.as_str()?;
    let limits = vectorcraft_plugins::Limits::default();
    // Too large, or not base64: `plugin.inspect` refuses it before anything runs.
    if data.len() > limits.max_module_bytes.div_ceil(3) * 4 {
        return None;
    }
    let bytes = vectorcraft_format::base64_decode(data)?;
    let hash = vectorcraft_plugins::permissions::sha256_hex(&bytes);
    if app.session.plugin_checked(&hash) {
        return None;
    }
    if app.plugin_runs.workers_taken() {
        return Some(Err(WORKERS_BUSY.into()));
    }
    let worker = match InWorker::start(app, ToWorker::Check { module: bytes }.encode(), limits.wall_time_ms) {
        Ok(w) => w,
        Err(e) => return Some(Err(e)),
    };
    app.plugin_runs.checks.push(Check { worker, module: module.clone(), hash, automated, opened: None, failed: None });
    Some(Ok(json!({ "pending": true })))
}

/// How many install checks run now, for [`report_checks_as_opened`].
pub fn checks_started(app: &VectorcraftApp) -> usize {
    app.plugin_runs.checks.len()
}

/// Reports a failure of each install check started since there were `from` as File › Open reports
/// one for file `name` ([`crate::io::report_open_error`]), not only in the status bar.
pub fn report_checks_as_opened(app: &mut VectorcraftApp, from: usize, name: &str) {
    for c in app.plugin_runs.checks.iter_mut().skip(from) {
        c.opened = Some(name.to_string());
    }
}

/// The page's clock, when workers run plug-ins.
fn now(app: &VectorcraftApp) -> f64 {
    app.services.plugin_workers.as_ref().map_or(0.0, |w| w.now_ms())
}

/// Applies the runs that are done (each frame). Not while a dialog is open: its OK acts on the
/// active document, which a run's result changes; the results wait until it is closed, except for the
/// Missing Fonts dialog while fonts wait for the runs ([`missing_fonts::fonts_wait_for_runs`]). Worker runs
/// and install checks are read from their inboxes, and their command calls are made, as are those of a
/// run on a thread ([`poll_calling`]); a checked install waits for the dialog too, since it may ask in
/// one. While a dialog is open, a worker still gets its request, and Cancel, a passed deadline and a
/// change to its document still end it. Cancel also ends a run that waits for the fonts then, and one that
/// was given files, without waiting for its thread. While a script runs, the runs wait as they do for a dialog:
/// every change to the documents is refused until it ends. While a tool press is held
/// ([`crate::canvas::press_in_progress`]), an output that can still apply waits for the release; a
/// run that failed, was canceled or whose document changed ends at once, and one that holds the
/// documents goes on. While a run holds the documents, the outputs of the other runs wait. Typing or a
/// preview open without a press doesn't delay an output. A run that waits for the fonts starts here once it
/// can, and not while a dialog is open, a script runs, a tool press is held or another run holds the
/// documents. Once no run holds the documents any more, it asks for a frame, in which the answers of the
/// file dialogs that waited for the run are used.
pub fn poll(app: &mut VectorcraftApp) {
    let held = app.session.plugin_calls_open();
    poll_runs(app);
    if held
        && !app.session.plugin_calls_open()
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.request_repaint();
    }
}

/// One pass over the install checks and the runs, as [`poll`] describes.
fn poll_runs(app: &mut VectorcraftApp) {
    poll_checks(app);
    let mut i = 0;
    while let Some(r) = app.plugin_runs.running.get(i) {
        let dialog = app.session.script_running() || (app.asking_dialog_open() && !missing_fonts::fonts_wait_for_runs(app));
        let canceled = r.progress.cancelled();
        let ended = match &r.backend {
            Backend::Waiting(_) if canceled => Some(Ended::Waiting(None)),
            // The system may hold up its thread's read of a file.
            Backend::Thread(thread) if canceled && thread.reads_files => Some(Ended::Thread(None)),
            Backend::Calling(_) => poll_calling(app, i, dialog),
            Backend::Waiting(_) | Backend::Thread(..) if dialog => None,
            Backend::Worker(..) if dialog => watch_worker(app, i),
            Backend::Waiting(_) => poll_waiting(app, i),
            Backend::Thread(..) => poll_thread(app, i),
            Backend::Worker(..) => poll_worker(app, i),
        };
        let Some(ended) = ended else {
            i += 1;
            continue;
        };
        let r = app.plugin_runs.running.remove(i);
        // The status bar no longer says it is running.
        if app.ui.status == r.label {
            app.ui.status.clear();
        }
        match ended {
            Ended::Waiting(why) => app.status(r.stopped(why)),
            Ended::Thread(done) => finish(app, r, done.map(|d| *d)),
            Ended::Worker(out) => finish_worker(app, r, out),
        }
        clear_refusal(app);
    }
}

/// Clears the refusal that the status line shows of a command that came while a run held the documents
/// ([`EngineError::PluginBusy`]), or while no worker was free ([`WORKERS_BUSY`]), once that is no longer the case.
fn clear_refusal(app: &mut VectorcraftApp) {
    let run_ended = !holds_documents(app) && app.ui.status == EngineError::PluginBusy.to_string();
    let worker_free = !app.plugin_runs.workers_taken() && app.ui.status == WORKERS_BUSY;
    if run_ended || worker_free {
        app.ui.status.clear();
    }
}

/// How a run ended.
enum Ended {
    /// While it waited for the fonts, so the plug-in did not run: why, when it failed ([`Running::stopped`]).
    Waiting(Option<String>),
    Thread(Option<Box<Done>>),
    /// In a worker, or on a thread while the session held it: its output, or why it has none; `None`: its
    /// document or its plug-in changed.
    Worker(Option<Result<Vec<u8>, String>>),
}

/// Starts run `i`, which waits for the fonts, on a thread of its own once its document is laid out in
/// them → how it ended, if it will not run. An edit that the active tool still computes on another
/// thread is not in the document yet, so the run waits for that too, and for another run that holds the
/// documents.
fn poll_waiting(app: &mut VectorcraftApp, i: usize) -> Option<Ended> {
    let held = crate::canvas::press_in_progress(app) || app.session.tool_waiting() || app.session.plugin_calls_open();
    let r = app.plugin_runs.running.get_mut(i)?;
    let Backend::Waiting(waiting) = &mut r.backend else { return None };
    if !waiting.current(&app.session) || plugin::unapplied_typing(&app.session) {
        return Some(Ended::Waiting(None));
    }
    if held {
        return None;
    }
    match waiting.prepare(&mut app.session) {
        Ok(Ready::NotYet) => return None,
        Ok(Ready::Never) => return Some(Ended::Waiting(None)),
        Err(e) => return Some(Ended::Waiting(Some(e.to_string()))),
        Ok(Ready::Now) => {}
    }
    r.params = named(&r.command, waiting.run(), std::mem::take(&mut r.params)).1;
    let (params, progress) = (r.params.clone(), Arc::clone(&r.progress));
    // A thread that ended stands in for the run until its own has started.
    let ended = FilterThread { done: channel().1, kept: None, reads_files: false };
    let Backend::Waiting(waiting) = std::mem::replace(&mut r.backend, Backend::Thread(ended)) else { return None };
    match launch(app, *waiting, &params, &progress) {
        Ok(backend) => {
            let r = app.plugin_runs.running.get_mut(i)?;
            r.backend = backend;
            if r.holds() {
                r.hidden = false;
            }
            None
        }
        Err(e) => Some(Ended::Waiting(Some(e))),
    }
}

/// Makes the command calls that the thread of run `i` sends, and reads its result → how it ended, if it
/// has. While `waits` (a dialog is open or a script runs), a call and an output wait; Cancel and a failure
/// end the run at once. After an answer it waits for the thread's next message until [`CALLS_MS`] have
/// passed, so calls that are quick to make do not each take a frame.
fn poll_calling(app: &mut VectorcraftApp, i: usize, waits: bool) -> Option<Ended> {
    let until = monotonic_ms() + CALLS_MS;
    let mut wait = Duration::ZERO;
    loop {
        let r = app.plugin_runs.running.get_mut(i)?;
        if r.progress.cancelled() {
            return Some(Ended::Worker(Some(Err(EngineError::Cancelled.to_string()))));
        }
        let Backend::Calling(thread) = &mut r.backend else { return None };
        let (command, args) = match thread.next(wait)? {
            FromThread::Done(Err(e)) => return Some(Ended::Worker(Some(Err(e)))),
            message if waits => {
                thread.kept = Some(message);
                return None;
            }
            FromThread::Done(output) => return Some(Ended::Worker(Some(output))),
            FromThread::Call { command, args } => (command, args),
        };
        let answer = app.session.plugin_call(&command, &args);
        let Backend::Calling(thread) = &app.plugin_runs.running.get(i)?.backend else { return None };
        // A thread that stopped waiting for the answer sends how its run ended.
        let _ = thread.answers.send(answer);
        let left = until - monotonic_ms();
        if left <= 0.0 {
            return None;
        }
        wait = Duration::from_secs_f64(left / 1000.0);
    }
}

/// Reads what the thread of run `i` handed back → how it ended, if it has. An output that can still
/// apply is kept while a tool press is held or another run holds the documents.
fn poll_thread(app: &mut VectorcraftApp, i: usize) -> Option<Ended> {
    let pressed = crate::canvas::press_in_progress(app);
    let r = app.plugin_runs.running.get_mut(i)?;
    let Backend::Thread(thread) = &mut r.backend else { return None };
    let done = match thread.kept.take() {
        Some(done) => done,
        None => match thread.done.try_recv() {
            Ok(done) => Box::new(done),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => return Some(Ended::Thread(None)),
        },
    };
    let (run, output) = &*done;
    let applies = output.is_ok() && run.current(&app.session) && !plugin::unapplied_typing(&app.session);
    if (pressed || app.session.plugin_calls_open()) && applies && !r.progress.cancelled() {
        thread.kept = Some(done);
        return None;
    }
    Some(Ended::Thread(Some(done)))
}

/// Worker run `i` while a dialog is open ([`InWorker::watch`]) → how it ended, if Cancel, its
/// deadline or a change to its document or its plug-in ended it.
fn watch_worker(app: &mut VectorcraftApp, i: usize) -> Option<Ended> {
    let t = now(app);
    let r = app.plugin_runs.running.get_mut(i)?;
    if r.progress.cancelled() {
        return Some(Ended::Worker(Some(Err(EngineError::Cancelled.to_string()))));
    }
    let Backend::Worker(worker, run) = &mut r.backend else { return None };
    // As in [`poll_worker`]: its output can't apply.
    if run.as_ref().is_some_and(|run| !run.current(&app.session) || plugin::unapplied_typing(&app.session)) {
        return Some(Ended::Worker(None));
    }
    if worker.held.is_some() {
        return None;
    }
    if let Some(e) = worker.watch(t) {
        return Some(Ended::Worker(Some(Err(e))));
    }
    // A run that failed ends at once, so one that holds the documents frees them; only an output
    // waits for the dialog to close.
    let mut inbox = worker.inbox.borrow_mut();
    if matches!(inbox.messages.front(), Some(FromWorker::Done(Err(_), _)))
        && let Some(FromWorker::Done(Err(e), lines)) = inbox.messages.pop_front()
    {
        vectorcraft_plugins::worker::log_lines(&r.plugin, &lines);
        return Some(Ended::Worker(Some(Err(e.to_string()))));
    }
    None
}

/// Reads the inbox of worker run `i` → how it ended, if it has.
fn poll_worker(app: &mut VectorcraftApp, i: usize) -> Option<Ended> {
    let t = now(app);
    let pressed = crate::canvas::press_in_progress(app);
    let r = app.plugin_runs.running.get_mut(i)?;
    if r.progress.cancelled() {
        return Some(Ended::Worker(Some(Err(EngineError::Cancelled.to_string()))));
    }
    let Backend::Worker(worker, run) = &mut r.backend else { return None };
    // A run whose document or plug-in changed is stopped at once: its output can't apply.
    if run.as_ref().is_some_and(|run| !run.current(&app.session) || plugin::unapplied_typing(&app.session)) {
        return Some(Ended::Worker(None));
    }
    // An output that waited while another run held the documents, or for a tool press to be
    // released, applies once neither is so.
    if let Some(output) = worker.held.take() {
        if pressed || app.session.plugin_calls_open() {
            worker.held = Some(output);
            return None;
        }
        return Some(Ended::Worker(Some(Ok(output))));
    }
    if let Some((done, total)) = worker.inbox.borrow_mut().progress.take() {
        progress::scope(&r.progress, || vectorcraft_doc::cancel::progress(done, total, vectorcraft_plugins::host::PROGRESS_STEP));
    }
    loop {
        let r = app.plugin_runs.running.get_mut(i)?;
        let Backend::Worker(worker, run) = &mut r.backend else { return None };
        let holds = run.is_none();
        match worker.next(t) {
            Err(e) => return Some(Ended::Worker(Some(Err(e)))),
            Ok(None) if worker.inbox.borrow().messages.is_empty() => return None,
            Ok(None) => {}
            Ok(Some(FromWorker::Call { command, args })) if holds => {
                let answer = app.session.plugin_call(&command, &args);
                let r = app.plugin_runs.running.get_mut(i)?;
                let Backend::Worker(worker, _) = &mut r.backend else { return None };
                if let Err(e) = worker.link.post(ToWorker::Answer(answer).encode()) {
                    return Some(Ended::Worker(Some(Err(e))));
                }
            }
            Ok(Some(FromWorker::Done(out, lines))) => {
                vectorcraft_plugins::worker::log_lines(&r.plugin, &lines);
                return match out {
                    // A tool press is held, or another run holds the documents: this output waits.
                    Ok(output) if !holds && (pressed || app.session.plugin_calls_open()) => {
                        worker.held = Some(output);
                        None
                    }
                    out => Some(Ended::Worker(Some(out.map_err(|e| e.to_string())))),
                };
            }
            Ok(Some(_)) => return Some(Ended::Worker(Some(Err(unexpected())))),
        }
    }
}

/// Ends run `r` as [`end_worker`] does. The SVG Source drafts of the documents that it puts back as they were can still
/// be applied.
fn finish_worker(app: &mut VectorcraftApp, r: Running, out: Option<Result<Vec<u8>, String>>) {
    let drafts = svg_source::drafts_before_run(app);
    end_worker(app, r, out);
    svg_source::keep_drafts(app, drafts);
}

/// Applies the output of run `r`, which ran in a worker or held the documents on a thread, as [`finish`]
/// does any other thread's: through its command, in the undo step the session holds for a filter that
/// calls commands. `None`: it stopped because its document or its plug-in changed.
fn end_worker(app: &mut VectorcraftApp, r: Running, out: Option<Result<Vec<u8>, String>>) {
    let (output, why) = match out.transpose() {
        Ok(output) => (output, None),
        Err(e) => (None, Some(e)),
    };
    // An output that can't apply any more stopped for the same reason as a run without one.
    let stopped = r.stopped(why);
    let run = match r.backend {
        // The worker ends here, whatever it was doing, and so does a thread's wait for an answer.
        Backend::Worker(worker, run) => {
            drop(worker);
            run
        }
        Backend::Calling(thread) => {
            drop(thread);
            None
        }
        Backend::Waiting(_) | Backend::Thread(..) => return,
    };
    let holds = run.is_none();
    let Some(output) = output else {
        if holds {
            app.session.end_plugin_calls();
        }
        app.status(stopped);
        return;
    };
    match run {
        Some(run) => {
            if !still_applies(app, &run, &r.command) {
                app.status(stopped);
                return;
            }
            (*run).hand_in(&mut app.session, output);
        }
        None => app.session.hand_in_plugin_calls(output),
    }
    app.plugin_runs.applying = true;
    let applied = app.run(&r.command, r.params);
    app.plugin_runs.applying = false;
    if let Err(e) = applied {
        // This run, when the session still holds it, changes nothing; another run that holds the
        // documents goes on.
        if holds {
            app.session.end_plugin_calls();
        }
        app.status(failure(&r.failed, &e));
    }
}

/// Reads the install checks' inboxes, and goes on with each checked install; while a dialog or
/// popup is open (one an install before it opened to ask, too), a run holds the documents or a
/// script runs, only a failed or overdue check ends ([`InWorker::watch`]), and a checked install
/// waits. A panel in an icon column's flyout does not count ([`VectorcraftApp::dialog_has_keys`]).
/// While a tool press is held, a checked install waits for the release, and so does the report of a
/// failed check: either may open a dialog, which takes the input that ends the press.
fn poll_checks(app: &mut VectorcraftApp) {
    let t = now(app);
    let mut i = 0;
    loop {
        let pressed = crate::canvas::press_in_progress(app);
        let waits = pressed || app.dialog_has_keys() || app.session.plugin_calls_open() || app.session.script_running();
        let Some(c) = app.plugin_runs.checks.get_mut(i) else { break };
        let checked = loop {
            if let Some(e) = c.failed.take() {
                break Some(Err(e));
            }
            if waits {
                if let Some(e) = c.worker.watch(t) {
                    break Some(Err(e));
                }
                // A failed check ends at once; only a checked install waits.
                if !matches!(c.worker.inbox.borrow().messages.front(), Some(FromWorker::Checked(Err(_)))) {
                    break None;
                }
            }
            match c.worker.next(t) {
                Err(e) => break Some(Err(e)),
                Ok(Some(FromWorker::Checked(r))) => break Some(r.map_err(|e| e.to_string())),
                Ok(Some(_)) => break Some(Err(unexpected())),
                Ok(None) if c.worker.inbox.borrow().messages.is_empty() => break None,
                Ok(None) => {}
            }
        };
        let checked = match checked {
            Some(Err(e)) if pressed => {
                // The worker ends now, whatever it was doing; the report waits, without the module.
                c.worker.link.terminate();
                c.worker.request = None;
                c.module = Value::Null;
                c.failed = Some(e);
                clear_refusal(app);
                None
            }
            checked => checked,
        };
        let Some(checked) = checked else {
            i += 1;
            continue;
        };
        let c = app.plugin_runs.checks.remove(i);
        let Check { worker, module, hash, automated, opened, failed: _ } = c;
        drop(worker);
        clear_refusal(app);
        let r = checked.and_then(|manifest| {
            app.session.hand_in_checked_plugin(&hash, manifest);
            crate::io::install_module_as(app, module, automated)
        });
        match (r, opened) {
            (Err(e), Some(name)) => crate::io::report_open_error(app, &name, &e),
            (Err(e), None) => app.status(e),
            (Ok(_), _) => {}
        }
    }
}

/// Can the output of `run` be applied by `command`: are the document, its selection and the plug-in
/// as they were, with no typing started meanwhile, which isn't in what the plug-in was given? An
/// edit the active tool computes on another thread, and the input held for it, which may select, go
/// first: `command` would wait for them only after this check. A run that is stale without them does
/// not wait.
fn still_applies(app: &mut VectorcraftApp, run: &FilterRun, command: &str) -> bool {
    let fits = |app: &VectorcraftApp| run.current(&app.session) && !plugin::unapplied_typing(&app.session);
    if !fits(app) {
        return false;
    }
    app.wait_for_tool_edit(command);
    fits(app)
}

/// Applies run `r`'s result: its output, as its command, while the document and the plug-in are as
/// they were; else why it has none, in the status bar.
fn finish(app: &mut VectorcraftApp, r: Running, done: Option<Done>) {
    // Cancel changes nothing, even when the run ended just before it.
    if r.progress.cancelled() {
        app.status(EngineError::Cancelled.to_string());
        return;
    }
    let (run, output) = match done {
        Some((run, Ok(output))) => (run, output),
        Some((_, Err(e))) => {
            app.status(failure(&r.failed, &e));
            return;
        }
        None => {
            app.status(failure(&r.failed, THREAD_STOPPED));
            return;
        }
    };
    let changed = format!("{} finished, but the document or the plug-in changed meanwhile: run it again", r.who);
    if !still_applies(app, &run, &r.command) {
        app.status(changed);
        return;
    }
    run.hand_in(&mut app.session, output);
    let applied = app.run(&r.command, r.params);
    app.session.clear_plugin_files();
    if let Err(e) = applied {
        // The command finds what `still_applies` does not see, such as another active artboard.
        let stale = e.ends_with(plugin::CHANGED_MEANWHILE);
        app.status(if stale { changed } else { failure(&r.failed, &e) });
    }
}

/// Shows in the status bar the notice of the plug-in run that command `cmd` (`plugin.run` or a
/// plug-in command) applied, with result `r`: `Plug-in “name”: notice`, the name of the plug-in that
/// ran (`pluginName`) escaped and capped as prompts show it. The notice is shown as the run returned
/// it (escaped and capped by the host) and never translated. A result without a notice leaves the
/// status bar as it is. For a `command.batch`, such as an action's steps, the last plug-in run among
/// its steps with a notice shows it.
pub fn show_notice(app: &mut VectorcraftApp, cmd: &str, r: &Value) {
    let r = if cmd == "command.batch" {
        match last_batch_notice(r) {
            Some(step) => step,
            None => return,
        }
    } else if cmd == "plugin.run" || vectorcraft_engine::cmd::plugin::is_command_id(cmd) {
        r
    } else {
        return;
    };
    let (Some(notice), Some(id)) = (r.get("notice").and_then(Value::as_str), r.get("plugin").and_then(Value::as_str)) else { return };
    let name = r
        .get("pluginName")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| registry::get(id).map(|p| p.manifest().name.clone()))
        .map(|name| name.trim().trim_end_matches('…').trim_end().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| id.to_string());
    let name = permissions::display_text(&name, permissions::MAX_SHOWN_NAME);
    let status = format!("Plug-in “{name}”: {notice}");
    let before = status.strip_suffix(notice).unwrap_or_default().to_string();
    app.status(status);
    app.ui.status_kept = Some((before, notice.to_string(), String::new()));
}

/// The result of the last step of `command.batch` result `r` that a plug-in run with a notice gave
/// (`{plugin, ids, notice}`).
fn last_batch_notice(r: &Value) -> Option<&Value> {
    r.get("results")?.as_array()?.iter().rev().find(|step| {
        step.get("notice").is_some_and(Value::is_string) && step.get("plugin").is_some_and(Value::is_string) && step.get("ids").is_some()
    })
}

/// The progress window's Cancel (also Esc): every filter running in the background stops and changes nothing →
/// `{cancelled: n}`. A run waiting for fonts, a run in a worker, a run that holds the documents and a run with chosen
/// files are removed at once. Other runs stop when they check `vc_cancelled` or at the next slice of their budget.
pub fn cancel_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.plugin_runs.running.iter().filter(|r| !r.progress.cancelled()) {
        r.progress.cancel();
        n += 1;
    }
    // Runs waiting for fonts, in a worker or with chosen files leave the list now.
    // A run that holds the documents frees them now.
    poll(app);
    json!({ "cancelled": n })
}

/// Cancels the run that holds the documents, if there is one, and puts them back as they were when it started. The other
/// runs go on.
pub(crate) fn release_documents(app: &mut VectorcraftApp) {
    let held = app.session.plugin_calls_open();
    let Some(i) = app.plugin_runs.running.iter().position(|r| held && r.holds()) else { return };
    let r = app.plugin_runs.running.remove(i);
    r.progress.cancel();
    finish_worker(app, r, Some(Err(EngineError::Cancelled.to_string())));
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// The progress window's Continue in Background: the runs go on, shown in the status bar only →
/// `{hidden: n}`. A run that holds the documents stays shown, and one that waits for the fonts is shown again
/// when it starts to hold them.
pub fn hide_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.plugin_runs.running.iter_mut().filter(|r| r.shown() && !r.holds()) {
        r.hidden = true;
        n += 1;
    }
    json!({ "hidden": n })
}

/// The filter runs still pending on this UI, without polling or applying their results. A module
/// may have several runs; its `plugin` is not a run handle. After Cancel, a run on a thread that was given no files and
/// calls no commands stays listed until the thread ends.
pub(crate) fn inspect(app: &VectorcraftApp) -> Value {
    json!(
        app.plugin_runs
            .running
            .iter()
            .map(|run| json!({
                "plugin": run.plugin,
                "label": run.label,
                "progress": run.progress.fraction(),
                "hidden": run.hidden,
                "cancelRequested": run.progress.cancelled(),
                "holdsDocuments": run.holds(),
                "waitsForFonts": run.waits(),
            }))
            .collect::<Vec<_>>()
    )
}

/// Is a filter running, or an install being checked? The frames go on then, to read their results
/// and end those past their deadline.
pub fn any_pending(app: &VectorcraftApp) -> bool {
    !app.plugin_runs.running.is_empty() || !app.plugin_runs.checks.is_empty()
}

/// Is a filter running that hasn't been cancelled, or waiting for the fonts to run?
pub fn any_running(app: &VectorcraftApp) -> bool {
    app.plugin_runs.running.iter().any(|r| !r.progress.cancelled())
}

/// Is a filter running that hasn't been cancelled and was given its document already? New fonts
/// would lay that document out again, and its output could not apply.
pub(crate) fn any_computing(app: &VectorcraftApp) -> bool {
    app.plugin_runs.running.iter().any(|r| !r.progress.cancelled() && !r.waits())
}

/// Is a filter running that the progress window shows?
pub fn any_shown(app: &VectorcraftApp) -> bool {
    app.plugin_runs.running.iter().any(Running::shown)
}

/// Is a filter running that holds the documents? Every command but Cancel waits for it then.
pub fn holds_documents(app: &VectorcraftApp) -> bool {
    app.session.plugin_calls_open() && app.plugin_runs.running.iter().any(Running::holds)
}

/// The progress window of the first run it shows. `export_progress::show` orders the job tables and
/// decides when a window may appear. The run that holds the documents comes first, since only its
/// Cancel goes through; its window shows at once and has Cancel only. A run that still waits once the
/// fonts are read waits for something under way in its document, such as a tool between two clicks, and
/// has no window, which would take the input that ends it.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<export_progress::Shown> {
    let loading = vectorcraft_text::FontDb::global().stands_in();
    let shows = |r: &&Running| r.shown() && (loading || !r.waits());
    let runs = &app.plugin_runs.running;
    let first = runs.iter().find(|r| shows(r) && r.holds()).or_else(|| runs.iter().find(shows))?;
    let holds = first.holds();
    Some(export_progress::Shown {
        title: crate::i18n::msg(&first.label).to_string(),
        step: if first.waits() { tl!("Loading fonts…") } else { tl!("The plug-in is computing…") }.to_string(),
        fraction: first.progress.fraction().map(|f| f as f32),
        counts: None,
        queued: None,
        // A window shows once its job has run `DELAY`: a holding run's counts from `DELAY` earlier.
        started: if holds { first.started - export_progress::DELAY } else { first.started },
        cancel: "plugin.cancelRuns",
        hide: (!holds).then_some("plugin.hideRuns"),
    })
}

#[cfg(test)]
mod tests;
