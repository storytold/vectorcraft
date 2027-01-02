use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

// The save panel's flow is the desktop's (craft-dialogs is native only); the web downloads.
#[cfg(not(target_arch = "wasm32"))]
use craft::dialogs::save::{Compare, SAVE_IN_PROGRESS, SaveDocument, SaveFlow, SaveStep, SaveTarget, WriteId, is_mail_temp_copy};
use craft::host::{FileFilter, PickRequest, Picked, Wake};
#[cfg(not(target_arch = "wasm32"))]
use craft::host::{Files, ScriptedFiles};
#[cfg(not(target_arch = "wasm32"))]
use craft::platform::watch::FileStamp;
use craft::platform::watch::FileWatch;
use craft::platform::watch::content_digest;
use craft::ui::dialog::DialogId;
#[cfg(not(target_arch = "wasm32"))]
use craft::ui::dialog::{DialogResult, PromptChoice, StandardPrompt};
use sha2::{Digest as _, Sha256};
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_engine::cmd::fileio::OwnFile;
use vectorcraft_engine::file_access::ScopeHandle;

use super::export::{file_url, open_in_app_for_person};
use super::open::{HOST_FILE_NAME_LIMIT, cleaned_host_file_name, host_file_name, host_name_taken, note_recent, other_host_names};
use super::own_file::OwnTarget;
use super::{
    EngineError, Format, Progress, SAVE_FORMATS, SaveMode, SavePlan, SavedView, Services, TEMPLATE_FORMATS, Value, VectorcraftApp, Writer,
    background, dialogs, fileio, json, progress, svg_options,
};
use crate::background::Waits;
use crate::file_asks::{self, Owner};
use crate::panels::actions::WriteSnapshot;

/// What runs once a save is written, failed or cancelled.
pub(crate) type Done = Box<dyn FnOnce(&mut VectorcraftApp, Result<Value, String>)>;

/// What follows a document's save ([`follow`]).
struct Follow {
    then: Done,
    stage: Stage,
}

/// Where the save that something follows is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// In the document's flow.
    Flow,
    /// In the queue, or written from there: the document's flow may run another save by now.
    Queue,
    /// Ended with a question whose OK runs the save again.
    Asked(SaveQuestion),
}

/// A question a save leaves behind when it ends without writing: its OK runs a save of its own ([`run_answered`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveQuestion {
    /// Whether to replace files beside the document, by its number in [`Saves::replace_unanswered`].
    ReplaceFiles(u64),
    /// Whether to replace the file the document was opened from, which loses what opening it left out.
    Losing,
    /// The format's options, in the dialog with this id.
    Options(DialogId),
}

/// What [`pump`] needs to go on with a document's save once its flow answers.
#[cfg(not(target_arch = "wasm32"))]
struct SaveDone {
    mode: SaveMode,
    params: Value,
    reverts: u64,
    ask_options: bool,
    /// The name the picker suggested: a typed extension is compared with it.
    suggested: String,
    /// The picker's filters: the index of the picked type names one of them.
    filters: Vec<FileFilter>,
    /// The read-only fallback's Save As: options of the original format carry through it.
    retrying: bool,
    retry: Option<super::read_only_save::Retry>,
    /// The changed-on-disk question, while it is open.
    question: Option<DialogId>,
    /// What the flow was started with, for a comparison made again ([`compare_again`]).
    document: SaveDocument<SaveKey>,
    /// The version of the document's own file when its comparison started, or the one that the changed-on-disk
    /// question's Replace allowed.
    compared: OwnVersion,
    /// The file the open changed-on-disk question is about, with its version when the question opened.
    asked_about: Option<(PathBuf, OwnVersion)>,
    /// The file-access scope and automation flag of the request that started the save: the steps
    /// [`pump`] runs once the flow answers run under them, not under the desktop's access of that frame.
    asked: (ScopeHandle, bool),
    /// The request had its reply before the save started, so the user is told of what fails.
    after_reply: bool,
    /// A control request answered the changed-on-disk question, so the rest of the save is automation's.
    answered_by_control: bool,
    /// What the write may replace, and the names it creates only while no file is there, when the OK of
    /// a replace question started the save.
    allowance: Allowance,
    then: Option<Done>,
}

/// A save whose flow compares its document's file with the version the document came from
/// (the watcher's digest of the bytes the app last read or wrote) before it writes or asks.
#[cfg(not(target_arch = "wasm32"))]
struct Checking {
    path: PathBuf,
    /// When the comparison started ([`crate::export_progress::now`]).
    started: f64,
    /// The app wrote a copy over the file meanwhile.
    copied: bool,
}

/// A version of the document's own file, told without reading it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
struct OwnVersion {
    /// Its stamp, which the save compares before the write starts; `None` when no file was there.
    stamp: Option<FileStamp>,
    /// The same version, which the writer compares just before it replaces the file ([`OwnTarget::for_compared`]).
    file: Option<OwnFile>,
}

#[cfg(not(target_arch = "wasm32"))]
impl OwnVersion {
    /// The version at `path` now.
    fn at(path: &Path) -> Self {
        Self { stamp: FileStamp::at(path), file: OwnFile::now(&path.to_string_lossy()).map(OwnFile::by_change_time) }
    }
}

/// The version of the document's own file that a save compared or was allowed to replace.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct ComparedFile {
    path: PathBuf,
    version: OwnVersion,
}

#[cfg(target_arch = "wasm32")]
type ComparedFile = std::convert::Infallible;

/// The name of the thread on which the watcher compares a file and then wakes the app.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) const COMPARE_THREAD: &str = "craft-file-compare";

#[cfg(any(not(test), target_arch = "wasm32"))]
type SaveKey = u64;

#[cfg(any(not(test), target_arch = "wasm32"))]
fn save_key(uid: u64) -> SaveKey {
    uid
}

#[cfg(all(not(test), not(target_arch = "wasm32")))]
fn document_uid(key: &SaveKey) -> u64 {
    *key
}

#[cfg(all(test, not(target_arch = "wasm32")))]
use self::comparison_probe::{SaveKey, document_uid, save_key};

// A comparison owns a clone of its file-watch key until it has sent its answer and called Wake.
// The test can observe that clone even when SaveFlow returns the answer before the wake.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod comparison_probe {
    use std::hash::{Hash, Hasher};
    use std::sync::{Arc, Condvar, Mutex, PoisonError};

    use super::COMPARE_THREAD;

    thread_local! {
        pub(super) static COMPARE_WOKE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[derive(Debug, Default)]
    struct Probe {
        state: Mutex<Observation>,
        changed: Condvar,
    }

    #[derive(Debug, Default)]
    struct Observation {
        copies: usize,
        woke: bool,
    }

    impl Probe {
        /// Waits while another clone can wake the app, then consumes the wake for this answer.
        fn take_wake(&self) -> bool {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            // SaveFlow splits the original key and one clone between the returned step and
            // its pending state. FileWatch's worker holds the only other clone until it exits.
            let mut state = self.changed.wait_while(state, |state| !state.woke && state.copies > 1).unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut state.woke)
        }
    }

    #[derive(Debug)]
    pub(crate) struct SaveKey {
        uid: u64,
        probe: Option<Tracked>,
    }

    pub(super) fn save_key(uid: u64) -> SaveKey {
        SaveKey { uid, probe: None }
    }

    pub(super) fn document_uid(key: &SaveKey) -> u64 {
        key.uid
    }

    impl SaveKey {
        pub(super) fn observe(&mut self) {
            self.probe = Some(Tracked { probe: Arc::default(), copy: false });
        }

        pub(super) fn take_comparison_wake(&self) -> bool {
            self.probe.as_ref().is_some_and(|tracked| tracked.probe.take_wake())
        }
    }

    impl Clone for SaveKey {
        fn clone(&self) -> Self {
            let probe = self.probe.as_ref().map(|tracked| {
                tracked.probe.state.lock().unwrap_or_else(PoisonError::into_inner).copies += 1;
                Tracked { probe: tracked.probe.clone(), copy: true }
            });
            Self { uid: self.uid, probe }
        }
    }

    impl PartialEq for SaveKey {
        fn eq(&self, other: &Self) -> bool {
            self.uid == other.uid
        }
    }

    impl Eq for SaveKey {}

    impl Hash for SaveKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.uid.hash(state);
        }
    }

    #[derive(Debug)]
    struct Tracked {
        probe: Arc<Probe>,
        copy: bool,
    }

    impl Drop for Tracked {
        fn drop(&mut self) {
            if self.copy {
                let mut state = self.probe.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.copies -= 1;
                state.woke |= std::thread::current().name() == Some(COMPARE_THREAD) && COMPARE_WOKE.with(std::cell::Cell::get);
                self.probe.changed.notify_all();
            }
        }
    }
}

/// What the watcher wakes when a comparison answers: the window, and the app's own wake. The
/// wakes given on a comparison's thread are counted, so a test can wait for the comparisons'
/// threads to have woken the window; a wake from any other thread (a change the watcher found,
/// a digest taken) is not.
struct Waker {
    ui: Mutex<Option<egui::Context>>,
    then: Wake,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    wakes: Mutex<u64>,
}

impl Waker {
    fn wake(&self) {
        if let Some(ctx) = self.ui.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            ctx.request_repaint();
        }
        self.then.wake();
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if std::thread::current().name() == Some(COMPARE_THREAD) {
            *self.wakes.lock().unwrap_or_else(PoisonError::into_inner) += 1;
            comparison_probe::COMPARE_WOKE.set(true);
        }
    }

    /// How many wakes the comparisons' threads have given.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn count(&self) -> u64 {
        *self.wakes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The saves of the app: one [`SaveFlow`] per document, and what the flows need to ask and write.
pub(crate) struct Saves {
    #[cfg(not(target_arch = "wasm32"))]
    flows: HashMap<u64, SaveFlow<SaveKey>>,
    /// The version of each document's file the app last read or wrote, with the digest of its bytes.
    watch: FileWatch<SaveKey>,
    /// What the watcher wakes when a save's comparison answers.
    #[cfg(not(target_arch = "wasm32"))]
    waker: Arc<Waker>,
    /// The saves whose flow compares their document's file before it writes or asks.
    #[cfg(not(target_arch = "wasm32"))]
    checks: HashMap<u64, Checking>,
    /// The steps the flows gave once their comparisons answered, which wait for the next [`pump`].
    #[cfg(not(target_arch = "wasm32"))]
    ready: HashMap<u64, SaveStep<SaveKey>>,
    /// The version of a document's own file that the save panel named and that was compared or asked about, for the
    /// write that follows the dialogs which the pick opened ([`finish_picked`]).
    #[cfg(not(target_arch = "wasm32"))]
    picked_own: HashMap<u64, ComparedFile>,
    /// A comparison's save waited in the last pass for a dialog, a file picker or a gesture in
    /// another document: [`after_ui`] asks for a frame once it no longer has to.
    #[cfg(not(target_arch = "wasm32"))]
    held: bool,
    /// Tests: when set, the next save in place whose start returned an answer, or the next save
    /// whose pick names the document's own file and returned one, waits in `ready` for the next
    /// pass, so the test sees the save pending even when it answers synchronously. Each such save
    /// clears it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) hold_answers: bool,
    /// Tests: with `hold_answers`, require the next in-place comparison to answer on a worker.
    /// A synchronous answer fails the test. Each in-place comparison clears this flag.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) held_from_thread: bool,
    /// Tests: how many comparison answers the app has taken and confirmed a worker wake for.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    answers: u64,
    /// The files written beside each document's file, which its next save replaces.
    pub(crate) written_beside: HashMap<u64, Vec<String>>,
    /// The files the OK of the replace question allows the save it runs again to replace.
    pub(crate) replace_files_ok: Vec<String>,
    /// The documents' own files that an OK of that question allowed to replace, as they were then
    /// ([`super::own_file::note_approved`]). They count only while [`Self::replace_files_ok`] names the file.
    pub(super) approved_own: Vec<fileio::OwnFile>,
    /// Those of them that a save wrote before it stopped to ask, with their versions then: until it
    /// writes them again, a later question's OK allows them only while they are unchanged.
    finished_before: Vec<(String, Version)>,
    /// The names that the save or export which that OK runs again writes only while no file is there.
    free_names: fileio::NewNames,
    /// The document (by uid) each of those questions is about and the question's number, in the order
    /// asked, while they are open or wait for the dialogs before them.
    pub(crate) replace_unanswered: Vec<(u64, u64)>,
    /// How many of those questions were asked: the number of the last one.
    pub(crate) replace_count: u64,
    /// One was asked since the frame last read their answers, so it may not have opened yet.
    pub(crate) replace_asked: bool,
    /// What that OK lets it lose of the file the document was read from.
    replace_losing_ok: LosingOk,
    /// The original snapshot for the export command a confirmation runs again.
    pub(super) export_retry: Option<WriteSnapshot>,
    #[cfg(not(target_arch = "wasm32"))]
    done: HashMap<u64, SaveDone>,
    /// What goes on once each document's save has compared the file, asked about it or picked one ([`follow`]).
    follows: HashMap<u64, Follow>,
}

impl Saves {
    /// No save in progress; `wake` runs a frame when the watcher has news.
    pub(crate) fn new(wake: Wake) -> Self {
        let waker = Arc::new(Waker {
            ui: Mutex::new(None),
            then: wake,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            wakes: Mutex::new(0),
        });
        let watched = Arc::clone(&waker);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            flows: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            checks: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            ready: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            picked_own: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            held: false,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            hold_answers: false,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            held_from_thread: false,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            answers: 0,
            watch: FileWatch::new(Wake::new(move || watched.wake())),
            #[cfg(not(target_arch = "wasm32"))]
            waker,
            written_beside: HashMap::new(),
            replace_files_ok: Vec::new(),
            approved_own: Vec::new(),
            finished_before: Vec::new(),
            free_names: fileio::NewNames::default(),
            replace_unanswered: Vec::new(),
            replace_count: 0,
            replace_asked: false,
            replace_losing_ok: LosingOk::default(),
            export_retry: None,
            #[cfg(not(target_arch = "wasm32"))]
            done: HashMap::new(),
            follows: HashMap::new(),
        }
    }

    /// Is a document's save asking, comparing or writing?
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn in_progress(&self) -> bool {
        self.flows.values().any(SaveFlow::is_busy)
    }

    /// The web has no save flows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn in_progress(&self) -> bool {
        false
    }

    /// The app just read document `uid`'s file at `path`: that version is not a change on disk.
    pub(crate) fn known_now(&mut self, uid: u64, path: &Path) {
        self.watch.known_now(save_key(uid), path);
    }

    /// Whether the file at `path` is not the version document `uid` last read or wrote there. A
    /// missing file, or one never read or written, is not a difference. Waits for the comparison. A
    /// file that the current file-access scope may not read is compared by its stamp alone.
    pub(crate) fn changed_on_disk(&self, uid: u64, path: &Path) -> bool {
        let key = save_key(uid);
        #[cfg(not(target_arch = "wasm32"))]
        if !may_read(ScopeHandle::capture(), path) {
            return self.watch.check_stamp(&key, path).wait();
        }
        self.watch.check_disk(&key, path, None).wait()
    }

    /// Stops tracking document `uid`'s file (the document closed).
    fn forget(&mut self, uid: u64) {
        self.watch.forget(&save_key(uid));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.picked_own.remove(&uid);
            self.drop_check(uid);
        }
    }

    /// Whether anything is recorded of document `uid`'s saves.
    #[cfg(test)]
    pub(crate) fn has_records(&self, uid: u64) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.flows.contains_key(&uid) {
            return true;
        }
        self.written_beside.contains_key(&uid)
    }

    /// Drops document `uid`'s pending comparison and any step it gave; `true` when one was pending.
    /// A comparison whose thread sent its answer wakes the window once after it, even when no one
    /// takes the answer. Tests take the answer and confirm its wake before canceling the flow.
    #[cfg(not(target_arch = "wasm32"))]
    fn drop_check(&mut self, uid: u64) -> bool {
        let taken = self.ready.remove(&uid).is_some();
        let dropped = self.checks.remove(&uid).is_some();
        #[cfg(test)]
        if dropped
            && !taken
            && let Some(step) = self.flows.get_mut(&uid).and_then(SaveFlow::wait_check)
        {
            assert!(self.take_comparison_wake(&step), "the save comparison stopped without waking the window");
        }
        #[cfg(not(test))]
        let _ = taken;
        dropped
    }

    /// Starts the document's save flow. The watcher's comparison wakes `ui` when it answers.
    #[cfg(not(target_arch = "wasm32"))]
    fn start(
        &mut self,
        files: &dyn Files,
        document: SaveDocument<SaveKey>,
        (target, compare): (SaveTarget, Compare),
        ui: Option<egui::Context>,
    ) -> SaveStep<SaveKey> {
        *self.waker.ui.lock().unwrap_or_else(PoisonError::into_inner) = ui;
        let Self { flows, watch, .. } = self;
        #[cfg(test)]
        let mut document = document;
        let uid = document_uid(&document.key);
        #[cfg(test)]
        document.key.observe();
        flows.entry(uid).or_default().start_comparing(files, watch, document, target, compare)
    }

    /// Counts an answer once its comparison thread has woken the window.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn take_comparison_wake(&mut self, step: &SaveStep<SaveKey>) -> bool {
        let woke = match step {
            SaveStep::AskChangedOnDisk { key, .. } | SaveStep::Write { key, .. } => key.take_comparison_wake(),
            _ => false,
        };
        self.answers += u64::from(woke);
        woke
    }

    /// The first `step` of a save over document `uid`'s own file, from its start or from the pick that named the file. With
    /// `hold_answers`, an answer that came with it waits in `ready` as one that comes later does, and the step is
    /// [`SaveStep::Picking`].
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn hold_answer(&mut self, uid: u64, step: SaveStep<SaveKey>) -> SaveStep<SaveKey> {
        let hold = std::mem::take(&mut self.hold_answers);
        let claimed = std::mem::take(&mut self.held_from_thread);
        if matches!(step, SaveStep::Picking) {
            return step;
        }
        let woke = self.take_comparison_wake(&step);
        assert!(!hold || !claimed || woke, "held_from_thread is set, but the save answered without a comparison thread's wake");
        if !hold {
            return step;
        }
        self.ready.insert(uid, step);
        SaveStep::Picking
    }

    /// Document `uid`'s flow compares its file at `path` before it writes or asks, since `started`.
    #[cfg(not(target_arch = "wasm32"))]
    fn checking(&mut self, uid: u64, path: PathBuf, started: f64) {
        self.checks.insert(uid, Checking { path, started, copied: false });
    }

    /// Frees the document's flow after a write that wrote nothing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn release(&mut self, uid: u64) {
        if let Some(flow) = self.flows.get_mut(&uid) {
            flow.failed(&save_key(uid));
        }
    }
}

/// Whether file comparisons need another frame to collect their answers.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn checks_pending(app: &VectorcraftApp) -> bool {
    // A save waiting for a dialog or a gesture goes on in the frame after the one that ends it ([`after_ui`]).
    app.saves.checks.keys().any(|uid| !held(app, *uid))
}

/// Whether document `uid`'s save has to wait: the document shows a dialog's preview or a drag not
/// yet committed, which the save would write (typing in progress is saved, as by any Save), or
/// writing it activates its document, which would put it under an open dialog or file picker of
/// another document, cancel a drag in progress in the active one, or fail while a script runs. A
/// panel shown in an icon column's flyout asks nothing, so the save does not wait for it to close
/// ([`VectorcraftApp::dialog_has_keys`]). Nor does a save that a command of automation finishes wait for the notice
/// about an update ([`VectorcraftApp::automation_passes_update_notice`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn held(app: &VectorcraftApp, uid: u64) -> bool {
    // An automatic save never brings its document to the front, nor cuts into anything begun
    // while its file was compared: it waits for the autosave timer to cancel it.
    if crate::autosave::started(app, uid) && crate::autosave::overtaken(app, uid) {
        return true;
    }
    if app.session.documents().iter().any(|d| d.uid == uid && d.interaction.as_ref().is_some_and(|it| it.label != "Typing")) {
        return true;
    }
    let active = app.session.active();
    active.map(|d| d.uid) != Some(uid)
        && ((app.dialog_has_keys() && !app.automation_passes_update_notice())
            || app.file_dialog_open()
            || active.is_some_and(|d| d.interaction.is_some())
            || app.canvas.grab.is_some()
            || app.session.script_running())
}

/// The web runs no work in the background, so nothing waits.
#[cfg(target_arch = "wasm32")]
pub(crate) fn held(_: &VectorcraftApp, _: u64) -> bool {
    false
}

/// Cancels document `uid`'s save whose file is still compared, as a Save As finished meanwhile
/// does ([`advance`]): nothing is written or asked.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn cancel_unasked(app: &mut VectorcraftApp, uid: u64) {
    if !app.saves.drop_check(uid) {
        return;
    }
    crate::autosave::flow_ended(app, uid);
    if let Some(step) = app.saves.flows.get_mut(&uid).and_then(|f| f.cancel(app.host.files())) {
        let _ = run_step(app, uid, step);
    }
}

/// The web has no file comparisons.
#[cfg(target_arch = "wasm32")]
pub(crate) fn cancel_unasked(_: &mut VectorcraftApp, _: u64) {}

/// Whether document `uid`'s save waits for the comparison of its file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn checking(app: &VectorcraftApp, uid: u64) -> bool {
    app.saves.checks.contains_key(&uid)
}

/// The web has no file comparisons.
#[cfg(target_arch = "wasm32")]
pub(crate) fn checking(_: &VectorcraftApp, _: u64) -> bool {
    false
}

/// The `pending` reply of a save whose changed-on-disk question is open.
pub(crate) const CHANGED_ON_DISK: &str = "changedOnDisk";

/// Set in what a save's writer gives back when it found another version of the document's file than the one compared
/// and left it as it is ([`go_on_overtaken`]).
const OVERTAKEN: &str = "overtaken";

/// Whether the changed-on-disk question of document `uid`'s save is open.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn asks(app: &VectorcraftApp, uid: u64) -> bool {
    app.saves.done.get(&uid).is_some_and(|d| d.question.is_some())
}

/// The web has no changed-on-disk question.
#[cfg(target_arch = "wasm32")]
pub(crate) fn asks(_: &VectorcraftApp, _: u64) -> bool {
    false
}

/// Waits for the comparison of document `uid`'s file, if its save makes one, and goes on with that save unless it is
/// [`held`]: a control client's close waits for the files before it replies.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_check(app: &mut VectorcraftApp, uid: u64) {
    /// How many comparison rounds a close waits for before leaving the save pending.
    const MAX_CHECK_ROUNDS: usize = 3;

    for _ in 0..MAX_CHECK_ROUNDS {
        if !checking(app, uid) {
            return;
        }
        if !app.saves.ready.contains_key(&uid)
            && let Some(step) = app.saves.flows.get_mut(&uid).and_then(SaveFlow::wait_check)
        {
            #[cfg(test)]
            assert!(app.saves.take_comparison_wake(&step), "the save comparison stopped without waking the window");
            app.saves.ready.insert(uid, step);
        }
        let stays = held(app, uid) || !app.saves.ready.contains_key(&uid);
        advance(app, uid, true);
        if stays {
            return;
        }
    }
}

/// The web has no file comparisons.
#[cfg(target_arch = "wasm32")]
pub(crate) fn finish_check(_: &mut VectorcraftApp, _: u64) {}

/// When the comparison of document `uid`'s file that its save waits for started ([`crate::export_progress::now`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn checking_since(app: &VectorcraftApp, uid: u64) -> Option<f64> {
    app.saves.checks.get(&uid).map(|check| check.started)
}

/// The web has no file comparisons.
#[cfg(target_arch = "wasm32")]
pub(crate) fn checking_since(_: &VectorcraftApp, _: u64) -> Option<f64> {
    None
}

/// Asks for one frame when a save waited in the last pass and this pass's UI closed what it
/// waited for: the dialog pumps and the canvas run after [`pump`], so nothing else would.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn after_ui(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.saves.held && app.saves.checks.keys().any(|uid| !held(app, *uid)) {
        app.saves.held = false;
        ctx.request_repaint();
    }
}

/// The web has no saves that wait.
#[cfg(target_arch = "wasm32")]
pub(crate) fn after_ui(_: &mut VectorcraftApp, _: &egui::Context) {}

/// The web has no file comparisons to collect.
#[cfg(target_arch = "wasm32")]
pub(crate) fn checks_pending(_: &VectorcraftApp) -> bool {
    false
}

/// Calls what waits for the document's save, once.
#[cfg(not(target_arch = "wasm32"))]
fn terminate(app: &mut VectorcraftApp, uid: u64, r: Result<Value, String>) {
    let follow = take_follow(app, uid, Stage::Flow);
    let then = app.saves.done.remove(&uid).and_then(|d| d.then);
    for f in [follow, then].into_iter().flatten() {
        f(app, r.clone());
    }
}

/// Runs `f` once document `uid`'s save, which replied `reply`, goes on: with the reply of the write it starts
/// (`background` while the worker writes the file), or with the error of a save that ends without one. The save compares,
/// asks about or picks its file now ([`flow_asks`]), or left a question behind ([`SaveQuestion`]), whose Cancel drops `f`.
/// `f` keeps the file access of the request that runs now. An error when no save of the document waits for an answer, or
/// something follows it already.
pub(crate) fn follow(
    app: &mut VectorcraftApp,
    uid: u64,
    reply: &Value,
    f: impl FnOnce(&mut VectorcraftApp, Result<Value, String>) + 'static,
) -> Result<(), String> {
    let (scope, automated) = (ScopeHandle::capture(), app.automation_asked());
    let after_reply = automated && !app.file_asks.automated() && app.dialog_work.after_reply();
    let stage = stage_to_follow(app, uid, reply)?;
    let f = Box::new(move |app: &mut VectorcraftApp, r| {
        app.after_reply(after_reply, |app| file_asks::as_answered(app, scope, automated && !after_reply, |app| f(app, r)));
    });
    app.saves.follows.insert(uid, Follow { then: f, stage });
    Ok(())
}

/// Where document `uid`'s save, which replied `reply`, waits for an answer. An error when it waits for none, or
/// something follows it already.
fn stage_to_follow(app: &VectorcraftApp, uid: u64, reply: &Value) -> Result<Stage, String> {
    let stage = question(app, uid, reply).map(Stage::Asked).or_else(|| flow_asks(app, uid).then_some(Stage::Flow));
    #[cfg(not(target_arch = "wasm32"))]
    let busy = SAVE_IN_PROGRESS.english;
    #[cfg(target_arch = "wasm32")]
    let busy = file_asks::busy();
    stage.filter(|_| !app.saves.follows.contains_key(&uid)).ok_or_else(|| busy.into())
}

