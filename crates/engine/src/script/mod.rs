//! Running a script: `script.run`, `script.stop` and the job behind them.
//!
//! A run works on its own copy of the open documents and the session state commands change (the
//! working copy). Between two slices of a run, the session holds the state as it was before the
//! run: what is drawn, what a read-only command returns and what Data Recovery copies never show a
//! script's unfinished work. Each slice swaps the working copy in, advances the interpreter by one
//! measured slice of fuel and swaps it out. A commit makes the working copy the session's state,
//! with one undo step for each document whose art changed. A rollback drops the working copy.
//!
//! While a job exists, [`Session::execute`] refuses any command that can edit, select, save or give
//! a document a new revision, and the tool events are refused the same way (the mutation lease).
//! The script's own commands run through [`Session::execute`] inside a slice, each with its own
//! parameter checks, enabled rule, undo history and journal entry, and a command that fails leaves
//! no trace of itself. Inside a run, `edit.undo` reaches only steps the script made.
//!
//! Files a script's commands saved or exported before it failed stay written, and the failure names
//! them. Ids given out in a run are never given out again for a document, also after an in-run
//! undo or a rollback.
//!
//! The values here are VectorCraft's own limits: [`MAX_SOURCE_BYTES`], [`DEFAULT_FUEL`],
//! [`MAX_FUEL`], [`SLICE_FUEL`], [`HEAP_BYTES`], [`MAX_HOST_CALLS`], [`GROWTH_OBJECTS`],
//! [`GROWTH_BYTES`], [`MAX_CONTINUES`], [`MAX_LOG_LINES`], [`MAX_LOG_BYTES`], [`MAX_ARGS_BYTES`],
//! and the 64 levels, 16 MiB and 1,048,576 entries of [`vectorcraft_js::DataLimits`]'s default,
//! and the console's ([`console`]).
//!
//! Before a run starts, its preprocessor lines are read ([`include`]): included files take the
//! place of their lines, and an error in one is reported at its own file, line and column.
//! `$.evalFile(file)` runs another file in the same global environment and gives its last value,
//! `$.fileName` is the file of the code that reads it (the file being run for code that `eval` or
//! `Function` compiled) and `$.includePath` the `#includepath` list.
//!
//! A run writes to the Script Console with `$.write` and `$.writeln`, and `vc.log` adds a line
//! there too. The session's console gets a start line, the run's output, its uncaught error, an end
//! line and a report line; the run's report holds its own output and error, its time, its host
//! calls by kind and its slowest commands. The rest of `$`, and the global `localize` and
//! `toSource`, are in [`dollar`].
//!
//! `alert`, `confirm` and `prompt` open dialogs ([`dialogs`]): in the app the run waits for the
//! person's answer, and a run with nobody to ask takes its answers from `script.run`'s `answers`.
//!
//! `File` and `Folder` read files inside the script's own folder, and write in the run's temporary
//! folder, the script's data folder and what a person allowed it in a file dialog ([`files`]).
//!
//! A script with `#targetengine name` runs in that named engine, which the session keeps with the
//! globals its runs leave, at most [`MAX_ENGINES`] of them with [`ENGINE_HEAP_BYTES`] of heap each
//! (VectorCraft's own limits). A script without the line, or with `main`, gets a new realm for each
//! run. An engine keeps no document and no run: its host functions reach the run through a link
//! that holds the run's host only while the run goes on. An error, a limit or a stop puts the
//! documents back and keeps the engine's globals; an internal error drops the engine. `export` and
//! `import` give a script the values and functions of another engine ([`calls`]).
//!
//! A run in a named engine can show ScriptUI palettes ([`palettes`]), which stay open after it and
//! whose events run as runs of their own in that engine, one at a time once no run is going. A run
//! of that engine whose own code calls `update()` handles the waiting events inside the run
//! instead. A palette closes with its engine.
//!
//! `Document.print` to a printer prepares its job in memory; the session holds the jobs of a run
//! only after the run's changes are kept, for the frontend to send once the person approves them
//! ([`printing`]).
//!
//! `app.saveWorkspace` and the other workspace methods change the run's copy of the frontend's
//! workspaces; the session holds the changes of a run that is kept, for the frontend to make
//! ([`workspaces`]).
//!
//! Local time in a script is that of [`Session::script_local_offset`], the computer's by default
//! ([`local_time`]).

pub mod actions;
mod calls;
pub mod dialogs;
pub mod dom;
pub mod palettes;
pub mod scriptui;
pub(crate) mod user_text;

#[cfg(test)]
pub(crate) use calls::Step as CallStep;
pub use vectorcraft_script::{
    API_FEATURES, API_VERSION, DEFAULT_FUEL, DialogAnswer, DialogKind, GROWTH_BYTES, GROWTH_OBJECTS, HEAP_BYTES, KEPT_MAP_BYTES, MAX_ARGS_BYTES,
    MAX_CONTINUES, MAX_ENGINE_CODE, MAX_FUEL, MAX_HOST_CALLS, MAX_LOG_BYTES, MAX_LOG_LINES, MAX_SOURCE_BYTES, MAX_WRITTEN, SLICE_FUEL,
    SLOWEST_COMMANDS, ScriptDialog, ScriptPalette, ScriptUiDialog, UiEvent, UiKind, UiValue, Waiting, console, dollar, files, folder, include,
    local_time, printing, refused_to_scripts, startup, workspaces,
};
use vectorcraft_script::{
    Counts, KeptMaps, NO_RUN, Written, bump, clock, data_size, dollar_object, each_line, end_flush_error, ending, error_text, failure_frame,
    failure_report, failure_text, function, growth_bytes, growth_objects, load_module, located, millis, preprocessor_error, result_limits, to_json,
    vc_log,
};
pub(crate) use vectorcraft_script::{Request, error_lines, refused_text, slowest, to_data, too_deep};
#[cfg(test)]
pub(crate) use vectorcraft_script::{
    TEST_BRIDGE_BYTES, TEST_ELAPSED, TEST_GROWTH, TEST_GROWTH_BYTES, TEST_JSINCLUDE, TEST_KEPT_MAP_BYTES, TEST_NO_CLOCK, TEST_RESULT_BYTES,
};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_js::{
    Data, DataLimits, HostError, HostItem, Interrupt, LimitKind, Limits, ModuleLimits, Options, Progress, Realm, RunError, RunErrorKind,
};

use crate::{
    Clipboard, DocState, DrawMode, EngineError, Journal, NodeId, PaintDefaults, Result, Session, cmd, command_specs, guard, history::Holds,
    waits_for_tool_edit,
};

/// The instructions the getters of a run that was stopped, or that ended outside a slice, may take
/// while its palettes are read (VectorCraft's own value, ten slices).
const ENDED_REFRESH_FUEL: u64 = 10 * SLICE_FUEL;

/// What the step of a run's one undo step is called.
pub const STEP_LABEL: &str = "Run Script";

/// Whether a script may not run the command `id` with `params`: one [`refused_to_scripts`] names, or
/// one that only reads what is outside the documents with some params and changes it with these:
/// `edit.colorSettings` given a setting, and `text.spelling.importDictionary` without `preview`. A
/// null setting changes nothing: a saved step reads it as left out, and other calls refuse it. The
/// same goes for a key that the command's params description does not name.
pub(crate) fn refused_call(id: &str, params: &Value) -> bool {
    let is_setting = |key: &str| crate::find_command(id).is_some_and(|spec| cmd::params::takes_key(spec.params, key));
    refused_to_scripts(id)
        || match id {
            "edit.colorSettings" => params.as_object().is_some_and(|p| p.iter().any(|(key, v)| !v.is_null() && is_setting(key))),
            "text.spelling.importDictionary" => params["preview"] != true,
            _ => false,
        }
}

// Not carried: a script runs on the thread of its session.
thread_local! {
    /// The running jobs of this thread's sessions. A job is held here, and not in its session,
    /// because it holds the interpreter, which stays on the thread that started it.
    static JOBS: RefCell<HashMap<u64, Job>> = RefCell::new(HashMap::new());
}

static NEXT_JOB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A session's hold on its running job: while one exists the lease is held. Dropping it ends the job.
/// It keeps the run's number and its name as console lines give it, so the run's console entry can
/// end when the job is gone.
#[derive(Debug)]
pub struct JobKey {
    id: u64,
    run: u64,
    name: Arc<str>,
}

impl Drop for JobKey {
    fn drop(&mut self) {
        let _ = JOBS.try_with(|jobs| {
            if let Ok(mut jobs) = jobs.try_borrow_mut() {
                jobs.remove(&self.id);
            }
        });
    }
}

fn with_job<T>(key: &JobKey, f: impl FnOnce(&mut Job) -> T) -> Option<T> {
    JOBS.with(|jobs| jobs.borrow_mut().get_mut(&key.id).map(f))
}

/// The most named engines (`#targetengine`) a session keeps.
pub const MAX_ENGINES: usize = 8;
/// The heap a named engine may use, with what it keeps between runs.
pub const ENGINE_HEAP_BYTES: usize = 64 << 20;
/// The engine of a script without `#targetengine`, which `#targetengine main` also names: a new
/// one for each run, never kept.
pub const MAIN_ENGINE: &str = "main";

/// A named engine: its interpreter, with the globals its runs left (`None` while a run has it),
/// the link its host functions use, its heap after its last run, and the source maps of the code
/// its earlier runs compiled.
struct Engine {
    name: String,
    realm: Option<Realm>,
    link: Link,
    heap: usize,
    maps: Rc<RefCell<KeptMaps>>,
}

/// A named engine taken for a run: its realm (`None` for an engine made now), its link and its
/// kept source maps.
type TakenEngine = (Option<Realm>, Link, Rc<RefCell<KeptMaps>>);

/// The named engines of one thread's sessions, by their key, each in the order they were made.
struct ThreadEngines {
    thread: std::thread::ThreadId,
    by_key: HashMap<u64, Vec<Engine>>,
}

impl ThreadEngines {
    fn new() -> Self {
        let thread = std::thread::current().id();
        released().insert(thread, Vec::new());
        Self { thread, by_key: HashMap::new() }
    }
}

impl Drop for ThreadEngines {
    fn drop(&mut self) {
        released().remove(&self.thread);
    }
}

// Not carried: a script runs on the thread of its session.
thread_local! {
    /// The named engines of this thread's sessions. They are held here, and not in their session,
    /// because they hold interpreters, which stay on this thread.
    static ENGINES: RefCell<ThreadEngines> = RefCell::new(ThreadEngines::new());
}

static NEXT_ENGINES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// For each thread that holds engines, the keys of the ones sessions let go of on another thread.
/// The thread drops them the next time it uses its engines; a thread that has ended has no entry,
/// since its engines ended with it.
static RELEASED_ENGINES: std::sync::LazyLock<std::sync::Mutex<HashMap<std::thread::ThreadId, Vec<u64>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

fn released() -> std::sync::MutexGuard<'static, HashMap<std::thread::ThreadId, Vec<u64>>> {
    RELEASED_ENGINES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Lets the engines with key `id` go, for `thread`, which holds them, to drop.
fn release_engines(thread: std::thread::ThreadId, id: u64) {
    if let Some(ids) = released().get_mut(&thread) {
        ids.push(id);
    }
}

/// A session's hold on its named engines: their key, and the thread that holds them once a run
/// made one. Dropping it drops them. The engines stay on that thread, so a session used on another
/// thread lets them go and starts there with none.
#[derive(Debug)]
pub struct EnginesKey(std::sync::Mutex<(u64, Option<std::thread::ThreadId>)>);

impl EnginesKey {
    pub(crate) fn new() -> Self {
        Self(std::sync::Mutex::new((NEXT_ENGINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed), None)))
    }

    /// The key of the session's engines on this thread.
    fn here(&self) -> u64 {
        let mut key = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let thread = std::thread::current().id();
        match key.1 {
            Some(t) if t != thread => {
                release_engines(t, key.0);
                *key = (NEXT_ENGINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed), Some(thread));
            }
            Some(_) => {}
            None => key.1 = Some(thread),
        }
        key.0
    }
}

impl Drop for EnginesKey {
    fn drop(&mut self) {
        let (id, thread) = *self.0.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(t) = thread.filter(|t| *t != std::thread::current().id()) {
            release_engines(t, id);
            return;
        }
        let gone = ENGINES.try_with(|engines| engines.try_borrow_mut().ok().and_then(|mut e| e.by_key.remove(&id)));
        drop(gone);
    }
}

fn with_engines<T>(key: &EnginesKey, f: impl FnOnce(&mut Vec<Engine>) -> T) -> T {
    let id = key.here();
    ENGINES.with(|engines| {
        let gone: Vec<Vec<Engine>> = {
            let mut here = engines.borrow_mut();
            let ids = released().get_mut(&here.thread).map(std::mem::take).unwrap_or_default();
            ids.iter().filter_map(|id| here.by_key.remove(id)).collect()
        };
        drop(gone);
        f(engines.borrow_mut().by_key.entry(id).or_default())
    })
}

/// Tests: the named engines this thread holds, for every session.
#[cfg(test)]
pub(crate) fn engines_on_this_thread() -> usize {
    ENGINES.with(|engines| engines.borrow().by_key.values().map(Vec::len).sum())
}

/// Tests: whether engines can still be let go for `thread`, which holds an entry while it lives.
#[cfg(test)]
pub(crate) fn releases_kept_for(thread: std::thread::ThreadId) -> bool {
    released().contains_key(&thread)
}

/// The heap of a named engine.
fn engine_heap() -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_ENGINE_HEAP.with(Cell::get) {
        return n;
    }
    ENGINE_HEAP_BYTES
}

/// The state a script changes that a rollback puts back.
struct World {
    swatch_renames: crate::swatch_state::Notifications,
    docs: Vec<DocState>,
    active: Option<usize>,
    paint: PaintDefaults,
    fill_active: bool,
    draw_mode: DrawMode,
    draw_inside: Option<NodeId>,
    draw_mode_picks: u64,
    clipboard: Clipboard,
    clipboard_copied: bool,
    repeater_geometry_clipboard: Option<Box<vectorcraft_doc::repeater::RepeaterGrid>>,
    untitled_counter: u32,
    menu: cmd::menucmds::MenuState,
    last_solid: crate::Color,
    last_gradient: crate::GradientPaint,
    recent_colors: Vec<crate::Color>,
    pending_paint: Option<crate::Paint>,
    choices: Choices,
    journal: Journal,
    /// The Concept to Vector jobs, and the number of the first job made after the run started.
    concept_jobs: std::collections::VecDeque<cmd::conceptvector::Job>,
    concept_from: u64,
    /// The preferences when the run started.
    start_prefs: crate::Prefs,
    /// The Caps Lock state when the run started.
    start_caps_lock: bool,
}

/// The choices outside the documents that a script's commands can change: the preferences, the
/// global edit options, the Select Similar Objects attribute, the recent URLs, the chosen gradient stop, freeform point and appearance
/// item, the Eyedropper's sample, the envelope defaults, the Repeater new Repeaters take their settings from, the Caps
/// Lock state, whether `view.capsLock` set it, and whether Overprint Preview turns on when the run ends.
#[derive(Clone)]
struct Choices {
    prefs: crate::Prefs,
    caps_lock: bool,
    caps_lock_set: bool,
    overprint_after_run: bool,
    eyedropper_sample: Option<cmd::appearance::Sample>,
    global_edit_options: cmd::globaledit::Options,
    select_similar: &'static str,
    recent_urls: Vec<String>,
    gradient_stop: Option<(usize, cmd::gradient::StopOwner)>,
    gradient_mid: Option<(usize, cmd::gradient::StopOwner)>,
    freeform_point: Option<(usize, cmd::gradient::StopOwner)>,
    active_appearance_item: Option<cmd::appearance::ActiveItem>,
    envelope_defaults: Option<(vectorcraft_doc::live::EnvelopeOptions, f64)>,
    repeater_last: Option<cmd::repeater::last::LastRepeater>,
}

impl Choices {
    fn of(s: &Session) -> Self {
        Self {
            prefs: s.prefs.clone(),
            caps_lock: s.caps_lock,
            caps_lock_set: s.caps_lock_set,
            overprint_after_run: s.overprint_after_run,
            eyedropper_sample: s.eyedropper_sample.clone(),
            global_edit_options: s.global_edit_options.clone(),
            select_similar: s.select_similar,
            recent_urls: s.recent_urls.clone(),
            gradient_stop: s.gradient_stop,
            gradient_mid: s.gradient_mid,
            freeform_point: s.freeform_point,
            active_appearance_item: s.active_appearance_item.clone(),
            envelope_defaults: s.envelope_defaults,
            repeater_last: s.repeater_last.clone(),
        }
    }

    fn put(self, s: &mut Session) {
        if self.prefs.trim_inner_stroke_lobes != s.prefs.trim_inner_stroke_lobes {
            vectorcraft_render::effects::stroke::set_trim_inner_lobes_by(self.prefs.trim_inner_stroke_lobes, s.setter);
        }
        s.prefs = self.prefs;
        s.caps_lock = self.caps_lock;
        s.caps_lock_set = self.caps_lock_set;
        s.overprint_after_run = self.overprint_after_run;
        s.eyedropper_sample = self.eyedropper_sample;
        s.global_edit_options = self.global_edit_options;
        s.select_similar = self.select_similar;
        s.recent_urls = self.recent_urls;
        s.gradient_stop = self.gradient_stop;
        s.gradient_mid = self.gradient_mid;
        s.freeform_point = self.freeform_point;
        s.active_appearance_item = self.active_appearance_item;
        s.envelope_defaults = self.envelope_defaults;
        s.repeater_last = self.repeater_last;
    }

    fn swap(&mut self, s: &mut Session) {
        use std::mem::swap;
        swap(&mut self.prefs, &mut s.prefs);
        swap(&mut self.caps_lock, &mut s.caps_lock);
        swap(&mut self.caps_lock_set, &mut s.caps_lock_set);
        swap(&mut self.overprint_after_run, &mut s.overprint_after_run);
        swap(&mut self.eyedropper_sample, &mut s.eyedropper_sample);
        swap(&mut self.global_edit_options, &mut s.global_edit_options);
        swap(&mut self.select_similar, &mut s.select_similar);
        swap(&mut self.recent_urls, &mut s.recent_urls);
        swap(&mut self.gradient_stop, &mut s.gradient_stop);
        swap(&mut self.gradient_mid, &mut s.gradient_mid);
        swap(&mut self.freeform_point, &mut s.freeform_point);
        swap(&mut self.active_appearance_item, &mut s.active_appearance_item);
        swap(&mut self.envelope_defaults, &mut s.envelope_defaults);
        swap(&mut self.repeater_last, &mut s.repeater_last);
    }
}

/// The preferences after a run: `current`, the session's, which the app may have changed while the
/// run went on, with each preference the run changed from `start` set to the run's value. A
/// preference the run emptied, which is then left out of the saved form, is left out of the result.
/// The values scripts store with `app.preferences` are merged the same way one key at a time, and the
/// perspective grid presets the run imported are added to the saved ones.
fn merged_prefs(start: &crate::Prefs, run: &crate::Prefs, current: &crate::Prefs) -> crate::Prefs {
    const MERGED_BELOW: [&str; 2] = ["scriptPreferences", "perspectivePresets"];
    let (Ok(Value::Object(start_json)), Ok(Value::Object(run_json)), Ok(Value::Object(mut out))) =
        (serde_json::to_value(start), serde_json::to_value(run), serde_json::to_value(current))
    else {
        return current.clone();
    };
    for key in start_json.keys().filter(|k| !MERGED_BELOW.contains(&k.as_str()) && !run_json.contains_key(*k)) {
        out.remove(key);
    }
    for (key, value) in run_json {
        if !MERGED_BELOW.contains(&key.as_str()) && start_json.get(&key) != Some(&value) {
            out.insert(key, value);
        }
    }
    let mut merged: crate::Prefs = serde_json::from_value(Value::Object(out)).unwrap_or_else(|_| current.clone());
    let script = &mut merged.script_preferences;
    for key in start.script_preferences.keys().filter(|k| !run.script_preferences.contains_key(*k)) {
        script.remove(key);
    }
    for (key, value) in &run.script_preferences {
        if start.script_preferences.get(key) != Some(value) {
            script.insert(key.clone(), value.clone());
        }
    }
    cmd::perspgrid::merge_run_presets(&start.perspective_presets, &run.perspective_presets, &mut merged.perspective_presets);
    merged
}

impl World {
    /// A working copy of the session's state: its documents, each with an undo history of its own
    /// that starts empty, and an empty journal.
    fn working(s: &Session) -> Self {
        let mut docs = s.docs.clone();
        for st in &mut docs {
            st.history.undo.clear();
            st.history.redo.clear();
            st.history.bookmarks.clear();
            st.history.start_swatch_prefix();
        }
        Self {
            swatch_renames: s.swatch_renames.working(),
            docs,
            active: s.active,
            paint: s.paint.clone(),
            fill_active: s.fill_active,
            draw_mode: s.draw_mode,
            draw_inside: s.draw_inside,
            draw_mode_picks: s.draw_mode_picks,
            clipboard: s.clipboard.clone(),
            clipboard_copied: s.clipboard_copied,
            repeater_geometry_clipboard: s.repeater_geometry_clipboard.clone(),
            untitled_counter: s.untitled_counter,
            menu: s.menu.clone(),
            last_solid: s.last_solid,
            last_gradient: s.last_gradient.clone(),
            recent_colors: s.recent_colors.clone(),
            pending_paint: s.pending_paint.clone(),
            choices: Choices::of(s),
            journal: s.journal.of_run(),
            concept_jobs: s.concept_jobs_snapshot(),
            concept_from: s.next_concept_job(),
            start_prefs: s.prefs.clone(),
            start_caps_lock: s.caps_lock,
        }
    }

    /// Exchanges this state with the session's.
    fn swap(&mut self, s: &mut Session) {
        use std::mem::swap;
        swap(&mut self.swatch_renames, &mut s.swatch_renames);
        swap(&mut self.docs, &mut s.docs);
        swap(&mut self.active, &mut s.active);
        swap(&mut self.paint, &mut s.paint);
        swap(&mut self.fill_active, &mut s.fill_active);
        swap(&mut self.draw_mode, &mut s.draw_mode);
        swap(&mut self.draw_inside, &mut s.draw_inside);
        swap(&mut self.draw_mode_picks, &mut s.draw_mode_picks);
        swap(&mut self.clipboard, &mut s.clipboard);
        swap(&mut self.clipboard_copied, &mut s.clipboard_copied);
        swap(&mut self.repeater_geometry_clipboard, &mut s.repeater_geometry_clipboard);
        swap(&mut self.untitled_counter, &mut s.untitled_counter);
        swap(&mut self.menu, &mut s.menu);
        swap(&mut self.last_solid, &mut s.last_solid);
        swap(&mut self.last_gradient, &mut s.last_gradient);
        swap(&mut self.recent_colors, &mut s.recent_colors);
        swap(&mut self.pending_paint, &mut s.pending_paint);
        self.choices.swap(s);
        swap(&mut self.journal, &mut s.journal);
        s.swap_concept_jobs(&mut self.concept_jobs);
    }
}

/// The commands that can change the clipboard and still fail, or still be put back because their
/// result cannot reach the script, and that do not put it back themselves. The clipboard can hold
/// a great deal, so a savepoint copies it only for these.
const CAN_FAIL_AFTER_COPYING: &[&str] = &[
    "action.batch",
    "artboard.copy",
    "artboard.cut",
    "clipboard.importSvg",
    "command.batch",
    "edit.copy",
    "edit.cut",
    "object.repeater.geometry.copy",
];

/// The commands that remove a document's undo history, or the document: a savepoint keeps a whole
/// copy of the histories for these. Any other command that removes or changes a step under the
/// newest undo or redo step and then fails ends the run ([`HISTORY_LOST`]).
const DROP_HISTORY: &[&str] = &["file.close", "file.closeAll", "document.close", "file.revert"];

/// A document's state before a command: everything but its undo history, which `mark` gives back,
/// or `whole` for the commands in [`DROP_HISTORY`].
struct SavedDoc {
    state: DocState,
    mark: crate::history::HistoryMark,
    whole: Option<crate::History>,
}

/// What one command may need to put back when it fails inside a run: the state of [`World`] the
/// command can reach.
pub(crate) struct Savepoint {
    swatch_renames: crate::swatch_state::Notifications,
    docs: Vec<SavedDoc>,
    active: Option<usize>,
    paint: PaintDefaults,
    fill_active: bool,
    draw_mode: DrawMode,
    draw_inside: Option<NodeId>,
    draw_mode_picks: u64,
    /// The clipboard, [`Session::clipboard_copied`] and [`Session::copies`].
    clipboard: Option<(Clipboard, bool, u64)>,
    repeater_geometry_clipboard: Option<Box<vectorcraft_doc::repeater::RepeaterGrid>>,
    untitled_counter: u32,
    menu: cmd::menucmds::MenuState,
    last_solid: crate::Color,
    last_gradient: crate::GradientPaint,
    recent_colors: Vec<crate::Color>,
    pending_paint: Option<crate::Paint>,
    choices: Choices,
    journal: usize,
    concept_jobs: std::collections::VecDeque<cmd::conceptvector::Job>,
    /// The plug-in events queued before the command ([`Session::plugin_events_mark`]).
    plugin_events: u64,
}

impl Savepoint {
    /// The state before command `id`. Until [`Savepoint::keep`] or [`Savepoint::restore`], the
    /// documents' undo histories let no step go.
    pub(crate) fn take(s: &mut Session, id: &str) -> Self {
        let whole = DROP_HISTORY.contains(&id);
        let docs = s
            .docs
            .iter_mut()
            .map(|st| {
                let history = std::mem::take(&mut st.history);
                let state = st.clone();
                st.history = history;
                let whole = whole.then(|| st.history.clone());
                SavedDoc { state, mark: st.history.mark(), whole }
            })
            .collect();
        Self {
            swatch_renames: s.swatch_renames.clone(),
            docs,
            active: s.active,
            paint: s.paint.clone(),
            fill_active: s.fill_active,
            draw_mode: s.draw_mode,
            draw_inside: s.draw_inside,
            draw_mode_picks: s.draw_mode_picks,
            clipboard: CAN_FAIL_AFTER_COPYING.contains(&id).then(|| (s.clipboard.clone(), s.clipboard_copied, s.copies)),
            repeater_geometry_clipboard: s.repeater_geometry_clipboard.clone(),
            untitled_counter: s.untitled_counter,
            menu: s.menu.clone(),
            last_solid: s.last_solid,
            last_gradient: s.last_gradient.clone(),
            recent_colors: s.recent_colors.clone(),
            pending_paint: s.pending_paint.clone(),
            choices: Choices::of(s),
            journal: s.journal.len(),
            concept_jobs: s.concept_jobs_snapshot(),
            plugin_events: s.plugin_events_mark(),
        }
    }

    /// Keeps what the command did: the histories' limits apply again.
    pub(crate) fn keep(self, s: &mut Session) {
        for saved in &self.docs {
            if let Some(st) = s.docs.iter_mut().find(|d| d.uid == saved.state.uid) {
                st.history.release(&saved.mark, Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
            }
        }
    }

    /// Puts back the state before the command. → `false` when an undo history could not be given
    /// back as it was (a step under the newest one was removed or changed in place, or its
    /// document was closed); the rest is put back all the same.
    pub(crate) fn restore(self, s: &mut Session) -> bool {
        let mut exact = true;
        let mut docs = Vec::with_capacity(self.docs.len());
        for SavedDoc { mut state, mark, whole } in self.docs {
            let now = s.docs.iter_mut().find(|d| d.uid == state.uid).map(|d| std::mem::take(&mut d.history));
            let holds = Holds::new(&state.doc, state.interaction.as_ref(), state.undo_group.as_ref());
            state.history = match (whole, now) {
                (Some(history), _) => history,
                (None, Some(mut history)) => {
                    exact &= history.put_back(mark, holds);
                    history
                }
                (None, None) => {
                    exact = false;
                    let mut history = crate::History::default();
                    history.put_back(mark, holds);
                    history
                }
            };
            docs.push(state);
        }
        s.swatch_renames = self.swatch_renames;
        s.docs = docs;
        s.active = self.active;
        s.paint = self.paint;
        s.fill_active = self.fill_active;
        s.draw_mode = self.draw_mode;
        s.draw_inside = self.draw_inside;
        s.draw_mode_picks = self.draw_mode_picks;
        if let Some((clipboard, copied, copies)) = self.clipboard {
            s.clipboard = clipboard;
            s.clipboard_copied = copied;
            s.copies = copies;
        }
        s.repeater_geometry_clipboard = self.repeater_geometry_clipboard;
        s.untitled_counter = self.untitled_counter;
        s.menu = self.menu;
        s.last_solid = self.last_solid;
        s.last_gradient = self.last_gradient;
        s.recent_colors = self.recent_colors;
        s.pending_paint = self.pending_paint;
        self.choices.put(s);
        s.journal.truncate(self.journal);
        s.restore_concept_jobs(self.concept_jobs);
        // The documents the command opened are closed again: plug-ins are not told of them.
        s.forget_plugin_opens_since(self.plugin_events);
        s.sync_front_profiles();
        exact
    }
}

/// The counters and the session a script's host functions share. Between slices `session` holds a
/// spare session; during a slice it holds the real one, because the interpreter cannot be given a
/// borrow of it.
struct Host {
    session: Rc<RefCell<Session>>,
    /// The counters and the state that need no session.
    run_host: Rc<vectorcraft_script::Host>,
    /// The run's state of the script object model (`app`).
    dom: dom::State,
    /// While a slice runs: the documents the interface has open ([`World::docs`] of the run's
    /// job), which a capture must not write over either. Empty between slices.
    interface_docs: RefCell<Vec<DocState>>,
    /// The index of each open document's active artboard as the run starts, by document uid. The
    /// view keeps that index while the run goes on, so the steps `app.doScript` plays act on it.
    active_artboards: Vec<(u64, usize)>,
    /// The artboards the Artboard tool had selected in the active document as the run starts (two or
    /// more), with that document's uid. The run gives the tool fresh state, which drops them, so the
    /// steps `app.doScript` plays read them here.
    artboard_picks: Option<(u64, Vec<usize>)>,
    /// The documents open when the run began as the person last left them, each with its own file
    /// and the file it was read from ([`crate::DocState::as_person_left`],
    /// [`crate::cmd::links::LinkBase::of_files`]), until the run's first command takes the files
    /// they link to from them ([`Host::linked`]).
    run_docs: RefCell<Vec<RunDoc>>,
    /// The files the documents open when the run began link to as the person left them
    /// ([`crate::file_access::ScriptGate::linked`]).
    linked: std::cell::OnceCell<crate::file_access::LinkedFiles>,
    /// The calls to functions of other named engines.
    engine_calls: calls::State,
}

/// A document open when a run began, with its own file and the file it was read from.
type RunDoc = (Arc<crate::Document>, Option<String>, Option<String>);

impl std::ops::Deref for Host {
    type Target = vectorcraft_script::Host;