/// The error [`follow`] gives for the save of document `uid` that replied `reply`, for a caller that changes the
/// document before it follows the save.
pub(crate) fn may_follow(app: &VectorcraftApp, uid: u64, reply: &Value) -> Result<(), String> {
    stage_to_follow(app, uid, reply).map(|_| ())
}

/// The question that the save of document `uid` which replied `reply` just left behind.
fn question(app: &VectorcraftApp, uid: u64, reply: &Value) -> Option<SaveQuestion> {
    match reply["pending"].as_str()? {
        dialogs::confirm::REPLACE_FILES => {
            app.saves.replace_unanswered.iter().rfind(|(doc, _)| *doc == uid).map(|(_, number)| SaveQuestion::ReplaceFiles(*number))
        }
        dialogs::confirm::KIND => Some(SaveQuestion::Losing),
        svg_options::KIND | dialogs::save_options::KIND => app.export_dialogs.last_id().map(SaveQuestion::Options),
        dialogs::save_pdf::PENDING => app.save_pdf.as_ref().map(|open| SaveQuestion::Options(open.id)),
        _ => None,
    }
}

/// Takes what follows document `uid`'s save, when that save is at `stage`.
#[cfg(not(target_arch = "wasm32"))]
fn take_follow(app: &mut VectorcraftApp, uid: u64, stage: Stage) -> Option<Done> {
    app.saves.follows.get(&uid).filter(|f| f.stage == stage)?;
    app.saves.follows.remove(&uid).map(|f| f.then)
}

/// Takes what follows the save that left `question` behind, with the uid of its document.
fn take_asked(app: &mut VectorcraftApp, question: SaveQuestion) -> Option<(u64, Done)> {
    let uid = *app.saves.follows.iter().find(|(_, f)| f.stage == Stage::Asked(question))?.0;
    app.saves.follows.remove(&uid).map(|f| (uid, f.then))
}

/// Runs `ok`, the save that the OK of `question` runs, and what follows the save that asked it as [`run_followed`]
/// does. That save takes the place of the one that asked, ahead of the queued work. With `stays`, an error leaves the
/// question open, and what follows the save waits for its next answer.
pub(crate) fn run_answered(
    app: &mut VectorcraftApp,
    question: SaveQuestion,
    stays: bool,
    ok: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>,
) -> Result<Value, String> {
    let Some((uid, follow)) = take_asked(app, question) else { return ok(app) };
    let r = background::ahead(app, ok);
    if stays && r.is_err() {
        app.saves.follows.insert(uid, Follow { then: follow, stage: Stage::Asked(question) });
        return r;
    }
    run_followed(app, uid, follow, |_| Some(r.clone()));
    r
}

/// Drops what follows the save that left `question` behind: it closed without an OK.
pub(crate) fn drop_asked(app: &mut VectorcraftApp, question: SaveQuestion) {
    drop(take_asked(app, question));
}

/// Whether document `uid`'s save ended with a question that something waits to follow ([`SaveQuestion`]).
pub(crate) fn asked(app: &VectorcraftApp, uid: u64) -> bool {
    app.saves.follows.get(&uid).is_some_and(|f| matches!(f.stage, Stage::Asked(_)))
}

/// Whether something waits to follow a save ([`follow`]).
pub(crate) fn followed(app: &VectorcraftApp) -> bool {
    !app.saves.follows.is_empty() || app.file_asks.followed()
}

/// Drops everything that follows a save ([`follow`]) → how many there were.
pub(super) fn drop_follows(app: &mut VectorcraftApp) -> usize {
    std::mem::take(&mut app.saves.follows).len() + app.file_asks.drop_follows()
}

/// Whether document `uid`'s save flow is in progress.
#[cfg(not(target_arch = "wasm32"))]
fn flow_busy(app: &VectorcraftApp, uid: u64) -> bool {
    app.saves.flows.get(&uid).is_some_and(SaveFlow::is_busy)
}

/// The web has no save flows.
#[cfg(target_arch = "wasm32")]
fn flow_busy(_: &VectorcraftApp, _: u64) -> bool {
    false
}

/// Runs `step` of document `uid`'s save, and `follow` ([`follow`]) once the step has started the write or ended the
/// save. While the flow still compares, asks or picks a file, the question whether to replace a picked file or one that
/// the save left behind ([`SaveQuestion`]) is open, or the save waits in the queue, `follow` stays for what goes on with
/// the save. It keeps to the file access the step runs with, as the rest of the save does: a control request may have
/// answered the save's question.
pub(crate) fn run_followed(
    app: &mut VectorcraftApp,
    uid: u64,
    follow: Done,
    step: impl FnOnce(&mut VectorcraftApp) -> Option<Result<Value, String>>,
) -> Option<Result<Value, String>> {
    let r = step(app);
    // Without a step, as in each frame while the save waits, `follow` goes back as it was. An earlier step's file access
    // is narrowed by that of a later one.
    let follow: Done = if r.is_some() {
        let scope = ScopeHandle::capture();
        Box::new(move |app: &mut VectorcraftApp, r| scope.within_current().run(|| follow(app, r)))
    } else {
        follow
    };
    let queued = matches!(&r, Some(Ok(v)) if v["queued"] == true);
    match &r {
        Some(Ok(v)) if v["pending"] == file_asks::REPLACE_FILE => app.file_asks.follow_replace(uid, follow),
        Some(r) if !queued && !matches!(r, Ok(v) if v.get("pending").is_some()) => follow(app, r.clone()),
        _ => {
            let asked = r.as_ref().and_then(|r| r.as_ref().ok()).and_then(|v| question(app, uid, v));
            let stage = if queued { Some(Stage::Queue) } else { asked.map(Stage::Asked) };
            if let Some(stage) = stage.or_else(|| flow_busy(app, uid).then_some(Stage::Flow)) {
                #[cfg(not(target_arch = "wasm32"))]
                if stage == Stage::Queue {
                    app.background.follow_queued();
                }
                app.saves.follows.insert(uid, Follow { then: follow, stage });
            }
        }
    }
    r
}

/// Document `uid`'s queued save has started and replied `r`: what follows it waits for the question that the save left
/// behind or for the document's flow when that asks now, and is dropped when the save failed. What follows another save
/// that still waits in the queue stays with that one.
#[cfg(not(target_arch = "wasm32"))]
fn left_queue(app: &mut VectorcraftApp, uid: u64, r: &Result<Value, String>) {
    let Ok(reply) = r else { return unfollow(app, uid) };
    let stage = question(app, uid, reply).map(Stage::Asked).or_else(|| flow_asks(app, uid).then_some(Stage::Flow));
    if let Some(stage) = stage
        && !app.background.holds_followed(uid)
        && let Some(follow) = app.saves.follows.get_mut(&uid).filter(|f| f.stage == Stage::Queue)
    {
        follow.stage = stage;
    }
}

/// Drops what follows document `uid`'s queued save, which will not run. What follows another save that still waits in
/// the queue stays.
#[cfg(not(target_arch = "wasm32"))]
fn unfollow(app: &mut VectorcraftApp, uid: u64) {
    if !app.background.holds_followed(uid) {
        drop(take_follow(app, uid, Stage::Queue));
    }
}

/// A written file's stamp, the digest of the bytes written to it, and the place of the version the write noted.
#[cfg(not(target_arch = "wasm32"))]
type Wrote = (FileStamp, Option<[u8; 32]>, u64);

/// The stamp of the file that was just written at `path`. `read_back` is asked once the stamp is taken, and a write after
/// that gives the file another one. When it says so, a file that does not hold the bytes `digest` was taken of has no stamp.
/// Where the file access in force allows no read, the stamp is then the one of the file that the writer put in place
/// ([`fileio::placed`]).
#[cfg(not(target_arch = "wasm32"))]
fn written_stamp(path: &Path, digest: Option<[u8; 32]>, read_back: impl FnOnce() -> bool) -> Option<FileStamp> {
    let stamp = FileStamp::at(path)?;
    let Some(written) = digest.filter(|_| read_back()) else { return Some(stamp) };
    let name = path.to_string_lossy();
    if vectorcraft_engine::file_access::check_read(&name).is_err() {
        return fileio::placed(&name).map(|placed| FileStamp::of(&placed));
    }
    holds(path, written).then_some(stamp)
}

/// Whether the file at `path` holds the bytes `digest` was taken of. A file that the file access in force may not read, that
/// cannot be read or that is replaced before it is opened does not.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn holds(path: &Path, digest: [u8; 32]) -> bool {
    let read = || {
        vectorcraft_engine::file_access::check_read(&path.to_string_lossy()).ok()?;
        let before = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
        let mut file = std::fs::File::open(path).ok()?;
        if FileStamp::of(&file.metadata().ok()?) != FileStamp::of(&before) {
            return None;
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut Digesting { inner: &mut std::io::sink(), hash: &mut hash }).ok()?;
        Some(<[u8; 32]>::from(hash.finalize()))
    };
    read() == Some(digest)
}

/// `fill`, writing through a SHA-256 of the bytes it writes into `hash`, started again on each call.
pub(super) fn digesting_fill<'a>(
    fill: &'a mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>,
    hash: &'a mut Option<Sha256>,
) -> impl FnMut(&mut dyn std::io::Write) -> std::io::Result<()> + 'a {
    move |w| fill(&mut Digesting { inner: w, hash: hash.insert(Sha256::new()) })
}

/// A writer that hashes the bytes its inner writer takes.
struct Digesting<'a> {
    inner: &'a mut dyn std::io::Write,
    hash: &'a mut Sha256,
}

impl std::io::Write for Digesting<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(buf.get(..n).unwrap_or(buf));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Records the version that a save with the reply `out` wrote (`wrote`) as the one of document `uid`'s own
/// file, when it wrote that file, also when it stopped at a later file to ask. When the document was reverted
/// since the save started, with `reverts` before it, the version of its file stays: the save noted what it
/// wrote as it wrote it, and Revert may have read a newer one after that.
#[cfg(not(target_arch = "wasm32"))]
fn note_own_version(app: &mut VectorcraftApp, uid: u64, out: &Result<Value, String>, wrote: Option<Wrote>, reverts: u64) {
    if let (Some(path), Some((stamp, digest, _))) = (written_path(out), wrote) {
        if app.session.documents().iter().any(|st| st.uid == uid && st.reverts != reverts && st.own_file_at(path).is_some()) {
            return;
        }
        app.session.note_own_file(uid, path, OwnFile::written(path, stamp.len(), stamp.modified(), digest));
    }
}

/// The file that a save with the reply `out` wrote: none for one that was canceled before it replaced the file.
#[cfg(not(target_arch = "wasm32"))]
fn written_path(out: &Result<Value, String>) -> Option<&str> {
    out.as_ref().ok().filter(|v| v.get("cancelled").is_none()).and_then(|v| v["path"].as_str())
}

/// Takes in the end of a canceled save or copy over the file `own` of document `uid` that comes after the app gave up
/// on it ([`background::Background::note_late`]). The document stays as modified as it is. When the file was replaced after
/// all, the watcher gets the version that was written (`wrote`), and the next save does not ask about that one, also when
/// the write failed after that. It keeps the one it has when the app has read or written another version since, or when the
/// document has another file by now. Nothing is looked up on disk: the folder may have stopped answering again.
#[cfg(not(target_arch = "wasm32"))]
fn ended_late(app: &mut VectorcraftApp, (uid, own): (u64, &str), scope: &ScopeHandle, wrote: Option<Wrote>) {
    let Some((stamp, Some(digest), newest)) = wrote else { return };
    let document = app.session.documents().iter().find(|d| d.uid == uid && d.path.as_deref() == Some(own));
    if !document.is_some_and(|d| d.own_file_cell().newest() == newest) {
        return;
    }
    engine_saves(app);
    let (key, path) = (save_key(uid), Path::new(own));
    if scope.is_confined() {
        app.saves.watch.known_stamp_only_as(key, path, Some(stamp));
    } else {
        app.saves.watch.known_as_digest(key, path, Some(stamp), digest);
    }
}

/// A save's end: the flow is free again (and the watcher knows the new version of a file the
/// document took), and the caller that waits for it is told, unless a question or a fallback picker
/// goes on with it. `id` is the flow's write the save ran, if any, and `wrote` the written file's
/// stamp, taken on the thread that wrote it, with the digest of the bytes written: the watcher records that version, so a change made between the write and this call is
/// asked about by the next save in place, and the same bytes put back are not. When the save's
/// file-access `scope` may not read the file, the stamp alone is recorded, without a digest. `reverts` is the
/// document's count as the save started.
#[cfg(not(target_arch = "wasm32"))]
fn finish(
    app: &mut VectorcraftApp,
    uid: u64,
    retargets: bool,
    scope: ScopeHandle,
    out: &Result<Value, String>,
    (id, wrote): (Option<WriteId>, Option<Wrote>),
    reverts: u64,
) {
    // An engine save not taken in yet is older than the version recorded here.
    engine_saves(app);
    note_own_version(app, uid, out, wrote, reverts);
    let (stamp, own_write) = (wrote.map(|(stamp, _, _)| stamp), id.is_some());
    let written = out.as_ref().ok().filter(|v| v.get("cancelled").is_none() && v.get("pending").is_none());
    // A copy written over the document's own file is that file's new version too.
    let own = app.session.documents().iter().find(|d| d.uid == uid).and_then(|d| d.path.clone());
    let flow = app.saves.flows.entry(uid).or_default();
    let path = written.and_then(|v| v["path"].as_str());
    let is_own = path.zip(own.as_deref()).is_some_and(|(path, own)| same_file(Path::new(path), Path::new(own)));
    match path {
        Some(path) if id.is_some() || retargets || is_own => {
            let path = Path::new(if is_own { own.as_deref().unwrap_or(path) } else { path });
            let compare = if may_read(scope.clone(), path) { Compare::Bytes } else { Compare::StampOnly };
            match id {
                // With the digest of the bytes written, another app that puts the same bytes back
                // before this call does not make the next save ask.
                Some(id) => match wrote {
                    Some((stamp, Some(digest), _)) => {
                        flow.written_id_stamped_digest(&mut app.saves.watch, id, save_key(uid), path, compare, Some((stamp, digest)))
                    }
                    _ => flow.written_id_stamped(&mut app.saves.watch, id, save_key(uid), path, compare, stamp),
                },
                None if compare == Compare::Bytes => match wrote {
                    Some((stamp, Some(digest), _)) => app.saves.watch.known_as_digest(save_key(uid), path, Some(stamp), digest),
                    _ => app.saves.watch.known_as(save_key(uid), path, stamp),
                },
                None => app.saves.watch.known_stamp_only_as(save_key(uid), path, stamp),
            }
        }
        _ => {
            // A save the flow did not run has no write in it to report.
            if let Some(id) = id {
                flow.failed_id(id);
            }
            // The save wrote the document's own file and stopped at a later one to ask: that
            // version is the save's, not a change on disk.
            let own = own.as_deref().filter(|own| written_path(out).is_some_and(|path| same_file(Path::new(path), Path::new(own))));
            if let (Some(own), Some((stamp, digest, _))) = (own.map(Path::new), wrote) {
                match digest {
                    Some(digest) if may_read(scope.clone(), own) => app.saves.watch.known_as_digest(save_key(uid), own, Some(stamp), digest),
                    _ => app.saves.watch.known_stamp_only_as(save_key(uid), own, Some(stamp)),
                }
            }
        }
    }
    let asks = matches!(out, Ok(v) if v.get("pending").is_some());
    let wrote_file = written.is_some();
    if !retargets && (flow_asks(app, uid) || !own_write && app.background.has_flow(uid)) {
        // A copy leaves the document unsaved. A flow that still compares, asks or picks once the copy is written, or whose
        // write waits in the queue, belongs to another save, which goes on after it.
        if is_own && let Some(check) = app.saves.checks.get_mut(&uid) {
            check.copied = true;
        }
        return;
    }
    // The write of another save's flow still waits in the queue. A save that wrote nothing leaves that one there.
    let flow_waits = !own_write && !wrote_file && app.background.has_flow(uid);
    // What follows a save that still waits in the queue, as the write of a picked file does, stays with it, whether this
    // one wrote its file or not.
    let follow_waits = app.background.holds_followed(uid);
    let follow = if retargets && !follow_waits { take_follow(app, uid, Stage::Queue) } else { None };
    // The changed-on-disk question of another save of the document. A save that wrote nothing leaves it open, and that
    // save's comparison or save panel too, unless the write was that flow's own.
    let question = app.saves.done.get(&uid).and_then(|d| d.question);
    let goes_on = question.is_some() || flow_waits || !own_write && flow_asks(app, uid);
    if !asks && (wrote_file || !goes_on) {
        // A comparison still pending belongs to the save this one ends (a save with an explicit path
        // ran meanwhile): it is dropped and its flow freed, since its answer would ask about the file
        // with no save left to apply the answer. A question already open closes for the same reason. What
        // follows that save goes on, since the document is saved, unless the question got its Cancel before.
        let mut ended = out.clone();
        if let Some(id) = question
            && let (Some(dialogs), Some(ctx)) = (app.dialogs(), app.ui_ctx.clone())
        {
            dialogs.with(|host| match host.take_by_id::<StandardPrompt>(id) {
                // The Cancel button and Escape answer with the choice Cancel.
                Some(DialogResult::Ok(a)) if a.choice != PromptChoice::Cancel => {}
                Some(_) => ended = Err("cancelled".into()),
                None => {
                    host.cancel_by_id(&ctx, id);
                    let _ = host.take_by_id::<StandardPrompt>(id);
                }
            });
        }
        let compared = app.saves.drop_check(uid);
        if (compared || question.is_some())
            && let Some(flow) = app.saves.flows.get_mut(&uid)
        {
            let _ = flow.cancel(app.host.files());
        }
        // What goes on keeps to this save's file access too: a control request's save may have ended the one it follows.
        scope.clone().within_current().run(|| terminate(app, uid, ended));
    }
    // A save that asks about files it would replace ends here: what follows it waits for that question's OK, with the
    // save's own file access, whichever request takes its result in.
    if let Some(follow) = follow {
        scope.within_current().run(|| run_followed(app, uid, follow, |_| Some(out.clone())));
    }
}

/// Takes in the saves the engine wrote itself (`document.save`, on its own or as a step of a batch, an
/// action or a script), which do not run through [`write_plan`]. The next save of each document
/// compares its file with the version the engine wrote, so a change another app made since is asked
/// about, and an automatic save that was pending or refused is the timer's to start again. A save
/// panel or question open for the document stays.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn engine_saves(app: &mut VectorcraftApp) {
    for saved in app.session.take_saved_files() {
        // Moved to another file since: that file's version is recorded by what moved it.
        if !app.session.documents().iter().any(|d| d.uid == saved.uid && d.path.as_deref() == Some(saved.path.as_str())) {
            continue;
        }
        crate::autosave::hand_over(app, saved.uid);
        // A script's save is taken in after the slice that made it, outside the roots the script ran in.
        let automated = app.automation_asked() || saved.scope.is_confined();
        saved.scope.run(|| crate::unsaved::save_goes_on(app, saved.uid, automated));
        let (key, path, stamp) = (save_key(saved.uid), Path::new(&saved.path), Some(FileStamp::of(&saved.metadata)));
        if may_read(ScopeHandle::capture(), path) {
            app.saves.watch.known_as_digest(key, path, stamp, saved.digest);
        } else {
            app.saves.watch.known_stamp_only_as(key, path, stamp);
        }
    }
}

/// The web has no automatic saves and no file comparisons.
#[cfg(target_arch = "wasm32")]
pub(crate) fn engine_saves(_: &mut VectorcraftApp) {}

/// Whether `a` and `b` name the same file: equal paths, or paths with the same file name that
/// resolve to the same file (a relative path, `..` or a link). Paths whose file names differ in more
/// than letter case are not resolved, so a copy saved under another name does not query either folder.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    a == b || name(a) == name(b) && matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// What the OK of a replace question allows the save or export it runs again, kept while that one
/// waits in the background queue.
#[derive(Default)]
pub(crate) struct Allowance {
    files: Vec<String>,
    finished: Vec<(String, Version)>,
    losing: LosingOk,
    retry: Option<WriteSnapshot>,
    free: fileio::NewNames,
}

impl Allowance {
    /// Applies the newer save's answer for each path it marks free or allows to be replaced.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn join(&mut self, newer: Self) {
        self.free.run(|| {
            let free = newer.free.hand_back();
            self.files.retain(|path| !free.contains(path));
            self.finished.retain(|(path, _)| !free.contains(path) && !newer.files.contains(path));
            for path in newer.files {
                fileio::settle_new(&path);
                if !self.files.contains(&path) {
                    self.files.push(path);
                }
            }
        });
        self.finished.extend(newer.finished);
    }
}

/// Takes what the save or export running now may replace, and the names it holds as free.
pub(crate) fn take_allowance(app: &mut VectorcraftApp) -> Allowance {
    Allowance {
        files: std::mem::take(&mut app.saves.replace_files_ok),
        finished: std::mem::take(&mut app.saves.finished_before),
        losing: std::mem::take(&mut app.saves.replace_losing_ok),
        retry: app.saves.export_retry.take(),
        free: std::mem::take(&mut app.saves.free_names),
    }
}

/// Gives `allowance` back to the save or export that starts now.
pub(crate) fn give_allowance(app: &mut VectorcraftApp, allowance: Allowance) {
    let left = std::mem::replace(&mut app.saves.free_names, allowance.free);
    note_picked(app, &left);
    app.saves.replace_files_ok = allowance.files;
    app.saves.finished_before = allowance.finished;
    app.saves.replace_losing_ok = allowance.losing;
    app.saves.export_retry = allowance.retry;
}

/// The names that the save or export to `path`, which starts now, writes only while no file is there:
/// those it held before a question ran it again, and `path` when it was free as it was picked
/// ([`fileio::expect_new`]). Files that an OK allowed it to replace are none of them. While a dialog
/// is open, `path` stays noted as well: the save that the dialog belongs to may have picked it.
pub(super) fn claim_names(app: &mut VectorcraftApp, path: Option<&str>) -> fileio::NewNames {
    let names = std::mem::take(&mut app.saves.free_names);
    let allowed = &app.saves.replace_files_ok;
    names.run(|| allowed.iter().for_each(|f| fileio::settle_new(f)));
    if let Some(path) = path.filter(|path| fileio::expects_new(path) && !allowed.iter().any(|f| f == path)) {
        names.claim(path, file_asks::holds_picked(app));
    }
    names
}

/// Runs `again`, which starts the save or export that held `names` again after its question.
pub(super) fn run_with_names<T>(app: &mut VectorcraftApp, names: fileio::NewNames, again: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    app.saves.free_names = names;
    let r = again(app);
    let left = std::mem::take(&mut app.saves.free_names);
    note_picked(app, &left);
    r
}

/// Restores `names` as names picked while no file was there ([`fileio::expect_new`]), for a save or an
/// export that asks something else before it writes, or that can't ask.
pub(super) fn note_picked(app: &mut VectorcraftApp, names: &fileio::NewNames) {
    app.file_asks.picked_free.extend(names.hand_back());
}

/// Lets the save that runs again replace `files`, which the OK of the replace question allowed.
pub(crate) fn allow_replacing(app: &mut VectorcraftApp, files: &[String]) {
    for f in files {
        fileio::settle_new(f);
        if !app.saves.replace_files_ok.contains(f) {
            app.saves.replace_files_ok.push(f.clone());
        }
    }
}

/// Lets the save that runs again replace the files it wrote before it stopped to ask, each given with
/// its version then. A name whose file has changed since counts as one that was free
/// ([`run_with_names`]), so the save asks about it before it writes.
fn allow_written(app: &mut VectorcraftApp, written: Vec<(String, Version)>) {
    app.saves.finished_before.clear();
    for (path, version) in written {
        if version_of(&path) == version {
            allow_replacing(app, std::slice::from_ref(&path));
            app.saves.finished_before.push((path, version));
        } else {
            app.saves.free_names.run(|| fileio::expect_new(&path));
        }
    }
}

/// The files that a save wrote before it stopped, each with its version then: those in `finished`, and those in `before`
/// from its earlier runs that it did not write again, without the files in `asked`.
fn written_so_far(finished: &Mutex<Vec<(String, Version)>>, before: &mut Vec<(String, Version)>, asked: &[String]) -> Vec<(String, Version)> {
    let mut written = std::mem::take(&mut *finished.lock().unwrap_or_else(PoisonError::into_inner));
    before.retain(|(path, _)| !asked.contains(path) && !written.iter().any(|(again, _)| again == path));
    written.append(before);
    written
}

/// A written file's version ([`version_of`]).
#[cfg(not(target_arch = "wasm32"))]
type Version = Option<FileStamp>;
#[cfg(target_arch = "wasm32")]
type Version = Option<()>;

/// The version of the file at `path` now; `None` when there is none, and on the web, which only downloads.
#[cfg(not(target_arch = "wasm32"))]
fn version_of(path: &str) -> Version {
    FileStamp::at(Path::new(path))
}

#[cfg(target_arch = "wasm32")]
fn version_of(_: &str) -> Version {
    None
}

/// Drops what is recorded of the saves of closed document `uid`: its flow, its file's version and the files written beside
/// it. Returns false and keeps the records while a save flow or background write for the document is pending.
pub(crate) fn forget_closed(app: &mut VectorcraftApp, uid: u64) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if app.background.writes_for(uid) || app.saves.done.contains_key(&uid) || app.saves.flows.get(&uid).is_some_and(SaveFlow::is_busy) {
            return false;
        }
        app.saves.flows.remove(&uid);
    }
    app.saves.forget(uid);
    app.saves.written_beside.remove(&uid);
    true
}

/// Takes what the flows and their questions have answered since the last pass: the comparison of
/// a document's file, the pick, the changed-on-disk question's answer. A save whose document
/// closed is cancelled and forgotten. [`forget_closed`] drops what the other closed documents' saves recorded.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let busy: Vec<u64> = app.saves.flows.iter().filter(|(_, f)| f.is_busy()).map(|(uid, _)| *uid).collect();
    for uid in busy {
        if !app.session.documents().iter().any(|d| d.uid == uid) {
            terminate(app, uid, Err(file_asks::closed().into()));
            app.status(file_asks::closed());
            if let Some(mut flow) = app.saves.flows.remove(&uid) {
                flow.cancel(app.host.files());
            }
            app.saves.forget(uid);
            continue;
        }
        advance(app, uid, true);
    }
    // A document closed while its save waited in the queue has no flow in progress above.
    let documents = app.session.documents();
    app.saves.follows.retain(|uid, _| documents.iter().any(|d| d.uid == *uid));
}