    fn deref(&self) -> &Self::Target {
        &self.run_host
    }
}

/// The run a script's host functions act for. A named engine keeps its functions between runs, so
/// they find the run through this link, which holds the run's [`Host`] only while the run goes on.
type Link = Rc<RunLink>;

/// What a [`Link`] holds: the run's [`Host`], and in `run` its part that needs no session, for the
/// host functions of `vectorcraft-script`.
#[derive(Default)]
struct RunLink {
    host: RefCell<Option<Rc<Host>>>,
    run: vectorcraft_script::Link,
}

impl RunLink {
    /// Puts `host` in the place of the run the link held. → that run.
    fn replace(&self, host: Option<Rc<Host>>) -> Option<Rc<Host>> {
        *self.run.borrow_mut() = host.as_ref().map(|h| h.run_host.clone());
        self.host.replace(host)
    }
}

/// The host of the run `link` holds, or an error when no run holds it.
fn current(link: &Link) -> std::result::Result<Rc<Host>, HostError> {
    link.host.borrow().clone().ok_or_else(|| HostError::Error(NO_RUN.to_string()))
}

impl Host {
    /// The files the commands the run runs may read because the documents open when the run began
    /// link to them, found once, from those documents as the person left them: a link a script's
    /// command added or changed, in this run or an earlier one, and a document it opened, give it
    /// no file to read.
    fn linked(&self) -> crate::file_access::LinkedFiles {
        self.linked
            .get_or_init(|| {
                let docs = std::mem::take(&mut *self.run_docs.borrow_mut());
                let files = docs.iter().flat_map(|(d, path, from)| {
                    crate::cmd::links::files_linked(d, crate::cmd::links::LinkBase::of_files(path.as_deref(), from.as_deref()))
                });
                crate::file_access::ScriptGate::real_files(files.collect::<Vec<_>>())
            })
            .clone()
    }
}

/// A run in progress.
struct Job {
    /// The realm whose code runs: the run's own, or the one a call to another engine runs in while
    /// `callers` hold the ones that wait for it, the run's own first.
    realm: Realm,
    callers: Vec<calls::Caller>,
    host: Rc<Host>,
    /// The link the host functions of the run's own realm find `host` through.
    link: Link,
    /// The named engine of the run's own realm, which gets it back when the run ends.
    engine: Option<String>,
    /// Between slices the working copy; during the last slice's commit the state before the run.
    world: World,
    /// The documents open when the run began, by [`DocState::uid`].
    start_uids: Vec<u64>,
    name: String,
    /// The file-access scope `script.run` came in, which every slice runs in, narrowed by each answer ([`Job::answered`]).
    scope: crate::file_access::ScopeHandle,
    /// The scope that `script.run` came in held automation roots ([`Session::script_started_confined`]).
    started_confined: bool,
    /// The script has ended, and the run waits for the person's growth answer before it is kept.
    finished: bool,
    /// The slice that ended the script gave the host its engine's palettes as the script left them.
    palettes_shown: bool,
}

impl Job {
    /// Holds the rest of the run to the file access of the caller that answers what the run waits at as well: a script
    /// that a person started goes on inside the automation roots once a control request answers its dialog. The files it
    /// has open are held to them too.
    fn answered(&mut self) {
        self.scope = self.scope.clone().within_current();
        let written = self.scope.clone().run(|| {
            let mut disk = self.host.disk.borrow_mut();
            disk.hold_to_roots();
            disk.take_written()
        });
        self.host.note_written(written);
    }
}

/// Brings each open document's next id up to the highest one the session has given out for it.
fn raise_ids(s: &mut Session) {
    let marks = std::mem::take(&mut s.script_high_water);
    for st in &mut s.docs {
        if let Some(&mark) = marks.get(&st.uid)
            && mark > st.doc.peek_next_id()
        {
            let before = Arc::as_ptr(&st.doc);
            st.change_unsaved(|d| Arc::make_mut(d).raise_next_id(mark));
            // Leaving symbol editing without an edit compares the entering step's state with the return's.
            st.history.symbol_edit_return.rebind(before, &st.doc);
        }
    }
    s.script_high_water = marks;
}

/// Every object in `d`: all its art ([`crate::Document::art_roots`]), opacity masks included.
fn all_objects(d: &crate::Document) -> u64 {
    d.art_roots().map(|n| n.count_with_masks() as u64).sum()
}

fn note_ids(s: &mut Session) {
    for st in &s.docs {
        let mark = s.script_high_water.entry(st.uid).or_insert(0);
        *mark = (*mark).max(st.doc.peek_next_id());
    }
}

/// Whether the retained steps changed the fill, stroke, or stroke weight of new art.
fn script_changed_new_art(history: &crate::History) -> bool {
    fn changed<T: PartialEq>(steps: impl Iterator<Item = (T, T)>) -> bool {
        steps.reduce(|(before, _), (_, after)| (before, after)).is_some_and(|(before, after)| before != after)
    }
    let paints = history.undo.iter().filter_map(|e| e.color_mode_paints.as_ref());
    let weight = history.undo.iter().filter_map(|e| e.new_art_weight.as_ref());
    changed(paints.map(|(before, after)| (before, after))) || changed(weight.copied())
}

/// Whether a run gets an undo step in `st`, which was `start` when it began. When the run left the document as
/// it was, apart from the dates a save stamped, `st` goes back to the document it began with, with those dates.
/// `beside_art` says that the run renamed swatches, or that a trimmed step changed the paint of new art.
fn script_changed_document(st: &mut crate::DocState, start: &mut crate::DocState, beside_art: bool, save_dates: Option<(i64, i64)>) -> bool {
    // The perspective grid's view state changes without an undo step, as it does outside a run, when no
    // command in the run recorded a step. The working copy starts with no undo steps (`World::working`),
    // so any step it holds now was recorded in the run.
    let recorded = !st.history.undo.is_empty();
    if st.same_content(&start.doc) || (!recorded && cmd::distortcmds::only_grid_view_changed(&st.doc, &start.doc)) {
        return false;
    }
    if beside_art || script_changed_new_art(&st.history) {
        return true;
    }
    let mut baseline = st.saved_from(&start.doc);
    if let Some((created, modified)) = save_dates
        && (baseline.metadata.created.is_none() || baseline.metadata.modified != Some(modified))
    {
        let metadata = &mut Arc::make_mut(&mut baseline).metadata;
        metadata.created.get_or_insert(created);
        metadata.modified = Some(modified);
    }
    if !st.unchanged_for_history(&baseline) {
        return true;
    }
    st.restore_equivalent_document(&baseline);
    if recorded {
        st.history_transform_again = Some(crate::history::TransformAgain::at(start));
    }
    false
}

/// Runs command `id` inside a slice. A command that fails puts everything back it had done.
/// → its result, the objects it added, the bytes of document data it added and the state before
/// it, for a result that cannot cross to the script.
fn step(s: &mut Session, host: &Host, id: &str, params: &Value) -> Result<(Value, u64, u64, Option<Savepoint>)> {
    raise_ids(s);
    s.script_style_trail = StyleTrail::start(s, dom::holds_resources(host));
    // The passes of an `action.batch` are batches too.
    if matches!(id, "command.batch" | "action.batch") {
        s.script_style_trail.text_selection = dom::held_text_selection(host);
        s.script_style_trail.clip_marks = dom::held_clip_marks(host);
    }
    let mutating = waits_for_tool_edit(id);
    // Inside an object-model call's own savepoint ([`dom`]), that savepoint puts a failure back. A
    // query that fills the clipboard (`clipboard.importSvg`) takes one too, for the clipboard.
    let save = ((mutating || CAN_FAIL_AFTER_COPYING.contains(&id)) && !host.dom.saving()).then(|| Savepoint::take(s, id));
    let before: Vec<(u64, Arc<crate::Document>, u64)> =
        if mutating { s.docs.iter().map(|d| (d.uid, d.doc.clone(), d.doc.peek_next_id())).collect() } else { Vec::new() };
    crate::file_access::start_recording_writes();
    // The command reads and writes only where the script's own files may, and the files the person gave
    // the open documents; it also reads the files the documents open when the run began link to, as the
    // person left them. A document a script's command opened gives it no file.
    let documents = s.docs.iter().filter_map(|d| d.as_person_left().and_then(|(_, path, _)| path.map(str::to_string))).collect();
    // The linked files are fixed at the run's first step, also when that step is an exact open that gets none.
    let linked = host.linked();
    let linked = if id == "document.open" && host.disk.borrow().exact { Default::default() } else { linked };
    let gate = host.disk.borrow().gate(documents, linked);
    let was: Vec<(u64, RunDoc)> = s.docs.iter().map(|d| (d.uid, (d.doc.clone(), d.path.clone(), d.links_from.clone()))).collect();
    let r = crate::file_access::with_script_gate(gate, || s.execute(id, params));
    // What the command opened, changed or gave another file is not as the person left it.
    for st in &mut s.docs {
        let prior = was.iter().find(|(uid, _)| *uid == st.uid);
        st.note_script_command(prior.map(|(_, (doc, path, from))| (doc, path, from)));
    }
    drop(was);
    // A file a command wrote before it failed is on disk all the same.
    let mut written = host.written.borrow_mut();
    for path in crate::file_access::finish_recording_writes(r.is_ok()) {
        written.add(path);
    }
    drop(written);
    match r {
        Ok(v) => {
            note_ids(s);
            // A command that is not a batch, such as `edit.undo`, notes the resources it removed too.
            note_resources(s);
            let (mut objects, mut bytes) = (0, 0);
            for st in &s.docs {
                match before.iter().find(|(uid, ..)| *uid == st.uid) {
                    Some((_, d, ids)) if !Arc::ptr_eq(d, &st.doc) => {
                        objects += st.doc.peek_next_id().saturating_sub(*ids);
                        bytes += d.retained_bytes_each(&st.doc).1 as u64;
                    }
                    Some(_) => {}
                    // A document the command opened or made counts whole.
                    None if mutating => {
                        objects += all_objects(&st.doc);
                        bytes += crate::Document::new(1.0, 1.0).retained_bytes_each(&st.doc).1 as u64;
                    }
                    None => {}
                }
            }
            Ok((v, objects, bytes, save))
        }
        Err(e) => {
            s.script_style_trail = StyleTrail { resources_scanned: s.script_style_trail.resources_scanned, ..Default::default() };
            if let Some(save) = save
                && !save.restore(s)
            {
                return Err(EngineError::Internal { cmd: id.to_string(), msg: HISTORY_LOST.to_string() });
            }
            Err(e)
        }
    }
}

fn vc_run(host: &Rc<Host>, args: Vec<Data>) -> std::result::Result<Data, HostError> {
    let Some(Data::String(id)) = args.first() else { return Err(HostError::Type(NO_COMMAND_ID.to_string())) };
    if args.len() > 2 {
        return Err(HostError::Type(TOO_MANY_ARGUMENTS.to_string()));
    }
    let id = id.clone();
    let params = match args.get(1) {
        None | Some(Data::Undefined) => json!({}),
        // The interpreter leaves out a property set to `undefined` at every depth (`read_plain` in
        // vectorcraft-js), so the command takes its default; an explicit `null` stays null.
        Some(d @ Data::Object(_)) => to_json(d),
        Some(_) => return Err(HostError::Type(PARAMS_NOT_OBJECT.to_string())),
    };
    let bytes = args.iter().map(data_size).sum();
    host.charge_call(bytes)?;
    bump(&host.counts.vc_run);
    // The point changes that wait may move the selected text to another frame.
    let r = dom::flush(host)
        .and_then(|()| dom::settle_text_selection(host))
        .and_then(|()| dom::settle_clip_marks(host))
        .and_then(|()| command(host, &id, &params));
    dom::settle_clip_marks(host)?;
    dom::forget_removed(host)?;
    r
}

/// Runs command `id` for the script as `vc.run` does, its call already charged: it joins the run's
/// transaction, its growth is counted, and a command that fails, or whose result cannot cross to
/// the script, is put back. → its result.
fn command(host: &Host, id: &str, params: &Value) -> std::result::Result<Data, HostError> {
    command_value(host, id, params).map(|(data, _)| data)
}

/// [`command`], with the command's result as it gave it as well as the script's copy of it.
fn command_value(host: &Host, id: &str, params: &Value) -> std::result::Result<(Data, Value), HostError> {
    command_crossing(host, id, params, true).map(|(data, value)| (data.unwrap_or(Data::Undefined), value))
}

/// [`command`] for a member that keeps the command's result itself: the result does not cross to
/// the script, so it is not held to the limits of a crossing. → the result as the command gave it.
fn command_kept(host: &Host, id: &str, params: &Value) -> std::result::Result<Value, HostError> {
    command_crossing(host, id, params, false).map(|(_, value)| value)
}

/// [`command_value`], with the script's copy of the result made only when `cross` is true.
fn command_crossing(host: &Host, id: &str, params: &Value, cross: bool) -> std::result::Result<(Option<Data>, Value), HostError> {
    // Point changes that wait in the object model are written before any command runs.
    dom::flush(host)?;
    let session = host.session.clone();
    let started = clock();
    let before = dom::before_command(host, id);
    let (copies, r) = {
        let mut s = session.borrow_mut();
        (s.copies, step(&mut s, host, id, params))
    };
    // The resource names a failed command's steps compared are still charged, before its error is
    // given.
    if r.is_err() {
        dom::keep_scanned(host);
        dom::charge_scanned(host)?;
    }
    // Only commands that exist are timed, so the table holds at most one row per command.
    if let (Some(started), Some(spec)) = (started, crate::find_command(id)) {
        let nanos = started.elapsed().as_nanos();
        let mut times = host.commands.borrow_mut();
        let row = times.entry(spec.id).or_insert((0, 0, 0));
        *row = (row.0 + 1, row.1.saturating_add(nanos), row.2.max(nanos));
    }
    let (value, objects, added, save) = match r {
        Ok(done) => done,
        // A bug is not something a script can handle, and neither is a request to stop.
        Err(e @ EngineError::Internal { .. }) => return Err(HostError::Abort(e.to_string())),
        Err(EngineError::Cancelled) => return Err(HostError::Abort("canceled".into())),
        Err(e) => return Err(HostError::Error(e.to_string())),
    };
    let mark = host.growth_mark();
    let crossed = host.charge_growth(objects, added).and_then(|()| {
        if !cross {
            return Ok(None);
        }
        let data = to_data(&value, &result_limits(), 0, &mut (0, 0))
            .map_err(|place| HostError::Range(format!("vc.run: the result{place} is too large for a script")))?;
        host.charge_call(data_size(&data))?;
        Ok(Some(data))
    });
    // A command whose result does not reach the script is put back, like one that failed, and so is
    // the growth it was charged.
    if crossed.is_err() {
        host.put_growth_back(mark);
    }
    let mut s = session.borrow_mut();
    if let Some(save) = save {
        if crossed.is_ok() {
            save.keep(&mut s);
        } else if !save.restore(&mut s) {
            return Err(HostError::Abort(HISTORY_LOST.to_string()));
        }
    }
    // A Copy or Cut counts for the run only once what it put on the clipboard is kept.
    if s.copies != copies {
        host.copied.set(true);
        // The run's slices run in the scope `script.run` came in, so its read roots are in force
        // here; the desktop app offers the clipboard to other apps after the run, outside them.
        host.copy_svg_refused.set(s.clipboard_svg_refused());
    }
    drop(s);
    dom::after_command(host, before);
    // Style objects follow only a command that is kept.
    if crossed.is_ok() {
        // The command stays kept when the look at its changes passes a limit, which ends the run.
        let seen = dom::see_points(host);
        dom::after_kept_command(host);
        seen?;
    } else {
        dom::keep_scanned(host);
        session.borrow_mut().script_style_trail = StyleTrail::default();
    }
    // The resource names the command's steps compared are charged whoever ran it.
    dom::charge_scanned(host)?;
    if crossed.is_ok() {
        dom::follow_text_selection(host, id, params, &value)?;
    }
    crossed.map(|data| (data, value))
}

/// A document's uid, revert count, and character and paragraph style lists.
pub(crate) type StyleLists =
    (u64, u64, vectorcraft_doc::Shared<Vec<vectorcraft_doc::TextStyleDef>>, vectorcraft_doc::Shared<Vec<vectorcraft_doc::TextStyleDef>>);

/// What the steps of a command a script runs did to the documents' style lists
/// ([`note_style_lists`]): each open document's lists as the last step left them, the styles a step
/// removed or renamed (a document's uid, whether it is a paragraph style, and the name), and the
/// documents a step reverted. It also holds each open document as the last step left it, and the
/// swatches, symbols, graphic styles and brushes a step removed or renamed, the gradient swatches
/// whose stops it changed, and whether a step of a batch ended the run's text selection
/// ([`note_selecting_step`]).
#[derive(Clone, Default)]
pub(crate) struct StyleTrail {
    lists: Vec<StyleLists>,
    pub(crate) gone: std::collections::HashSet<(u64, bool, String)>,
    pub(crate) reverted: Vec<u64>,
    /// Whether the run holds resource objects, so that the steps note what they remove.
    watch_resources: bool,
    docs: Vec<(u64, Arc<crate::Document>)>,
    /// Whether the step now running is a `swatch.merge`, an undo or a redo, which can end the link of
    /// a gradient stop in another way than by removing the swatch it names. Taken by
    /// [`note_resources`].
    pub(crate) relinked: bool,
    pub(in crate::script) resources_gone: std::collections::HashSet<(u64, dom::ResourceGone, String)>,
    /// The resource names the steps compared and the clipping marks they checked, charged to the run
    /// with the check that follows.
    pub(crate) resources_scanned: u64,
    /// For a batch: the uid of the document the run has text selected in, that document's selection,
    /// and its selections while the text was in other frames ([`dom::held_text_selection`]).
    text_selection: Option<(u64, crate::Selection, Vec<crate::Selection>)>,
    /// Whether a step of the batch changed that document's selection.
    ends_text_selection: bool,
    /// The uids of the documents a step of the batch chose the selected objects of
    /// ([`dom::selects_objects`]).
    objects_chosen: std::collections::HashSet<u64>,
    /// For a batch: the paths the run set to clip that no step gave a group or layer to clip
    /// ([`note_clipping_step`]). `None` without one.
    clip_marks: Option<std::collections::HashSet<dom::ClipMark>>,
}

impl StyleTrail {
    /// A trail that starts from the documents' style lists now, and from the documents themselves
    /// when `watch_resources`.
    fn start(s: &Session, watch_resources: bool) -> Self {
        let lists = s.docs.iter().map(|st| (st.uid, st.reverts, st.doc.char_styles.clone(), st.doc.para_styles.clone())).collect();
        let docs = if watch_resources { s.docs.iter().map(|st| (st.uid, st.doc.clone())).collect() } else { Vec::new() };
        StyleTrail { lists, docs, watch_resources, ..Default::default() }
    }

    /// Restore the style and resource identities of the document whose preview was canceled.
    /// Keep the work charged to the script and changes that other documents retained.
    pub(crate) fn discard_document(&mut self, uid: u64, before: Self) {
        self.lists.retain(|(id, ..)| *id != uid);
        self.lists.extend(before.lists.into_iter().filter(|(id, ..)| *id == uid));
        self.gone.retain(|(id, ..)| *id != uid);
        self.gone.extend(before.gone.into_iter().filter(|(id, ..)| *id == uid));
        self.docs.retain(|(id, _)| *id != uid);
        self.docs.extend(before.docs.into_iter().filter(|(id, _)| *id == uid));
        self.resources_gone.retain(|(id, ..)| *id != uid);
        self.resources_gone.extend(before.resources_gone.into_iter().filter(|(id, ..)| *id == uid));
    }
}

/// After a step of a batch a script runs: notes the styles the step removed or renamed and the
/// documents it reverted, so the style objects see a style the batch removed and made again under
/// its name as another style ([`dom::after_kept_command`]). The trail keeps one copy of each open
/// document's lists, however many steps change them.
pub(crate) fn note_style_lists(s: &mut Session) {
    let trail = &mut s.script_style_trail;
    trail.lists.retain(|(uid, ..)| s.docs.iter().any(|d| d.uid == *uid));
    for st in &s.docs {
        let (c, p) = (&st.doc.char_styles, &st.doc.para_styles);
        let Some(last) = trail.lists.iter_mut().find(|(uid, ..)| *uid == st.uid) else {
            trail.lists.push((st.uid, st.reverts, c.clone(), p.clone()));
            continue;
        };
        if last.1 != st.reverts {
            if !trail.reverted.contains(&st.uid) {
                trail.reverted.push(st.uid);
            }
        } else {
            for (para, old, new) in [(false, &last.2, c), (true, &last.3, p)] {
                if vectorcraft_doc::Shared::ptr_eq(old, new) {
                    continue;
                }
                let names: std::collections::HashSet<&str> = new.iter().map(|d| d.name.as_str()).collect();
                for d in old.iter().filter(|d| !names.contains(d.name.as_str())) {
                    trail.gone.insert((st.uid, para, d.name.clone()));
                }
            }
        }
        *last = (st.uid, st.reverts, c.clone(), p.clone());
    }
    note_resources(s);
}

/// After the step `id` of a batch, which ran with `params` and gave `reply`: notes whether the step
/// ends the text selection of the script that runs the batch ([`dom::after_kept_command`]), as the
/// same command on its own does. It does when it changed the selection of the text's document, also
/// when a later step puts it back, or selected the objects that were selected already. An undo or a
/// redo that puts back the selection from while the text was in another frame does not. A step that
/// selects objects is noted also while no text is selected. A preview's steps are not noted: a
/// script's preview is canceled, which puts the selection back.
pub(crate) fn note_selecting_step(s: &mut Session, id: &str, params: &Value, reply: &Value) {
    if !s.script_in_run || s.previewing {
        return;
    }
    if dom::selects_objects(id, params, reply)
        && let Some(uid) = s.active().map(|st| st.uid)
    {
        s.script_style_trail.objects_chosen.insert(uid);
    }
    if s.script_style_trail.ends_text_selection {
        return;
    }
    let Some((uid, objects, past)) = &mut s.script_style_trail.text_selection else { return };
    let st = s.docs.iter().find(|d| d.uid == *uid);
    if matches!(id, "edit.undo" | "edit.redo")
        && let Some(st) = st.filter(|st| st.selection != *objects)
        && let Some(then) = past.iter_mut().find(|then| **then == st.selection)
    {
        std::mem::swap(objects, then);
    }
    s.script_style_trail.ends_text_selection = st.is_none_or(|st| st.selection != *objects);
}

/// Before a step of a batch that a script runs: gives no id a second time, as before each command of the script
/// ([`raise_ids`]). A step that goes back in the history frees the ids of the art it takes out, and the script's objects
/// and clipping marks for that art would otherwise stand for the art that a later step makes. A preview is canceled.
pub(crate) fn keep_batch_ids(s: &mut Session) {
    if s.script_in_run && !s.previewing {
        note_ids(s);
        raise_ids(s);
    }
}

/// After a step of a batch: drops the clipping marks of the paths the step gave a group or layer to
/// clip, as the same command on its own does, also when a later step releases the mask
/// ([`dom::after_kept_command`]). The steps of a preview, which is canceled, drop none.
pub(crate) fn note_clipping_step(s: &mut Session) {
    if s.previewing {
        return;
    }
    let trail = &mut s.script_style_trail;
    if let Some(marks) = &mut trail.clip_marks {
        trail.resources_scanned = trail.resources_scanned.saturating_add(dom::settle_batch_marks(&s.docs, marks));
    }
}

/// After a step of a batch a script runs, and after each command it runs: notes the swatches,
/// symbols, styles and brushes the documents no longer have, and the gradient swatches whose stops
/// changed, when the run holds objects for them ([`dom::after_kept_command`]). A document the trail
/// already compared is not compared again.
fn note_resources(s: &mut Session) {
    let trail = &mut s.script_style_trail;
    let relinked = std::mem::take(&mut trail.relinked);
    if !trail.watch_resources {
        return;
    }
    trail.docs.retain(|(uid, _)| s.docs.iter().any(|d| d.uid == *uid));
    for st in &s.docs {
        let Some(last) = trail.docs.iter_mut().find(|(uid, _)| *uid == st.uid) else {
            trail.docs.push((st.uid, st.doc.clone()));
            continue;
        };
        if !Arc::ptr_eq(&last.1, &st.doc) {
            let (gone, scanned) = dom::resources_gone(&last.1, &st.doc, relinked);
            trail.resources_scanned = trail.resources_scanned.saturating_add(scanned);
            for (what, name) in gone {
                trail.resources_gone.insert((st.uid, what, name));
            }
            last.1 = st.doc.clone();
        }
    }
}

/// How many sets of style lists the steps of a batch keep ([`note_style_lists`]).
#[cfg(test)]
pub(crate) fn retained_style_lists(s: &Session) -> usize {
    s.script_style_trail.lists.len()
}

/// A bounded snapshot of the active document, or `null` with none open. A snapshot past the limits
/// of a crossing throws a `RangeError`.
fn vc_document(host: &Host) -> std::result::Result<Data, HostError> {
    dom::flush(host)?;
    dom::settle_text_selection(host)?;
    let s = host.session.borrow();
    let Some(st) = s.active() else { return Ok(Data::Null) };
    let ids: Vec<u64> = st.selection.objects.iter().take(1_000).map(|i| i.0).collect();
    let v = json!({
        "name": st.title(),
        "path": st.path,
        "modified": st.is_dirty(),
        "artboards": st.doc.artboards.len(),
        "layers": st.doc.layers.len(),
        "selection": ids,
        "selectionCount": st.selection.objects.len(),
    });
    to_data(&v, &DataLimits::default(), 0, &mut (0, 0)).map_err(|place| HostError::Range(format!("vc.document{place} is too large for a script")))
}

/// Every command a script may run: its id, label and parameters.
fn vc_commands() -> Data {
    Data::Array(
        command_specs()
            .iter()
            .filter(|c| !refused_to_scripts(c.id))
            .map(|c| {
                Data::Object(vec![
                    ("id".into(), Data::String(c.id.into())),
                    ("label".into(), Data::String(c.label.into())),
                    ("params".into(), Data::String(c.params.into())),
                ])
            })
            .collect(),
    )
}

/// The `vc` object, made once for each realm: its members act for the run `link` holds when they
/// are called.
fn vc_object(link: &Link) -> Vec<(String, HostItem)> {
    let args = {
        let l = link.clone();
        function(move |_| {
            let h = current(&l)?;
            let (args, size) = &*h.args.borrow();
            h.charge_call(*size)?;
            Ok(args.clone())
        })
    };
    let run = {
        let l = link.clone();
        function(move |a| vc_run(&current(&l)?, a))
    };
    let document = {
        let l = link.clone();
        function(move |_| {
            let h = current(&l)?;
            h.charge_call(64)?;
            bump(&h.counts.document_reads);
            vc_document(&h)
        })
    };
    let commands = {
        let l = link.clone();
        let list = Rc::new(vc_commands());
        let size = data_size(&list);
        function(move |_| {
            let h = current(&l)?;
            h.charge_call(size)?;
            bump(&h.counts.command_list_reads);
            Ok((*list).clone())
        })
    };
    let log = {
        let l = link.clone();
        function(move |a| {
            let h = current(&l)?;
            h.charge_call(data_size(a.first().unwrap_or(&Data::Undefined)))?;
            bump(&h.counts.vc_log);
            vc_log(&h, a)
        })
    };
    let has = function(|a| Ok(Data::Bool(matches!(a.first(), Some(Data::String(f)) if API_FEATURES.contains(&f.as_str())))));
    vec![
        ("run".into(), HostItem::Function(run)),
        ("document".into(), HostItem::Getter(document)),
        ("commands".into(), HostItem::Getter(commands)),
        ("log".into(), HostItem::Function(log)),
        ("args".into(), HostItem::FrozenGetter(args)),
        (
            "api".into(),
            HostItem::Object(vec![("version".into(), HostItem::Value(Data::String(API_VERSION.into()))), ("has".into(), HostItem::Function(has))]),
        ),
    ]
}

impl Session {
    /// Is a script running, or a run `script.startup.run` queued waiting to start at the next
    /// [`Self::script_pump`]? While one is, the commands that change anything are refused.
    pub fn script_running(&self) -> bool {
        self.script_key.is_some() || !self.script_queue.is_empty()
    }

    /// Did the running script start under automation roots ([`crate::file_access::confine`])? Between two runs that
    /// `script.startup.run` queued, did that command come under them? A script started without roots stays one when a
    /// caller under them answers its dialog. False with none running.
    pub fn script_started_confined(&self) -> bool {
        match &self.script_key {
            Some(key) => with_job(key, |job| job.started_confined).unwrap_or(false),
            None => !self.script_queue.is_empty() && self.script_queue_scope.as_ref().is_some_and(crate::file_access::ScopeHandle::is_confined),
        }
    }

    /// How many runs started in this session, which is the number of the run that started last. A
    /// caller that waits for the run it started compares it, since another run replaces that run's
    /// report ([`Self::script_report`]).
    pub fn script_run_count(&self) -> u64 {
        self.script_runs
    }