/// Goes on with document `uid`'s save once its flow has a step: the comparison's answer (an
/// unchanged file is written over, and a changed one is asked about), the pick or the question's
/// answer. With `hold`, a save whose comparison would write while [`held`] waits for a later pass.
#[cfg(not(target_arch = "wasm32"))]
fn advance(app: &mut VectorcraftApp, uid: u64, hold: bool) {
    // Writing activates the save's document: while a dialog or file picker of another document is
    // open, a drag goes on in it, or a script runs, the comparison's answer stays for a later pass.
    if hold && app.saves.checks.contains_key(&uid) && held(app, uid) {
        app.saves.held = true;
        return;
    }
    // An answer to the changed-on-disk question holds the rest of the save to the access of the caller that gives it.
    let question = app.saves.done.get(&uid).and_then(|d| d.question).filter(|_| !app.saves.ready.contains_key(&uid));
    if question.is_some_and(|id| app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.open_serial(id).is_none()))) {
        // A hidden window runs no dialog pump: its tick takes the answer here.
        let (answered, automated) = app.answered_access();
        if let Some(done) = app.saves.done.get_mut(&uid) {
            let asked = done.asked.0.clone();
            done.asked.0 = answered.run(|| asked.within_current());
            done.answered_by_control |= automated;
        }
    }
    let answered = app.saves.done.get(&uid).is_some_and(|d| d.answered_by_control);
    let after_reply = app.saves.done.get(&uid).is_some_and(|d| d.after_reply);
    let (scope, automated) = app.saves.done.get(&uid).map_or_else(|| (ScopeHandle::capture(), app.automation_asked()), |d| d.asked.clone());
    let step = |app: &mut VectorcraftApp| {
        // The document now uses another file (a Save As finished meanwhile): the comparison is
        // dropped and its save cancelled, without asking about the old file.
        let file = app.session.documents().iter().find(|d| d.uid == uid).and_then(|d| d.path.clone());
        if app.saves.checks.get(&uid).is_some_and(|c| file.as_deref().map(Path::new) != Some(c.path.as_path())) {
            app.saves.drop_check(uid);
            crate::autosave::flow_ended(app, uid);
            let step = app.saves.flows.get_mut(&uid).and_then(|f| f.cancel(app.host.files()));
            return step.map(|step| run_step(app, uid, step));
        }
        let step = next_step(app, uid)?;
        Some(run_step(app, uid, step))
    };
    let go_on = |app: &mut VectorcraftApp| match take_follow(app, uid, Stage::Flow) {
        Some(follow) => run_followed(app, uid, follow, step),
        None => step(app),
    };
    let r = scope.run(|| app.after_reply(answered || after_reply, |app| file_asks::as_automated(app, automated && !after_reply, go_on)));
    if let Some(Err(e)) = r
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// Waits for every save's file comparison and goes on with those saves.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wait_for_checks(app: &mut VectorcraftApp) {
    wait_for_answers(app);
    let ready: Vec<u64> = app.saves.ready.keys().copied().collect();
    for uid in ready {
        if app.session.documents().iter().any(|d| d.uid == uid) {
            advance(app, uid, false);
        }
    }
}

/// Waits for every save's file comparison to answer and its thread to wake the window, leaving
/// each answer for the next [`pump`].
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wait_for_answers(app: &mut VectorcraftApp) {
    let checking: Vec<u64> = app.saves.checks.keys().copied().collect();
    for uid in checking {
        // A step kept by `hold_answers` may have answered without a comparison thread.
        if app.saves.ready.contains_key(&uid) {
            continue;
        }
        if let Some(step) = app.saves.flows.get_mut(&uid).and_then(SaveFlow::wait_check) {
            assert!(app.saves.take_comparison_wake(&step), "the save comparison stopped without waking the window");
            app.saves.ready.insert(uid, step);
        }
    }
}

/// Wakes the saves' watcher from a thread named `thread`, as a watcher thread does, and gives how
/// many wakes the comparisons' threads have given since the app started.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wake_from(app: &VectorcraftApp, thread: &str) -> u64 {
    let waker = Arc::clone(&app.saves.waker);
    if let Ok(woke) = std::thread::Builder::new().name(thread.into()).spawn(move || waker.wake()) {
        let _ = woke.join();
    }
    app.saves.waker.count()
}

/// How many answers were taken and confirmed to have a comparison worker's wake.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn awaited_wakes(app: &VectorcraftApp) -> u64 {
    app.saves.answers
}

/// Checks the wake count after [`wait_for_answers`] or a save whose comparison was already collected.
/// Each collected comparison answer has already waited for its own worker's wake.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wait_for_compare_wakes(app: &VectorcraftApp, count: u64) {
    let woke = app.saves.waker.count();
    assert!(woke >= count, "expected {count} wakes from comparison threads, but {woke} came and no thread is left to give the rest");
}

/// Waits for the digest of the active document's file, the version it was opened or last saved
/// as: `Some` when one was taken.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wait_for_contents(app: &VectorcraftApp) -> Option<()> {
    let document = app.session.active()?;
    app.saves.watch.wait_for_digest(&save_key(document.uid)).then_some(())
}

/// Records the active document's file stamp and drops its digest for a save test.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn record_stamp_only(app: &mut VectorcraftApp, path: &Path) -> Option<()> {
    let uid = app.session.active()?.uid;
    app.saves.watch.known_stamp_only(save_key(uid), path);
    Some(())
}

/// Makes file comparisons answer on the caller's thread for a save test.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn use_inline_watch(app: &mut VectorcraftApp) {
    let waker = Arc::clone(&app.saves.waker);
    app.saves.watch = FileWatch::new(Wake::new(move || waker.wake())).inline();
}

/// The web has no save flows: nothing answers between passes.
#[cfg(target_arch = "wasm32")]
pub(crate) fn pump(_: &mut VectorcraftApp, _: &egui::Context) {}

#[cfg(not(target_arch = "wasm32"))]
/// The step the document's flow has reached since the last pass: its question's answer, else its
/// pick or its comparison's answer.
fn next_step(app: &mut VectorcraftApp, uid: u64) -> Option<SaveStep<SaveKey>> {
    if let Some(step) = app.saves.ready.remove(&uid) {
        let check = app.saves.checks.remove(&uid);
        return Some(settled(app, uid, check, step));
    }
    if let Some(id) = app.saves.done.get(&uid).and_then(|d| d.question) {
        let (answer, open) = app.dialogs()?.with(|host| (host.take_by_id::<StandardPrompt>(id), host.open_serial(id).is_some()));
        if answer.is_none() && open {
            return None;
        }
        let asked_about = app.saves.done.get_mut(&uid).and_then(|done| {
            done.question = None;
            let (path, asked) = done.asked_about.take()?;
            // A file that changed since its comparison started may not be the version compared.
            let stamp = asked.stamp.filter(|stamp| done.compared.stamp == Some(*stamp));
            // Replace allows the version that was there as the question opened, and no later one.
            done.compared = asked;
            Some((path, stamp))
        });
        let flow = app.saves.flows.get_mut(&uid)?;
        return match answer {
            Some(DialogResult::Ok(a)) if a.choice == PromptChoice::Proceed => Some(flow.replace()),
            Some(DialogResult::Ok(a)) if a.choice == PromptChoice::Alternate => Some(flow.save_elsewhere(app.host.files())),
            // The question went with a window's replaced graphics context: its save ends unanswered.
            None => flow.cancel(app.host.files()),
            Some(_) => {
                let step = flow.cancel(app.host.files());
                // The automatic saves leave this version of the file alone ([`crate::autosave::declined`]).
                if let Some((path, stamp)) = asked_about {
                    crate::autosave::declined(app, uid, &path, stamp);
                }
                step
            }
        };
    }
    let Saves { flows, watch, .. } = &mut app.saves;
    let step = flows.get_mut(&uid)?.take_pick(app.host.files(), watch)?;
    let own = app.session.documents().iter().find(|d| d.uid == uid).and_then(|d| d.path.as_deref());
    #[cfg(test)]
    let step = {
        // A pick of another file compares nothing.
        let names_own = match &step {
            SaveStep::Picking | SaveStep::AskChangedOnDisk { .. } => true,
            SaveStep::Write { path, .. } => own.map(Path::new) == Some(path.as_path()),
            _ => false,
        };
        if names_own && !app.saves.checks.contains_key(&uid) { app.saves.hold_answer(uid, step) } else { step }
    };
    let Saves { checks, done, .. } = &mut app.saves;
    if !checks.contains_key(&uid)
        && (matches!(step, SaveStep::Picking | SaveStep::AskChangedOnDisk { .. })
            || matches!(&step, SaveStep::Write { path, .. } if own.map(Path::new) == Some(path.as_path())))
        && let Some(done) = done.get_mut(&uid)
    {
        // The pick named the document's own file, whose comparison starts or answers with this pick.
        done.compared = own.map(|p| OwnVersion::at(Path::new(p))).unwrap_or_default();
    }
    if matches!(step, SaveStep::Picking) {
        // The pick named the document's own file: the flow compares it before it writes or asks.
        if let Some(path) = app.session.documents().iter().find(|d| d.uid == uid).and_then(|d| d.path.clone()) {
            let started = crate::export_progress::now(app);
            app.saves.checking(uid, PathBuf::from(path), started);
        }
    } else {
        let check = app.saves.checks.remove(&uid);
        #[cfg(test)]
        if check.is_some() {
            assert!(app.saves.take_comparison_wake(&step), "the save comparison stopped without waking the window");
        }
        return Some(settled(app, uid, check, step));
    }
    Some(step)
}

#[cfg(not(target_arch = "wasm32"))]
/// `step`, the answer of document `uid`'s comparison `check`, or the step of a new comparison when the answer is about an
/// older version of the file: the app wrote a copy over it meanwhile, or the save would write over a file that changed
/// since the comparison started.
fn settled(app: &mut VectorcraftApp, uid: u64, check: Option<Checking>, step: SaveStep<SaveKey>) -> SaveStep<SaveKey> {
    let Some(check) = check else { return step };
    let changed = matches!(&step, SaveStep::Write { path, .. }
        if app.saves.done.get(&uid).is_some_and(|done| changed_since_compared(&done.compared, path)));
    if !check.copied && !changed {
        return step;
    }
    // The flow names the write its question holds; [`compare_again`] ends that write before it starts.
    let write = match step {
        SaveStep::AskChangedOnDisk { .. } => app.saves.flows.get_mut(&uid).map_or(SaveStep::Busy, SaveFlow::replace),
        step => step,
    };
    compare_again(app, uid, write, check.started)
}

/// Whether the file at `path` differs from `compared`, the version the save compared or was allowed to replace.
#[cfg(not(target_arch = "wasm32"))]
fn changed_since_compared(compared: &OwnVersion, path: &Path) -> bool {
    compared.stamp != FileStamp::at(path)
}

#[cfg(not(target_arch = "wasm32"))]
/// Compares document `uid`'s file again before `write`, a [`SaveStep::Write`] of it that has not started, with the version
/// the app last read or wrote now → the step that comparison gives. Any other step is given back. `started` is when the
/// save's first comparison started.
fn compare_again(app: &mut VectorcraftApp, uid: u64, write: SaveStep<SaveKey>, started: f64) -> SaveStep<SaveKey> {
    let SaveStep::Write { path, target, file_type, .. } = &write else { return write };
    let Some(done) = app.saves.done.get_mut(&uid) else { return write };
    let (path, target) = (path.clone(), *target);
    let document = done.document.clone();
    done.compared = OwnVersion::at(&path);
    let compare = compare_for(Some(&path.to_string_lossy()));
    // A file named in the save panel is given to the flow as that panel's answer, so no panel opens.
    let picked = ScriptedFiles::answering([Picked::Saved { path: path.clone(), file_type: *file_type }]);
    let unasked = app.saves.flows.get(&uid).is_some_and(SaveFlow::write_unasked);
    let picked = if unasked { picked.saving_unasked() } else { picked };
    let ui = app.ui_ctx.clone();
    app.saves.release(uid);
    let mut step = app.saves.start(&picked, document, (target, compare), ui);
    if !picked.requests().is_empty() {
        let Saves { flows, watch, .. } = &mut app.saves;
        step = flows.get_mut(&uid).and_then(|flow| flow.take_pick(&picked, watch)).unwrap_or(SaveStep::Busy);
    }
    if matches!(step, SaveStep::Picking) {
        app.saves.checking(uid, path, started);
    }
    step
}

/// A save that compared its document's file and has not written it, because another version is there by now.
#[cfg(not(target_arch = "wasm32"))]
struct Overtaken<'a> {
    plan: &'a SavePlan,
    params: &'a Value,
    retry: Option<super::read_only_save::Retry>,
    /// The file it compared.
    path: PathBuf,
    /// It runs the write of its document's flow.
    flow: bool,
    /// Its write has ended ([`go_on_overtaken`]): the document need not be in front, and a dialog or a drag can be in
    /// the way of a question now. An answer that the comparison gives at once waits for the next [`pump`], as one
    /// that comes later does.
    later: bool,
}

/// Compares the file again for `save`, a save of document `uid`, which then goes on as after its first comparison: it
/// writes over an unchanged file and asks about a changed one. Its write has what [`take_allowance`] gives now.
#[cfg(not(target_arch = "wasm32"))]
fn compare_overtaken(app: &mut VectorcraftApp, uid: u64, save: Overtaken<'_>) -> Result<Value, String> {
    let Overtaken { plan, params, retry, path, flow, later } = save;
    if !flow {
        let start = Start {
            mode: plan.mode,
            params,
            ask_options: false,
            target: SaveTarget::InPlace,
            retry,
            name: plan.name.clone(),
            directory: plan.folder.clone().map(PathBuf::from),
            retrying: false,
            later: later.then_some(uid),
        };
        return start_flow(app, plan, start);
    }
    let allowance = take_allowance(app);
    if let Some(done) = app.saves.done.get_mut(&uid) {
        done.retry = retry;
        done.allowance = allowance;
    }
    let started = crate::export_progress::now(app);
    let write = SaveStep::Write { key: save_key(uid), path: path.clone(), target: SaveTarget::InPlace, file_type: None };
    let step = compare_again(app, uid, write, started);
    crate::autosave::compares_again(app, uid);
    after_start(app, uid, step, (path, started), later)
}

/// Goes on with document `uid`'s save from `step`, which the comparison of its file at `path` gave as it started at
/// `started`. A [`pump`] goes on with it once the comparison's thread answers, and for an answer that is there already
/// with `later` ([`Overtaken::later`]) → `{pending: "checkingFile"}`.
#[cfg(not(target_arch = "wasm32"))]
fn after_start(app: &mut VectorcraftApp, uid: u64, step: SaveStep<SaveKey>, (path, started): (PathBuf, f64), later: bool) -> Result<Value, String> {
    if !matches!(step, SaveStep::Picking) {
        if !later {
            return run_step(app, uid, step);
        }
        app.saves.ready.insert(uid, step);
    }
    app.saves.checking(uid, path, started);
    Ok(json!({ "pending": "checkingFile" }))
}

/// [`compare_overtaken`] for a save whose write has ended: its writer found another version than the save compared and
/// left that one there. The write after the new comparison may replace the files that `allowance` names, and those in
/// `written`, which this one wrote before it stopped, while they are unchanged. `reverts` is the document's count as the
/// save started. `scope` and `automated` are those of the request it is for. An error when nothing can go on with the
/// save: the document was closed or reverted, or another save of it is in progress.
#[cfg(not(target_arch = "wasm32"))]
fn go_on_overtaken(
    app: &mut VectorcraftApp,
    uid: u64,
    save: Overtaken<'_>,
    (mut allowance, written): (Allowance, Vec<(String, Version)>),
    reverts: u64,
    (scope, automated): (ScopeHandle, bool),
) -> Result<Value, String> {
    let changed = || EngineError::ChangedOnDisk.to_string();
    let now = app.session.documents().iter().find(|d| d.uid == uid).map(|d| d.reverts).ok_or_else(changed)?;
    if now != reverts {
        return Err(REVERTED.into());
    }
    allowance.files.retain(|file| !written.iter().any(|(path, _)| path == file));
    // The request that is answered now may be another one than the save's.
    let answering = std::mem::take(&mut app.ui.answering_control);
    let outer = take_allowance(app);
    give_allowance(app, allowance);
    allow_written(app, written);
    // The save was asked for before the work that waits in the queue.
    let compare = |app: &mut VectorcraftApp| background::ahead(app, |app| compare_overtaken(app, uid, save));
    let r = scope.run(|| file_asks::as_automated(app, automated, compare));
    give_allowance(app, outer);
    app.ui.answering_control = answering;
    r.map_err(|_| changed())
}

#[cfg(not(target_arch = "wasm32"))]
/// Runs `step` of the document `uid`'s save; a failure frees the flow and tells the caller.
fn run_step(app: &mut VectorcraftApp, uid: u64, step: SaveStep<SaveKey>) -> Result<Value, String> {
    let r = proceed(app, step);
    settle(app, uid, r)
}

#[cfg(not(target_arch = "wasm32"))]
/// The result `r` of a step of document `uid`'s save; a failure frees the flow and tells the caller.
fn settle(app: &mut VectorcraftApp, uid: u64, r: Result<Value, String>) -> Result<Value, String> {
    if r.is_err() {
        app.saves.release(uid);
        terminate(app, uid, r.clone());
    }
    r
}

#[cfg(not(target_arch = "wasm32"))]
/// The changed-on-disk question about document `key`'s file at `path`.
fn ask_changed_on_disk(app: &mut VectorcraftApp, key: u64, path: &Path) -> Result<Value, String> {
    let name = fileio::file_name(&path.to_string_lossy());
    let prompt = StandardPrompt::changed_on_disk(name).instance(("changed-on-disk", key));
    let id = app.dialogs().ok_or("no window to ask in")?.with(|host| host.open(prompt));
    if let Some(done) = app.saves.done.get_mut(&key) {
        done.question = Some(id);
        done.asked_about = Some((path.to_path_buf(), OwnVersion::at(path)));
    }
    Ok(json!({ "pending": CHANGED_ON_DISK }))
}