    /// Whether the running script runs in the named engine `name` or called one of its functions.
    fn run_uses_engine(&self, name: &str) -> bool {
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.engine.as_deref() == Some(name) || j.host.engine_calls.called(name))) == Some(true)
    }

    /// The named engines (`#targetengine`) this session keeps, in the order they were made: each
    /// one's name, its heap after its last run in bytes, and whether a run has it now.
    pub fn script_engines(&self) -> Vec<(String, usize, bool)> {
        with_engines(&self.script_engines, |engines| engines.iter().map(|e| (e.name.clone(), e.heap, e.realm.is_none())).collect())
    }

    /// Drops the named engine `name` and the globals its runs left; a later run that names it gets a
    /// new one.
    pub fn drop_script_engine(&mut self, name: &str) -> Result<()> {
        if name == MAIN_ENGINE {
            return Err(EngineError::Other(DROP_MAIN.to_string()));
        }
        if self.run_uses_engine(name) {
            return Err(EngineError::Busy);
        }
        let gone = with_engines(&self.script_engines, |engines| {
            let at = engines.iter().position(|e| e.name == name)?;
            Some(engines.remove(at))
        });
        match gone {
            Some(engine) => {
                drop(engine);
                self.keep_engines_palettes();
                Ok(())
            }
            None => Err(EngineError::Other(format!("there is no script engine named {name:?}"))),
        }
    }

    /// The realm of the named engine `name` for a run, with the link its host functions use and the
    /// source maps it kept: the realm its last run left, or `None` for an engine made now. → the
    /// kind and text of the failure when the engine cannot be had.
    fn take_engine(&mut self, name: &str) -> std::result::Result<TakenEngine, (include::FailKind, String)> {
        if cfg!(target_arch = "wasm32") {
            return Err((include::FailKind::Error, NO_ENGINES_ON_WEB.to_string()));
        }
        with_engines(&self.script_engines, |engines| {
            if let Some(e) = engines.iter_mut().find(|e| e.name == name) {
                let realm = e.realm.take().ok_or((include::FailKind::Error, ENGINE_BUSY.to_string()))?;
                return Ok((Some(realm), e.link.clone(), e.maps.clone()));
            }
            if engines.len() >= MAX_ENGINES {
                return Err((
                    include::FailKind::Limit,
                    format!("a session keeps at most {MAX_ENGINES} script engines; drop one with script.engine.drop"),
                ));
            }
            let link = Link::default();
            let maps = Rc::new(RefCell::new(KeptMaps::default()));
            engines.push(Engine { name: name.to_string(), realm: None, link: link.clone(), heap: 0, maps: maps.clone() });
            Ok((None, link, maps))
        })
    }

    /// The end of a run in engine `engine` (`None` for a realm that is not kept): the link no longer
    /// holds the run, and the engine keeps `realm`, with the source maps of the code the run
    /// compiled, or is dropped without one.
    fn return_engine(&self, engine: Option<&str>, link: &Link, realm: Option<Realm>) {
        let host = link.replace(None);
        if let (Some(h), Some(_)) = (&host, &realm) {
            h.keep_maps();
        }
        drop(host);
        let Some(name) = engine else { return };
        let mut realm = realm;
        let heap = realm.as_mut().map(Realm::collect_garbage);
        let gone = with_engines(&self.script_engines, |engines| {
            let at = engines.iter().position(|e| e.name == name)?;
            match (realm.take(), engines.get_mut(at)) {
                (Some(r), Some(e)) => {
                    e.realm = Some(r);
                    e.heap = heap.unwrap_or(0);
                    None
                }
                _ => Some(engines.remove(at)),
            }
        });
        drop(gone);
        drop(realm);
    }

    /// The end of `job`: its engine gets its realm back, with a run that was stopped where it was
    /// ended, unless the run ended with an internal error, which drops the engine.
    fn end_job(&self, mut job: Job, internal: bool) {
        // The error is that of the realm that ran, so the realms that waited for it are kept.
        let internal = internal && !calls::end_call(self, &mut job, false);
        while calls::end_call(self, &mut job, true) {}
        calls::end_calls(self, &job.host);
        let Job { mut realm, link, engine, host, .. } = job;
        drop(host);
        realm.end();
        self.return_engine(engine.as_deref(), &link, (!internal).then_some(realm));
    }

    /// The flag that stops the script running in this session from any thread, at its next
    /// instruction.
    pub fn script_interrupt(&self) -> Interrupt {
        self.script_stop.clone()
    }

    /// The report of the run that ended last (`script.run`'s result, or its failure).
    pub fn script_report(&self) -> Option<&Value> {
        self.script_report.as_ref()
    }

    /// Whether jobs a run prepared for a printer wait to be sent or dropped ([`printing`]).
    pub fn script_prints_waiting(&self) -> bool {
        !self.script_prints.is_empty()
    }

    /// The jobs that wait, as [`Self::take_script_prints`] would give them.
    pub fn script_prints(&self) -> &[printing::PreparedPrint] {
        &self.script_prints
    }

    /// The jobs the last run that printed to a printer prepared, which the session no longer holds:
    /// the frontend sends them or drops them ([`printing`]).
    pub fn take_script_prints(&mut self) -> Vec<printing::PreparedPrint> {
        std::mem::take(&mut self.script_prints)
    }

    /// The changes to the workspaces the kept runs made, in order, which the session no longer
    /// holds: the frontend makes them ([`workspaces`]).
    pub fn take_script_workspace_changes(&mut self) -> Vec<workspaces::WorkspaceChange> {
        std::mem::take(&mut self.script_workspace_changes)
    }

    /// Adds to the last run's report (`workspaceError`) why the frontend left out changes the run
    /// made to the workspaces.
    pub fn report_script_workspace_error(&mut self, error: &str) {
        if let Some(report) = self.script_report.as_mut().and_then(Value::as_object_mut) {
            report.insert("workspaceError".into(), json!(error));
        }
    }

    /// The Script Console: the lines of this session's runs, oldest first.
    pub fn script_console(&self) -> &console::Console {
        &self.script_console
    }

    /// Empties the Script Console and sets its counts to zero. The last run's report, and the
    /// report of a running script, keep their lines. → the lines removed.
    pub fn clear_script_console(&mut self) -> usize {
        let n = self.script_console.lines().len();
        self.script_console.clear();
        n
    }

    /// The error text of the last run when it failed: its name, place, message and kind, and the
    /// files it left written.
    pub fn script_failure_text(&self) -> Option<String> {
        self.script_report.as_ref().filter(|r| r["ok"] == false).map(failure_text)
    }

    /// [`Self::script_failure_text`] split around the message when that message is text the script
    /// supplied itself (`messageOrigin` `script`): the text before it, the message and the text after
    /// it. `None` when the last run did not fail, or failed with one of the app's own errors.
    pub fn script_authored_failure(&self) -> Option<(String, &str, String)> {
        let r = self.script_report.as_ref().filter(|r| r["ok"] == false && r["messageOrigin"] == "script")?;
        let (before, after) = failure_frame(r);
        Some((before, r["message"].as_str().unwrap_or_default(), after))
    }

    /// Has the running script used up its growth allowance, so a person must answer? A run asked
    /// to stop no longer waits: the next [`Session::script_pump`] ends it.
    pub fn script_waiting(&self) -> bool {
        !self.script_stop.is_set() && self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.waiting.get())).unwrap_or(false)
    }

    /// The time left of the running script's `$.sleep`, or none when it is not asleep. A run asked
    /// to stop is not asleep: the next [`Session::script_pump`] ends it.
    pub fn script_sleep_left(&self) -> Option<std::time::Duration> {
        if self.script_stop.is_set() {
            return None;
        }
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.asleep())).flatten()
    }

    /// The dialog (`alert`, `confirm` or `prompt`) the running script waits at for the person's
    /// answer. A run asked to stop no longer waits: the next [`Session::script_pump`] ends it.
    pub fn script_dialog(&self) -> Option<ScriptDialog> {
        if self.script_stop.is_set() {
            return None;
        }
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.dialogs.waiting())).flatten()
    }

    /// Whether [`Session::script_dialog`] is the confirm the app opened to turn off the external
    /// script warning, which only a person answers Yes to. A script's own confirm with the same
    /// text is not.
    pub fn script_dialog_turns_warning_off(&self) -> bool {
        self.script_dialog().is_some() && self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.dialogs.asks_warning_off())).unwrap_or(false)
    }

    /// Gives the dialog the running script waits at its answer; the next [`Session::script_pump`]
    /// goes on from the call. → false when nothing waits, the answer is for another kind of
    /// dialog, or a prompt's text is longer than [`dialogs::MAX_PROMPT_BYTES`]. Yes to a confirm the
    /// app opened for the script ([`dialogs::Dialogs::ask`]) also does what it asked.
    pub fn script_answer(&mut self, answer: DialogAnswer) -> bool {
        let Some(k) = self.script_key.as_ref().filter(|_| !self.script_stop.is_set()) else { return false };
        with_job(k, |j| {
            let given = j.host.dialogs.answer(&mut j.realm, answer);
            // Between slices the run's preferences are in its working copy.
            if let Some(dialogs::OnYes::ExternalScriptWarningOff) = j.host.dialogs.take_approved() {
                j.world.choices.prefs.show_external_script_warning = false;
            }
            if given {
                j.answered();
            }
            given
        })
        .unwrap_or(false)
    }

    /// The ScriptUI dialog the running script's `show()` waits at for what the person does. A run
    /// asked to stop no longer waits: the next [`Session::script_pump`] ends it.
    pub fn script_window(&self) -> Option<ScriptUiDialog> {
        if self.script_stop.is_set() {
            return None;
        }
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.dialogs.waiting_window())).flatten()
    }

    /// The ScriptUI dialog whose `show()` the running script is in, whether it waits at it or runs
    /// one of its handlers. A run asked to stop is in none.
    pub fn script_window_showing(&self) -> Option<ScriptUiDialog> {
        if self.script_stop.is_set() {
            return None;
        }
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.dialogs.showing_window())).flatten()
    }

    /// Gives the ScriptUI dialog the running script waits at `event`; the next
    /// [`Session::script_pump`] runs the control's handler. → an error, and the dialog still
    /// waits, when nothing waits or the dialog cannot take the event ([`scriptui::check_event`]).
    pub fn script_window_answer(&mut self, event: UiEvent) -> std::result::Result<(), String> {
        let Some(k) = self.script_key.as_ref().filter(|_| !self.script_stop.is_set()) else { return Err("no script dialog waits".into()) };
        with_job(k, |j| {
            j.host.dialogs.window_answer(&mut j.realm, event)?;
            j.answered();
            Ok(())
        })
        .unwrap_or_else(|| Err("no script dialog waits".into()))
    }

    /// The file dialog (`File.openDialog`, `File.saveDialog`, `Folder.selectDialog` and the objects'
    /// `openDlg`, `saveDlg` and `selectDlg`) the running script waits at. A run asked to stop no
    /// longer waits.
    pub fn script_picker(&self) -> Option<files::ScriptPicker> {
        if self.script_stop.is_set() {
            return None;
        }
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.host.disk.borrow().picker.clone())).flatten()
    }

    /// Gives the file dialog the running script waits at its answer: the paths the person picked
    /// and allowed, or a denial. The next [`Session::script_pump`] goes on from the call. → false
    /// when no file dialog waits.
    pub fn script_pick(&mut self, answer: files::PickAnswer) -> bool {
        let Some(k) = self.script_key.as_ref().filter(|_| !self.script_stop.is_set()) else { return false };
        with_job(k, |j| {
            let Some(data) = j.host.disk.borrow_mut().answer(answer) else { return false };
            j.host.note_written(j.host.disk.borrow_mut().take_written());
            if let Err(e) = j.realm.answer(data) {
                j.host.disk.borrow_mut().failed = Some(e);
            }
            j.answered();
            true
        })
        .unwrap_or(false)
    }

    /// Holds the rest of the running script to the file access of the caller as well, as an answer to its dialog does:
    /// for an event that waits until the script can take it.
    pub fn script_answer_queued(&mut self) {
        if let Some(k) = &self.script_key {
            with_job(k, Job::answered);
        }
    }

    /// The name of the running script.
    pub fn script_name(&self) -> Option<String> {
        self.script_key.as_ref().and_then(|k| with_job(k, |j| j.name.clone()))
    }

    /// Lets the run go past its growth allowance by one more allowance.
    pub fn script_continue(&mut self) {
        if let Some(k) = &self.script_key {
            with_job(k, |j| {
                let h = &j.host;
                if h.waiting.replace(false) {
                    h.continues.set(h.continues.get() + 1);
                    h.allowance_objects.set(h.allowance_objects.get().saturating_add(growth_objects()));
                    h.allowance_bytes.set(h.allowance_bytes.get().saturating_add(growth_bytes()));
                    j.answered();
                }
            });
        }
    }

    /// Asks the running script to stop; it is rolled back at the next slice. Between two runs
    /// `script.startup.run` queued, the next one stops as it starts. False with none running.
    pub fn script_request_stop(&mut self) -> bool {
        if !self.script_running() {
            return false;
        }
        self.script_stop.set();
        true
    }

    /// Stops the running script at once and puts everything back, with the report of a stopped run
    /// ([`Self::script_report`]). Between two runs `script.startup.run` queued, the queued runs are
    /// not started, and the report stays the last run's. False with none running or queued.
    pub fn script_abandon(&mut self) -> bool {
        // The runs queued after it are not started.
        let queued = !self.script_queue.is_empty();
        self.script_queue.clear();
        self.script_queue_scope = None;
        self.script_queue_then = None;
        self.startup_ended();
        let Some(key) = self.script_key.take() else { return queued };
        let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().remove(&key.id)) else {
            self.script_gone(key, console::Ending::Stopped);
            return true;
        };
        drop(key);
        let kind = LimitKind::Interrupted;
        let e = RunError { kind: RunErrorKind::Limit(kind), message: format!("limit reached: {kind:?}"), line: 0, column: 0, authored: false };
        let _ = self.script_failed(job, &e);
        true
    }

    /// Ends the run whose job is no longer held: its console entry ends with `ending`, with no
    /// report line, since its time and host calls went with the job, and the session's state is
    /// put back as at the end of any run.
    fn script_gone(&mut self, key: JobKey, ending: console::Ending) {
        let line = console::ConsoleLine { run: key.run, name: key.name.clone(), entry: console::Entry::End(ending) };
        self.script_console.push(line, false);
        drop(key);
        // The realm of the job's named engine went with the job, so the engine is dropped.
        // The engines it called no longer act for it.
        let (lost, hosts) = with_engines(&self.script_engines, |engines| {
            let (lost, kept): (Vec<Engine>, Vec<Engine>) = std::mem::take(engines).into_iter().partition(|e| e.realm.is_none());
            *engines = kept;
            let hosts: Vec<_> = engines.iter().filter_map(|e| e.link.replace(None)).collect();
            (lost, hosts)
        });
        drop((lost, hosts));
        self.keep_engines_palettes();
        // The job's working copy went with it, with the documents the run opened.
        self.plugin_events_script_ended(false);
        raise_ids(self);
        self.follow_bookmarks();
        self.script_stop.clear();
        self.restart_tool();
        self.restore_user_text();
        cmd::compositefonts::sync(self);
    }

    /// A script named `name` that did not start because its file could not be read as a script:
    /// the Script Console gets a run with a start line, `message` as its error and an end line.
    pub(crate) fn note_unread(&mut self, name: &str, message: &str) {
        self.script_runs += 1;
        let name = console::line_name(name);
        for entry in [console::Entry::Start, console::Entry::Error(format!("{name}: {message}")), console::Entry::End(console::Ending::Error)] {
            self.script_console.push(console::ConsoleLine { run: self.script_runs, name: name.clone(), entry }, false);
        }
    }

    /// A script can't start while a document holds a drag in progress or an undo group, which its
    /// one undo step could not take in.
    fn settle_for_script(&mut self) -> Result<()> {
        #[cfg(test)]
        if SETTLE_FAILS.with(Cell::get) {
            return Err(EngineError::Other("the open edit could not be settled".into()));
        }
        self.finish_tool_edit_later()?;
        if self.active().is_some() {
            cmd::settle_interaction(self)?;
        }
        if self.explicit_undo_group.is_some() || self.docs.iter().any(|d| d.undo_group.is_some() || d.interaction.is_some()) {
            return Err(EngineError::Other(OPEN_EDIT.to_string()));
        }
        Ok(())
    }

    /// Begins a run of `request`. → the run's name.
    pub(crate) fn script_start(&mut self, request: Request) -> Result<String> {
        let palette_event = self.script_palettes.starting.take();
        self.settle_for_script()?;
        // In a build where a fault ends the program, every unsaved document has a copy first.
        if self.script_copy_first && self.docs.iter().any(DocState::is_dirty) && cmd::recovery::save_copies(self).is_err() {
            return Err(EngineError::Other(NO_RECOVERY_COPY.to_string()));
        }
        // The Artboard tool's selection, which the fresh tool state below drops.
        let picks = cmd::artboard_tool_picks(self);
        let artboard_picks = self.active().filter(|_| !picks.is_empty()).map(|d| (d.uid, picks));
        // A lent selection tool can hide the Type tool's selection.
        let _ = self.give_back_tool(self.last_view);
        self.measure_type_for_script();
        // The text the person has selected, which the script reads and the tool gets back.
        let user_text = self.user_text();
        self.restart_tool();
        self.script_user_text = user_text.filter(|text| self.has_user_text(text));
        let open: Vec<u64> = self.docs.iter().map(|d| d.uid).collect();
        self.script_high_water.retain(|uid, _| open.contains(uid));
        self.script_stop.clear();
        self.script_report = None;
        let mut files = include::Files::new(request.file.as_deref(), request.checked_real, include::Files::jsinclude_env());
        if request.module {
            files.read_es2015();
        }
        // A module (a `.mjs` file, or a script run with `module`) has no preprocessor lines;
        // `module_key` names it among the modules it imports.
        let (expanded, module_key) = if request.module {
            match files.module_entry(&request.source) {
                Ok((key, expanded)) => (Ok(expanded), Some(key)),
                Err(f) => (Err(f), None),
            }
        } else {
            (files.expand_script(&request.source), None)
        };
        let name = match &expanded {
            Ok(include::Expanded { name: Some(name), .. }) if !request.name_given => name.clone(),
            _ => request.name,
        };
        // The engine named by `#targetengine`, other than `main`: its realm, kept from its last run,
        // or none for an engine this run makes.
        let named = match &expanded {
            Ok(include::Expanded { engine: Some((engine, line, column)), .. }) if engine != MAIN_ENGINE => Some((engine.clone(), *line, *column)),
            _ => None,
        };
        let (expanded, kept) = match named {
            None => (expanded, None),
            Some((engine, line, column)) => match self.take_engine(&engine) {
                Ok(kept) => (expanded, Some((engine, kept))),
                Err((kind, message)) => {
                    let file = Arc::from(files.file_name());
                    (Err(include::Failure { kind, message, index: 0, file, line, column }), None)
                }
            },
        };
        let heap_bytes = if kept.is_some() { engine_heap() } else { HEAP_BYTES };
        let limits = Limits { fuel: request.fuel, heap_bytes, ..Limits::default() };
        let (engine, realm, link, kept_maps) = match kept {
            None => (None, None, Link::default(), None),
            Some((engine, (realm, link, maps))) => (Some(engine), realm, link, Some(maps)),
        };
        // A realm made here gets the script extensions, `$` and the dialogs; a kept one has them
        // from its first run, and they act for the run that calls them.
        let fresh = realm.is_none();
        // A `.js` script reads ECMAScript 2015; `eval`, `Function`, includes and `$.evalFile` read
        // code the way the script does. Its realm has `Promise`; a kept realm retains it.
        let es2015 = request.module || include::es2015_script(request.file.as_deref());
        // It also reads async functions and `await` (ECMAScript 2017).
        let options = Options { max_source_units: include::MAX_TOTAL_BYTES.saturating_mul(2), ..include::run_options(es2015) };
        let strict = options.strict;
        // A kept engine reads each run's code the way that run's script does.
        let mut realm = match realm {
            Some(mut realm) => {
                realm.set_limits(limits);
                realm.set_es2015(es2015);
                realm.set_es2017(es2015);
                if es2015 {
                    realm.add_es2015();
                }
                realm
            }
            None => {
                let mut realm = Realm::with_options(options, limits);
                // Code the run evaluates withdraws the kept file grants not kept for it, before it runs.
                let l = link.clone();
                realm.observe_code(move |units| {
                    if let Ok(h) = current(&l) {
                        calls::saw_code(&h, units);
                    }
                });
                realm.set_engine_links(calls::links(&link));
                realm
            }
        };
        realm.share_interrupt(&self.script_stop);
        realm.set_data_limits(DataLimits::default());
        realm.set_time_zone(self.script_local_offset);
        self.script_runs += 1;
        let session = Rc::new(RefCell::new(Session::new()));
        // During a slice, a line of the run's console is the session's too.
        let lent = session.clone();
        let session_console = Box::new(move |line, cut| {
            if let Ok(mut s) = lent.try_borrow_mut() {
                s.script_console.push(line, cut);
            }
        });
        let run_host = Rc::new(vectorcraft_script::Host {
            session_console,
            pause: realm.pause_flag(),
            framed: self.script_frames,
            calls: Cell::new(0),
            calls_this_slice: Cell::new(0),
            objects: Cell::new(0),
            bytes_kept: Cell::new(0),
            bridge: Cell::new(0),
            allowance_objects: Cell::new(growth_objects()),
            allowance_bytes: Cell::new(growth_bytes()),
            continues: Cell::new(0),
            waiting: Cell::new(false),
            log: RefCell::new(Vec::new()),
            log_bytes: Cell::new(0),
            written: RefCell::new(Written::default()),
            copied: Cell::new(false),
            copy_svg_refused: Cell::new(false),
            run: self.script_runs,
            name: console::line_name(&name),
            console: RefCell::default(),
            pending: RefCell::default(),
            counts: Counts::default(),
            commands: RefCell::default(),
            run_nanos: Cell::new(0),
            dialogs: dialogs::Dialogs::new(self.script_frames, &realm, request.answers),
            disk: RefCell::new(files::Disk::new(
                files.scope(),
                files::Setup {
                    framed: self.script_frames,
                    script: request.file.clone(),
                    // The text with its included files, so a changed included file asks again.
                    source: expanded.as_ref().map_or_else(|_| request.source.clone(), |e| e.source.clone()),
                    own: palette_event.as_ref().and_then(|q| q.grants.clone()),
                    data_dir: self.script_data_dir.clone(),
                    engine_code: kept_maps.as_ref().map_or_else(Default::default, |m| {
                        let m = m.borrow();
                        (m.code.iter().cloned().collect(), m.code_full)
                    }),
                },
            )),
            files: RefCell::new(files),
            script_map: RefCell::default(),
            eval_maps: RefCell::default(),
            module_maps: RefCell::default(),
            eval_failures: RefCell::default(),
            script_tag: Cell::new(vectorcraft_js::UNKNOWN_SOURCE),
            report_name: Arc::from(name.as_str()),
            kept_maps: RefCell::new(kept_maps),
            started: clock(),
            wake_at: Cell::new(None),
            drawn_at: Cell::new(None),
            can_wait: realm.wait_flag(),
            eval_strict: Cell::new(None),
            dollar: dollar::RunState::new(&request.locale),
            args: RefCell::new((Data::Undefined, 0)),
            engine: RefCell::new(engine.clone()),
            file: request.file.clone(),
            palette_event: RefCell::new(palette_event),
            actions: request.actions,
            palette_actions: RefCell::new(None),
        });
        let host = Rc::new(Host {
            session,
            run_host,
            dom: dom::State::new(self.documents(), heap_bytes),
            interface_docs: RefCell::new(Vec::new()),
            active_artboards: self.docs.iter().map(|d| (d.uid, dom::active_artboard(d))).collect(),
            artboard_picks,
            run_docs: RefCell::new(
                self.docs
                    .iter()
                    .filter_map(DocState::as_person_left)
                    .map(|(doc, path, from)| (doc.clone(), path.map(str::to_string), from.map(str::to_string)))
                    .collect(),
            ),
            linked: std::cell::OnceCell::new(),
            engine_calls: calls::State::new(request.fuel),
        });
        // The printers the frontend listed are this run's alone, and a run may not print while
        // jobs an earlier run prepared still wait for the person.
        host.dom.start_printing(self.script_printers.take(), !self.script_prints.is_empty());
        if let Some(text) = &self.script_user_text {
            host.dom.start_text(text.uid, text.selection.clone());
        }
        host.dom.workspaces.start(self.script_workspaces.take());
        link.replace(Some(host.clone()));
        let args = match to_data(&Value::Object(request.args), &DataLimits::default(), 0, &mut (0, 0)) {
            Ok(args) => args,
            Err(place) => {
                self.restore_user_text();
                self.return_engine(engine.as_deref(), &link, (!fresh).then_some(realm));
                return Err(EngineError::BadParams { cmd: "script.run".into(), msg: format!("`args{place}` is nested more than 64 levels deep") });
            }
        };
        let size = data_size(&args);
        *host.args.borrow_mut() = (args, size);
        let line = console::ConsoleLine { run: host.run, name: host.name.clone(), entry: console::Entry::Start };
        self.script_console.push(line, false);
        let engine_name = match &expanded {
            Ok(include::Expanded { engine: Some((name, ..)), .. }) => Some(name.clone()),
            _ => None,
        };
        let info = dollar::RunInfo { strict, engine: engine_name };
        let localization = realm.localization();
        dollar::start_run(&localization, &request.locale);
        let started = match expanded {
            Err(f) => Err(preprocessor_error(f)),
            Ok(expanded) => {
                *host.script_map.borrow_mut() = expanded.map;
                realm.set_strict_writes(expanded.strict == Some(true));
                realm.set_script_name(Some(host.name.to_string()));
                if fresh {
                    let l = link.clone();
                    realm.set_source_locator(Rc::new(move |tag, line| match current(&l) {
                        Ok(h) => h.source_place(tag, line),
                        Err(_) => ("[unknown]".to_string(), 0),
                    }));
                }
                (if fresh { realm.add_script_extensions() } else { Ok(()) })
                    .and_then(|()| if fresh { realm.add_unit_values() } else { Ok(()) })
                    .and_then(|()| if fresh { realm.define_host_object("vc", vc_object(&link)) } else { Ok(()) })
                    .and_then(|()| if fresh { realm.define_host_object("$", dollar_object(&link.run, info, &localization)) } else { Ok(()) })
                    .and_then(|()| if fresh { dialogs::install(&mut realm, &link.run) } else { Ok(()) })
                    .and_then(|()| if fresh { scriptui::add_window(&mut realm, &link) } else { Ok(()) })
                    .and_then(|()| if fresh { dom::install(&mut realm, &link) } else { Ok(()) })
                    .and_then(|()| if fresh { files::install(&mut realm, &link.run) } else { realm.reset_folder_current() })
                    .and_then(|()| {
                        let r = match &module_key {
                            None => realm.start(&expanded.source),
                            Some(key) => {
                                let limits = ModuleLimits { modules: include::MAX_FILES + 1, depth: include::MAX_DEPTH };
                                realm.start_module(key, &expanded.source, limits, &mut |referrer, specifier| load_module(&host, referrer, specifier))
                            }
                        };
                        // Source that does not compile defines no code, so its map is not kept.
                        if !matches!(&r, Err(e) if e.kind == RunErrorKind::Syntax) {
                            host.script_tag.set(realm.script_tag());
                        }
                        r
                    })
                    .map_err(|e| located(&host, &realm, &e))
            }
        };
        if let Err((e, file)) = started {
            // An engine this run made is not kept: only a run that starts makes one. An internal
            // error drops a kept one.
            let keep = !fresh && e.kind != RunErrorKind::Internal;
            self.return_engine(engine.as_deref(), &link, keep.then_some(realm));
            self.keep_engines_palettes();
            self.restore_user_text();
            let mut report = failure_report(&name, &e, file.as_deref(), &host, 0, 0);
            close_run(self, &host, &mut report, ending(&e.kind));
            let message = failure_text(&report);
            self.script_report = Some(report);
            return Err(EngineError::Other(message));
        }
        let scope = crate::file_access::ScopeHandle::capture();
        let (run, line_name) = (host.run, host.name.clone());
        let job = Job {
            realm,
            callers: Vec::new(),
            host,
            link,
            engine,
            world: World::working(self),
            start_uids: open,
            name: name.clone(),
            started_confined: scope.is_confined(),
            scope,
            finished: false,
            palettes_shown: false,
        };
        let id = NEXT_JOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        JOBS.with(|jobs| jobs.borrow_mut().insert(id, job));
        self.script_key = Some(JobKey { id, run, name: line_name });
        Ok(name)
    }

    /// Advances the running script by one slice. `None` while it is still running; otherwise the
    /// run has ended: its report, or the error that ended it, with the documents put back. When
    /// `script.startup.run` queued more runs, the next one starts at the pump after that, so the
    /// ended run's report ([`Self::script_report`]) stays until then; a queued run that cannot start
    /// is kept for [`Self::take_startup_failures`].
    pub fn script_pump(&mut self) -> Option<Result<Value>> {
        if self.script_key.is_none() {
            // A stop asked for between two runs stops the run that starts now, which clears it.
            let stop = self.script_stop.is_set();
            self.start_queued();
            if stop && (self.script_key.is_some() || !self.script_queue.is_empty()) {
                self.script_stop.set();
            } else {
                self.script_stop.clear();
            }
            return None;
        }
        // Held aside while the run ends, so that its commit does not see the queue as a running script.
        let queue = std::mem::take(&mut self.script_queue);
        let result = self.pump_one();
        self.script_queue = queue;
        let result = result?;
        self.startup_ended();
        Some(result)
    }

    /// [`Self::script_pump`] for the running script alone.
    fn pump_one(&mut self) -> Option<Result<Value>> {
        let key = self.script_key.take()?;
        let Some(mut job) = JOBS.with(|jobs| jobs.borrow_mut().remove(&key.id)) else {
            self.script_gone(key, console::Ending::Internal);
            return Some(Err(EngineError::Other(JOB_GONE.to_string())));
        };
        let picker_failed = job.host.disk.borrow_mut().failed.take();
        if let Some(e) = job.host.dialogs.take_failure().or(picker_failed) {
            return Some(self.script_failed(job, &e));
        }
        // A canceled request ends a sleep or a wait at this pump.
        if vectorcraft_doc::cancel::check().is_err() {
            self.script_stop.set();
        }
        let picking = job.host.disk.borrow().picker.is_some();
        if (job.host.waiting.get() || job.host.asleep().is_some() || job.host.dialogs.is_waiting() || picking) && !self.script_stop.is_set() {
            JOBS.with(|jobs| jobs.borrow_mut().insert(key.id, job));
            self.script_key = Some(key);
            return None;
        }
        // A run whose script ended past its growth allowance is kept once the person lets it go on,
        // and put back when they stop it.
        if job.finished {
            if self.script_stop.is_set() {
                let kind = LimitKind::Interrupted;
                let e =
                    RunError { kind: RunErrorKind::Limit(kind), message: format!("limit reached: {kind:?}"), line: 0, column: 0, authored: false };
                return Some(self.script_failed(job, &e));
            }
            // What the script added must fit the allowance the last answer gave: past it, the
            // person is asked again, as a running script is at its next charge.
            if let Err(e) = job.host.charge_growth(0, 0) {
                return Some(self.script_failed(job, &end_flush_error(e)));
            }
            if job.host.waiting.get() {
                JOBS.with(|jobs| jobs.borrow_mut().insert(key.id, job));
                self.script_key = Some(key);
                return None;
            }
            return Some(self.script_ended(job));
        }
        // A stop while a dialog waits ends the run there; the interpreter cannot go on from the call.
        if job.realm.waits() {
            let kind = LimitKind::Interrupted;
            let e = RunError { kind: RunErrorKind::Limit(kind), message: format!("limit reached: {kind:?}"), line: 0, column: 0, authored: false };
            return Some(self.script_failed(job, &e));
        }
        job.host.calls_this_slice.set(0);
        let outcome = run_slice(self, &mut job);
        // A failure a dialog recorded in the slice (steps a show left unused) ends the run, even
        // when the script went on.
        let outcome = match (outcome, job.host.dialogs.take_failure()) {
            (Ok(Ok(_)), Some(e)) => Ok(Err(e)),
            (outcome, _) => outcome,
        };
        match outcome {
            Err(panic) => {
                let e = RunError { kind: RunErrorKind::Internal, message: panic, line: 0, column: 0, authored: false };
                Some(self.script_failed(job, &e))
            }
            Ok(Err(e)) => Some(self.script_failed(job, &e)),
            Ok(Ok(Progress::Paused)) => {
                JOBS.with(|jobs| jobs.borrow_mut().insert(key.id, job));
                self.script_key = Some(key);
                None
            }
            Ok(Ok(Progress::Done(_))) => {
                // What the script added must fit the allowance the last answer gave, which one
                // answer can leave short of what the script had already added.
                if !job.host.waiting.get()
                    && let Err(e) = job.host.charge_growth(0, 0)
                {
                    return Some(self.script_failed(job, &end_flush_error(e)));
                }
                // The point changes written as the script ended, or what it added before, went past
                // the growth allowance.
                if job.host.waiting.get() {
                    job.finished = true;
                    JOBS.with(|jobs| jobs.borrow_mut().insert(key.id, job));
                    self.script_key = Some(key);
                    return None;
                }
                Some(self.script_ended(job))
            }
        }
    }

    /// Ends the run whose script has ended: it fails when answers it was given went unused, and is
    /// kept otherwise.
    fn script_ended(&mut self, job: Job) -> Result<Value> {
        let n = job.host.dialogs.unused();
        if n > 0 {
            let kind = LimitKind::Host;
            let message = if n == 1 {
                format!("`answers` has {n} answer the script did not use")
            } else {
                format!("`answers` has {n} answers the script did not use")
            };
            return self.script_failed(job, &RunError { kind: RunErrorKind::Limit(kind), message, line: 0, column: 0, authored: false });
        }
        let r = self.script_commit(job);
        self.trim_histories();
        r
    }

    fn script_failed(&mut self, mut job: Job, e: &RunError) -> Result<Value> {
        job.host.dialogs.stopped();
        job.host.disk.borrow_mut().picker = None;
        let fuel_left = job.realm.fuel_left();
        let (e, file) = located(&job.host, &job.realm, e);
        job.host.end_files();
        let internal = e.kind == RunErrorKind::Internal || !self.show_palettes_left(&mut job, &e.kind);
        // The palettes' getters may have evaluated more code, which the grants kept with Always take
        // after an error, and not after a stop.
        if e.kind != RunErrorKind::Limit(LimitKind::Interrupted) {
            job.host.disk.borrow_mut().record_code();
        }
        let mut report = failure_report(&job.name, &e, file.as_deref(), &job.host, fuel_left, job.realm.limits().fuel.saturating_sub(fuel_left));
        close_run(self, &job.host, &mut report, ending(&e.kind));
        self.end_job(job, internal);
        self.keep_engines_palettes();
        self.plugin_events_script_ended(false);
        raise_ids(self);
        self.follow_bookmarks();
        self.script_stop.clear();
        self.restart_tool();
        self.restore_user_text();
        cmd::compositefonts::sync(self);
        let message = failure_text(&report);
        self.script_report = Some(report);
        Err(EngineError::Other(message))
    }

    /// Shows the palettes of the engine of a run that ended with an error of `kind` outside a slice,
    /// or was stopped, as the script left them, and those of the engines it called that had not
    /// returned, whose calls end here. The script's getters that this reads may take
    /// [`ENDED_REFRESH_FUEL`]; past it, or when one throws, the palettes not read yet stay as they
    /// were. The caller has ended the run's file writes ([`Host::end_files`]). → false when
    /// the refresh panicked.
    fn show_palettes_left(&mut self, job: &mut Job, kind: &RunErrorKind) -> bool {
        if *kind == RunErrorKind::Internal {
            return true;
        }
        loop {
            let named = job.host.engine.borrow().is_some();
            if named && !job.palettes_shown {
                // The run ends where it waits, and the stop that ended it does not end the refresh.
                job.realm.end();
                self.script_stop.clear();
                let shown = lend(self, job, |realm, host| {
                    *host.palette_actions.borrow_mut() = None;
                    realm.set_unbroken_fuel(ENDED_REFRESH_FUEL);
                    realm.refresh_script_ui_after_error();
                    realm.set_unbroken_fuel(vectorcraft_js::MAX_UNBROKEN_FUEL);
                });
                if shown.is_err() {
                    return false;
                }
            }
            if !calls::end_call(self, job, true) {
                return true;
            }
            job.palettes_shown = false;
        }
    }

    /// Makes the working copy the session's state: one undo step for each document whose art
    /// changed, nothing for the others.
    fn script_commit(&mut self, mut job: Job) -> Result<Value> {
        let unwritten = job.host.flush_files();
        if !unwritten.is_empty() {
            let message = format!("{UNWRITTEN_FILES}: {}", unwritten.join(", "));
            let e = RunError { kind: RunErrorKind::Thrown, message, line: 0, column: 0, authored: false };
            return self.script_failed(job, &e);
        }
        // The working copy goes into the session; `job.world` holds the state before the run.
        job.world.swap(self);
        self.prefs = merged_prefs(&job.world.start_prefs, &self.prefs, &job.world.choices.prefs);
        // The Caps Lock state takes the run's value only when the run changed it.
        if self.caps_lock == job.world.start_caps_lock {
            self.caps_lock = job.world.choices.caps_lock;
        }
        self.caps_lock_set |= job.world.choices.caps_lock_set;
        note_ids(self);
        raise_ids(self);
        // The selected gradient stop, midpoint and freeform point before the run: Undo of the run's step puts them back.
        let c = &job.world.choices;
        let gradient_marks = cmd::gradient::GradientMarks::new(c.gradient_stop, c.gradient_mid, c.freeform_point);
        let mut start = std::mem::take(&mut job.world.docs);
        for st in &self.docs {
            let changed = start.iter().find(|b| b.uid == st.uid).is_none_or(|b| !st.same_content(&b.doc));
            if changed && (!crate::sanity::doc_sane(&st.doc, &st.selection) || st.doc.too_deep(None)) {
                job.world.docs = start;
                job.world.swap(self);
                let e = RunError { kind: RunErrorKind::Internal, message: INVALID_RESULT.to_string(), line: 0, column: 0, authored: false };
                return self.script_failed(job, &e);
            }
        }
        let notifications = std::mem::replace(&mut self.swatch_renames, std::mem::take(&mut job.world.swatch_renames));
        self.swatch_renames.append(notifications);
        let mut changed_names = Vec::new();
        for st in &mut self.docs {
            let save_dates = st.script_save_dates.take();
            let Some(b) = start.iter_mut().find(|b| b.uid == st.uid) else {
                // A document the script opened or made starts with no undo steps.
                st.history = crate::History {
                    limit: st.history.limit,
                    symbol_edit_return: std::mem::take(&mut st.history.symbol_edit_return),
                    ..crate::History::default()
                };
                st.revision += 1;
                changed_names.push(st.title());
                continue;
            };
            let trimmed_new_art = st.history.trimmed_new_art();
            let mut swatch_edits = st.history.take_swatch_prefix();
            swatch_edits.extend(st.history.undo.iter_mut().flat_map(|e| std::mem::take(&mut e.swatch_edits)));
            let changed = script_changed_document(st, b, trimmed_new_art || !swatch_edits.is_empty(), save_dates);
            // Only retained edits count: a row edit the script undid must not restore a row.
            let row_remaps = st.history.undo.iter().fold(0u64, |n, e| n.saturating_add(e.appearance_item_remaps));
            let entered = st.history.state_after_entry(&st.doc);
            let symbol_edit_return = std::mem::take(&mut st.history.symbol_edit_return);
            st.history = std::mem::take(&mut b.history);
            st.history.symbol_edit_return = symbol_edit_return;
            st.recovery.clone_from(&b.recovery);
            if changed {
                let before = st.saved_from(&b.doc);
                if let Some(text) = self.script_user_text.as_mut().filter(|text| text.uid == st.uid) {
                    text.run_step = Some(before.clone());
                }
                // When the run entered symbol editing from the state it began in, the run's step is the
                // entering step from now on, with the edits the run made after entering.
                let back = &mut st.history.symbol_edit_return;
                if back.before.as_ref().is_some_and(|d| Arc::ptr_eq(d, &before)) {
                    back.entry = None;
                }
                // A step of the run's own goes back to what Transform Again repeated before the run.
                let repeat = crate::history::TransformAgain::at(b);
                let after = st.history_transform_again.replace(repeat);
                st.push_undo(STEP_LABEL.to_string(), before.clone(), Arc::new(b.selection.clone()), Some(gradient_marks), false);
                st.note_edit_after_entry(entered.as_ref().unwrap_or(&before));
                st.history_transform_again = after;
                if let Some(e) = st.history.undo.last_mut() {
                    e.swatch_edits.extend(swatch_edits);
                    e.recost_paints();
                    if row_remaps > 0 {
                        e.appearance_item = Some(c.active_appearance_item.clone());
                        e.appearance_item_changed = true;
                        e.appearance_item_remaps = row_remaps;
                    }
                }
                changed_names.push(st.title());
            }
            if changed || st.revision != b.revision {
                st.revision = st.revision.max(b.revision) + 1;
            }
            st.sync_new_art();
        }
        // The run may have let go of a symbol editing return, and with it of bookmarked states.
        self.histories_seen = None;
        // A document a frontend opened while the run went on stays open.
        for st in start.iter().filter(|b| !job.start_uids.contains(&b.uid)) {
            self.docs.push(st.clone());
        }
        // So do the Concept to Vector jobs the app made while the run went on.
        let others = std::mem::take(&mut job.world.concept_jobs);
        self.merge_concept_jobs(others, job.world.concept_from);
        // A document the script closed is gone now, with its recovery copy.
        let open: std::collections::BTreeSet<u64> = self.docs.iter().map(|d| d.uid).collect();
        for b in start.iter().filter(|b| job.start_uids.contains(&b.uid) && !open.contains(&b.uid)) {
            cmd::recovery::forget_closed(self, b);
        }
        // A document the script saved has nothing left to recover.
        cmd::recovery::forget_clean(self);
        let run = std::mem::replace(&mut self.journal, std::mem::take(&mut job.world.journal));
        self.journal.append_run(run);
        self.script_stop.clear();
        self.restart_tool();
        cmd::compositefonts::sync(self);
        if std::mem::take(&mut self.overprint_after_run) {
            cmd::colormgmt::turn_on_overprint_preview(self);
        }
        let host = &job.host;
        let mut report = json!({
            "ok": true,
            "name": job.name,
            "changed": changed_names,
            "written": host.written.borrow().paths,
            "log": *host.log.borrow(),
            "fuelUsed": job.realm.limits().fuel - job.realm.fuel_left(),
            "hostCalls": host.calls.get(),
        });
        host.more_written(&mut report);
        let start: Vec<(u64, usize)> = host.dom.boards_at_start.iter().chain(host.dom.boards_chosen_in_new.borrow().iter()).copied().collect();
        if let Some(boards) = dom::layers::active_artboards(&host.dom.active_artboards.borrow(), &start, self.documents()) {
            report["activeArtboards"] = boards;
        }
        // The run ran a Copy or Cut, and the clipboard still holds what one put there.
        if host.copied.get()
            && self.clipboard_copied
            && let Some(o) = report.as_object_mut()
        {
            o.insert("copied".into(), json!(true));
            if host.copy_svg_refused.get() {
                o.insert("copySvgRefused".into(), json!(true));
            }
        }
        // The jobs it prepared for a printer wait for the frontend now that its changes are kept.
        let prints = host.dom.take_prints();
        if !prints.is_empty() {
            report["prints"] = json!(prints.len());
            self.script_prints = prints;
        }
        self.script_workspace_changes.extend(host.dom.workspaces.take_changes());
        let (rejections, count) = calls::all_rejections(&self.script_engines, host, &job.realm);
        if let (false, Some(o)) = (rejections.is_empty(), report.as_object_mut()) {
            o.insert("unhandledRejections".into(), Value::Array(rejections));
            o.insert("unhandledRejectionCount".into(), json!(count));
        }
        close_run(self, host, &mut report, console::Ending::Finished);
        let mut tool = host.dom.chosen_tool();
        let text = host.dom.tool_selection().filter(|text| self.active().is_some_and(|st| st.uid == text.uid));
        // Text the script selected needs a tool that can hold it: the tool chosen for the run, the
        // current one, or else the Type tool.
        if text.as_ref().is_some_and(|text| !text.users) && !tool.is_some_and(crate::tooling::holds_text_selection) {
            tool = (!self.tool_has_text_selection()).then_some("type");
        }
        let objects_chosen = self.script_user_text.as_ref().is_some_and(|user| host.dom.objects_chosen(user.uid));
        self.end_job(job, false);
        self.plugin_events_script_ended(true);
        // The edit of the person's text goes on while text of the same type object is selected.
        let mut user_text = self.script_user_text.take();
        // Escape still goes back to the tool it went back to before the run when the same tool goes
        // on in other text of the document: a cut or a paste can move the insertion point to
        // another frame of the story.
        let same_tool =
            |user: &&user_text::UserText| tool.is_none() && self.keeps_tool_of(user) && text.as_ref().is_some_and(|text| text.uid == user.uid);
        let prev_tool = user_text.as_ref().filter(same_tool).map(|user| user.prev_tool.clone());
        // The person ended the edit of their own text while the script ran, which a tool the script
        // chooses does not undo.
        let left = text.as_ref().is_some_and(|text| text.users) && user_text.as_ref().is_some_and(|user| user.left);
        if let Some(mut ended) = user_text.take_if(|user| !text.as_ref().is_some_and(|text| user.edits(text))) {
            if objects_chosen {
                ended.keep_selection();
            }
            self.end_user_text(ended);
        }
        // The tool `app.selectTool` chose last becomes the current tool, as a choice on the
        // toolbar makes it; the run's changes are kept when the tool cannot be chosen.
        if let Some(id) = tool
            && let Err(e) = self.select_tool(id, self.last_view)
        {
            report["toolError"] = json!(e.to_string());
        } else if let Some(text) = text {
            match user_text {
                Some(user_text) if tool.is_none() && (text.users || self.keeps_tool_of(&user_text)) => {
                    self.give_back_user_text(user_text, &text.selection);
                }
                Some(user_text) if left => self.end_user_text(user_text),
                Some(user_text) => self.select_user_text(user_text, &text.selection),
                None if left => {}
                // The person's text is in another frame, and the tool they chose while the script ran
                // does not have it.
                None if text.users && tool.is_none() && prev_tool.is_none() => {}
                None => {
                    self.set_tool_option("textSelection", &text.selection);
                    if let Some(prev_tool) = prev_tool {
                        self.set_tool_option("prevTool", &prev_tool);
                    }
                }
            }
        }
        self.note_text_left();
        self.script_report = Some(report.clone());
        Ok(report)
    }

    /// Runs the running script until it ends.
    pub(crate) fn script_run_to_end(&mut self) -> Result<Value> {
        loop {
            if let Some(result) = self.script_pump() {
                return result;
            }
            if self.script_waiting() || self.script_dialog().is_some() {
                self.script_stop.set();
            }
            // A `$.sleep` waits here, where nothing is drawn, instead of turning the loop over.
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(left) = self.script_sleep_left() {
                std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
            }
        }
    }
}

pub(crate) const OPEN_EDIT: &str = "a drag or an undo group is open; finish it before running a script";
const INVALID_RESULT: &str = "the script left a document that cannot be kept";
const UNWRITTEN_FILES: &str = "Error: the script left open files that could not be written";
const JOB_GONE: &str = "the script's run is no longer available";
const HISTORY_LOST: &str = "a failed command changed undo steps that could not be put back, so the script was stopped";
const NO_COMMAND_ID: &str = "vc.run: give a command id, as a string";
const TOO_MANY_ARGUMENTS: &str = "vc.run: takes a command id and an object of parameters";
const PARAMS_NOT_OBJECT: &str = "vc.run: the parameters must be an object";
const NO_RECOVERY_COPY: &str = "a recovery copy could not be written, so the script was not run";
const DROP_MAIN: &str = "the main script engine is new for each run and is never kept, so it cannot be dropped";
const NO_ENGINES_ON_WEB: &str = "named script engines (#targetengine) are not available on the web";
const ENGINE_BUSY: &str = "the script engine is in use by another run";
const UNHANDLED_REJECTION: &str = "unhandled promise rejection";
const UNHANDLED_REJECTIONS: &str = "unhandled promise rejections";

/// Adds a line of `host`'s run to the session's console and to the run's own.
fn line_to(s: &mut Session, host: &Host, entry: console::Entry, cut: bool) {
    let line = console::ConsoleLine { run: host.run, name: host.name.clone(), entry };
    s.script_console.push(line.clone(), cut);
    host.console.borrow_mut().push(line, cut);
}