#[cfg(not(target_arch = "wasm32"))]
fn proceed(app: &mut VectorcraftApp, step: SaveStep<SaveKey>) -> Result<Value, String> {
    match step {
        SaveStep::Picking => Ok(json!({ "pending": "fileDialog" })),
        // The flow has compared the file with the bytes the app last read or wrote (a file whose
        // stamp alone changed, as when a cloud-sync folder puts the same bytes back as a new file,
        // is written over without asking, #10734): its bytes changed.
        SaveStep::AskChangedOnDisk { key, path } => ask_changed_on_disk(app, document_uid(&key), &path),
        SaveStep::Write { key, path, target, file_type } => {
            let uid = document_uid(&key);
            let allowance = app.saves.done.get_mut(&uid).map(|done| std::mem::take(&mut done.allowance)).unwrap_or_default();
            let outer = take_allowance(app);
            give_allowance(app, allowance);
            let r = write_step(app, uid, &path.to_string_lossy(), target, file_type);
            give_allowance(app, outer);
            r
        }
        SaveStep::Cancelled { key } => {
            let key = document_uid(&key);
            crate::autosave::flow_ended(app, key);
            terminate(app, key, Err("cancelled".into()));
            Err("cancelled".into())
        }
        SaveStep::Busy => Err(SAVE_IN_PROGRESS.english.into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The flow's `Write` step for document `uid`: its own file written as it is, or a picked path
/// made into the file the picked type names, asking before it replaces a file the panel did not
/// ask about.
fn write_step(app: &mut VectorcraftApp, uid: u64, path: &str, target: SaveTarget, file_type: Option<usize>) -> Result<Value, String> {
    let front = app.session.active().map(|d| d.uid).filter(|front| *front != uid);
    to_front(app, uid)?;
    not_reverted(app, app.saves.done.get(&uid).ok_or(file_asks::closed())?.reverts)?;
    let (mode, params, ask, suggested, retrying, retry, picked_ext, compared) = {
        let done = app.saves.done.get_mut(&uid).ok_or(file_asks::closed())?;
        // `None` without a picked type: the typed or suggested extension decides (Windows reports no type).
        let picked_ext = file_type.and_then(|i| done.filters.get(i)).and_then(|f| f.extensions.first().cloned());
        // A save that a request asked for or let go on opens no picker when its location refuses it: a background write
        // ends after the request.
        let by_control = done.asked.1 || done.answered_by_control;
        let retry = done.retry.take().filter(|_| !by_control);
        let compared = done
            .document
            .path
            .as_deref()
            .filter(|own| *own == Path::new(path))
            .map(|own| ComparedFile { path: own.to_path_buf(), version: done.compared.clone() });
        (done.mode, done.params.clone(), done.ask_options, done.suggested.clone(), done.retrying, retry, picked_ext, compared)
    };
    // The comparison or the save panel has asked about the file at `path` itself.
    app.saves.free_names.run(|| fileio::settle_new(path));
    let own = target == SaveTarget::InPlace && app.session.active().is_some_and(|st| st.path.as_deref() == Some(path));
    if own {
        // The write asks about a change to the file made after its comparison started.
        if let Some(stamp) = compared.as_ref().and_then(|file| file.version.stamp)
            && let Some((_, version)) = app.saves.finished_before.iter_mut().find(|(finished, _)| finished == path)
        {
            *version = Some(stamp);
        }
        // The document's own file, whatever a save panel answered with this name before.
        fileio::settle_new(path);
        let view = params["options"]["viewAfterSaving"] == true;
        let r = plan(app, mode, &params).and_then(|plan| write_plan(app, plan, params, retry, false, compared));
        // A Save As over the file whose write found another version goes on here.
        if view && let Ok(r) = &r {
            view_written(app, r);
        }
        // The document the user went to while the file was compared stays in front, unless the save asks something.
        if r.as_ref().is_ok_and(|r| r.get("pending").is_none_or(|p| p == "checkingFile"))
            && let Some(index) = front.and_then(|front| app.session.documents().iter().position(|d| d.uid == front))
        {
            app.session.set_active(index);
        }
        return r;
    }
    let first = plan_acknowledged(app, mode, &params)?;
    let answered = path.to_string();
    let path = with_picked_type(&answered, &suggested, picked_ext.as_deref(), first.format, mode);
    let unasked = app.saves.flows.get(&uid).is_some_and(SaveFlow::write_unasked);
    // The flow ends here: the questions and options dialogs that follow run on the path alone.
    app.saves.release(uid);
    if portal_renamed(&answered, &path) {
        let name = confirm_portal_name(app, &answered, &path);
        let folder = Path::new(&answered).parent().map(Path::to_path_buf);
        // The picker opens again before the document's work that waited for this save.
        return background::ahead(app, |app| ask_again(app, mode, &params, ask, target, retrying, (name, folder)));
    }
    // Asked before the question whether to replace the file, whose OK could not save there.
    let mut picked = first;
    picked.format = fileio::format_for_name(&path).unwrap_or(picked.format);
    picked.path = Some(path.clone());
    if let Some(r) = ask_for_another_name(app, mode, &picked, &params, ask) {
        return r;
    }
    let source = app.session.active().map(|d| (d.uid, d.reverts)).ok_or("no document")?;
    let write = move |app: &mut VectorcraftApp, path: String| {
        // A control request can make another document active, or close or revert this one, while the question is open.
        file_asks::return_to(app, source).map_err(|why| tl!(&why).to_string())?;
        let r = finish_picked(app, mode, &params, ask, (&path, compared), retrying, false)?;
        // The write of the picked file is not the flow's, which ended above, but the work in the queue waited for it too.
        if r["queued"] == true {
            app.background.goes_first();
        }
        Ok(r)
    };
    file_asks::as_picked(app, unasked, |app| replaces_unasked(app, &answered, &path, false, write))
}

/// Makes document `uid` the active one; an error when it is closed.
#[cfg(not(target_arch = "wasm32"))]
fn to_front(app: &mut VectorcraftApp, uid: u64) -> Result<(), String> {
    let index = app.session.documents().iter().position(|d| d.uid == uid).ok_or(file_asks::closed())?;
    if app.session.active_index() != Some(index) {
        app.run("document.activate", json!({ "index": index }))?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// The save panel again for the active document's save (`mode`, `params`), in the folder the last
/// answer was in and suggesting `name` in the format its extension names, as a new flow with the
/// same options question (`ask_options`) and `target`. A read-only retry (`retrying`) that changes
/// format drops the options it carries and asks for the new format's, as [`finish_picked`] does.
fn ask_again(
    app: &mut VectorcraftApp,
    mode: SaveMode,
    params: &Value,
    mut ask_options: bool,
    target: SaveTarget,
    retrying: bool,
    (name, directory): (String, Option<PathBuf>),
) -> Result<Value, String> {
    let original = plan_acknowledged(app, mode, params)?.format.id;
    let mut q = if params.is_object() { params.clone() } else { json!({}) };
    if let Some(f) = fileio::format_for_name(&name) {
        if retrying && f.id != original {
            if let Some(o) = q.as_object_mut() {
                o.remove("options");
            }
            ask_options = true;
        }
        q["format"] = json!(f.id);
    }
    let first = plan_acknowledged(app, mode, &q)?;
    start_flow(app, &first, Start { mode, params: &q, ask_options, target, retry: None, name, directory, retrying, later: None })
}

#[cfg(not(target_arch = "wasm32"))]
/// What [`start_flow`] needs besides the plan.
struct Start<'a> {
    mode: SaveMode,
    params: &'a Value,
    ask_options: bool,
    target: SaveTarget,
    retry: Option<super::read_only_save::Retry>,
    name: String,
    directory: Option<PathBuf>,
    retrying: bool,
    /// The document of a save whose write has ended ([`Overtaken::later`]); `None` for the one in front.
    later: Option<u64>,
}

#[cfg(not(target_arch = "wasm32"))]
/// Whether file-access `scope` may read the file at `path`.
fn may_read(scope: ScopeHandle, path: &Path) -> bool {
    scope.run(|| vectorcraft_engine::file_access::check_read(&path.to_string_lossy()).is_ok())
}

#[cfg(not(target_arch = "wasm32"))]
/// How the flow compares the document's file at `path` (none: a new document): when the save's
/// file-access scope may not read it, by its stamp alone, so the changed-on-disk check asks about any
/// change without reading the file.
fn compare_for(path: Option<&str>) -> Compare {
    match path {
        Some(p) if !may_read(ScopeHandle::capture(), Path::new(p)) => Compare::StampOnly,
        _ => Compare::Bytes,
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Starts a save of the active document, or of the one in [`Start::later`], on its flow: the picker, or the
/// changed-on-disk check of its own file, then the write.
fn start_flow(app: &mut VectorcraftApp, first: &SavePlan, s: Start<'_>) -> Result<Value, String> {
    // Its folder may not answer: the file is not compared first.
    if s.target == SaveTarget::InPlace
        && let Some(path) = first.path.as_deref()
    {
        refuse_unended(app, false, path)?;
    }
    let st = s.later.map_or_else(|| app.session.active(), |uid| app.session.documents().iter().find(|d| d.uid == uid)).ok_or("no document")?;
    let (uid, reverts) = (st.uid, st.reverts);
    let template = s.mode == SaveMode::Template;
    let id = first.format.id;
    // A Save whose plan names no file asks where to save, as Save As does: a converted or recovered
    // document, or one saved in another format, keeps the file it was read from (#11305).
    let target = if s.target == SaveTarget::InPlace && first.path.is_none() { SaveTarget::As } else { s.target };
    let document = SaveDocument {
        key: save_key(uid),
        name: s.name.clone(),
        path: st.path.clone().map(PathBuf::from),
        extension: first.format.extensions.first().map_or_else(String::new, |e| (*e).to_string()),
        filters: file_asks::filters(&if template { fileio::template_filters(id) } else { fileio::save_filters(id) }),
        purpose: if template { "template" } else { "document" }.into(),
        saved: None,
        directory: s.directory,
    };
    // A scope that may not read the file gets no comparison of its bytes.
    let compare = compare_for(st.path.as_deref());
    let filters = document.filters.clone();
    // A save of the document's own file in place compares it first; while it does, the flow's step is Picking.
    let compares = target == SaveTarget::InPlace && document.path.as_deref().is_some_and(|p| !is_mail_temp_copy(p));
    let own = document.path.clone();
    let kept = document.clone();
    // Taken before the comparison starts: a file changed meanwhile is not remembered as declined.
    let compared = own.as_deref().filter(|_| compares).map(OwnVersion::at).unwrap_or_default();
    let ui = app.ui_ctx.clone();
    // A save the user asks for takes over an automatic save of the document still comparing its file.
    crate::autosave::hand_over(app, uid);
    // A save of the document that waits in the queue starts before this one.
    let mut step = if app.background.queued_for(uid) {
        SaveStep::Busy
    } else {
        app.saves.start(app.host.files(), document.clone(), (target, compare), ui.clone())
    };
    // A save that goes on after its write has ended does not wait for another one.
    if matches!(step, SaveStep::Busy) && s.later.is_none() && app.background.busy_with(uid) {
        // The document's last save is still written: this one starts after it, from the document as it is then.
        if background::queues(app, Waits::Document) {
            let Start { mode, params, ask_options, target, retry, name, retrying, .. } = s;
            let (params, directory) = (params.clone(), document.directory);
            let label = format!("Saving {}", own.as_deref().map_or_else(|| name.clone(), |path| fileio::file_name(&path.to_string_lossy())));
            let key = format!("{mode:?} {target:?} {reverts} {params}");
            return background::queue_once(app, Waits::Document, background::Kind::Save, label, key, move |app| {
                let r = not_reverted(app, reverts).and_then(|()| plan_acknowledged(app, mode, &params)).and_then(|first| {
                    let start = Start { mode, params: &params, ask_options, target, retry, name, directory, retrying, later: None };
                    start_flow(app, &first, start)
                });
                left_queue(app, uid, &r);
                r
            });
        }
        step = app.saves.start(app.host.files(), document, (target, compare), ui);
    }
    if matches!(step, SaveStep::Busy) {
        return Err(SAVE_IN_PROGRESS.english.into());
    }
    #[cfg(test)]
    if compares {
        step = app.saves.hold_answer(uid, step);
    }
    let then = app.saves.done.remove(&uid).and_then(|d| d.then);
    let done = SaveDone {
        mode: s.mode,
        params: s.params.clone(),
        reverts,
        ask_options: s.ask_options,
        suggested: s.name,
        filters,
        retrying: s.retrying,
        retry: s.retry,
        question: None,
        document: kept,
        compared,
        asked_about: None,
        asked: (ScopeHandle::capture(), app.automation_asked()),
        after_reply: app.automation_asked() && !app.file_asks.automated() && app.dialog_work.after_reply(),
        answered_by_control: false,
        allowance: take_allowance(app),
        then,
    };
    app.saves.done.insert(uid, done);
    if compares && let Some(path) = own {
        let started = crate::export_progress::now(app);
        return after_start(app, uid, step, (path, started), s.later.is_some());
    }
    run_step(app, uid, step)
}

/// The status once a save running in the background was canceled.
pub const SAVE_CANCELED: &str = "Save canceled";

/// The error of a save that names no file to write, outside the web.
pub(crate) const NO_FILE_TO_SAVE: &str = "no file to save to: choose one with Save As";

/// File › Cancel Save (the progress window's Cancel): every save running in the background stops
/// before it replaces its file, and those that wait for it or still compare their file meanwhile do
/// not start. The file stays as it was, and the document keeps its file, format and modified state →
/// `{cancelled: n}`. A save whose file was already written is reported as saved.
pub fn cancel_saves(app: &mut VectorcraftApp) -> Value {
    let queued = app.background.drop_queued(background::Kind::Save);
    let n = app.background.cancel_saves() + queued.len();
    #[cfg(not(target_arch = "wasm32"))]
    let comparing: Vec<u64> = if n > 0 { app.saves.checks.keys().copied().collect() } else { Vec::new() };
    #[cfg(not(target_arch = "wasm32"))]
    let n = n + comparing.len();
    #[cfg(not(target_arch = "wasm32"))]
    for uid in comparing {
        cancel_unasked(app, uid);
    }
    // A flow whose write was queued has no job left to end it.
    #[cfg(not(target_arch = "wasm32"))]
    for uid in queued {
        unfollow(app, uid);
        if writes(app, uid) && !app.background.runs_flow(uid) {
            let _ = settle(app, uid, Err("cancelled".into()));
        }
    }
    if n > 0 {
        app.status(SAVE_CANCELED);
        app.background.save_cancel_line = Some(app.ui.status_sets);
    }
    json!({ "cancelled": n })
}

/// Does the status bar still show Cancel Save's line, or the line a save it reached set after it?
/// A line set since by another command or another job stays.
fn cancel_line_shown(app: &VectorcraftApp) -> bool {
    app.background.save_cancel_line == Some(app.ui.status_sets)
}

/// The progress window's Continue in Background for saves: they go on, shown in the status bar
/// only → `{hidden: n}`.
pub fn hide_saves(app: &mut VectorcraftApp) -> Value {
    json!({ "hidden": app.background.hide_saves() })
}

/// A save or an export that didn't write `path`: say so in a dialog that names the file and the
/// reason and stays until it is closed, as an editor does (#1685). The status bar's line, which
/// the caller's error becomes, is replaced by the next message, and a document that wasn't saved
/// must not look saved: it stays modified, and what was at `path` is as it was. Not for a request
/// an agent sent and waits on: the error is its reply. Nor for a file that [`write_asking`] asks about.
pub(crate) fn report_write_error(app: &mut VectorcraftApp, export: bool, path: &str, e: &str) {
    report_write_error_over(app, None, export, path, e);
}

/// [`report_write_error`] over the open dialog `over` when there is one, at once: the dialog the write was asked from
/// shows again when the message closes.
fn report_write_error_over(app: &mut VectorcraftApp, over: Option<DialogId>, export: bool, path: &str, e: &str) {
    if app.reply_tells() || fileio::asks_about_taken() {
        return;
    }
    let name = fileio::file_name(path);
    let message = if export { tl!("Can't export “{name}”.") } else { tl!("Can't save “{name}”.") };
    let (message, detail) = (crate::i18n::fmt(message, &[("name", &name)]), crate::i18n::message(crate::i18n::current(), e));
    let over = over.filter(|parent| app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.stack().contains(*parent))));
    match over {
        Some(parent) => dialogs::confirm::tell_over(app, parent, &message, &detail),
        None => dialogs::confirm::tell(app, &message, &detail),
    }
}

/// Refuses to write `path` while a canceled save or export, which the app gave up on, can still replace that file
/// ([`fileio::is_unended`]), and says so ([`report_write_error`]). An automatic save says it in the status bar alone.
pub(crate) fn refuse_unended(app: &mut VectorcraftApp, export: bool, path: &str) -> Result<(), String> {
    if !fileio::is_unended(path) {
        return Ok(());
    }
    if export || !crate::autosave::starts(app) {
        report_write_error(app, export, path, fileio::UNENDED_WRITE);
    }
    Err(fileio::UNENDED_WRITE.into())
}

/// Checks each file in order and returns the first refusal.
pub(super) fn refuse_unended_files(app: &mut VectorcraftApp, export: bool, files: &[String]) -> Result<(), String> {
    files.iter().try_for_each(|path| refuse_unended(app, export, path))
}

/// [`write_to`], a failure reported ([`report_write_error`]).
pub(crate) fn write_reporting(app: &mut VectorcraftApp, path: &str, bytes: &[u8]) -> Result<(), String> {
    let r = write_to(&mut app.services, path, bytes);
    if let Err(e) = &r {
        report_write_error(app, false, path, e);
    }
    r
}

/// Web: download `bytes` under `path`'s file name; desktop: write them to `path`.
pub(crate) fn write_to(services: &mut Services, path: &str, bytes: &[u8]) -> Result<(), String> {
    if let Some(dl) = services.download.as_mut() {
        return dl(&fileio::file_name(path), bytes);
    }
    services.write.as_mut().ok_or("no file writer")?(path, bytes)?;
    // Written: the next save there replaces the file ([`fileio::expect_new`]).
    fileio::settle_new(path);
    Ok(())
}

/// [`write_to`] for a file that holds something else than the drawing: a set of shortcuts or actions, a
/// library, a report. It does not replace the file of an open document ([`fileio::check_data_file`]).
pub(crate) fn write_data_to(app: &mut VectorcraftApp, path: &str, bytes: &[u8]) -> Result<(), String> {
    if !is_web(app) {
        fileio::check_data_file(&app.session, path)?;
    }
    write_to(&mut app.services, path, bytes)
}

/// Runs `write` to write the file `path`, then `then` with what it returned. When the writer finds that
/// another program has put a file at a name that was free ([`fileio::expect_new`]), that file is kept, and
/// a question asks before replacing it: `write` runs again on its OK (the reply is `{pending: "replaceFile"}`).
pub(crate) fn write_asking<T>(
    app: &mut VectorcraftApp,
    path: String,
    write: impl FnMut(&mut VectorcraftApp, &str) -> Result<T, String> + 'static,
    then: impl FnOnce(&mut VectorcraftApp, String, T) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    write_asking_for_source(app, path, None, write, then)
}

/// Like [`write_asking`], with a loss check against the original drawing's source before asking and again on OK.
/// A link to the document's own file under a name of another format is refused before anything is written.
pub(crate) fn write_asking_for_source<T>(
    app: &mut VectorcraftApp,
    path: String,
    source: Option<fileio::LossySource>,
    mut write: impl FnMut(&mut VectorcraftApp, &str) -> Result<T, String> + 'static,
    then: impl FnOnce(&mut VectorcraftApp, String, T) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    if let Some(source) = source.as_ref().filter(|_| !is_web(app)) {
        source.check_drawing(&path)?;
    }
    // Without a window there is nobody to ask, and the error says that another program made the file.
    let (written, taken) = if app.dialogs().is_some() { fileio::asking_if_taken(|| write(app, &path)) } else { (write(app, &path), false) };
    if taken && written.is_err() {
        check_source_overwrite(source.as_ref(), &path)?;
        let late = path.clone();
        return Ok(file_asks::ask_replace(app, &late, &late, move |app| {
            fileio::settle_new(&path);
            check_source_overwrite(source.as_ref(), &path)?;
            let written = write(app, &path)?;
            then(app, path, written)
        }));
    }
    then(app, path, written?)
}

/// Refuses to overwrite the source file when reading it left content out, and a link to the
/// document's own file under a name of another format.
pub(crate) fn check_source_overwrite(source: Option<&fileio::LossySource>, path: &str) -> Result<(), String> {
    let Some(source) = source else { return Ok(()) };
    if let Some(losses) = fileio::source_overwrite_losses(source, path) {
        return Err(lossy_overwrite_error(path, losses));
    }
    source.check_drawing(path)
}

/// Explains what overwriting the source file would permanently lose.
pub(crate) fn lossy_overwrite_error(path: &str, losses: &[String]) -> String {
    let what = fileio::losses_summary(losses);
    format!(
        "{path} is the file this document was read from, and reading it left things out ({what}): writing over it would lose them for good. Write another file instead"
    )
}

/// The web saves by downloading: no save panel, no folders.
pub(crate) fn is_web(app: &VectorcraftApp) -> bool {
    app.services.download.is_some()
}

/// Write `bytes` to `path`, else to a file picked in a save panel that suggests `name` next to the
/// document and shows its file type, [`file_types`] (the web downloads them as `name`); `then`
/// gets where they went. While the panel is open the reply is `{pending: "fileDialog"}`.
pub(crate) fn write_named(
    app: &mut VectorcraftApp,
    path: Option<String>,
    name: &str,
    bytes: Vec<u8>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    write_named_as(app, path, name, file_types(&fileio::extension(name)), bytes, then)
}

/// [`write_named`] with an explicit picker lifetime and error parent.
pub(crate) fn write_named_for(
    app: &mut VectorcraftApp,
    context: WriteContext,
    path: Option<String>,
    name: &str,
    bytes: Vec<u8>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    write_named_in(app, context, path, name, file_types(&fileio::extension(name)), bytes, then)
}

/// [`write_named`] asked from the open dialog `parent`: a failed write is told over it.
pub(crate) fn write_named_over(
    app: &mut VectorcraftApp,
    parent: DialogId,
    path: Option<String>,
    name: &str,
    bytes: Vec<u8>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    write_named_in(app, WriteContext { owner: Owner::MadeFile, over: Some(parent) }, path, name, file_types(&fileio::extension(name)), bytes, then)
}

/// [`write_named`] with a save panel that shows `filters`, for a file whose extension names no one
/// type (`.json` holds shortcut sets as well as preferences).
pub(crate) fn write_named_as(
    app: &mut VectorcraftApp,
    path: Option<String>,
    name: &str,
    filters: Vec<FileFilter>,
    bytes: Vec<u8>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    write_named_in(app, WriteContext { owner: Owner::MadeFile, over: None }, path, name, filters, bytes, then)
}

/// The picker lifetime and the dialog over which a failed write is reported.
pub(crate) struct WriteContext {
    pub(crate) owner: Owner,
    pub(crate) over: Option<DialogId>,
}

/// Write with the caller's file types and picker lifetime, reporting write errors over `over`.
pub(crate) fn write_named_in(
    app: &mut VectorcraftApp,
    context: WriteContext,
    path: Option<String>,
    name: &str,
    filters: Vec<FileFilter>,
    bytes: Vec<u8>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let WriteContext { owner, over } = context;
    let ext = fileio::extension(name);
    let (_, folder) = suggested(app, "");
    ask_path(app, owner, path, name.to_string(), folder, filters, PickedName::with_extension(ext, false), move |app, path| {
        let write = move |app: &mut VectorcraftApp, path: &str| {
            write_data_to(app, path, &bytes).inspect_err(|e| report_write_error_over(app, over, false, path, e))
        };
        write_asking(app, path, write, move |app, path, ()| then(app, path))
    })
}

/// Where a file goes when no path was given: the suggested name on the web (a download), else the
/// save panel's choice with the suggested name's extension, [`with_written_extension`]: a name
/// typed with the extension of a format `keeps` takes stays as typed too. `then` gets the path:
/// at once for a given one, else once the panel is answered (the reply is then `{pending:
/// "fileDialog"}`; a cancelled panel runs nothing).
#[allow(clippy::too_many_arguments)]
fn ask_path(
    app: &mut VectorcraftApp,
    owner: Owner,
    path: Option<String>,
    name: String,
    folder: Option<String>,
    filters: Vec<FileFilter>,
    made: PickedName<impl Fn(&Format) -> bool + 'static>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    if let Some(p) = path {
        return then(app, p);
    }
    if is_web(app) {
        return then(app, with_written_extension(&name, &made.ext, &made.keeps));
    }
    let mut request = PickRequest::save("export").file_name(name);
    request.filters = filters;
    if let Some(folder) = folder {
        request = request.directory(folder);
    }
    Ok(ask_save_path(app, request, owner, made, |path| Ok(path.to_string_lossy().into_owned()), None::<fn(&mut VectorcraftApp, &str)>, then))
}

/// How [`ask_save_path`] makes the file's path from the name picked, and what a refusal of that file calls the work.
pub(crate) struct PickedName<K> {
    /// The extension that the file gets ([`with_written_extension`]).
    pub(crate) ext: String,
    /// The formats whose extension stays as it was typed.
    pub(crate) keeps: K,
    /// Whether the work is an export, and no save ([`refuse_unended`]).
    pub(crate) export: bool,
}

impl PickedName<fn(&Format) -> bool> {
    /// A file that always gets the extension `ext`.
    pub(crate) fn with_extension(ext: impl Into<String>, export: bool) -> Self {
        Self { ext: ext.into(), keeps: |_| false, export }
    }
}

/// Asks for a save path, settles its extension and confirms replacement if the settled path exists.
/// `on_failure` sees picker, path-name and continuation errors before they go to the status bar, and the refusal of a
/// file that a save or export given up on can still replace ([`refuse_unended`]).
/// With [`Owner::Document`], `then` runs on the document that was active when asked, also when another
/// one was made active while the replace question was open; when that document was closed or reverted
/// meanwhile, `then` does not run.
pub(crate) fn ask_save_path(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    PickedName { ext, keeps, export }: PickedName<impl Fn(&Format) -> bool + 'static>,
    path_name: impl Fn(&Path) -> Result<String, String> + 'static,
    on_failure: Option<impl FnOnce(&mut VectorcraftApp, &str) + 'static>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Value {
    let report_picker_failure = on_failure.is_some();
    let pick_request = request.clone();
    let source = app.session.active().filter(|_| owner == Owner::Document).map(|d| (d.uid, d.reverts));
    let on_pick = move |app: &mut VectorcraftApp, picked| {
        let picked = match picked {
            Picked::Saved { path, .. } => path_name(&path),
            Picked::Failed(error) => Err(error),
            _ => return Err("cancelled".into()),
        };
        let picked = match picked {
            Ok(picked) => picked,
            Err(error) => {
                if let Some(on_failure) = on_failure {
                    on_failure(app, &error);
                }
                return Err(error);
            }
        };
        let path = with_written_extension(&picked, &ext, &keeps);
        if let Some((name, folder)) = portal_ask_again(app, &picked, &path) {
            let mut request = request.file_name(name);
            request.directory = folder;
            return Ok(ask_save_path(app, request, owner, PickedName { ext, keeps, export }, path_name, on_failure, then));
        }
        if let Err(error) = refuse_unended(app, export, &path) {
            if let Some(on_failure) = on_failure {
                on_failure(app, &error);
            }
            return Err(error);
        }
        replaces_unasked(app, &picked, &path, export, move |app, path| {
            // A control request can make another document active, or close this one, while the question is open.
            if let Some(why) = source.and_then(|source| file_asks::return_to(app, source).err()) {
                // The requester gets the English text and translates it where it draws it.
                if let Some(on_failure) = on_failure {
                    on_failure(app, &why);
                }
                return Err(tl!(&why).into());
            }
            let result = then(app, path);
            if let Err(error) = &result
                && let Some(on_failure) = on_failure
            {
                on_failure(app, error);
            }
            result
        })
    };
    if report_picker_failure {
        file_asks::ask_with_picker_failures(app, pick_request, owner, on_pick)
    } else {
        file_asks::ask(app, pick_request, owner, on_pick)
    }
}

/// Whether the save panel's answer `picked` was made into another name, `path`, in a folder of the
/// document portal ([`fileio::in_document_portal`]).
fn portal_renamed(picked: &str, path: &str) -> bool {
    path != picked && fileio::in_document_portal(picked)
}

/// The file name of `path`, for the save panel to ask with again in place of the answer `picked`;
/// the status bar says why the panel opens again.
fn confirm_portal_name(app: &mut VectorcraftApp, picked: &str, path: &str) -> String {
    let name = fileio::file_name(path);
    app.status(format!("The file chooser can only save “{}”: confirm “{name}” to save it", fileio::file_name(picked)));
    name
}

/// When `path`, the file the save panel's answer `picked` was made into, is another name in a
/// folder of the document portal ([`portal_renamed`]): the name for the save panel to ask with
/// again and the folder of the answer, for it to open in. The status bar says why.
pub(crate) fn portal_ask_again(app: &mut VectorcraftApp, picked: &str, path: &str) -> Option<(String, Option<PathBuf>)> {
    if !portal_renamed(picked, path) {
        return None;
    }
    let name = confirm_portal_name(app, picked, path);
    Some((name, std::path::Path::new(picked).parent().map(std::path::Path::to_path_buf)))
}

/// `path` as typed in a save panel for a file with extension `ext`: kept when its extension is
/// `ext` in any letter case, or names the format `ext` names (`photo.jpeg` for a `.jpg` file) or
/// a format `keeps` takes. An extension that names another format (`card.svg` for a `.png` file)
/// is replaced with `ext`, and `.ext` is added to any other path (`v1.2` becomes `v1.2.png`).
fn with_written_extension(path: &str, ext: &str, keeps: impl Fn(&Format) -> bool) -> String {
    let written = fileio::format(ext);
    let keeps = |g: &Format| written.is_some_and(|w| w.id == g.id) || keeps(g);
    if !ext.is_empty() && !fileio::extension(path).eq_ignore_ascii_case(ext) && fileio::format_for_name(path).is_some_and(|g| !keeps(g)) {
        return std::path::Path::new(path).with_extension(ext).to_string_lossy().into_owned();
    }
    with_extension(path, ext, keeps)
}

/// `then` on `path`, the file the save panel's answer `picked` was made into. When a file is there
/// that the panel did not ask about, a question asks before replacing it and `then` runs on its OK
/// (the reply is `{pending: "replaceFile"}`): the answer's name was changed (an extension added or
/// replaced), or the file was created after the panel closed ([`file_asks::as_picked`]). A file that a
/// save or export given up on can still replace is refused before it is looked up ([`refuse_unended`], with
/// `export`), and nothing is asked. When no file is there, `path` is written only while that is so
/// ([`fileio::expect_new`]).
pub(crate) fn replaces_unasked(
    app: &mut VectorcraftApp,
    picked: &str,
    path: &str,
    export: bool,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let Some(exists) = app.services.exists.clone().filter(|_| !is_web(app)) else { return then(app, path.to_string()) };
    replaces_found(app, picked, path, export, || exists(path), then)
}

/// [`replaces_unasked`] where `there` looks whether a file is at `path`.
pub(crate) fn replaces_found(
    app: &mut VectorcraftApp,
    picked: &str,
    path: &str,
    export: bool,
    there: impl FnOnce() -> bool,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    // The lookup can take forever in the folder that such a write waits for.
    refuse_unended(app, export, path)?;
    let there = there();
    // The document portal can put an empty file at the name it answers with.
    let portal = fileio::in_document_portal(path);
    if there || portal {
        fileio::settle_new(path);
    } else {
        fileio::expect_new(path);
        app.file_asks.picked_free.push(path.to_string());
    }
    let asked = path == picked && (portal || !app.file_asks.unasked());
    if !there || asked {
        return then(app, path.to_string());
    }
    let path = path.to_string();
    Ok(file_asks::ask_replace(app, &path.clone(), picked, move |app| then(app, path)))
}

/// `path` as typed in a save panel: kept when it ends in `ext` or its extension names a format
/// `keeps` takes, else with `.ext` added.
fn with_extension(path: &str, ext: &str, keeps: impl Fn(&Format) -> bool) -> String {
    let has = fileio::extension(path);
    if ext.is_empty() || has.eq_ignore_ascii_case(ext) || fileio::format_for_name(path).is_some_and(keeps) {
        path.to_string()
    } else {
        format!("{path}.{ext}")
    }
}

/// The active document's file name with extension `ext`, and its folder.
pub(super) fn suggested(app: &VectorcraftApp, ext: &str) -> (String, Option<String>) {
    let st = app.session.active();
    let stem = st.map_or_else(|| "Untitled".into(), |d| d.save_stem());
    let folder = st.and_then(|d| d.path.as_deref()).and_then(|p| std::path::Path::new(p).parent()).map(|p| p.to_string_lossy().to_string());
    (format!("{stem}.{ext}"), folder.filter(|f| !f.is_empty()))
}

/// The save panel's file type, `(label, extensions)`, for the files `write_named` and
/// `target_path` write that are not a document format (`fileio::format` has those).
pub(crate) const FILE_TYPES: &[(&str, &[&str])] = &[
    ("Swatch libraries", &["vcswatches"]),
    ("Swatch libraries", &["gpl"]),
    ("Swatch libraries", &["ase"]),
    ("Graphic Style Libraries", &[vectorcraft_doc::style_libs::STYLES_EXT]),
    ("Libraries", vectorcraft_engine::cmd::library::LIBRARY_EXTS),
    ("Flattener presets", vectorcraft_engine::cmd::flatten::PRESET_EXTS),
    ("PDF presets", vectorcraft_engine::cmd::pdfcmds::PRESET_EXTS),
    ("Perspective grid presets", vectorcraft_engine::cmd::perspgrid::PRESET_EXTS),
    ("Print presets", vectorcraft_engine::cmd::printpresets::PRESET_EXTS),
    ("Tracing presets", vectorcraft_engine::cmd::TRACE_PRESET_EXTS),
    ("Action sets", &[crate::panels::actions::ACTIONS_EXT]),
    ("Export presets", fileio::SCREEN_EXPORT_PRESET_EXTS),
    ("Composite fonts", vectorcraft_engine::cmd::compositefonts::EXTS),
    ("Mojikumi Set", vectorcraft_engine::cmd::mojikumi_sets::EXTS),
    ("CSS", &["css"]),
    ("PostScript", &["ps"]),
    ("Preferences", &["json"]),
];

/// The file type a save panel shows for a file with extension `ext`: its format's, else its
/// [`FILE_TYPES`] row; none for any other extension.
fn file_types(ext: &str) -> Vec<FileFilter> {
    if let Some(f) = fileio::format(ext) {
        return file_asks::filters(&[(f.label, f.extensions)]);
    }
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let row = FILE_TYPES.iter().find(|(_, exts)| exts.contains(&ext.as_str())).copied();
    file_asks::filters(&row.into_iter().collect::<Vec<_>>())
}

/// `then` on `path`, else on one picked in a save panel (the web: the suggested name) for the
/// active document with extension `ext`, filtered to its file type when it has one
/// ([`file_types`]). A name typed with another format's extension gets `ext` instead
/// ([`with_written_extension`]). While the panel is open the reply is `{pending: "fileDialog"}`.
/// `then` runs with that document active, for example to ask what replacing its own file loses, and
/// does not run once it was closed or reverted ([`Owner::Document`]).
pub(crate) fn target_path(
    app: &mut VectorcraftApp,
    path: Option<String>,
    ext: &str,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    target_path_keeping(app, path, ext, |_| false, then)
}

/// [`target_path`] for a file whose bytes are made already ([`Owner::MadeFile`]): `then` does not
/// read the active document, which can be another one after the replace question.
pub(crate) fn made_file_path(
    app: &mut VectorcraftApp,
    ext: &str,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let (name, folder) = suggested(app, ext);
    ask_path(app, Owner::MadeFile, None, name, folder, file_types(ext), PickedName::with_extension(ext, true), then)
}

/// [`target_path`] for an export in format `f` (Export As's OK and [`export`]): a name typed with
/// `.svgz` for an SVG stays as typed, and [`export`] writes it compressed. Export As can
/// suggest the one artboard's name as a suffix; a path supplied or edited by the user is kept.
pub(crate) fn export_path(
    app: &mut VectorcraftApp,
    path: Option<String>,
    f: &Format,
    suggested_artboard: Option<usize>,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let id = f.id;
    let ext = f.extensions.first().copied().unwrap_or_default();
    let (mut name, folder) = suggested(app, ext);
    if let Some(i) = suggested_artboard
        && let Some(source) = app.session.active()
        && source.doc.artboards.get(i).is_some()
        && let Some(board) = fileio::artboard_file_names(&source.doc, &[i]).into_iter().next()
    {
        let stem = format!("{}-{board}", fileio::file_stem(&name));
        // The embedded web host truncates whole file names. Leave room for the extension.
        let suffix = format!(".{ext}");
        let stem: String = stem.chars().take(HOST_FILE_NAME_LIMIT.saturating_sub(suffix.chars().count())).collect();
        name = format!("{stem}{suffix}");
    }
    let made = PickedName { ext: ext.to_string(), keeps: move |g: &Format| id == "svg" && g.id == "svgz", export: true };
    ask_path(app, Owner::Document, path, name, folder, file_types(ext), made, then)
}

/// [`target_path`], keeping a typed extension of a format `keeps` takes.
pub(super) fn target_path_keeping(
    app: &mut VectorcraftApp,
    path: Option<String>,
    ext: &str,
    keeps: impl Fn(&Format) -> bool + 'static,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let (name, folder) = suggested(app, ext);
    ask_path(app, Owner::Document, path, name, folder, file_types(ext), PickedName { ext: ext.to_string(), keeps, export: true }, then)
}

/// Keep the active document's saved view current before a save (native files reopen at it), and
/// each document's active artboard ([`remember_active_artboard`]).
pub fn remember_view(app: &mut VectorcraftApp) {
    remember_active_artboard(app);
    let Some(v) = app.view().copied().filter(|v| v.fitted) else { return };
    if let Some(st) = app.session.active_mut() {
        st.view = Some(SavedView { name: String::new(), center: v.center, zoom: v.zoom, rotation: v.rotation });
    }
}

/// Keep every open document's active artboard current (a `.ai` file saved or exported names it as
/// its active one, also in Export All Open Documents): its own view's, an index past the last
/// artboard being the last one as in the Artboards panel; `None` without a view.
pub fn remember_active_artboard(app: &mut VectorcraftApp) {
    let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
    for uid in uids {
        let index = app.view_uids.iter().position(|u| *u == uid).and_then(|k| app.views.get(k)).map(|v| v.artboard);
        if let Some(st) = app.session.document_mut(uid) {
            let last = st.doc.artboards.len().saturating_sub(1);
            st.active_artboard = index.and_then(|i| st.doc.artboards.get(i.min(last))).map(|a| a.id);
        }
    }
}

/// A path typed in a save panel: kept when its extension names one of the panel's file types (a
/// save format, or a template format for Save as Template, `mode`). An extension that names
/// another format (`card.png`, or `card.ait` in Save As) is replaced with `f`'s, and `f`'s is
/// added to any other path (`notes.v2` becomes `notes.v2.vectorcraft`).
fn with_save_extension(path: &str, f: &Format, mode: SaveMode) -> String {
    let formats = if mode == SaveMode::Template { TEMPLATE_FORMATS } else { SAVE_FORMATS };
    if fileio::format_for_name(path).is_some_and(|g| !formats.contains(&g.id)) {
        return std::path::Path::new(path).with_extension(f.extensions[0]).to_string_lossy().into_owned();
    }
    with_extension(path, f.extensions[0], |g| formats.contains(&g.id))
}

/// [`with_save_extension`] for a save panel that reports the file type picked in it (`picked`,
/// that type's extension; the panels of macOS and of the XDG portal on Linux and the BSDs), which then takes `f`'s
/// place. A path that still ends in the extension of the name the panel suggested (`suggested`),
/// in any letter case, gets the picked type's extension instead, unless that extension is one of
/// the picked type's; such a path stays as typed. Without a picked type, or with one the panel did not
/// offer, [`with_save_extension`] with `f`.
fn with_picked_type(path: &str, suggested: &str, picked: Option<&str>, f: &Format, mode: SaveMode) -> String {
    let formats = if mode == SaveMode::Template { TEMPLATE_FORMATS } else { SAVE_FORMATS };
    let Some(g) = picked.and_then(fileio::format).filter(|g| formats.contains(&g.id)) else {
        return with_save_extension(path, f, mode);
    };
    let has = fileio::extension(path);
    if !has.is_empty() && has == fileio::extension(suggested) && !g.extensions.contains(&has.as_str()) {
        return std::path::Path::new(path).with_extension(g.extensions[0]).to_string_lossy().into_owned();
    }
    with_save_extension(path, g, mode)
}

fn plan(app: &VectorcraftApp, mode: SaveMode, p: &Value) -> Result<SavePlan, String> {
    fileio::save_plan(&app.session, mode, p).map_err(|e| e.to_string())
}

/// Validates the loss answer for new requests before planning with the loss provisionally acknowledged.
fn plan_acknowledged(app: &VectorcraftApp, mode: SaveMode, p: &Value) -> Result<SavePlan, String> {
    super::export::check_loss_answer(app, p, mode.command(), true)?;
    plan(app, mode, &acknowledged(p))
}

/// The key of a queued Save ([`background::queue_once`]): its kind, the document's reverts and its params.
#[cfg(not(target_arch = "wasm32"))]
fn save_request(kind: &str, reverts: u64, params: &Value) -> String {
    format!("{kind} {reverts} {params}")
}

/// Queues `save`, a Save of the active document that names no file, behind the document's saves that are
/// still being written: a Save As among them gives the document the file this one then goes to → the
/// reply, or an error when `p` plans no save. `None` when the save can start now; for a control client,
/// and while an action records, the earlier saves are written first. `key` tells the kinds of Save apart
/// ([`background::queue_once`]).
#[cfg(not(target_arch = "wasm32"))]
fn follow_saves(
    app: &mut VectorcraftApp,
    key: &str,
    p: &Value,
    save: impl FnOnce(&mut VectorcraftApp, &Value) -> Result<Value, String> + 'static,
) -> Option<Result<Value, String>> {
    let uid = app.session.active()?.uid;
    if p.get("path").is_some_and(|path| !path.is_null()) || !app.background.saves(uid, true) {
        return None;
    }
    let names_file = match plan_acknowledged(app, SaveMode::Save, p) {
        Ok(first) => first.path.is_some(),
        Err(e) => return Some(Err(e)),
    };
    // A Save that asks for its file does so at once when the save before it was canceled.
    if !app.background.saves(uid, names_file) || !background::queues(app, Waits::Document) {
        return None;
    }
    let st = app.session.active()?;
    let label = format!("Saving {}", st.path.as_deref().map_or_else(|| st.doc.title.clone(), fileio::file_name));
    let (reverts, params) = (st.reverts, p.clone());
    let key = save_request(key, reverts, &params);
    Some(background::queue_once(app, Waits::Document, background::Kind::Save, label, key, move |app| {
        let r = not_reverted(app, reverts).and_then(|()| save(app, &params));
        left_queue(app, uid, &r);
        r
    }))
}

/// Whether `first`, the plan of a Save of the active document, writes the document's own file in its own format.
#[cfg(not(target_arch = "wasm32"))]
fn saves_own_file(app: &VectorcraftApp, first: &SavePlan) -> bool {
    !is_web(app)
        && first.path.is_some()
        && app.session.active().is_some_and(|st| !st.converted && !st.recovered && st.path == first.path && st.format == first.format.id)
}

/// Starts the in-place Save `first` with params `p` on the active document's flow, which asks before it writes over a
/// file that another app changed.
#[cfg(not(target_arch = "wasm32"))]
fn start_in_place(app: &mut VectorcraftApp, first: &SavePlan, p: &Value, retry: Option<super::read_only_save::Retry>) -> Result<Value, String> {
    let start = Start {
        mode: SaveMode::Save,
        params: p,
        ask_options: false,
        target: SaveTarget::InPlace,
        retry,
        name: first.name.clone(),
        directory: first.folder.clone().map(PathBuf::from),
        retrying: false,
        later: None,
    };
    start_flow(app, first, start)
}

/// The save of the active document that a Save answer to Save Changes makes before Close, Close All or Quit goes on, and
/// that Package makes first: File › Save's in-place flow, with its changed-on-disk question, but without the Save As
/// offer a refused location makes. Another document is saved as [`save`] does.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_before_close(app: &mut VectorcraftApp) -> Result<Value, String> {
    save_before_close_with(app, &json!({}))
}

/// [`save_before_close`] with File › Save's params `p`: the OK of the question about what replacing the file loses runs it
/// again with that loss acknowledged, so a control request's save compares the file too.
#[cfg(not(target_arch = "wasm32"))]
fn save_before_close_with(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if let Some(r) = follow_saves(app, "save before close", p, save_before_close_with) {
        return r;
    }
    remember_view(app);
    let first = plan_acknowledged(app, SaveMode::Save, p)?;
    // The flow opens a panel for a mail attachment's temporary copy, which a control request could not answer.
    let panel = app.automation_asked() && first.path.as_deref().is_some_and(|p| is_mail_temp_copy(Path::new(p)));
    if panel || !saves_own_file(app, &first) {
        return save(app, SaveMode::Save, p, false);
    }
    if let Some(r) = follow_flow(app) {
        return Ok(r);
    }
    if let Some(path) = first.path.as_deref() {
        refuse_unended(app, false, path)?;
    }
    let reverts = reverts(app);
    let asked = first.path.as_deref().and_then(|path| {
        ask_before_losing_with(app, path, p, |app, message, detail, params| {
            let save = move |app: &mut VectorcraftApp| {
                not_reverted(app, reverts)?;
                save_before_close_with(app, &params)
            };
            dialogs::confirm::ask_in_document_then(app, message, detail, Box::new(save));
        })
    });
    if let Some(r) = asked {
        return Ok(r);
    }
    start_in_place(app, &first, p, None)
}

/// Makes way for a save of the active document that Close, Quit or Package goes on after → `{pending}` when an earlier
/// save of it compares the file or asks about it, which they follow instead. An open Save As panel is given up.
#[cfg(not(target_arch = "wasm32"))]
fn follow_flow(app: &mut VectorcraftApp) -> Option<Value> {
    let uid = app.session.active()?.uid;
    // A copy over the document's own file leaves its changes unsaved: this save writes that file instead.
    let saves = app.saves.done.get(&uid).is_some_and(|d| matches!(d.mode, SaveMode::Save | SaveMode::SaveAs));
    if let Some(question) = app.saves.done.get(&uid).and_then(|d| d.question) {
        if saves {
            return Some(json!({ "pending": CHANGED_ON_DISK }));
        }
        let ctx = app.ui_ctx.clone()?;
        app.dialogs()?.with(|host| host.cancel_by_id(&ctx, question));
        advance(app, uid, false);
        return None;
    }
    if checking(app, uid) {
        // An automatic save gives way to this one ([`crate::autosave::hand_over`]).
        if crate::autosave::started(app, uid) {
            return None;
        }
        if saves {
            return Some(json!({ "pending": "checkingFile" }));
        }
        cancel_unasked(app, uid);
        return None;
    }
    if !app.background.busy_with(uid) && !app.background.queued_for(uid) {
        let files = app.host.files();
        let step = app.saves.flows.get_mut(&uid).and_then(|flow| flow.cancel(files));
        if let Some(step) = step {
            let _ = run_step(app, uid, step);
        }
    }
    None
}

/// The web compares no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn save_before_close(app: &mut VectorcraftApp) -> Result<Value, String> {
    save(app, SaveMode::Save, &json!({}), false)
}

/// Ordinary File > Save alone offers another destination when its own location refuses writes.
/// Save Changes during Close/Quit uses [`save_before_close`].
pub(crate) fn save_current(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    save_current_in(app, p, fileio::documents_dialog_folder())
}

/// The same entry with a resolved Documents folder (also permits deterministic host-free tests).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn save_current_in(app: &mut VectorcraftApp, p: &Value, folder: Option<String>) -> Result<Value, String> {
    let documents = folder.clone();
    if let Some(r) = follow_saves(app, "file.save", p, move |app, p| save_current_in(app, p, documents)) {
        // A save the user asks for takes over an automatic save of the document that is still written.
        if r.is_ok()
            && !app.automation_asked()
            && let Some(uid) = app.session.active().map(|st| st.uid)
        {
            crate::autosave::hand_over(app, uid);
        }
        return r;
    }
    remember_view(app);
    let first = plan_acknowledged(app, SaveMode::Save, p)?;
    let own = !app.automation_asked() && p.get("path").is_none_or(Value::is_null) && saves_own_file(app, &first);
    if !own {
        // A person answers the question that another document's queued save asks meanwhile with that
        // document in front. A control client's document stays in front.
        let waits = !background::answers_client(app) && fileio::saves_library_graphic(&app.session, SaveMode::Save, p);
        let asks = if waits { wait_for_document(app) } else { None };
        let r = save(app, SaveMode::Save, p, true);
        if let Some(asks) = asks
            && !matches!(&r, Ok(r) if r.get("pending").is_some())
        {
            background::bring_to_front(app, asks);
        }
        return r;
    }
    if let Some(path) = first.path.as_deref() {
        refuse_unended(app, false, path)?;
        if let Some(r) = ask_before_losing(app, path, "file.save", p) {
            return Ok(r);
        }
    }
    let retry = super::read_only_save::Retry::new(&first, folder);
    // Only `path` was asked about: the save asks about the files it writes beside it, those the
    // document was read from among them. The flow checks that another app did not change the file since.
    start_in_place(app, &first, p, Some(retry))
}