/// Ends the console lines of `host`'s run: the line `$.write` left unended, then for a failed run
/// (`report["ok"]` false) its error as `name:line:column: message`, then an end line and a report
/// line in the session's console. Adds the run's time, host calls by kind, slowest commands,
/// console and dialogs to `report`.
fn close_run(s: &mut Session, host: &Host, report: &mut Value, ending: console::Ending) {
    let mut pending = std::mem::take(&mut *host.pending.borrow_mut());
    if !pending.is_empty() {
        let mut last = None;
        pending.end_line(|line, cut| last = Some((line, cut)));
        if let Some((line, cut)) = last {
            line_to(s, host, console::Entry::Output(line), cut);
        }
    }
    if report["ok"] == false {
        each_line(&error_text(&host.name, report), |line, cut| line_to(s, host, console::Entry::Error(line), cut));
    }
    if let Some(rejections) = report["unhandledRejections"].as_array() {
        for r in rejections {
            let mut placed = r.clone();
            placed["message"] = json!(format!("{UNHANDLED_REJECTION}: {}", r["message"].as_str().unwrap_or_default()));
            each_line(&error_text(&host.name, &placed), |line, cut| line_to(s, host, console::Entry::Error(line), cut));
        }
        let more = report["unhandledRejectionCount"].as_u64().unwrap_or(0).saturating_sub(rejections.len() as u64);
        if more > 0 {
            let text = format!("{}: {more} more {UNHANDLED_REJECTIONS}", host.name);
            each_line(&text, |line, cut| line_to(s, host, console::Entry::Error(line), cut));
        }
    }
    let timing = clock().is_some();
    let ms = millis(host.run_nanos.get());
    let slow = slowest(&host.commands.borrow());
    let slow_json: Vec<Value> = slow.iter().map(|c| json!({"id": c.id, "calls": c.calls, "totalMs": c.total_ms, "maxMs": c.max_ms})).collect();
    let line = |entry| console::ConsoleLine { run: host.run, name: host.name.clone(), entry };
    s.script_console.push(line(console::Entry::End(ending)), false);
    let summary = console::Entry::Report { ms: timing.then_some(ms), host_calls: host.calls.get(), slowest: slow };
    s.script_console.push(line(summary), false);
    if let Some(o) = report.as_object_mut() {
        o.insert("runTimeMs".into(), json!(if timing { ms } else { 0 }));
        o.insert("timingAvailable".into(), json!(timing));
        o.insert("hostCallCounts".into(), host.counts.json());
        o.insert("slowestCommands".into(), Value::Array(slow_json));
        o.insert("console".into(), host.console.borrow().report());
        host.dialogs.report(o);
    }
}