/// Save Changes to File Automatically's save of the active document to its own file
/// ([`crate::autosave`]): File › Save's in-place flow, with its changed-on-disk question, but
/// without the Save As offer a refused location makes (#6146): the write's failure is reported as
/// any failed save is, and the next round tries again. A document File › Save would ask where or
/// how to save is refused.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_in_place_unasked(app: &mut VectorcraftApp) -> Result<Value, String> {
    remember_view(app);
    let p = json!({});
    let first = plan_acknowledged(app, SaveMode::Save, &p)?;
    if !saves_own_file(app, &first) || first.path.as_deref().is_some_and(|p| is_mail_temp_copy(Path::new(p))) {
        return Err(NO_FILE_TO_SAVE.into());
    }
    start_in_place(app, &first, &p, None)
}

/// The web saves by downloading: it makes no automatic saves.
#[cfg(target_arch = "wasm32")]
pub(crate) fn save_in_place_unasked(_: &mut VectorcraftApp) -> Result<Value, String> {
    Err(NO_FILE_TO_SAVE.into())
}

/// The web has no save panel to fall back on: Save downloads as [`save`] does.
#[cfg(target_arch = "wasm32")]
pub(super) fn save_current_in(app: &mut VectorcraftApp, p: &Value, _folder: Option<String>) -> Result<Value, String> {
    save(app, SaveMode::Save, p, true)
}

/// File → Save, Save As…, Save a Copy…, Save as Template… and the options dialogs' OK. `p` is the
/// engine command's `{path?, format?, options?, svg?}`. Save in a document opened from a library
/// graphic or text item puts it back into the library ([`fileio::saves_library_graphic`]).
///
/// When no path is known, desktop asks with a save panel (one file type per save format, or one
/// per template format for Save as Template) and the web opens the Save As dialog (file name and
/// format). On the web, Save without a `path` opens that dialog too when the file name it would
/// write under is another open document's. It suggests the first unused numbered name and asks
/// again if another document takes that name before the save runs.
/// With `ask_options` and no options in `p`, the chosen format can ask for options before writing (SVG
/// Options, the Save PDF dialog, or the save options dialog: native files on Save As only, `.ai`
/// files on Save As and Save a Copy), and so does Save As or Save a Copy to a given SVG path.
/// → `{path, format, warnings…}` once written, or `{pending: <dialog kind>,
/// path?}` while a dialog is open.
pub fn save(app: &mut VectorcraftApp, mode: SaveMode, p: &Value, ask_options: bool) -> Result<Value, String> {
    save_suggesting(app, mode, p, ask_options, None)
}

/// Puts the active document's art or text back into the library item it was opened from, without a
/// file or a dialog.
fn save_library_graphic(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let r = app.run("document.save", p.clone())?;
    let name = r["name"].as_str().unwrap_or_default();
    report_saved(app, &format!("{name} to its library"), &r);
    Ok(r)
}

/// Wait for the background work of the active document, an export or a canceled save too. The document
/// stays the active one → the document whose queued work asked something meanwhile.
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_document(app: &mut VectorcraftApp) -> Option<u64> {
    let uid = app.session.active()?.uid;
    if app.background.busy_with(uid) { background::wait_all_behind(app) } else { None }
}

/// Whether the save flow of the active document is at a step the user has to answer.
#[cfg(not(target_arch = "wasm32"))]
fn save_in_progress(app: &VectorcraftApp) -> bool {
    app.session.active().and_then(|st| app.saves.flows.get(&st.uid)).is_some_and(SaveFlow::is_busy)
}

/// Reuse Save As with a captured name and folder (`suggestion`), without changing the document
/// before writing.
pub(super) fn save_suggesting(
    app: &mut VectorcraftApp,
    mode: SaveMode,
    p: &Value,
    ask_options: bool,
    suggestion: Option<(&str, Option<PathBuf>)>,
) -> Result<Value, String> {
    #[cfg(not(target_arch = "wasm32"))]
    if mode == SaveMode::Save && suggestion.is_none() {
        let key = if ask_options { "save asking" } else { "save" };
        if let Some(r) = follow_saves(app, key, p, move |app, p| save(app, SaveMode::Save, p, ask_options)) {
            return r;
        }
    }
    remember_view(app);
    if suggestion.is_none() && fileio::saves_library_graphic(&app.session, mode, p) {
        // A save of the document in progress is waited for or refuses this one, as in `start_flow`.
        #[cfg(not(target_arch = "wasm32"))]
        {
            wait_for_document(app);
            if save_in_progress(app) {
                return Err(SAVE_IN_PROGRESS.english.into());
            }
        }
        // A Save As that was still being written gave the document a file of its own.
        if fileio::saves_library_graphic(&app.session, mode, p) {
            return save_library_graphic(app, p);
        }
    }
    // Writing over the file the document was read from is asked about here, not refused.
    let first = plan_acknowledged(app, mode, p)?;
    let ask = ask_options && !has_options(p);
    // On the web, Save asks when another open document uses the destination's file name.
    let web = is_web(app);
    let automatic = web && mode == SaveMode::Save && p.get("path").and_then(Value::as_str).is_none();
    if automatic && let Some(name) = host_file_name(first.path.as_deref().unwrap_or(&first.name)) {
        let uid = app.session.active().map(|st| st.uid);
        if host_name_taken(app, &name, uid) {
            return Ok(suggest_host_name(app, &name, first.format, uid));
        }
    }
    if web && ask_options && first.path.is_none() {
        return Ok(dialogs::save_options::open(app, mode.command(), first.format, &first.name, true));
    }
    if let Some(path) = first.path.clone() {
        if let Some(r) = ask_for_another_name(app, mode, &first, p, ask_options) {
            return r;
        }
        if let Some(r) = ask_before_losing(app, &path, save_command(mode), p) {
            return Ok(r);
        }
        if ask && matches!(mode, SaveMode::SaveAs | SaveMode::Copy) && matches!(first.format.id, "svg" | "svgz") {
            return ask_format_options(app, mode, first.format, &path);
        }
        // Only `path` was asked about: the save asks about the files it writes beside it, those the
        // document was read from among them.
        return write_plan(app, plan(app, mode, p)?, with_path(p, &path), None, automatic, None);
    }
    let retrying = suggestion.is_some();
    let name = suggestion.as_ref().map_or_else(|| first.name.clone(), |(name, _)| (*name).to_string());
    // The desktop asks with the save panel; the web downloads under the suggested name.
    #[cfg(not(target_arch = "wasm32"))]
    if !web {
        let directory = match suggestion {
            _ if mode == SaveMode::Template => fileio::templates_dialog_folder(&app.session.prefs).map(PathBuf::from),
            Some((_, directory)) => directory,
            None => first.folder.clone().map(PathBuf::from),
        };
        let target = match mode {
            SaveMode::Save => SaveTarget::InPlace,
            SaveMode::SaveAs => SaveTarget::As,
            SaveMode::Copy | SaveMode::Template => SaveTarget::Copy,
        };
        return start_flow(app, &first, Start { mode, params: p, ask_options, target, retry: None, name, directory, retrying, later: None });
    }
    let picked = with_picked_type(&name, &name, None, first.format, mode);
    finish_picked(app, mode, p, ask_options, (&picked, None), retrying, automatic)
}

/// Opens the web's Save As dialog with the first numbered name after `base` that no other open
/// document has.
fn suggest_host_name(app: &mut VectorcraftApp, base: &str, f: &'static Format, uid: Option<u64>) -> Value {
    let name = available_host_name(app, base, f, uid);
    dialogs::save_options::open_suggested(app, SaveMode::Save.command(), f, base, &name)
}

/// Checks a numbered name again after a dialog. Ask for another name if it was taken while
/// the dialog was open or a format change made it longer than the host's filename limit.
pub(crate) fn recheck_host_name(app: &mut VectorcraftApp, base: &str, f: &'static Format, path: &str) -> Option<Value> {
    let uid = app.session.active().map(|st| st.uid);
    let name = cleaned_host_file_name(path)?;
    if name.chars().count() > HOST_FILE_NAME_LIMIT || host_name_taken(app, &name, uid) {
        return Some(suggest_host_name(app, base, f, uid));
    }
    None
}

/// Finishes a save under an automatic suggestion. If a loss warning delays the write, its
/// confirmation checks the name again. The caller owns the suggestion for any retries.
pub(crate) fn save_under_host_suggestion(app: &mut VectorcraftApp, mode: SaveMode, p: &Value, base: &str) -> Result<Value, String> {
    let first = plan_acknowledged(app, mode, p)?;
    if let Some(path) = first.path.as_deref() {
        if let Some(asked) = recheck_host_name(app, base, first.format, path) {
            return Ok(asked);
        }
        if let Some(asked) = ask_before_losing_with(app, path, p, |app, message, detail, params| {
            let base = base.to_owned();
            dialogs::confirm::ask_in_document_then(app, message, detail, Box::new(move |app| save_under_host_suggestion(app, mode, &params, &base)));
        }) {
            return Ok(asked);
        }
        if app.services.host_bridge {
            remember_view(app);
            return write_plan(app, plan(app, mode, p)?, p.clone(), None, true, None);
        }
    }
    app.run(save_command(mode), p.clone())
}

/// Finds the first numbered file name available to this document on the hosting page.
fn available_host_name(app: &VectorcraftApp, name: &str, format: &Format, uid: Option<u64>) -> String {
    let stem = fileio::file_stem(name);
    let extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|_| fileio::format_for_name(name).is_some_and(|f| f.id == format.id))
        .unwrap_or(format.extensions[0]);
    let mut number = 2_usize;
    loop {
        let suffix = format!("-{number}.{extension}");
        let stem: String = stem.chars().take(HOST_FILE_NAME_LIMIT.saturating_sub(suffix.chars().count())).collect();
        let candidate = format!("{stem}{suffix}");
        if !host_name_taken(app, &candidate, uid) {
            return candidate;
        }
        number += 1;
    }
}

/// The rest of a save to the path the save panel's answer was made into: the options dialog of
/// the picked format, or the write.
fn finish_picked(
    app: &mut VectorcraftApp,
    mode: SaveMode,
    p: &Value,
    ask_options: bool,
    (picked, compared): (&str, Option<ComparedFile>),
    retrying: bool,
    automatic: bool,
) -> Result<Value, String> {
    let first = plan_acknowledged(app, mode, p)?;
    let ask = ask_options && !has_options(p);
    // Only the read-only retry carries options for the original format through Save As.
    // A different format must use its own normal options flow instead.
    let changed_retry_format = retrying && fileio::format_for_name(picked).is_some_and(|f| f.id != first.format.id);
    // The picked file type wins over a `format` param.
    let mut q = if p.is_object() { p.clone() } else { json!({}) };
    if let Some(o) = q.as_object_mut() {
        o.remove("format");
        if changed_retry_format {
            o.remove("options");
        }
        o.insert("path".into(), json!(picked));
    }
    let chosen = plan_acknowledged(app, mode, &q)?;
    // The dialogs asked below start the save again with its path alone.
    #[cfg(not(target_arch = "wasm32"))]
    note_picked_own(app, compared.as_ref());
    if let Some(path) = chosen.path.as_deref() {
        let asked = if automatic && app.services.host_bridge {
            ask_before_losing_with(app, path, &q, |app, message, detail, params| {
                dialogs::confirm::ask_in_document_then(
                    app,
                    message,
                    detail,
                    Box::new(move |app| write_plan(app, plan(app, mode, &params)?, params, None, true, None)),
                );
            })
        } else {
            ask_before_losing(app, path, save_command(mode), &q)
        };
        if let Some(r) = asked {
            return Ok(r);
        }
    }
    if (ask || changed_retry_format) && asks_options(mode, chosen.format) {
        let path = chosen.path.clone().unwrap_or_default();
        return ask_format_options(app, mode, chosen.format, &path);
    }
    let chosen = plan(app, mode, &q)?;
    #[cfg(not(target_arch = "wasm32"))]
    let compared = compared.filter(|file| chosen.path.as_deref().map(Path::new) == Some(file.path.as_path()));
    write_plan(app, chosen, q, None, automatic, compared)
}

/// Notes what the active document's save panel compared as it named the document's own file, `None` for another file
/// ([`Saves::picked_own`]).
#[cfg(not(target_arch = "wasm32"))]
fn note_picked_own(app: &mut VectorcraftApp, compared: Option<&ComparedFile>) {
    let Some(uid) = app.session.active().map(|d| d.uid) else { return };
    match compared {
        Some(file) => app.saves.picked_own.insert(uid, file.clone()),
        None => app.saves.picked_own.remove(&uid),
    };
}

/// `p` (an object, else none) with `path`.
pub(super) fn with_path(p: &Value, path: &str) -> Value {
    let mut p = if p.is_object() { p.clone() } else { json!({}) };
    p["path"] = json!(path);
    p
}

/// The names a save or export found free beside the one picked, written only while no file is there
/// ([`fileio::expect_new`]). Dropped once the write has ended.
pub(super) struct FreeNames(Vec<String>);

impl FreeNames {
    /// The names among `paths` that [`replaced_files`], given the same, found free. Those in `known`
    /// may be replaced, and `path` itself is the picked file's.
    pub(super) fn note<'a>(exists: Option<&crate::ExistsFn>, path: &str, known: &[String], paths: impl IntoIterator<Item = &'a str>) -> Self {
        let free = |p: &&str| exists.is_some() && *p != path && !known.iter().any(|k| k == p);
        let names: Vec<String> = paths.into_iter().filter(free).map(str::to_string).collect();
        names.iter().for_each(|p| fileio::expect_new(p));
        Self(names)
    }
}

impl Drop for FreeNames {
    fn drop(&mut self) {
        self.0.iter().for_each(|p| fileio::settle_new(p));
    }
}

/// The files among `paths` that a write to `path` replaces although the save panel asked only
/// about `path`: every other one that `exists` finds, but those in `known`, and `path` itself when it
/// was free then ([`fileio::expects_new`]). None without `exists`.
pub(super) fn replaced_files<'a>(
    exists: Option<&crate::ExistsFn>,
    path: &str,
    known: &[String],
    paths: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let Some(exists) = exists else { return Vec::new() };
    let asks = |p: &str| p != path || fileio::expects_new(p);
    paths.into_iter().filter(|p| asks(p) && !known.iter().any(|k| k == p) && exists(p)).map(str::to_string).collect()
}

/// The `exists` service with which a save or export checks the files it writes beside the one
/// picked ([`replaced_files`]), none on the web (downloads), and the files it replaces without
/// asking: those the OK of the question about them allowed while it runs that again (taken: the
/// allowance is for that one save).
pub(super) fn checks_replaced(app: &mut VectorcraftApp) -> (Option<crate::ExistsFn>, Vec<String>) {
    (app.services.exists.clone().filter(|_| !is_web(app)), std::mem::take(&mut app.saves.replace_files_ok))
}

/// Ask before a save or export of the document `doc` (its uid) replaces `files`, files that are
/// there beside the one picked in the save panel (a file per artboard, a linked image), which the
/// panel did not ask about. OK runs `then` ([`save_again`]) with permission to replace them and `allowed`
/// (those an earlier OK allowed); Cancel writes nothing → `{pending}`. `written` are the files that are
/// written already, if any: the question says that there are some, and OK replaces them too while
/// they are as they were written. `losing` says what replacing the source files among `files` loses
/// ([`losing_files`]). `names` are the names it still writes only while no file is there.
/// `asked` is the file-access scope and automation flag of the request that started the save or
/// export, captured before it went to the background: `then` runs under them.
fn ask_to_replace_files(
    app: &mut VectorcraftApp,
    doc: u64,
    (files, losing): (&[String], &str),
    (allowed, names): (&[String], fileio::NewNames),
    written: Vec<(String, Version)>,
    then: dialogs::confirm::Then,
    asked: (ScopeHandle, bool),
) -> Result<Value, String> {
    if let Err(e) = refuse_unended_files(app, false, files).and_then(|()| replacement_window(app)) {
        note_picked(app, &names);
        return Err(e);
    }
    let (scope, automated) = asked;
    let note = if written.is_empty() { "" } else { tl!("Some files have already been saved. Cancel skips only the remaining files.") };
    let note = joined_notes(note, losing);
    let allowed: Vec<String> = allowed.iter().filter(|f| !written.iter().any(|(w, _)| w == *f)).cloned().collect();
    let then = Box::new(move |app: &mut VectorcraftApp| {
        run_with_names(app, names, |app| {
            allow_written(app, written);
            then(app)
        })
    });
    scope.run(|| {
        file_asks::as_automated(app, automated, |app| dialogs::confirm::ask_replace_files_noting(app, doc, files, &allowed, &note, then));
    });
    Ok(json!({ "pending": dialogs::confirm::REPLACE_FILES }))
}

/// The paragraphs `first` and `second` of a question about replacing files, without an empty one.
fn joined_notes(first: &str, second: &str) -> String {
    [first, second].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The files among `files` that lead to one of `source`, the files a document was read from, each with
/// what replacing it loses, and what the question about replacing `files` says of them, a line for each.
/// `text` is the English text of [`losing_note`].
fn losing_files(source: Option<&fileio::LossySource>, files: &[String], text: &str) -> (Vec<(String, fileio::FileLosses)>, String) {
    // Resolved once: the OK allows exactly the files the note is about.
    let lost: Vec<(String, fileio::FileLosses)> = files.iter().filter_map(|f| Some((f.clone(), source?.lost(f)?))).collect();
    // One line for two paths to one source file.
    let mut said = HashSet::new();
    let notes: Vec<String> =
        lost.iter().filter(|(_, lost)| said.insert(lost.file.clone())).map(|(path, lost)| losing_note(text, path, &lost.losses)).collect();
    let note = notes.join("\n");
    (lost, note)
}

/// What the question about replacing `files` says of the ones among them that a save's document was read from
/// (`source`), and the save's params `p` with the loss of those files accepted, which its OK runs.
fn losing_save(source: Option<&fileio::LossySource>, files: &[String], p: Value) -> (String, Value) {
    let (lost, note) = losing_files(source, files, LOSING_SAVE);
    let p = if lost.is_empty() { p } else { acknowledging(&p, lost.into_iter().map(|(_, lost)| lost.file)) };
    (note, p)
}

/// What the OK of the question about other files runs ([`ask_to_replace_files`]): the save `mode` with `params`, unless
/// the document was reverted since `reverts`. A save of the version in `compared` writes that file without comparing it
/// again while it is unchanged, unless the same Save waits in the queue: that one then writes for both. A PDF saved
/// with View PDF after Saving opens once it is written.
fn save_again(
    mode: SaveMode,
    params: Value,
    retry: Option<super::read_only_save::Retry>,
    automatic: bool,
    compared: Option<ComparedFile>,
    reverts: u64,
) -> dialogs::confirm::Then {
    Box::new(move |app: &mut VectorcraftApp| {
        let result = not_reverted(app, reverts).and_then(|()| {
            // The same Save asked for while the question was open and still queued writes the document for both.
            let command = save_command(mode);
            #[cfg(not(target_arch = "wasm32"))]
            let joins = !app.automation_asked()
                && app.session.active().is_some_and(|st| app.background.queued_once(st.uid, &save_request(command, reverts, &params)));
            #[cfg(target_arch = "wasm32")]
            let joins = false;
            if compared.is_none() || joins {
                return dialogs::confirm::run_again(command, params)(app);
            }
            let view = params["options"]["viewAfterSaving"] == true;
            remember_view(app);
            let r = write_plan(app, plan(app, mode, &params)?, params, retry, automatic, compared)?;
            if view {
                view_written(app, &r);
            }
            Ok(r)
        });
        app.saves.replace_files_ok.clear();
        result
    })
}

/// `compared` after a save wrote the files in `written` and stopped: the document's own file among them has the version
/// that the save wrote.
#[cfg(not(target_arch = "wasm32"))]
fn compared_as_written(compared: Option<ComparedFile>, written: &[(String, Version)]) -> Option<ComparedFile> {
    compared.map(|file| match written.iter().find(|(path, _)| Path::new(path) == file.path) {
        // The document's own file is the version that the app wrote ([`OwnTarget::for_compared`]).
        Some((_, stamp)) => ComparedFile { version: OwnVersion { stamp: *stamp, file: None }, ..file },
        None => file,
    })
}

/// Pending replacement replies require a window that can retain their continuation.
pub(super) fn replacement_window(app: &VectorcraftApp) -> Result<(), String> {
    if app.dialogs().is_some() { Ok(()) } else { Err(tl!("The window is not ready to ask about replacing files. Try again.").to_string()) }
}

/// How an export of the active document asks before it replaces files that are there: the question
/// a save or Export As asks, about every file it writes but the one a save panel asked about.
pub(crate) struct ReplaceAsk {
    rules: ReplaceRules,
    /// The document's uid and revert count.
    doc: Option<(u64, u64)>,
    /// The file-access scope of the request that started the export.
    scope: ScopeHandle,
    /// Automation started the export.
    automated: bool,
    /// The file the document was read from, whose question says what replacing it loses.
    losing: Losing,
}

/// Which files an export may write without asking ([`ReplaceAsk`]).
#[derive(Clone)]
pub(crate) struct ReplaceRules {
    /// Whether to ask about a file.
    check: Option<fileio::ReplaceCheck>,
    /// The files the save panel or an earlier OK allowed.
    allowed: Vec<String>,
    /// The host says which files are there, so the others are written only while they are not.
    creates: bool,
    /// The document's own file ([`Losing::drawing`]).
    drawing: Option<Arc<fileio::LossySource>>,
}

impl ReplaceRules {
    /// Refuses `path` right before it is written when it is a link to the document's own file under a
    /// name of another format ([`fileio::LossySource::check_drawing`]).
    pub(crate) fn check_drawing(&self, path: &str, format: Option<&str>) -> Result<(), String> {
        self.drawing.as_ref().map_or(Ok(()), |drawing| drawing.check_drawing_as(path, format))
    }

    /// Whether to ask about a file.
    pub(crate) fn check(&self) -> Option<&fileio::ReplaceCheck> {
        self.check.as_ref()
    }

    /// Whether `path` is written only while no file is there.
    pub(crate) fn creates(&self, path: &str) -> bool {
        self.creates && !self.allowed.iter().any(|a| a == path)
    }

    /// Whether to ask about `path` right before writing over it: it may have come to lead to the
    /// file the document was read from since the files were checked.
    pub(crate) fn asks(&self, path: &str) -> bool {
        self.check.as_ref().is_some_and(|check| check(path))
    }

    /// Whether a file was allowed.
    pub(crate) fn allows_any(&self) -> bool {
        !self.allowed.is_empty()
    }
}

/// How an export asks about the files the document was read from, when reading them left things out.
#[derive(Clone, Default)]
pub(super) struct Losing {
    /// The document's [`fileio::lossy_source`]; none on the web, whose exports are downloads.
    source: Option<fileio::LossySource>,
    /// The same with the document's own file, also when nothing was left out or the loss is acknowledged.
    drawing: Option<Arc<fileio::LossySource>>,
    allowed: Vec<LosingFile>,
    /// The request's `acknowledgeLoss: true`: `source` is none, also when a question's OK runs it again.
    acknowledged: bool,
}

/// A path whose question said what replacing its file loses, and got OK. The OK of a question about
/// another file that was there doesn't count: the path may lead to a source file since, or to
/// another one.
#[derive(Clone)]
struct LosingFile {
    path: String,
    /// The file it led to ([`fileio::LossySource::lost`]).
    source: String,
}

/// What the OK of a question lets the export it runs again lose ([`Losing`]).
#[derive(Default)]
struct LosingOk {
    files: Vec<LosingFile>,
    /// The request acknowledged the loss itself.
    any: bool,
}

/// Whether the OK that runs an export again answered the question what replacing `path`, a file
/// the document was read from, loses.
pub(super) fn loss_allowed(app: &VectorcraftApp, path: &str) -> bool {
    app.saves.replace_losing_ok.files.iter().any(|f| f.path == path)
}

impl Losing {
    /// For an export with params `p` of a document whose [`fileio::lossy_source`] is `source`, with
    /// what the OK that runs the export again allowed.
    pub(super) fn new(app: &mut VectorcraftApp, source: Option<fileio::LossySource>, p: &Value) -> Self {
        let ok = std::mem::take(&mut app.saves.replace_losing_ok);
        let acknowledged = ok.any || p["acknowledgeLoss"] == json!(true);
        let drawing = source.filter(|_| !is_web(app));
        let source = drawing.clone().filter(|source| !acknowledged && source.has_losses());
        Self { source, drawing: drawing.map(Arc::new), allowed: ok.files, acknowledged }
    }

    /// Refuses `p` when it is a link to the document's own file under a name of another format
    /// ([`fileio::LossySource::check_drawing`]).
    pub(super) fn check_drawing(&self, p: &str, format: Option<&str>) -> Result<(), String> {
        self.drawing.as_ref().map_or(Ok(()), |drawing| drawing.check_drawing_as(p, format))
    }

    /// Whether to ask before the export writes `p`: a source file until a question said what that
    /// loses, any other file as [`replaced_files`] does.
    pub(super) fn asks(&self, exists: Option<&crate::ExistsFn>, path: &str, known: &[String], p: &str) -> bool {
        match self.lost(p) {
            Some(lost) => !self.allows(p, &lost),
            None => !replaced_files(exists, path, known, [p]).is_empty(),
        }
    }

    /// Whether writing `p` would lose what no question allowed to lose. A file of the export may
    /// have come to lead to a source file since [`Losing::asks`] checked them all.
    pub(super) fn loses(&self, p: &str) -> bool {
        self.lost(p).is_some_and(|lost| !self.allows(p, &lost))
    }

    /// The source file `p` leads to, and what replacing it loses.
    fn lost(&self, p: &str) -> Option<fileio::FileLosses> {
        self.source.as_ref()?.lost(p)
    }

    /// Whether the OK of a question that said that replacing `p` loses `lost` allowed it.
    fn allows(&self, p: &str, lost: &fileio::FileLosses) -> bool {
        self.allowed.iter().any(|a| a.path == p && a.source == lost.file)
    }

    /// What the question about replacing `files` says of the source files among them, a line for
    /// each, and `again`, which its OK runs with those files allowed.
    pub(super) fn asking(self, files: &[String], again: dialogs::confirm::Then) -> (String, dialogs::confirm::Then) {
        let Self { source, mut allowed, acknowledged, .. } = self;
        let (lost, note) = losing_files(source.as_ref(), files, LOSING_EXPORT);
        allowed.extend(lost.into_iter().map(|(path, lost)| LosingFile { path, source: lost.file }));
        let again = Box::new(move |app: &mut VectorcraftApp| {
            app.saves.replace_losing_ok = LosingOk { files: allowed, any: acknowledged };
            let r = again(app);
            app.saves.replace_losing_ok = LosingOk::default();
            r
        });
        (note, again)
    }
}

impl ReplaceAsk {
    /// `path` is the file whose replacement the save panel approved, or empty without that approval.
    pub(crate) fn new(app: &mut VectorcraftApp, path: &str) -> Self {
        Self::for_params(app, path, &Value::Null)
    }

    /// [`ReplaceAsk::new`] for an export with params `p`, whose `acknowledgeLoss` counts as the
    /// answer about the file the document was read from. Without it, that file is asked about even
    /// when it is the `path` the save panel approved: the panel doesn't say what replacing it loses.
    pub(crate) fn for_params(app: &mut VectorcraftApp, path: &str, p: &Value) -> Self {
        let (exists, known) = checks_replaced(app);
        let source = app.session.active().and_then(|st| fileio::lossy_source(st, p));
        let losing = Losing::new(app, source, p);
        let doc = app.session.active().map(|st| (st.uid, st.reverts));
        Self::with(app, doc, path, exists, known, losing)
    }

    /// [`ReplaceAsk::for_params`] for an export of the document `doc` (its uid and revert count)
    /// that has taken what it may replace ([`checks_replaced`]) and lose ([`Losing::new`]).
    pub(super) fn with(
        app: &VectorcraftApp,
        doc: Option<(u64, u64)>,
        path: &str,
        exists: Option<crate::ExistsFn>,
        known: Vec<String>,
        losing: Losing,
    ) -> Self {
        let mut allowed = known.clone();
        if !path.is_empty() && !allowed.iter().any(|p| p == path) {
            allowed.push(path.to_string());
        }
        let (path, asks, creates) = (path.to_string(), losing.clone(), exists.is_some());
        // The source file is asked about without an `exists` service too.
        let check = (exists.is_some() || losing.source.is_some())
            .then(|| -> fileio::ReplaceCheck { Arc::new(move |p: &str| asks.asks(exists.as_ref(), &path, &known, p)) });
        let rules = ReplaceRules { check, allowed, creates, drawing: losing.drawing.clone() };
        Self { rules, doc, scope: ScopeHandle::capture(), automated: app.automation_asked(), losing }
    }

    /// Which files the export may write without asking, for a writer on another thread.
    pub(crate) fn rules(&self) -> ReplaceRules {
        self.rules.clone()
    }

    /// Whether to ask about a file, for an export that checks its files itself.
    pub(crate) fn check(&self) -> Option<&fileio::ReplaceCheck> {
        self.rules.check()
    }

    /// Runs `export` on the app with the engine's exports checking the files they write
    /// ([`vectorcraft_engine::Session::replace_check`]).
    pub(crate) fn checking<T>(&self, app: &mut VectorcraftApp, export: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
        let outer = std::mem::replace(&mut app.session.replace_check, self.check().cloned());
        let r = export(app);
        app.session.replace_check = outer;
        r
    }

    /// The files reply `r` of an engine export says it would replace.
    pub(crate) fn replaces(r: &Value) -> Vec<String> {
        r.get("replaces").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    }

    /// Asks whether `files` may be replaced: OK runs `again` on the document, unless it has been
    /// reverted since, and Cancel writes nothing → `{pending}`.
    pub(crate) fn ask(self, app: &mut VectorcraftApp, files: &[String], again: dialogs::confirm::Then) -> Result<Value, String> {
        self.ask_noting(app, files, "", again)
    }

    /// A replacement question that also explains output already committed by this export, and what
    /// is lost when one of `files` is the file the document was read from.
    pub(crate) fn ask_noting(self, app: &mut VectorcraftApp, files: &[String], note: &str, again: dialogs::confirm::Then) -> Result<Value, String> {
        refuse_unended_files(app, true, files)?;
        replacement_window(app)?;
        let Self { rules: ReplaceRules { allowed, .. }, doc, scope, automated, losing } = self;
        let (losing_note, again) = losing.asking(files, again);
        let note = joined_notes(note, &losing_note);
        let (uid, reverts) = doc.unwrap_or_default();
        let again: dialogs::confirm::Then = Box::new(move |app| {
            if app.session.active().is_some_and(|st| st.reverts != reverts) {
                app.saves.replace_files_ok.clear();
                app.status("The document was reverted. Reopen this dialog to continue.");
                return Ok(Value::Null);
            }
            again(app)
        });
        scope.run(|| {
            file_asks::as_automated(app, automated, |app| {
                dialogs::confirm::ask_replace_files_noting(app, uid, files, &allowed, &note, again);
            });
        });
        Ok(json!({ "pending": dialogs::confirm::REPLACE_FILES }))
    }
}

/// The UI command that runs a save in `mode`.
fn save_command(mode: SaveMode) -> &'static str {
    match mode {
        SaveMode::Save => "file.save",
        SaveMode::SaveAs => "file.saveAs",
        SaveMode::Copy => "file.saveCopy",
        SaveMode::Template => "file.saveAsTemplate",
    }
}

/// Returns `p` with `acknowledgeLoss: true`.
fn acknowledged(p: &Value) -> Value {
    let mut p = if p.is_object() { p.clone() } else { json!({}) };
    p["acknowledgeLoss"] = json!(true);
    p
}

/// `p` with `files` first in the list of files whose losses `acknowledgeLoss` accepts. Of a list that
/// gets too long, the last files are left out: a write over them is still refused or asked about. A list
/// that a save refuses, which only a saved step can bring here, is left out.
fn acknowledging(p: &Value, files: impl IntoIterator<Item = String>) -> Value {
    let mut p = if p.is_object() { p.clone() } else { json!({}) };
    let taken = fileio::check_acknowledge_loss(&p, "file.save", true).is_ok();
    let earlier = p["acknowledgeLoss"].as_array().filter(|_| taken).cloned().unwrap_or_default();
    p["acknowledgeLoss"] = files.into_iter().map(Value::String).chain(earlier).take(fileio::MAX_ACKNOWLEDGED).collect();
    p
}

/// Writing `path` over a file the active document was read from, when reading it left things
/// out (hidden text, art or layers VectorCraft can't read yet): asks first, and OK runs `command`
/// with `params` and `acknowledgeLoss` → `{pending}` while it asks, `None` when nothing is lost.
/// The OK is about that file alone: a save or an export asks about another one the document was read
/// from, written beside `path`, with the files it would replace.
pub(crate) fn ask_before_losing(app: &mut VectorcraftApp, path: &str, command: &str, params: &Value) -> Option<Value> {
    ask_before_losing_with(app, path, params, |app, message, detail, mut params| {
        if command != "file.save" {
            params["path"] = json!(path);
        }
        dialogs::confirm::ask_in_document(app, message, detail, command, params);
    })
}

/// Ask before overwriting a file that opened with losses, passing the acknowledged params to the prompt.
pub(super) fn ask_before_losing_with(
    app: &mut VectorcraftApp,
    path: &str,
    params: &Value,
    ask: impl FnOnce(&mut VectorcraftApp, &str, &str, Value),
) -> Option<Value> {
    let st = app.session.active()?;
    let source = fileio::lossy_source(st, params)?;
    let (losses, answered) = if is_web(app) {
        let target = host_file_name(path)?;
        let read = source.files().iter().find(|f| host_file_name(&f.file).as_deref() == Some(target.as_str()))?;
        (read.losses.clone(), acknowledged(params))
    } else {
        let lost = source.lost(path)?;
        (lost.losses, acknowledging(params, [lost.file]))
    };
    // The question's Cancel has no step of the flow to answer: the OK runs the command again.
    #[cfg(not(target_arch = "wasm32"))]
    app.saves.release(st.uid);
    let (message, detail) = losing_question(path, &losses);
    ask(app, &message, &detail, answered);
    Some(json!({ "pending": dialogs::confirm::KIND }))
}

/// [`ask_before_losing`] for an export, whose document need not be the active one or still be open:
/// `source` is its [`fileio::lossy_source`], taken when the bytes were made. OK runs `then`, which
/// writes them → `{pending}` while it asks, `None` when nothing is lost. An export holds no save
/// flow, so a save of a document that is being written goes on.
pub(crate) fn ask_before_losing_then(
    app: &mut VectorcraftApp,
    source: Option<&fileio::LossySource>,
    path: &str,
    then: dialogs::confirm::Then,
) -> Option<Value> {
    let (message, detail) = losing_question(path, fileio::source_overwrite_losses(source?, path)?);
    dialogs::confirm::ask_then(app, &message, &detail, then);
    Some(json!({ "pending": dialogs::confirm::KIND }))
}

/// Refuses `plan`, a save of the active document, when it would give the document a file that another open document has or
/// that a running save is giving one ([`fileio::check_not_open_elsewhere`]). A download on the web takes no file.
fn check_not_open_elsewhere(app: &mut VectorcraftApp, plan: &SavePlan) -> vectorcraft_engine::Result<()> {
    if is_web(app) {
        return Ok(());
    }
    tell_saving_files(app);
    fileio::check_not_open_elsewhere(&app.session, plan)
}

/// Gives the session the files that running saves make their documents' own ([`vectorcraft_engine::Session::saving_files`]),
/// when such a save starts or ends and before a command that can save: the steps of a batch, a script and a script
/// palette's handler save in the engine.
pub(crate) fn tell_saving_files(app: &mut VectorcraftApp) {
    app.session.saving_files = app.background.own_files().map(|(uid, file)| (uid, file.to_string())).collect();
}

/// The error message `e` of a refused save for the message window, which names the command nowhere.
fn refusal_reason(e: &EngineError) -> String {
    match e {
        EngineError::BadParams { msg, .. } => msg.clone(),
        e => e.to_string(),
    }
}

/// The answer to a save (`mode`, `p`), planned as `plan`, to a file that another open document has
/// ([`check_not_open_elsewhere`]), `None` for any other save. A person is asked for another name: the question's button opens
/// the save panel again in the folder of that file, for the same format and options (`ask_options` as in [`save`]). The save
/// of a client, or one without a window to ask in, fails. So does a save to a file that a save or export given up on can still
/// replace ([`refuse_unended`]), before that file is looked up.
#[cfg(not(target_arch = "wasm32"))]
fn ask_for_another_name(app: &mut VectorcraftApp, mode: SaveMode, plan: &SavePlan, p: &Value, ask_options: bool) -> Option<Result<Value, String>> {
    let path = plan.path.clone()?;
    if let Err(e) = refuse_unended(app, false, &path) {
        return Some(Err(e));
    }
    let refused = check_not_open_elsewhere(app, plan).err()?;
    if app.automation_asked() || replacement_window(app).is_err() {
        report_write_error(app, false, &path, &refusal_reason(&refused));
        return Some(Err(refused.to_string()));
    }
    let message = crate::i18n::fmt(tl!("“{name}” is already open."), &[("name", &fileio::file_name(&path))]);
    let detail = tl!("Save this document under another name, or close the other one first.");
    let name = format!("{}.{}", fileio::file_stem(&plan.name), plan.format.extensions[0]);
    let folder = Path::new(&path).parent().filter(|folder| !folder.as_os_str().is_empty()).map(Path::to_path_buf);
    let params = with_path(p, &path);
    let again = move |app: &mut VectorcraftApp| ask_again(app, mode, &params, ask_options, SaveTarget::As, true, (name, folder));
    dialogs::confirm::ask_in_document_to(app, &message, detail, tl!("Save As…"), Box::new(again));
    Some(Ok(json!({ "pending": dialogs::confirm::KIND })))
}

/// The web downloads a file under its name whatever other documents are called.
#[cfg(target_arch = "wasm32")]
fn ask_for_another_name(_: &mut VectorcraftApp, _: SaveMode, _: &SavePlan, _: &Value, _: bool) -> Option<Result<Value, String>> {
    None
}

/// The question asked before writing `path` over the file a document was read from, whose reading
/// gave these `losses`.
fn losing_question(path: &str, losses: &[String]) -> (String, String) {
    let name = fileio::file_name(path);
    let message = crate::i18n::fmt(tl!("Replace “{name}”, the file this document was opened from?"), &[("name", &name)]);
    let detail = crate::i18n::fmt(
        tl!("Opening it left out what VectorCraft can't read yet ({what}), so replacing it loses that for good. Save under another name to keep it."),
        &[("what", &losses_shown(losses))],
    );
    (message, detail)
}