/// `f` with the run's realm: the working copy in, the real session lent to the host functions, `f`
/// measured and run in the file-access scope the run began in, and everything back. A panic in the
/// interpreter is the `Err`.
fn lend<R>(s: &mut Session, job: &mut Job, f: impl FnOnce(&mut Realm, &Rc<Host>) -> R) -> std::result::Result<R, String> {
    let depth = std::mem::replace(&mut s.depth, 0);
    // The run's commands start as top-level ones, which drop what an enclosing batch keeps.
    let batch = (s.batch_stash.take(), s.batch_input_notes.take());
    job.world.swap(s);
    // The interface's documents are the host's to read during the slice, and the job's again after.
    std::mem::swap(&mut job.world.docs, &mut *job.host.interface_docs.borrow_mut());
    // The run's front document draws and converts through its own profiles, and the interface's
    // again after the slice.
    s.sync_front_profiles();
    s.script_in_run = true;
    let cell = job.host.session.clone();
    std::mem::swap(s, &mut *cell.borrow_mut());
    let scope = job.scope.clone();
    let realm = &mut job.realm;
    let host = &job.host;
    let started = clock();
    let r = scope.run(|| guard::catch_panic(|| f(realm, host)));
    if let Some(started) = started {
        job.host.run_nanos.set(job.host.run_nanos.get().saturating_add(started.elapsed().as_nanos()));
    }
    std::mem::swap(s, &mut *cell.borrow_mut());
    s.script_in_run = false;
    // A panic in a member that opened the fence for one command skips its own reset.
    s.script_unfenced = None;
    std::mem::swap(&mut job.world.docs, &mut *job.host.interface_docs.borrow_mut());
    job.world.swap(s);
    s.depth = depth;
    (s.batch_stash, s.batch_input_notes) = batch;
    s.sync_front_profiles();
    r
}

/// One slice of a run ([`lend`]).
fn run_slice(s: &mut Session, job: &mut Job) -> std::result::Result<std::result::Result<Progress, RunError>, String> {
    let mut callers = std::mem::take(&mut job.callers);
    let r = lend(s, job, |realm, host| {
        #[cfg(test)]
        if PANIC_IN_SLICE.with(Cell::get) {
            panic!("a slice failed");
        }
        // Point changes that still wait in the object model are written when the script ends. Between
        // slices the run's documents are put aside, so they can wait across slices.
        let selected = dom::start_text_selection(host).map_err(end_flush_error);
        let progress = selected.and_then(|()| calls::advance(host, realm, &mut callers, SLICE_FUEL)).and_then(|progress| {
            if matches!(progress, Progress::Done(_)) {
                dom::flush(host).map_err(end_flush_error)?;
            }
            Ok(progress)
        });
        // The engine whose code ended, which can be one the run called.
        let named = host.engine.borrow().is_some();
        // A limit that ends a palette's handler which `update()` took leaves the handler's
        // actions in place of the run's: once the run ends, the refresh's getters play the
        // run's own.
        if !matches!(progress, Ok(Progress::Paused)) {
            *host.palette_actions.borrow_mut() = None;
        }
        let progress = match progress {
            // The palettes of a named engine show the controls as the run left them. A getter
            // the refresh reads may change points, which are written before the run ends.
            Ok(Progress::Done(v)) if named => realm.refresh_script_ui().and_then(|()| {
                dom::flush(host).map_err(end_flush_error)?;
                Ok(Progress::Done(v))
            }),
            // A failed run keeps its globals, so its palettes show what it left too; a refresh
            // that fails as well (the fuel is spent) leaves them as they were, and the run's
            // error keeps its place. The getters it reads write no file. A stop would end the refresh
            // too, so [`Session::script_failed`] does it then.
            Err(e) if named && !matches!(e.kind, RunErrorKind::Internal | RunErrorKind::Limit(LimitKind::Interrupted)) => {
                host.end_files();
                realm.refresh_script_ui_after_error();
                Err(e)
            }
            r => r,
        };
        if matches!(progress, Ok(Progress::Done(_))) {
            dom::end_text_selection(host).map_err(end_flush_error)?;
        }
        progress
    });
    job.callers = callers;
    job.palettes_shown = match &r {
        Ok(Ok(Progress::Paused)) => false,
        Ok(Err(e)) => e.kind != RunErrorKind::Limit(LimitKind::Interrupted),
        _ => true,
    };
    r
}

/// Tests: removes the session's running job while the session keeps its hold on it. → whether a
/// job was removed.
#[cfg(test)]
pub(crate) fn forget_job(s: &Session) -> bool {
    s.script_key.as_ref().is_some_and(|k| JOBS.with(|jobs| jobs.borrow_mut().remove(&k.id)).is_some())
}

#[cfg(test)]
thread_local! {
    /// Tests: makes the next slice panic.
    pub(crate) static PANIC_IN_SLICE: Cell<bool> = const { Cell::new(false) };
    /// Tests: makes the next call to another engine panic there, as its realm is readied or as the
    /// call ends.
    pub(crate) static PANIC_IN_CALL: Cell<Option<calls::Step>> = const { Cell::new(None) };
    /// Tests: makes settling the open edits before a run fail.
    pub(crate) static SETTLE_FAILS: Cell<bool> = const { Cell::new(false) };
    /// Tests: makes the next command a member runs past the script fence panic before it runs.
    pub(crate) static PANIC_WHILE_UNFENCED: Cell<bool> = const { Cell::new(false) };
    /// Tests: the bytes the offset tables of the text frames' indexes may hold in a run, in place
    /// of 64 MiB.
    pub(crate) static TEST_INDEX_BUDGET: Cell<Option<usize>> = const { Cell::new(None) };
    /// Tests: the swatch, symbol, style and brush objects a run may hold, in place of 100,000.
    pub(crate) static TEST_MAX_SLOTS: Cell<Option<usize>> = const { Cell::new(None) };
    /// Tests: how many times the object model worked out where the points of each subpath of a
    /// path start.
    pub(crate) static LAYOUTS_BUILT: Cell<u64> = const { Cell::new(0) };
    /// Tests: the heap of a named engine in place of [`ENGINE_HEAP_BYTES`].
    pub(crate) static TEST_ENGINE_HEAP: Cell<Option<usize>> = const { Cell::new(None) };
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::swatch_state::SwatchEdit;

    /// A script's working copy starts with no bookmarks, so the bookmarks of the steps it left out
    /// do not count against its memory, and the live history keeps them.
    #[test]
    fn a_scripts_working_history_has_no_bookmarks() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
        s.execute("history.addBookmark", &json!({"index": 0})).unwrap();
        let world = World::working(&s);
        assert!(world.docs[0].history.bookmarks().is_empty());
        assert_eq!(world.docs[0].history.bytes(), 0);
        assert_eq!(s.doc().unwrap().history.bookmarks().len(), 1);
    }

    /// A failed branch must put the set-aside redo back without changing trimmed edits.
    #[test]
    fn script_swatch_prefix_survives_savepoint_restore_and_redo() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": "#336699", "global": true})).unwrap();
        s.doc_mut().unwrap().history.limit = crate::History::MIN_STEPS;
        let mut original = World::working(&s);
        original.swap(&mut s);
        s.execute("swatch.edit", &json!({"name": "Ink", "newName": "Middle"})).unwrap();
        for x in 0..16 {
            let save = Savepoint::take(&mut s, "shape.rectangle");
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 1, "height": 1})).unwrap();
            save.keep(&mut s);
            let history = &s.doc().unwrap().history;
            assert!(history.undo.len() <= history.limit);
        }
        let prefix = s.doc().unwrap().history.clone().take_swatch_prefix();
        assert_eq!(prefix, vec![SwatchEdit::Rename { from: "Ink".into(), to: "Middle".into() }]);
        s.execute("swatch.edit", &json!({"name": "Middle", "newName": "Final"})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let bytes_before_failure = s.doc().unwrap().history.bytes();
        let save = Savepoint::take(&mut s, "swatch.edit");
        s.execute("swatch.edit", &json!({"name": "Middle", "newName": "Wrong"})).unwrap();
        assert!(!s.doc().unwrap().history.set_aside.as_ref().unwrap().is_empty());
        assert!(save.restore(&mut s));
        assert_eq!(s.doc().unwrap().history.bytes(), bytes_before_failure);
        assert_eq!(s.doc().unwrap().history.clone().take_swatch_prefix(), prefix);
        assert!(s.doc().unwrap().doc.swatch("Middle").is_some());
        s.take_swatch_renames();
        s.execute("edit.redo", &json!({})).unwrap();
        let renames = s.take_swatch_renames();
        assert_eq!(renames.iter().map(|(_, from, to)| (from.as_str(), to.as_str())).collect::<Vec<_>>(), vec![("Middle", "Final")]);
        assert_eq!(s.doc().unwrap().history.clone().take_swatch_prefix(), prefix);
        let save = Savepoint::take(&mut s, "file.close");
        let saved_bytes = save.docs[0].whole.as_ref().unwrap().bytes();
        s.execute("file.close", &json!({})).unwrap();
        assert!(s.doc().is_err());
        assert!(save.restore(&mut s));
        assert_eq!(s.doc().unwrap().history.bytes(), saved_bytes);
        assert_eq!(s.doc().unwrap().history.clone().take_swatch_prefix(), prefix);
    }

    #[test]
    fn consecutive_scripts_account_for_swatch_history_bytes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": "#336699", "global": true})).unwrap();
        s.doc_mut().unwrap().history.limit = crate::History::MIN_STEPS;
        s.script_frames = true;
        for (from, to) in [("Ink", "Middle"), ("Middle", "Final")] {
            let source = format!(
                "vc.run('swatch.edit', {{name:'{from}', newName:'{to}'}}); \
                 for (var i=0; i<600; i++) {{ vc.run('shape.rectangle', {{x:i,y:0,width:1,height:1}}); }}"
            );
            assert_eq!(s.execute("script.run", &json!({"source": source})).unwrap()["running"], true);
            JOBS.with(|jobs| {
                let jobs = jobs.borrow();
                let job = jobs.get(&s.script_key.as_ref().unwrap().id).unwrap();
                let history = &job.world.docs[0].history;
                assert_eq!(history.bytes(), 0, "each working history starts empty");
            });
            let mut trimmed = false;
            loop {
                let done = s.script_pump();
                JOBS.with(|jobs| {
                    if let Some(key) = &s.script_key
                        && let Some(job) = jobs.borrow().get(&key.id)
                    {
                        let history = &job.world.docs[0].history;
                        trimmed |= !history.clone().take_swatch_prefix().is_empty();
                    }
                });
                if let Some(result) = done {
                    assert_eq!(result.unwrap()["ok"], true);
                    break;
                }
            }
            assert!(trimmed, "each script trims its rename into the prefix before consolidation");
            let history = &s.doc().unwrap().history;
            assert!(history.clone().take_swatch_prefix().is_empty());
            assert_eq!(history.bytes(), history.undo.iter().chain(&history.redo).map(|e| e.bytes).sum::<usize>());
        }
        assert!(s.doc().unwrap().doc.swatch("Final").is_some());
    }

    #[test]
    fn script_swatch_history_keeps_limits_while_steps_expire() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": "#336699", "global": true})).unwrap();
        let limit = crate::History::MIN_STEPS;
        let budget = 1;
        s.doc_mut().unwrap().history.limit = limit;
        s.doc_mut().unwrap().history.byte_budget = budget;
        s.script_frames = true;
        let source = "vc.run('swatch.edit', {name:'Ink', newName:'Final'}); \
            for (var i=0; i<600; i++) { vc.run('shape.rectangle', {x:i,y:0,width:1,height:1}); }";
        assert_eq!(s.execute("script.run", &json!({"source": source})).unwrap()["running"], true);
        let mut observed = false;
        loop {
            let done = s.script_pump();
            JOBS.with(|jobs| {
                for job in jobs.borrow().values() {
                    for st in &job.world.docs {
                        observed |= !st.history.undo.is_empty();
                        assert!(st.history.undo.len() <= limit, "working history kept {} steps with limit {limit}", st.history.undo.len());
                        assert_eq!(st.history.limit, limit);
                        assert_eq!(st.history.byte_budget, budget);
                    }
                }
            });
            if let Some(result) = done {
                assert_eq!(result.unwrap()["ok"], true);
                break;
            }
        }
        assert!(observed, "inspect the working history before consolidation");
        s.take_swatch_renames();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.take_swatch_renames().iter().map(|(_, from, to)| (from.as_str(), to.as_str())).collect::<Vec<_>>(), vec![("Final", "Ink")]);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.take_swatch_renames().iter().map(|(_, from, to)| (from.as_str(), to.as_str())).collect::<Vec<_>>(), vec![("Ink", "Final")]);
    }
}