/// Up to three of `losses` in the interface language, quoted, and how many more. The errors that
/// commands answer with take the English [`fileio::losses_summary`].
fn losses_shown(losses: &[String]) -> String {
    let lang = crate::i18n::current();
    let list = losses.iter().take(3).map(|note| format!("“{}”", crate::i18n::message(lang, note))).collect::<Vec<_>>().join("; ");
    match losses.len().saturating_sub(3) {
        0 => list,
        more => crate::i18n::fmt(tl!("{list} and {n} more"), &[("list", &list), ("n", &more.to_string())]),
    }
}

/// The English text of [`losing_note`] for an export.
const LOSING_EXPORT: &str = tl_later!(
    "Opening “{name}” left out what VectorCraft can't read yet ({what}), so replacing it loses that for good. Export to another folder to keep it."
);

/// The English text of [`losing_note`] for a save.
const LOSING_SAVE: &str = tl_later!(
    "Opening “{name}” left out what VectorCraft can't read yet ({what}), so replacing it loses that for good. Save under another name to keep it."
);

/// What replacing `file`, which a document was read from with these `losses`
/// ([`fileio::lossy_source`]), loses for good, for the question about replacing files: `text` in the
/// interface language.
fn losing_note(text: &str, file: &str, losses: &[String]) -> String {
    crate::i18n::fmt(tl!(text), &[("name", &fileio::file_name(file)), ("what", &losses_shown(losses))])
}

/// Does a save (`mode`) to a picked file of format `f` ask for its options first? Native and `.ai`
/// files on Save As (the options dialog after the save panel), and `.ai` files also on Save a Copy,
/// so the copy is not written in the version last saved whatever the panel's `.ai` type says
/// (#3141); Save and templates reuse the remembered options or Use Compression.
fn asks_options(mode: SaveMode, f: &Format) -> bool {
    !f.options.is_empty()
        && match f.id {
            "vectorcraft" => mode == SaveMode::SaveAs,
            "ai" => matches!(mode, SaveMode::SaveAs | SaveMode::Copy),
            "template" | "ait" => false,
            _ => true,
        }
}

/// Does `p` give format options (`options`, `svg: {…}` or SVG options at its top level)?
fn has_options(p: &Value) -> bool {
    ["options", "svg"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) || fileio::svg_options(p).is_ok_and(|m| !m.is_empty())
}

/// Ask for format `f`'s options before a save (`mode`) to `path`: SVG Options for SVG, the Save
/// PDF dialog for PDF, else the save options dialog. OK finishes the save.
pub fn ask_format_options(app: &mut VectorcraftApp, mode: SaveMode, f: &'static Format, path: &str) -> Result<Value, String> {
    ask_format_options_with(app, mode, f, path, None)
}

pub(crate) fn ask_format_options_with(
    app: &mut VectorcraftApp,
    mode: SaveMode,
    f: &'static Format,
    path: &str,
    suggested_from: Option<String>,
) -> Result<Value, String> {
    match f.id {
        "pdf" => ask_pdf_options_with(app, mode, path, suggested_from),
        "svg" | "svgz" => {
            let m = if mode == SaveMode::Copy { svg_options::Mode::SaveCopy } else { svg_options::Mode::Save };
            svg_options::open_with_suggestion(app, m, Some(path), false, suggested_from);
            Ok(json!({ "pending": svg_options::KIND, "dialog": svg_options::KIND, "path": path }))
        }
        _ => Ok(dialogs::save_options::open(app, mode.command(), f, path, false)),
    }
}

/// A save as PDF asks with the Save PDF dialog, filled with the PDF options the document was last
/// saved with; its OK finishes the save ([`save_pdf`]).
pub fn ask_pdf_options(app: &mut VectorcraftApp, mode: SaveMode, path: &str) -> Result<Value, String> {
    ask_pdf_options_with(app, mode, path, None)
}

fn ask_pdf_options_with(app: &mut VectorcraftApp, mode: SaveMode, path: &str, suggested_from: Option<String>) -> Result<Value, String> {
    // Reading the defaults writes nothing. The save checks for import losses when OK runs.
    let mut p = Value::Object(plan_acknowledged(app, mode, &json!({ "path": path, "format": "pdf" }))?.options);
    p["path"] = json!(path);
    dialogs::save_pdf::open_for_save(app, &p, mode, suggested_from)
}

/// The Save PDF dialog's OK during a save (`mode`): `params` are its `document.exportPdf` options
/// and `path`.
pub fn save_pdf(app: &mut VectorcraftApp, mode: SaveMode, params: Value) -> Result<Value, String> {
    save_pdf_with(app, mode, params, None)
}

pub(crate) fn save_pdf_with(app: &mut VectorcraftApp, mode: SaveMode, mut params: Value, suggested_from: Option<&str>) -> Result<Value, String> {
    let path = params.as_object_mut().and_then(|o| o.remove("path"));
    let view = params.get("viewAfterSaving").and_then(Value::as_bool).unwrap_or(false);
    let params = json!({ "path": path, "format": "pdf", "options": params });
    let r = match suggested_from {
        Some(base) => save_under_host_suggestion(app, mode, &params, base),
        None => save(app, mode, &params, false),
    }?;
    if view {
        view_written(app, &r);
    }
    Ok(r)
}

/// Opens the file of the save that replied `r` in the system viewer once it is written: now, when its
/// background job ends, or when a queued save has run. A save that asks first has written nothing to
/// open yet.
pub(crate) fn view_written(app: &mut VectorcraftApp, r: &Value) {
    if app.automation_asked() {
        return;
    }
    if r["queued"] == true {
        if let Some(uid) = app.session.active().map(|st| st.uid) {
            app.background.view_queued(uid);
        }
    } else if r["background"] == true {
        if let Some(id) = app.background.jobs.last().map(background::Job::id) {
            background::after(app, id, |app, r| {
                // A person asked for it, also when a control client's request applies the result.
                if let Ok(r) = r
                    && r["cancelled"] != true
                    && r.get("pending").is_none()
                    && let Some(path) = r["path"].as_str()
                    && !is_web(app)
                {
                    open_written_pdf(app, path);
                }
            });
        }
    } else if r["cancelled"] != true
        && r.get("pending").is_none()
        && let Some(path) = r["path"].as_str()
    {
        view_file(app, path);
    }
}

/// Open a written file in the system viewer (not on the web, which downloads it).
pub(super) fn view_file(app: &mut VectorcraftApp, path: &str) {
    // The viewer is another app: an export automation asked for is written but not opened, also
    // when it goes on from a save panel automation opened.
    if !is_web(app) && !app.automation_asked() {
        open_written_pdf(app, path);
    }
}

/// A written PDF opens in the system's app for PDF files, not the browser (which is still used for
/// Show in Browser). Fall back to the browser if the host's file opener is absent or fails, or
/// when the caller gave the output an extension other than PDF: do not invoke other file associations.
fn open_written_pdf(app: &mut VectorcraftApp, path: &str) {
    if Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
        let result = std::path::absolute(path).map_err(|e| e.to_string()).and_then(|path| open_in_app_for_person(app, &path.to_string_lossy()));
        match result {
            Ok(()) => return,
            Err(error) => log::warn!("could not open {path:?}: {error}"),
        }
    }
    app.open_url(&file_url(path));
}

/// "Saved <path>", with the first of the result's warnings and how many there are; hovering the
/// message lists up to 30 of them, fewer when the window is small, with how many were left out
/// ([`show_with_notes`]).
pub(crate) fn report_saved(app: &mut VectorcraftApp, path: &str, r: &Value) {
    show_with_notes(app, saved_status(path, r), notes_of(r));
}

/// The warnings of a reply `r`, in the reply's order.
pub(crate) fn notes_of(r: &Value) -> Vec<String> {
    r["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

pub(crate) fn prepend_save_note(reply: &mut Value, note: &str) {
    let mut warnings = notes_of(reply);
    warnings.insert(0, note.to_owned());
    reply["warnings"] = json!(warnings);
}

/// Show `status`, which names the first of `notes`, in the status bar and keep `notes` for its
/// hover ([`crate::state::UiState::status_notes`]). Without notes nothing is kept.
pub(crate) fn show_with_notes(app: &mut VectorcraftApp, status: String, notes: Vec<String>) {
    app.status(status);
    app.ui.script_print_failure_notes.clear();
    app.ui.status_startup_note_text.clear();
    app.ui.status_notes = (!notes.is_empty()).then(|| (app.ui.status.clone(), notes));
}

/// Clear the status bar's message and its hover notes when `left` is still what the status bar
/// shows: a message with notes, and [`crate::state::UiState::status_sets`] when it was shown.
/// A message set since stays, one with the same text included.
pub(crate) fn clear_notes_left(app: &mut VectorcraftApp, left: Option<(String, u64)>) {
    if left.is_some_and(|(status, sets)| status == app.ui.status && sets == app.ui.status_sets) {
        app.status("");
        app.ui.status_notes = None;
        app.ui.status_startup_note_text.clear();
    }
}

/// [`report_saved`]'s message.
pub(crate) fn saved_status(path: &str, r: &Value) -> String {
    let warnings = notes_of(r);
    match warnings.first() {
        Some(first) => crate::i18n::msg_n(
            warnings.len() as u64,
            "Saved {path} with {n} note: {first}",
            "Saved {path} with {n} notes: {first}",
            &[("path", path), ("first", first.as_str())],
        ),
        None => format!("Saved {path}"),
    }
}

/// A string writer's error during a save or an export: [`EngineError::Cancelled`] when it was canceled and
/// the writer stopped on that Cancel (its message is the Cancel's own, alone or after the path), so
/// the file was not put in place, and [`EngineError::ChangedOnDisk`] when the writer left a version that
/// another program wrote. Any other message, such as one naming the copies a failed replacement kept,
/// stays [`EngineError::Other`].
pub(super) fn writer_error(e: String) -> EngineError {
    use vectorcraft_engine::cancel;
    if e == EngineError::ChangedOnDisk.to_string() {
        return EngineError::ChangedOnDisk;
    }
    let stopped = [EngineError::Cancelled.to_string(), cancel::Cancelled.to_string()]
        .iter()
        .any(|c| e == *c || e.strip_suffix(c.as_str()).is_some_and(|rest| rest.ends_with(": ")));
    if stopped && cancel::is_cancelled() { EngineError::Cancelled } else { EngineError::Other(e) }
}

/// Check the names the hosting page would receive before sending any files.
fn check_host_outputs(paths: &[&str], content_named: Range<usize>, occupied: &HashSet<String>) -> Option<String> {
    let mut seen = HashSet::new();
    for (i, path) in paths.iter().enumerate() {
        let Some(name) = cleaned_host_file_name(path) else { continue };
        let message = if name.chars().count() > HOST_FILE_NAME_LIMIT {
            tl!("“{name}” is too long. Choose another name or change the save options.")
        } else if !content_named.contains(&i) && (occupied.contains(&name) || !seen.insert(name.clone())) {
            tl!("“{name}” is already in use. Choose another name or change the save options.")
        } else {
            continue;
        };
        return Some(crate::i18n::fmt(message, &[("name", &name)]));
    }
    None
}

/// Validate before discarding a dialog preview or applying a pending draft, then snapshot the save.
fn prepare_save(app: &mut VectorcraftApp, plan: SavePlan) -> vectorcraft_engine::Result<(fileio::SaveJob, Option<&'static str>)> {
    // Another document can have taken the file while this save waited in the queue or for an answer.
    check_not_open_elsewhere(app, &plan)?;
    let draft_note = crate::panels::svg_source::prepare_for_save(app, |session| plan.validate(session))?;
    let job = fileio::save_job(&mut app.session, plan)?;
    Ok((job, draft_note))
}

/// What the status bar says when a document was reverted while its save waited in the background queue.
pub(crate) const REVERTED: &str = "The document was reverted before its save started, so the save was canceled";

/// How many times the document in front was reverted.
fn reverts(app: &VectorcraftApp) -> u64 {
    app.session.active().map_or(0, |st| st.reverts)
}

/// Refuses a save asked for when the document in front had been reverted `then` times, if it was reverted since:
/// the changes the save was asked for are gone.
fn not_reverted(app: &VectorcraftApp, then: u64) -> Result<(), String> {
    if reverts(app) == then { Ok(()) } else { Err(REVERTED.into()) }
}

/// Runs `write` ([`write_plan`]) from the background queue. The save flow of document `uid` that waits for
/// this write, if any, ends when the write fails to start, and so does what follows a save that `retargets`: a copy is
/// not the save that something follows.
fn write_queued(
    app: &mut VectorcraftApp,
    uid: u64,
    retargets: bool,
    write: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>,
) -> Result<Value, String> {
    let r = write(app);
    #[cfg(not(target_arch = "wasm32"))]
    if retargets && r.is_err() {
        unfollow(app, uid);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if writes(app, uid) && !app.background.has_flow(uid) {
        return settle(app, uid, r);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (uid, retargets);
    r
}

/// Whether document `uid`'s save flow waits for a write.
#[cfg(not(target_arch = "wasm32"))]
fn writes(app: &VectorcraftApp, uid: u64) -> bool {
    app.saves.flows.get(&uid).and_then(SaveFlow::running_write).is_some()
}

/// The running write of document `uid`'s save flow.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn running_write(app: &VectorcraftApp, uid: u64) -> Option<WriteId> {
    app.saves.flows.get(&uid).and_then(SaveFlow::running_write)
}

/// Starts a save of document `uid` to `path` whose write never finishes, for tests of what else happens meanwhile.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn start_unfinished_write(app: &mut VectorcraftApp, uid: u64, path: &Path) {
    let document = SaveDocument {
        key: save_key(uid),
        name: "Drawing".into(),
        path: Some(path.to_path_buf()),
        extension: "vcraft".into(),
        filters: Vec::new(),
        purpose: "document".into(),
        saved: None,
        directory: None,
    };
    let flow = app.saves.flows.entry(uid).or_default();
    let step = flow.start_comparing(app.host.files(), &app.saves.watch, document, SaveTarget::InPlace, Compare::StampOnly);
    assert!(matches!(step, SaveStep::Write { .. }), "the save writes at once: {step:?}");
}

/// Whether document `uid`'s save flow is in progress and writes nothing yet: it picks a file, compares
/// the document's own or asks about it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn flow_asks(app: &VectorcraftApp, uid: u64) -> bool {
    // A comparison whose answer is not taken yet writes nothing either.
    app.saves.checks.contains_key(&uid) || app.saves.flows.get(&uid).is_some_and(|flow| flow.is_busy() && flow.running_write().is_none())
}

/// The web has no save flows.
#[cfg(target_arch = "wasm32")]
pub(crate) fn flow_asks(_: &VectorcraftApp, _: u64) -> bool {
    false
}

/// Whether the save panel of document `uid`'s save is open.
pub(crate) fn picks(app: &VectorcraftApp, uid: u64) -> bool {
    flow_asks(app, uid) && !checking(app, uid) && !asks(app, uid)
}

/// Write a planned save through the services and report it in the status bar.
/// A document with a job in progress gets its write queued behind that job: this returns
/// `{background: true, queued: true}` at once ([`background::queue`]).
/// With Background Save on, the file is encoded and written from a snapshot off the UI thread
/// ([`background`]): this returns `{path, background: true, status, format, warnings}` at once
/// (`warnings`: any omitted SVG Source draft, what the format loses, the document's many bristle
/// brush strokes, and notes on the save's params),
/// and the document takes the file (and counts as saved, as of the snapshot) once it is written.
/// Validate against the confirmed document before canceling a dialog preview.
/// A file it writes beside the one at its path that is there already, and that the document's last
/// save did not write, is asked about before anything is written. The answer resumes the save
/// with `params`.
/// A save that compared the document's own file replaces the version in `compared` alone. It is checked before the
/// write starts and just before the writer replaces the file: when another version is there by then, nothing is
/// written over it, and the save compares the file again ([`compare_overtaken`]).
fn write_plan(
    app: &mut VectorcraftApp,
    plan: SavePlan,
    params: Value,
    retry: Option<super::read_only_save::Retry>,
    automatic: bool,
    compared: Option<ComparedFile>,
) -> Result<Value, String> {
    let names = claim_names(app, plan.path.as_deref());
    #[cfg(not(target_arch = "wasm32"))]
    let compared = compared_or_picked(app, plan.path.as_deref(), compared);
    write_claimed(app, plan, params, retry, automatic, compared, names)
}

/// `compared`, or the version that the active document's save panel compared or asked about before the dialogs whose OK
/// starts this write to `path` ([`Saves::picked_own`]). A write to another file leaves that version for the OK, and so
/// does one that automation asked for. What automation writes is compared with the version the app read or wrote last
/// ([`OwnTarget::of`]).
#[cfg(not(target_arch = "wasm32"))]
fn compared_or_picked(app: &mut VectorcraftApp, path: Option<&str>, compared: Option<ComparedFile>) -> Option<ComparedFile> {
    let is_picked = |file: &ComparedFile| !app.automation_asked() && path.map(Path::new) == Some(file.path.as_path());
    let uid = app.session.active().map(|d| d.uid).filter(|uid| app.saves.picked_own.get(uid).is_some_and(is_picked));
    let picked = uid.and_then(|uid| app.saves.picked_own.remove(&uid));
    compared.or(picked)
}

/// The document's own file for a save of document `uid` to `path`. A save that compared the file replaces that version
/// alone, and its writer checks that. One that automation asked for and that compared none is refused over a changed
/// file, since nobody is asked about it.
fn own_target(app: &VectorcraftApp, uid: u64, path: Option<&str>, compared: Option<&ComparedFile>) -> Result<OwnTarget, String> {
    let Some(path) = path else { return Ok(OwnTarget::default()) };
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(file) = compared {
        return Ok(OwnTarget::for_compared(app, uid, path, file.version.file.clone()));
    }
    #[cfg(target_arch = "wasm32")]
    let _ = compared;
    OwnTarget::of(app, uid, path)
}

/// [`write_plan`] for a save that holds `names` as free ([`claim_names`]), also while it waits in the queue.
fn write_claimed(
    app: &mut VectorcraftApp,
    plan: SavePlan,
    params: Value,
    retry: Option<super::read_only_save::Retry>,
    automatic: bool,
    compared: Option<ComparedFile>,
    names: fileio::NewNames,
) -> Result<Value, String> {
    let uid = app.session.active().ok_or("no document")?.uid;
    let reverts = reverts(app);
    // Only the web writes a save that names no file, as a download; elsewhere such a save would
    // write nothing and leave the document modified (#11305).
    if plan.path.is_none() && !is_web(app) {
        report_write_error(app, false, &plan.name, NO_FILE_TO_SAVE);
        return Err(NO_FILE_TO_SAVE.into());
    }
    // Saves of one document finish in order: this one starts once the document's jobs are done. A copy
    // holds the document as it is now: one written in the background follows the jobs there, or the saves
    // and exports in the queue, and one written at once waits in the queue for both.
    let copies = !plan.retargets() && app.ui.recording.is_none() && !background::answers_client(app);
    if !copies && background::queues(app, Waits::Document) {
        let label = format!("Saving {}", plan.path.as_deref().map_or_else(|| plan.name.clone(), fileio::file_name));
        #[cfg(not(target_arch = "wasm32"))]
        let flow = writes(app, uid) && !app.background.has_flow(uid);
        #[cfg(not(target_arch = "wasm32"))]
        let goes_on = flow || compared.is_some();
        let reply = background::queue(app, Waits::Document, background::Kind::Save, label, move |app| {
            write_queued(app, uid, plan.retargets(), |app| {
                not_reverted(app, reverts)?;
                let r = write_claimed(app, plan, params, retry, automatic, compared, names);
                // The save may compare its file again, and then ask about it.
                #[cfg(not(target_arch = "wasm32"))]
                if goes_on && r.is_ok() {
                    left_queue(app, uid, &r);
                }
                r
            })
        })?;
        #[cfg(not(target_arch = "wasm32"))]
        if flow {
            app.background.queued_flow();
        }
        return Ok(reply);
    }
    // While the automatic save still compares its file or asks about it, this save is another one.
    let quiet = plan.mode == SaveMode::Save && crate::autosave::saving(app, uid) && !flow_asks(app, uid);
    if let Some(path) = plan.path.as_deref() {
        if quiet && fileio::is_unended(path) {
            crate::autosave::save_ended(app, uid, path, Some(fileio::UNENDED_WRITE));
            return Err(fileio::UNENDED_WRITE.into());
        }
        refuse_unended(app, false, path)?;
    }
    let occupied = (automatic && app.services.host_bridge).then(|| other_host_names(app, Some(uid)).collect::<HashSet<_>>());
    // The flow's write this save runs, if any: its result is reported by the write's id. A copy is not the write of a
    // save whose comparison has answered and that has not gone on yet.
    #[cfg(not(target_arch = "wasm32"))]
    let runs_flow = (plan.retargets() || !checking(app, uid)) && !app.background.has_flow(uid);
    #[cfg(not(target_arch = "wasm32"))]
    let write_id = app.saves.flows.get(&uid).filter(|_| runs_flow).and_then(SaveFlow::running_write);
    #[cfg(not(target_arch = "wasm32"))]
    let flow = write_id.is_some();
    #[cfg(target_arch = "wasm32")]
    let flow = false;
    // A copy or another app may have written the document's file since its save compared it, as while the save waited for
    // the document's jobs.
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(file) = &compared {
        // A Save As can give the document another file while a question is open: that file was not compared.
        if plan.path.as_deref().map(Path::new) != Some(file.path.as_path()) || changed_since_compared(&file.version, &file.path) {
            // The write that follows the new comparison may replace the same files and holds the same names.
            app.saves.free_names = names;
            let save = Overtaken { plan: &plan, params: &params, retry, path: file.path.clone(), flow, later: false };
            return compare_overtaken(app, uid, save);
        }
    }
    let own_file = own_target(app, uid, plan.path.as_deref(), compared.as_ref())?;
    let over_own = plan.path.as_deref().is_some_and(|path| own_file.is_at(path));
    // The written file's stamp, taken on the thread that wrote it, with the digest of the bytes
    // written to it.
    #[cfg(not(target_arch = "wasm32"))]
    let (stamp, stamped) = {
        let stamp = Arc::new(Mutex::new(None::<Wrote>));
        (Arc::clone(&stamp), stamp)
    };
    // A copy over the document's own file is read back after it is written: a save that compares the file meanwhile goes on
    // over it without a question, and the stamp taken then may be of a file another app has put there since.
    #[cfg(not(target_arch = "wasm32"))]
    let read_back = !plan.retargets()
        && plan.path.as_deref().map(Path::new).is_some_and(|path| {
            let own = app.session.active().and_then(|d| d.path.as_deref()).map(Path::new);
            own.is_some_and(|own| same_file(path, own)) && may_read(ScopeHandle::capture(), path)
        });
    let refused = plan.path.clone().unwrap_or_else(|| plan.name.clone());
    // The files the document was read from: the save asks before it replaces one. An automatic save, and one without a window to
    // ask in, is refused.
    let source_files = plan.lossy_source.clone().filter(|source| source.has_losses() && !quiet && !is_web(app) && replacement_window(app).is_ok());
    let mode = plan.mode;
    let (job, draft_note) = prepare_save(app, plan).map_err(|e| {
        report_write_error(app, false, &refused, &refusal_reason(&e));
        e.to_string()
    })?;
    let (retargets, target) = (job.plan().retargets(), job.plan().path.clone());
    let format = job.plan().format.id;
    let warnings: Vec<_> = draft_note.into_iter().map(str::to_owned).chain(job.known_warnings()).collect();
    // Only writes to a file can be played again. Fixed destinations keep the resolved format and
    // options. An in-place Save plays with the active document's own file, format and options.
    let recorded = if let Some(path) = target.as_deref().filter(|_| !is_web(app)) {
        let id = mode.command();
        let in_place = id == "document.save"
            && app.session.active().is_some_and(|st| !st.converted && !st.recovered && st.path.as_deref() == Some(path) && st.format == format);
        let mut recorded_params = json!({"path": path, "format": format, "options": job.recording_options()});
        if !in_place {
            recorded_params["useRememberedOptions"] = json!(false);
            if job.records_compression_for_write_only() {
                recorded_params["rememberCompression"] = json!(false);
            }
        }
        if let Some(modified) = params.get("modified") {
            recorded_params["modified"] = modified.clone();
        }
        match crate::panels::actions::WrittenStep::save(app, id, recorded_params, in_place) {
            Ok(step) => Some(step),
            Err(e) => {
                app.status(e.clone());
                return Err(e);
            }
        }
    } else {
        None
    };
    let label = match &target {
        Some(path) => format!("Saving {}", fileio::file_name(path)),
        None => "Saving".into(),
    };
    // Without a path the bytes come back to the caller: nothing to do in the background. While an
    // action records, the file is written before the command returns, so its step comes before the
    // edits that follow it, from the document it wrote.
    let enabled = app.session.prefs.background_save && target.is_some() && app.ui.recording.is_none();
    // The work writes the file; the copy makes it the document's own afterwards.
    let done = job.clone();
    // Capture the caller before background work leaves the request: it must never open a panel
    // or error dialog later, when answering_control has been reset.
    let by_control = app.automation_asked();
    // A save that automation asked for tells why it failed in the reply. One that a request only let go on, by answering
    // its question, tells the user.
    let told_in_reply = by_control && (app.file_asks.automated() || !app.dialog_work.after_reply());
    // Ask whether the save may replace files and resolve recent paths under the request's scope.
    let asked_scope = ScopeHandle::capture();
    // The watcher records the written file only when this scope may read it.
    #[cfg(not(target_arch = "wasm32"))]
    let finish_scope = asked_scope.clone();
    let location_refused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let refused_by_work = location_refused.clone();
    let own_path = target.clone();
    let save_write = app.services.save_write.clone().filter(|_| !is_web(app));
    let save_stream = app.services.save_stream.clone().filter(|_| job.streams() && !is_web(app));
    // A native file streams into the file as it is encoded (desktop; not to a download).
    let stream = app.services.stream_shared.clone().filter(|_| job.streams() && !is_web(app));
    let (exists, allowed) = checks_replaced(app);
    let known: Vec<String> = allowed.iter().chain(app.saves.written_beside.get(&uid).into_iter().flatten()).cloned().collect();
    // The progress window's Cancel: a save canceled before it replaces its file writes nothing.
    let progress = Progress::new();
    let (reporting, asked) = (progress.clone(), progress.clone());
    // The files the save wrote before it came to one another program had created, and those it wrote
    // when it ran before and stopped to ask.
    let mut finished_before = std::mem::take(&mut app.saves.finished_before);
    finished_before.retain(|(path, _)| allowed.contains(path));
    let finished = Arc::new(Mutex::new(Vec::new()));
    let finishing = finished.clone();
    let rewritten = finished_before.clone();
    let asks_losing = source_files.is_some();
    // The path that the document has for its file when the save goes there. The save may spell it in another way.
    #[cfg(not(target_arch = "wasm32"))]
    let own = app.session.documents().iter().find(|d| d.uid == uid && over_own).and_then(|d| d.path.clone());
    // Whether the save wrote that file.
    #[cfg(not(target_arch = "wasm32"))]
    let own_written = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(not(target_arch = "wasm32"))]
    let (document_file, wrote_own) = (own.clone(), Arc::clone(&own_written));
    let write_file = move |write: Writer| {
        // The writes before this one have ended.
        let own_file = own_path.as_deref().map_or_else(OwnTarget::default, |path| {
            let target = own_file.reaching(path);
            // The files per artboard and the linked images get their names from the encoder.
            if job.streams() { target } else { target.reaching_beside([path]) }
        });
        let mut own_refused = false;
        let mut observed = |p: &str, r: vectorcraft_engine::Result<()>| {
            own_refused = own_path.as_deref() == Some(p) && matches!(&r, Err(EngineError::ReadOnlyLocation(_)));
            r
        };
        // A streamed save writes the picked file alone and checks no others below.
        let streams = save_stream.is_some() || save_write.is_none() && stream.is_some();
        if let Some(path) = own_path.as_deref().filter(|_| streams) {
            let replaced = replaced_files(exists.as_ref(), path, &known, [path]);
            if !replaced.is_empty() {
                return Ok(json!({ "replaces": replaced }));
            }
        }
        let mut refused = None;
        // Another version of the document's file is there than the one the save compared.
        let mut overtaken = false;
        let mut free = Vec::new();
        let check = |paths: &[&str], content_named: Range<usize>, untouched: &[usize]| {
            if let Some(error) = occupied.as_ref().and_then(|occupied| check_host_outputs(paths, content_named, occupied)) {
                refused = Some(error);
                return Some(Value::Null);
            }
            let path = job.plan().path.as_deref().unwrap_or_default();
            let writes = paths.iter().enumerate().filter(|(i, _)| untouched.binary_search(i).is_err()).map(|(_, p)| *p);
            // The question includes files the document was read from with losses if the save would replace them.
            let source = job.plan().lossy_source.as_ref();
            let loses = |p: &str| source.is_some_and(|source| source.lost(p).is_some());
            // The engine refuses the save after this check when it cannot ask about those losses.
            if !asks_losing && writes.clone().any(loses) {
                return None;
            }
            let replaces = |p: &str| !replaced_files(exists.as_ref(), path, &known, [p]).is_empty();
            let replaced: Vec<&str> = writes.clone().filter(|p| loses(p) || replaces(p)).collect();
            if replaced.is_empty() {
                // Before the first file is written, so that a refusal leaves no part of the save.
                if let Some(error) = writes.clone().find_map(|p| own_file.check(p).err()) {
                    overtaken = own_file.is_compared();
                    refused = Some(error.to_string());
                    return Some(Value::Null);
                }
                free.push(FreeNames::note(exists.as_ref(), path, &known, writes));
                return None;
            }
            Some(json!({ "replaces": replaced }))
        };
        // A file that was free is checked again right before it is written, and its writer only creates
        // it: when another program has created it by then, the save stops there and asks. A file that
        // the save wrote when it ran before, which may have changed since the OK, is checked again too.
        let mut done_files = Vec::new();
        let mut late = None;
        // The place of the version that the write of the document's file noted. The files after it do not change it.
        #[cfg(not(target_arch = "wasm32"))]
        let mut own_newest = own_file.newest();
        let changed = |p: &str| {
            let was = rewritten.iter().find(|(path, _)| path == p);
            was.is_some_and(|(_, was)| version_of(p).is_some_and(|now| was.as_ref() != Some(&now)))
        };
        let mut put = |p: &str, write: &mut dyn FnMut() -> vectorcraft_engine::Result<()>| {
            if changed(p) || fileio::expects_new(p) && exists.as_ref().is_some_and(|exists| exists(p)) {
                late = Some(p.to_string());
                return Err(EngineError::Cancelled);
            }
            own_file.check(p)?;
            let (written, taken) = own_file.replacing(p, || fileio::asking_if_taken(write));
            #[cfg(not(target_arch = "wasm32"))]
            if own_path.as_deref() == Some(p) {
                own_newest = own_file.newest();
            }
            if taken && written.is_err() {
                late = Some(p.to_string());
                return Err(EngineError::Cancelled);
            }
            written?;
            done_files.push((p.to_string(), version_of(p)));
            Ok(())
        };
        // The digest of the bytes written to the document's file, taken as they are written.
        let mut digest = None::<[u8; 32]>;
        let mut note = |p: &str, success, d: Option<[u8; 32]>| {
            if own_path.as_deref() == Some(p) {
                digest = d;
            }
            own_file.written_after(p, success, || d);
        };
        let r = match (save_stream, save_write, stream) {
            (Some(stream), _, _) => job.write_streamed(&mut |p, fill| {
                put(p, &mut || {
                    let mut hash = None;
                    let r = stream(p, &mut digesting_fill(&mut own_file.checking_fill(p, &mut *fill), &mut hash));
                    let digest = hash.map(|h| h.finalize().into());
                    job.note_digest(digest);
                    note(p, r.is_ok(), digest);
                    observed(p, r)
                })
            }),
            (_, Some(write), _) => job.write_unless_with_content_names(check, |p, b| {
                put(p, &mut || {
                    let digest = Some(content_digest(b));
                    let r = write(p, b);
                    note(p, r.is_ok(), digest);
                    observed(p, r)
                })
            }),
            (_, _, Some(stream)) => job.write_streamed(&mut |p, fill| {
                put(p, &mut || {
                    let mut hash = None;
                    let r = stream(p, &mut digesting_fill(&mut own_file.checking_fill(p, &mut *fill), &mut hash));
                    let digest = hash.map(|h| h.finalize().into());
                    job.note_digest(digest);
                    note(p, r.is_ok(), digest);
                    r.map_err(writer_error)
                })
            }),
            _ => job.write_unless_with_content_names(check, |p, b| {
                put(p, &mut || {
                    let digest = Some(content_digest(b));
                    let r = write(p, b);
                    note(p, r.is_ok(), digest);
                    r.map_err(writer_error)
                })
            }),
        };
        let r = match late {
            Some(p) => {
                let mut out = json!({ "replaces": [p] });
                if let Some(path) = own_path.as_ref().filter(|path| done_files.iter().any(|(p, _)| p == *path)) {
                    out["path"] = json!(path);
                }
                *finishing.lock().unwrap_or_else(PoisonError::into_inner) = done_files;
                Ok(out)
            }
            None if overtaken || own_file.is_compared() && matches!(&r, Err(EngineError::ChangedOnDisk)) => {
                *finishing.lock().unwrap_or_else(PoisonError::into_inner) = done_files;
                return Ok(json!({ OVERTAKEN: true }));
            }
            None => r,
        };
        if let Some(error) = refused {
            return Err(error);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = job.plan().path.as_deref()
            // A save can fail after it put this file in place, as at a later file.
            && r.as_ref().map_or_else(|_| fileio::placed(path).is_some(), |v| v.get("replaces").is_none() || v.get("path").is_some())
        {
            // A copy over another name of the document's file can have put a file of its own there.
            let is_own = document_file.as_deref().is_some_and(|own| fileio::same_file(path, own));
            wrote_own.store(is_own, std::sync::atomic::Ordering::Relaxed);
            let stamp = written_stamp(Path::new(path), digest, || read_back || fileio::is_given_up());
            *stamped.lock().unwrap_or_else(PoisonError::into_inner) = stamp.map(|s| (s, digest, own_newest));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = digest;
        match r {
            // Nothing written: the file is as it was.
            Err(EngineError::Cancelled) => Ok(json!({ "cancelled": true })),
            r => r.map_err(|e| {
                if let EngineError::ReadOnlyLocation(reason) = &e {
                    refused_by_work.store(own_refused, std::sync::atomic::Ordering::Relaxed);
                    if !by_control {
                        return reason.clone();
                    }
                }
                e.to_string()
            }),
        }
    };
    let held = names.clone();
    let work = move |write: Writer| held.run(|| progress::scope(&reporting, || write_file(write)));
    let failed = target.clone().unwrap_or_default();
    // The status line before the save starts: on the worker, the save sets one line ("<label>…")
    // right after this; written right away, it sets none before `then` runs.
    // A copy that waits in the queue notes it when it starts.
    let (sets, started_line) = (std::rc::Rc::new(std::cell::Cell::new(app.ui.status_sets)), format!("{label}…"));
    let starting_sets = sets.clone();
    // The read-only fallback's picker takes over the save: its end is the save's end.
    let handed = std::rc::Rc::new(std::cell::Cell::new(false));
    let handing = handed.clone();
    let outcome = move |app: &mut VectorcraftApp, r: Result<Value, String>| {
        let mut retry = retry;
        #[cfg(not(target_arch = "wasm32"))]
        let r = if let Some(file) = compared.as_ref().filter(|_| r.as_ref().is_ok_and(|r| r.get(OVERTAKEN).is_some())) {
            if asked.cancelled() {
                Ok(json!({ "cancelled": true }))
            } else {
                let written = written_so_far(&finished, &mut finished_before, &[]);
                let allowance = Allowance { files: allowed.clone(), free: names.clone(), ..Allowance::default() };
                let save = Overtaken { plan: done.plan(), params: &params, retry: retry.take(), path: file.path.clone(), flow, later: true };
                let r = go_on_overtaken(app, uid, save, (allowance, written), reverts, (asked_scope.clone(), by_control));
                if r.is_ok() {
                    handing.set(true);
                    // The line that says the file is being saved.
                    if app.ui.status == started_line && background::status_unchanged(app, sets.get(), &started_line) {
                        app.status("");
                    }
                    left_queue(app, uid, &r);
                    return r;
                }
                r
            }
        } else {
            r
        };
        if r.is_err()
            && location_refused.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(retry) = retry.take()
            && let Some(r) = retry.instead(app, uid)
        {
            handing.set(true);
            #[cfg(not(target_arch = "wasm32"))]
            left_queue(app, uid, &r);
            return r;
        }
        // Not written: the document keeps its file, format and modified state, and the user is told,
        // once for a refused automatic save ([`crate::autosave::save_ended`]).
        let quiet = crate::autosave::save_ended(app, uid, &failed, r.as_ref().err().map(String::as_str));
        let mut r = r.inspect_err(|e| {
            if !told_in_reply && !quiet {
                report_write_error(app, false, &failed, e);
            }
        })?;
        // Canceled before the file was replaced: the document keeps its file, format and modified
        // state.
        if r.get("cancelled").and_then(Value::as_bool) == Some(true) {
            // A line set since Cancel Save (another command's, another job's) stays.
            let owned = cancel_line_shown(app);
            if owned || background::status_unchanged(app, sets.get(), &started_line) {
                app.status(SAVE_CANCELED);
            }
            if owned {
                app.background.save_cancel_line = Some(app.ui.status_sets);
            }
            return Ok(r);
        }
        // Not saved either: asked first, or on the way to a file that was free until then.
        if let Some(files) = r.get("replaces").and_then(Value::as_array) {
            let files: Vec<String> = files.iter().filter_map(Value::as_str).map(str::to_string).collect();
            // The question names the files that changed, so its OK allows them as they are then.
            let written = written_so_far(&finished, &mut finished_before, &files);
            #[cfg(not(target_arch = "wasm32"))]
            let compared = compared_as_written(compared, &written);
            let (losing, params) = losing_save(source_files.as_ref(), &files, params);
            let then = save_again(mode, params, retry, automatic, compared, reverts);
            let known = (allowed.as_slice(), names);
            let mut asked = ask_to_replace_files(app, uid, (&files, &losing), known, written, then, (asked_scope, by_control))?;
            // `finish` takes in the version of the document's own file that was written.
            if let Some(path) = r.get("path") {
                asked["path"] = path.clone();
            }
            return Ok(asked);
        }
        // The document may have closed meanwhile: the file is written all the same.
        let not_updated = asked_scope.clone().run(|| done.complete(&mut app.session, uid));
        fileio::add_save_warnings(&mut r, not_updated);
        if let Some(note) = draft_note {
            prepend_save_note(&mut r, note);
        }
        let path = r["path"].as_str().unwrap_or_default().to_string();
        crate::autosave::save_written(app, uid, &path);
        if retargets {
            crate::unsaved::save_written(app, uid);
            asked_scope.run(|| {
                crate::unsaved::save_goes_on(app, uid, by_control);
                note_recent(app, &path);
            });
            // The files written beside the document's file, which its next save replaces.
            let beside = ["files", "linked"].iter().flat_map(|k| r[*k].as_array().into_iter().flatten()).filter_map(Value::as_str);
            let beside: Vec<String> = beside.filter(|p| *p != path).map(str::to_string).collect();
            app.saves.written_beside.insert(uid, beside);
        }
        // A line set while the file was written (another command's, another job's) stays. A Cancel
        // that came once the file was being replaced said it was canceled: the file is saved, which
        // replaces that line while it is still shown, and only then.
        let owned = asked.cancelled() && cancel_line_shown(app);
        if owned || background::status_unchanged(app, sets.get(), &started_line) {
            report_saved(app, &path, &r);
        }
        if owned {
            app.background.save_cancel_line = Some(app.ui.status_sets);
        }
        // After the status: a recording whose steps no longer fit names its limit there.
        if let Some(step) = recorded {
            step.journal(app);
        }
        Ok(r)
    };
    #[cfg(not(target_arch = "wasm32"))]
    let late = {
        let (stamp, scope) = (Arc::clone(&stamp), finish_scope.clone());
        move |app: &mut VectorcraftApp, _: &Result<Value, String>| {
            let wrote = stamp.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(own) = own.filter(|_| own_written.load(std::sync::atomic::Ordering::Relaxed)) {
                ended_late(app, (uid, &own), &scope, wrote);
            }
        }
    };
    let then = move |app: &mut VectorcraftApp, r: Result<Value, String>| {
        let out = outcome(app, r);
        // The desktop's flow ends with the write, unless the read-only fallback's picker took the save over.
        #[cfg(not(target_arch = "wasm32"))]
        if !handed.get() {
            // The stamp of a save that the app gave up on stays for the late result ([`ended_late`]).
            let wrote = written_path(&out).and_then(|_| stamp.lock().unwrap_or_else(PoisonError::into_inner).take());
            finish(app, uid, retargets, finish_scope.clone(), &out, (write_id, wrote), reverts);
        }
        out
    };
    let source = app.session.active().filter(|st| retargets && st.uid == uid).map(|st| st.doc.clone());
    let own_file = target.clone().filter(|_| retargets);
    let queued_label = label.clone();
    let start = move |app: &mut VectorcraftApp| {
        starting_sets.set(app.ui.status_sets);
        let r = background::run_saving(app, enabled, label, uid, progress, work, then)?;
        if r["background"] == true {
            app.background.note_save(source, own_file, flow);
            #[cfg(not(target_arch = "wasm32"))]
            app.background.note_late(late);
            if over_own {
                app.background.note_over_own(uid);
            }
            tell_saving_files(app);
        }
        Ok(r)
    };
    #[cfg(not(target_arch = "wasm32"))]
    let behind = copies && (app.background.queued_for(uid) || !enabled && background::queues(app, Waits::Document));
    #[cfg(target_arch = "wasm32")]
    let behind = false;
    let mut r = if behind {
        let r = background::queue(app, Waits::Document, background::Kind::Save, queued_label, start)?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            app.background.queued_copy();
            if flow {
                app.background.queued_flow();
            }
        }
        r
    } else {
        start(app)?
    };
    if let Some(path) = target.filter(|_| r.get("path").is_none()) {
        r["path"] = json!(path);
    }
    if r.get("background").and_then(Value::as_bool) == Some(true) {
        r["format"] = json!(format);
        r["warnings"] = json!(warnings);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::{LOSING_EXPORT, LOSING_SAVE, NO_FILE_TO_SAVE, SaveMode, losing_note, losing_question, plan, plan_acknowledged, write_plan};
    use crate::{Services, VectorcraftApp};

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_write_given_up_on_while_taking_the_stamp_checks_the_bytes() {
        let dir = vectorcraft_testkit::TempDir::new("save-stamp-read-back");
        let path = dir.join("own.svg");
        for changed in [false, true] {
            std::fs::write(&path, b"saved").unwrap();
            let digest = super::content_digest(b"saved");
            let stamp = super::written_stamp(&path, Some(digest), || {
                if changed {
                    std::fs::write(&path, b"other bytes").unwrap();
                }
                true
            });
            assert_eq!(stamp.is_some(), !changed);
        }
        let stamp = super::written_stamp(&path, Some([0; 32]), || {
            std::fs::remove_file(&path).unwrap();
            false
        });
        assert!(stamp.is_some());
    }

    /// A save given up on that may not read its file gets the stamp of the file that it put in place, also when another
    /// program has written the file by then. A writer that tells of no such file gives no stamp.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_late_write_that_may_not_read_its_file_has_the_stamp_of_what_it_wrote() {
        use vectorcraft_engine::cmd::fileio::{WriteJob, write_save_file};
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let dir = vectorcraft_testkit::TempDir::new("save-stamp-write-only");
        let path = dir.join("own.svg");
        let roots = AutomationRoots::new(&[], &[&dir]).unwrap();
        for (by_engine, changed) in [(true, false), (true, true), (false, false)] {
            let (ours, stamp) = WriteJob::unique().run(|| {
                confine(roots.as_ref(), || {
                    if by_engine {
                        write_save_file(path.to_str().unwrap(), b"saved").unwrap();
                    } else {
                        std::fs::write(&path, b"saved").unwrap();
                    }
                    let ours = super::FileStamp::of(&std::fs::metadata(&path).unwrap());
                    let stamp = super::written_stamp(&path, Some(super::content_digest(b"saved")), || {
                        if changed {
                            std::fs::write(&path, b"other bytes").unwrap();
                        }
                        true
                    });
                    (ours, stamp)
                })
            });
            assert!(stamp == by_engine.then_some(ours), "by the engine: {by_engine}, changed: {changed}");
        }
    }

    /// A save that ends in the background after Revert read a newer version of the file leaves that one as the
    /// document's version. Without a Revert since it started, its own version is the document's.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_that_ends_after_a_revert_keeps_the_version_that_was_read() {
        let folder = vectorcraft_testkit::TempDir::new("save-ends-after-revert");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": path})).unwrap();
        let newer = std::fs::read(&own).unwrap();
        app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
        app.run("document.save", json!({"path": path})).unwrap();
        let (uid, reverts) = app.session.active().map(|st| (st.uid, st.reverts)).unwrap();
        let wrote = (super::FileStamp::at(&own).unwrap(), Some(super::content_digest(&std::fs::read(&own).unwrap())), 0);
        std::fs::write(&own, newer).unwrap();
        app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        for (started, changed) in [(reverts, false), (reverts + 1, true)] {
            super::note_own_version(&mut app, uid, &Ok(json!({"path": path})), Some(wrote), started);
            assert_eq!(app.session.active().unwrap().own_file().unwrap().changed(), changed, "reverts: {started}");
        }
    }

    /// The watcher takes the version of a save given up on when that save ends, but not after a later save, also when both
    /// wrote the same bytes. The first save here may not read the file, so its version has no digest.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_late_save_leaves_the_version_of_a_later_one_with_the_same_bytes() {
        let folder = vectorcraft_testkit::TempDir::new("save-ends-late");
        let own = folder.join("own.svg");
        let path = own.to_string_lossy().into_owned();
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": path})).unwrap();
        super::engine_saves(&mut app);
        let uid = app.session.active().unwrap().uid;
        let digest = super::content_digest(&std::fs::read(&own).unwrap());
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[&folder]).unwrap();
        let scope = vectorcraft_engine::file_access::confine(roots.as_ref(), super::ScopeHandle::capture);
        for later in [true, false] {
            let cell = app.session.active().unwrap().own_file_cell();
            let wrote = (super::FileStamp::at(&own).unwrap(), Some(digest), cell.newest());
            if later {
                cell.set(super::OwnFile::just_written(&path, digest).unwrap());
            }
            super::ended_late(&mut app, (uid, &path), &scope, Some(wrote));
            assert_eq!(super::wait_for_contents(&app).is_some(), later, "a later save: {later}");
        }
    }

    /// The questions asked before replacing the file a document was read from show the import's
    /// warnings in the interface language: three of them, and how many more there are.
    #[test]
    fn the_questions_about_replacing_a_file_translate_what_opening_it_left_out() {
        const LOSS: &str = "shadings of an unknown type were left out";
        let de = crate::i18n::shared().from_code("de").expect("German is a catalog");
        let shown = format!("“{}”", crate::i18n::message(de, LOSS));
        assert!(!shown.contains(LOSS), "the German catalog has the warning's row");
        let questions = |losses: usize| {
            let losses = vec![LOSS.to_string(); losses];
            crate::i18n::in_language(de, || {
                let [export, save] = [LOSING_EXPORT, LOSING_SAVE].map(|text| losing_note(text, "/art/a.pdf", &losses));
                [losing_question("/art/a.pdf", &losses).1, export, save]
            })
        };
        let three = [shown.as_str(); 3].join("; ");
        let more = "{list} and {n} more";
        assert!(crate::i18n::has(de, more), "the German catalog has the row for the rest");
        let two_more = crate::i18n::fmt(crate::i18n::tr(de, more), &[("list", &three), ("n", "2")]);
        for (losses, what) in [(1, shown), (3, three), (5, two_more)] {
            for question in questions(losses) {
                assert!(question.contains(&format!("({what})")), "{question}");
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_newer_save_allowance_decides_for_each_path() {
        use super::{Allowance, fileio};

        let mut older = Allowance {
            files: vec!["free.eps".into(), "allowed.eps".into()],
            finished: vec![("free.eps".into(), None), ("allowed.eps".into(), None)],
            ..Allowance::default()
        };
        older.free.run(|| fileio::expect_new("finished.eps"));
        let newer = Allowance {
            files: vec!["allowed.eps".into(), "finished.eps".into()],
            finished: vec![("finished.eps".into(), None)],
            ..Allowance::default()
        };
        newer.free.run(|| fileio::expect_new("free.eps"));

        older.join(newer);

        assert_eq!(older.files, ["allowed.eps", "finished.eps"]);
        assert_eq!(older.finished, [("finished.eps".to_owned(), None)]);
        assert_eq!(older.free.take(), ["free.eps"]);
    }

    /// The answer to the question about a file is a list that a save takes, also beside a full list or
    /// one that a save refuses.
    #[test]
    fn the_answer_about_a_file_is_a_list_that_a_save_takes() {
        use super::{acknowledging, fileio::MAX_ACKNOWLEDGED};

        let path = |name: &str| std::env::temp_dir().join(name).to_string_lossy().into_owned();
        let (source, other) = (path("source.svg"), path("other.svg"));
        let answer = |before: serde_json::Value| acknowledging(&json!({"acknowledgeLoss": before}), [source.clone()])["acknowledgeLoss"].clone();
        assert_eq!(answer(json!(false)), json!([source]));
        assert_eq!(answer(json!([other])), json!([source, other]));
        assert_eq!(answer(json!([other, 42])), json!([source]));
        let full = answer(json!(vec![other; MAX_ACKNOWLEDGED]));
        assert_eq!((&full[0], full.as_array().map(Vec::len)), (&json!(source), Some(MAX_ACKNOWLEDGED)));
    }

    #[test]
    fn a_saved_step_can_plan_a_lossy_overwrite_with_a_legacy_loss_answer() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        let source = std::env::temp_dir().join("lossy-source.svg").to_string_lossy().into_owned();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(source.clone());
        st.import_losses = vec!["hidden layers".into()];
        let params = json!({"path": source, "acknowledgeLoss": "true"});

        app.session.set_replaying(true);
        let first = plan_acknowledged(&app, SaveMode::SaveAs, &params).unwrap();
        assert_eq!(first.path.as_deref(), Some(source.as_str()));

        app.session.set_replaying(false);
        let error = plan_acknowledged(&app, SaveMode::SaveAs, &params).unwrap_err();
        assert!(error.contains("`acknowledgeLoss` must be true, false or a list"), "{error}");
    }

    #[test]
    fn save_path_picker_reports_failure_and_keeps_cancellation_silent() {
        use super::{Owner, PickRequest, PickedName, ask_save_path, file_asks};

        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let picker = crate::tests::picks::scripted(&mut app);
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        let ask = |app: &mut VectorcraftApp| {
            ask_save_path(
                app,
                PickRequest::save("font specimen").file_name("Proof.pdf"),
                Owner::Document,
                PickedName::with_extension("pdf", true),
                |path| Ok(path.to_string_lossy().into_owned()),
                None::<fn(&mut VectorcraftApp, &str)>,
                |_, _| panic!("the picker returned no path"),
            )
        };

        assert_eq!(ask(&mut app), json!({"pending": "fileDialog"}));
        let error = "The specimen save picker failed.";
        picker.fail(error);
        file_asks::poll(&mut app);
        assert_eq!(app.ui.status, error);

        assert_eq!(ask(&mut app), json!({"pending": "fileDialog"}));
        let status_sets = app.ui.status_sets;
        picker.cancel();
        file_asks::poll(&mut app);
        assert_eq!(app.ui.status_sets, status_sets);
    }

    /// The wake check fails until a comparison thread wakes the window.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_missing_save_comparison_wake_does_not_wait_forever() {
        let app = VectorcraftApp::new(Session::new(), Services::default());
        let missing = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::wait_for_compare_wakes(&app, 1)));
        let woke = super::wake_from(&app, super::COMPARE_THREAD);
        super::wait_for_compare_wakes(&app, 1);
        assert!(missing.is_err(), "the wait for a wake no comparison owes fails");
        assert_eq!(woke, 1, "a comparison's thread woke the window");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_comparison_key_dropped_by_a_failed_spawn_owes_no_wake() {
        let mut key = super::save_key(1);
        key.observe();
        let would_compare = {
            let worker_key = key.clone();
            move || drop(worker_key)
        };
        drop(would_compare);
        let question_key = key.clone();
        assert!(!question_key.take_comparison_wake(), "only the caller holds a copy of the comparison key");
    }

    /// Outside the web, a save that names no file is refused: nothing is written and the document
    /// stays modified (#11305).
    #[test]
    fn a_save_that_names_no_file_is_refused_outside_the_web() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let picker = crate::tests::picks::scripted(&mut app);
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        let st = app.session.active_mut().unwrap();
        st.path = Some("/art/poster.vectorcraft".into());
        st.converted = true;
        let pathless = plan(&app, SaveMode::Save, &json!({})).unwrap();
        assert_eq!(pathless.path, None);
        assert_eq!(write_plan(&mut app, pathless, json!({}), None, false, None), Err(NO_FILE_TO_SAVE.to_string()));
        assert!(picker.written().is_empty());
        assert!(app.session.active().unwrap().is_dirty());
    }
}
