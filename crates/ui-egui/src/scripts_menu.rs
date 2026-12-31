//! File › Scripts: the scripts of the Scripts folder next to the settings
//! ([`vectorcraft_engine::Session::attach_scripts_dir`]), each `.js` or `.jsx` file by its name
//! without the extension and each subfolder as a submenu, above Check Script… and Other Script….
//!
//! The folder is read by a job of the host's queue ([`vectorcraft_engine::script::folder::list`]:
//! names only, within its limits), one read at a time: when the app starts, each time its window
//! becomes the active one, and each time a menu of the window's menu bar opens ([`refresh`]). The
//! menus show the last finished listing ([`items`]), so a script added to the folder is listed
//! without a restart.
//!
//! Until the first read ends the menu shows [`LOADING`], and [`SLOW`] once that read has taken
//! [`SLOW_SECS`].
//!
//! `ui.runInstalledScript {path}` runs a listed script (`script.run`) without the warning Other
//! Script… shows: the file was put in the folder to be run from the menu. The path is one a
//! listing gave; a file that is no longer a plain script under the folder is not run. With General ›
//! Run Startup Scripts on, the startup scripts run first (`script.startup.run`).
//!
//! A listed script's menu item gives `{script}`, the file's path below the folder with `/` between the
//! folders (`Export/PNG.jsx`). That is also the script's row in Edit › Keyboard Shortcuts and its
//! button on a toolbar made with New Toolbar ([`rows`]), so a saved shortcut names the same script
//! when the settings folder moves and in an exported set. A script a shortcut or a button names keeps
//! its row while its file is away and before the first listing. A shortcut runs its script before
//! the first listing if the file is there. The missing-script message appears only if the file is
//! absent or is no longer a script of the folder.

// PLAN: needs craft-menu, craft-host and craft-platform in crates/ui-egui/Cargo.toml (shell owner).
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::host::{Host, Wake};
use craft::menu::{CommandRef, Item, Node};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::scripts::NOT_LISTED;
use vectorcraft_engine::script::folder::{Entry, Listing, MAX_LABEL_CHARS};

use crate::VectorcraftApp;
use crate::shortcut_editor::Snapshot;

/// The command a listed script's menu item runs.
pub const COMMAND: &str = "ui.runInstalledScript";
/// The menu's note under a listing that may lack scripts.
pub const TRUNCATED: &str = "Some scripts were not listed";
/// The menu's note when the folder is there and cannot be read.
pub const UNREADABLE: &str = "The Scripts folder cannot be read";
/// The menu's note while the first read is under way.
pub const LOADING: &str = "Loading scripts…";
/// The menu's note once the first read has taken [`SLOW_SECS`].
pub const SLOW: &str = "The Scripts folder is still being read";
/// The notes, for the catalogs ([`crate::menus::menu_strings`]).
pub const LABELS: &[&str] = &[TRUNCATED, UNREADABLE, LOADING, SLOW];
/// How long the first read runs before the menu shows [`SLOW`].
pub const SLOW_SECS: f64 = 2.0;

/// The command Other Script… runs, which only File › Scripts itself lists.
const OTHER_SCRIPT: &str = "ui.runScript";

/// A script that Keyboard Shortcuts and the toolbars list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptRow {
    /// What its menu item runs: [`COMMAND`] with `{script}`.
    pub command: CommandRef,
    /// The label of its menu item.
    pub label: String,
    /// The titles of the menus that hold it, from File: a subfolder's title is the folder's name.
    pub path: Vec<String>,
    /// True when the script is in the folder listing. False when only a shortcut or button names it.
    pub listed: bool,
}

impl ScriptRow {
    /// The row of the script at `script` below the folder, shown as `label` under `folders`; `None`
    /// when a shortcut set cannot save it ([`script_of`]).
    fn new(script: &str, label: String, folders: impl IntoIterator<Item = String>, listed: bool) -> Option<ScriptRow> {
        let command = CommandRef::with_params(COMMAND, json!({ "script": script }));
        script_of(&command.id, &command.params)?;
        let path = ["File", "Scripts"].map(String::from).into_iter().chain(folders).collect();
        Some(ScriptRow { command, label, path, listed })
    }

    /// The row of a script the listing does not hold, named from its path.
    fn away(script: &str) -> Option<ScriptRow> {
        let (folders, file) = script.rsplit_once('/').map_or((None, script), |(folders, file)| (Some(folders), file));
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        ScriptRow::new(script, shown_name(stem), folders.into_iter().flat_map(|folders| folders.split('/')).map(shown_name), false)
    }
}

/// The file or folder name `name` as a listing's labels show it.
fn shown_name(name: &str) -> String {
    vectorcraft_plugins::permissions::display_text(name, MAX_LABEL_CHARS)
}

/// The rows of `scripts`, which the rows `listed` do not hold. One whose folder has another script with
/// its label shows its whole file name, as a listing's do.
fn away_rows<'a>(listed: &[ScriptRow], scripts: impl Iterator<Item = &'a String>) -> Vec<ScriptRow> {
    let mut away: Vec<(&str, ScriptRow)> = scripts.filter_map(|script| Some((script.as_str(), ScriptRow::away(script)?))).collect();
    let mut names: HashMap<(Vec<String>, String), usize> = HashMap::new();
    for row in listed.iter().chain(away.iter().map(|(_, row)| row)) {
        *names.entry((row.path.clone(), row.label.clone())).or_default() += 1;
    }
    for (script, row) in &mut away {
        if names.get(&(row.path.clone(), row.label.clone())).is_some_and(|n| *n > 1) {
            row.label = shown_name(script.rsplit('/').next().unwrap_or(script));
        }
    }
    away.into_iter().map(|(_, row)| row).collect()
}

/// The shortcut editor's entries with the scripts' rows, and what they were made from.
struct KeptSnapshot {
    base: Arc<Snapshot>,
    rows: Arc<[ScriptRow]>,
    with_rows: Arc<Snapshot>,
}

#[derive(Default)]
struct State {
    /// The reads of the folder, keyed by the folder; built at the first read.
    queue: Option<JobQueue<PathBuf, Listing>>,
    /// The Scripts folder of the last read asked for or taken in.
    root: Option<PathBuf>,
    /// The scripts that a shortcut or a toolbar's button names ([`note_saved`]).
    saved: Vec<String>,
    /// The listed scripts, then the ones of `saved` that are not listed.
    rows: Arc<[ScriptRow]>,
    snapshot: Option<KeptSnapshot>,
    /// The last finished listing.
    listing: Arc<Listing>,
    /// How many finished listings differed from the one before, and how often the note before the
    /// first listing changed.
    revision: u64,
    /// A listing has been taken in.
    loaded: bool,
    /// When the first read started, in seconds of [`craft::platform::clock::monotonic_ms`], until a
    /// listing comes.
    first_read: Option<f64>,
}

impl State {
    /// The queue, built on the host's jobs; false without a host (no listing is read then).
    fn ensure_queue(&mut self, ctx: &egui::Context) -> bool {
        if self.queue.is_none() {
            let Some(host) = Host::try_of_ctx(ctx) else { return false };
            let wake = ctx.clone();
            let wake = Wake::new(move || wake.request_repaint());
            self.queue = Some(JobQueue::new(host.jobs_shared().clone(), wake, QueueOptions::default()));
        }
        true
    }

    /// The note in place of a listing before the first one, at `now` seconds.
    fn note_at(&self, now: f64) -> Option<&'static str> {
        if self.loaded {
            return None;
        }
        let started = self.first_read?;
        Some(if now - started >= SLOW_SECS { SLOW } else { LOADING })
    }

    /// Show a finished listing of the folder `root`; the first one also takes the place of the loading
    /// note.
    fn take_in(&mut self, root: PathBuf, listing: Listing) {
        let changed = *self.listing != listing;
        if changed {
            self.listing = Arc::new(listing);
        }
        if changed || !self.loaded {
            self.revision += 1;
        }
        (self.loaded, self.first_read) = (true, None);
        self.root = Some(root);
        self.list_rows();
    }

    /// Makes `rows` from the listing and `saved`. Equal rows stay the same allocation, which the lists
    /// made from them are kept by.
    fn list_rows(&mut self) {
        let mut rows = Vec::new();
        let mut listed = HashSet::new();
        if let Some(root) = &self.root {
            for (folders, label, path) in self.listing.scripts() {
                let Some(script) = relative(root, path) else { continue };
                rows.extend(ScriptRow::new(&script, label.to_string(), folders.into_iter().map(String::from), true));
                listed.insert(script);
            }
        }
        let away = away_rows(&rows, self.saved.iter().filter(|script| !listed.contains(*script)));
        rows.extend(away);
        if *self.rows != *rows {
            self.rows = rows.into();
        }
    }
}

/// The path of the script `path` below the Scripts folder `root`, with `/` between the folders;
/// `None` for a path that is not below it or not Unicode.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let names: Option<Vec<&str>> = path.strip_prefix(root).ok()?.components().map(|c| c.as_os_str().to_str()).collect();
    Some(names?.join("/")).filter(|script| is_relative(script))
}

/// Is `script` file and folder names with `/` between them, which name nothing outside the folder?
fn is_relative(script: &str) -> bool {
    script.split('/').all(|name| {
        let mut parts = Path::new(name).components();
        !name.starts_with('.') && matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == name)
    })
}

/// The file at `script` below the folder `root`.
fn below(root: &Path, script: &str) -> PathBuf {
    script.split('/').fold(root.to_path_buf(), |path, name| path.join(name))
}

/// The script the command `id` with `params` runs by its path below the folder, when a shortcut set
/// can save it: a key longer than a set reads back names none.
pub(crate) fn script_of<'a>(id: &str, params: &'a Value) -> Option<&'a str> {
    let params_given = params.as_object().filter(|given| id == COMMAND && given.len() == 1)?;
    let script = params_given.get("script")?.as_str().filter(|script| is_relative(script))?;
    CommandRef::parse_key(&CommandRef::with_params(id, params.clone()).key()).map(|_| script)
}

/// The script the shortcut or button saved as `key` runs.
fn saved_script(key: &str) -> Option<String> {
    let command = CommandRef::parse_key(key.starts_with(COMMAND).then_some(key)?)?;
    script_of(&command.id, &command.params).map(str::to_string)
}

/// The relative key for a shortcut saved with only a string `path` below the Scripts folder.
pub(crate) fn key_of_saved_path(key: &str) -> Option<String> {
    let command = CommandRef::parse_key(key.strip_prefix(COMMAND)?.starts_with(' ').then_some(key)?)?;
    let params = command.params.as_object().filter(|params| params.len() == 1)?;
    let path = params.get("path")?.as_str()?;
    let script = relative(state().root.as_deref()?, Path::new(path))?;
    ScriptRow::away(&script).map(|row| row.command.key())
}

/// Notes the scripts that `app`'s shortcuts and toolbar buttons name, so that they have [`rows`]
/// while they are not listed.
pub(crate) fn note_saved(app: &VectorcraftApp) {
    let shortcuts = app.shortcut_overrides.iter().filter(|(_, texts)| !texts.is_empty()).filter_map(|(key, _)| saved_script(key));
    let buttons = app.ui.custom_toolbars.iter().flat_map(|bar| &bar.commands).filter_map(|id| saved_script(id));
    let mut seen = HashSet::new();
    let saved: Vec<String> = shortcuts.chain(buttons).filter(|script| seen.insert(script.clone())).collect();
    let mut state = state();
    if state.saved != saved {
        state.saved = saved;
        state.list_rows();
    }
}

/// The scripts that Keyboard Shortcuts and the toolbars list: the listed ones in menu order, then
/// the ones only a shortcut or a button names.
pub(crate) fn rows() -> Arc<[ScriptRow]> {
    state().rows.clone()
}

/// The shortcut editor's entries `base` with the scripts' [`rows`], which `build` adds; the same
/// allocation while neither changes.
pub(crate) fn snapshot_with_rows(base: Arc<Snapshot>, build: fn(&Snapshot, &[ScriptRow]) -> Snapshot) -> Arc<Snapshot> {
    let rows = {
        let state = state();
        if state.rows.is_empty() {
            return base;
        }
        if let Some(kept) = &state.snapshot
            && Arc::ptr_eq(&kept.base, &base)
            && Arc::ptr_eq(&kept.rows, &state.rows)
        {
            return kept.with_rows.clone();
        }
        state.rows.clone()
    };
    // Built without the lock held.
    let with_rows = Arc::new(build(&base, &rows));
    state().snapshot = Some(KeptSnapshot { base, rows, with_rows: with_rows.clone() });
    with_rows
}

/// The listing the menus show. One per process in the app; one per thread in tests, which run in
/// parallel threads, each with its own folder.
fn state() -> MutexGuard<'static, State> {
    #[cfg(any(test, feature = "testing"))]
    if crate::under_test() {
        thread_local!(static OF_THREAD: &'static Mutex<State> = Box::leak(Box::default()));
        return OF_THREAD.with(|s| *s).lock().unwrap_or_else(|e| e.into_inner());
    }
    static S: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The clock the notes follow, in seconds.
fn now() -> f64 {
    craft::platform::clock::monotonic_ms() / 1000.0
}

/// The most different names the menu shows in one session. Each is kept for the rest of the
/// session (menu items hold `&'static str` labels), at most 128 characters each.
pub const MAX_NAMES: usize = 16_384;

/// Leak-once interning of the names the menu shows; `None` for a new name once [`MAX_NAMES`] are
/// kept, so renaming scripts over and over keeps the memory bounded.
pub(crate) fn intern(s: &str) -> Option<&'static str> {
    type Names = Mutex<std::collections::HashSet<&'static str>>;
    static SET: std::sync::OnceLock<Names> = std::sync::OnceLock::new();
    let names = || SET.get_or_init(Default::default);
    #[cfg(any(test, feature = "testing"))]
    let names = || {
        thread_local!(static OF_THREAD: &'static Names = Box::leak(Box::default()));
        if crate::under_test() { OF_THREAD.with(|s| *s) } else { names() }
    };
    let mut set = names().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = set.get(s) {
        return Some(v);
    }
    if set.len() >= MAX_NAMES {
        return None;
    }
    let v: &'static str = Box::leak(s.to_string().into_boxed_str());
    set.insert(v);
    Some(v)
}

/// Changes whenever the menus' listing or the note before the first listing changes, so the menus
/// are laid out again. The low bit is the [`SLOW`] note, which the clock brings in.
pub fn revision() -> u64 {
    let state = state();
    state.revision * 2 + u64::from(state.note_at(now()) == Some(SLOW))
}

/// Moves [`revision`] on this test's thread with the listing left as it was, as a read that finds the same scripts does.
#[cfg(test)]
pub(crate) fn bump_revision() {
    state().revision += 1;
}

/// Read the Scripts folder again, unless the session has no folder (the web, and a run without
/// preferences) or the context has no host. A read asked for while one runs waits for it (the
/// queue runs one job per folder). `ctx` is asked to draw when the read ends.
pub fn refresh(app: &VectorcraftApp, ctx: &egui::Context) {
    let Some(root) = app.session.scripts_dir().map(Path::to_path_buf) else { return };
    let mut state = state();
    if !state.ensure_queue(ctx) {
        return;
    }
    state.root = Some(root.clone());
    if let Some(queue) = &state.queue {
        let read = root.clone();
        let clock = app.session.script_listing_clock();
        // The app's own folder, read for the person at the keyboard.
        queue.submit(root, Priority::VISIBLE, move |_| {
            vectorcraft_engine::file_access::unconfined(|| vectorcraft_engine::script::folder::list(&read, clock))
        });
    }
    if !state.loaded && state.first_read.is_none() {
        // The menus show the loading note, and a frame comes when it is due to change to SLOW.
        state.first_read = Some(now());
        state.revision += 1;
        ctx.request_repaint_after(Duration::from_secs_f64(SLOW_SECS));
    }
}

/// Once per pass: read the folder at the first pass and in a pass whose input says the window
/// became the active one, then take in the reads that ended. Only the pass that receives the
/// window event reads; a second pass of the frame just takes in.
pub fn poll(app: &VectorcraftApp, ctx: &egui::Context) {
    let first = state().queue.is_none();
    if first || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
        refresh(app, ctx);
    }
    take();
}

/// Take in the reads that ended.
fn take() {
    let mut state = state();
    let Some(queue) = &state.queue else { return };
    let done: Vec<(PathBuf, Listing)> = std::iter::from_fn(|| queue.try_recv()).map(|done| (done.key, done.result)).collect();
    for (root, listing) in done {
        state.take_in(root, listing);
    }
}

/// Wait for the reads under way, however long they take, and take them in.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn finish() {
    {
        let state = state();
        if let Some(queue) = &state.queue {
            assert!(queue.finish(Duration::MAX), "the reads of the Scripts folder could not finish");
        }
    }
    take();
}

/// File › Scripts' items: the listed scripts and subfolders, a note when some may be missing or
/// the folder cannot be read, or one before the first listing, then Check Script… and Other
/// Script….
pub fn items() -> Vec<Node> {
    items_at(now())
}

/// [`items`] with the notes as they are at `now` seconds.
pub(crate) fn items_at(now: f64) -> Vec<Node> {
    fn level(entries: &[Entry], root: &Path) -> Vec<Node> {
        entries
            .iter()
            .filter_map(|e| match e {
                Entry::Script { label, path } => {
                    let params = relative(root, path).map_or_else(|| json!({ "path": path.to_string_lossy() }), |script| json!({ "script": script }));
                    Some(Node::Item(Item::new(CommandRef::with_params(COMMAND, params), label.to_string())))
                }
                Entry::Folder { label, entries } => {
                    let inner = level(entries, root);
                    (!inner.is_empty()).then(|| Node::submenu(label.to_string(), inner))
                }
            })
            .collect()
    }
    let (listing, root, note) = {
        let state = state();
        (state.listing.clone(), state.root.clone().unwrap_or_default(), state.note_at(now))
    };
    let mut nodes = level(&listing.entries, &root);
    let notes = [listing.truncated.then_some(TRUNCATED), listing.unreadable.then_some(UNREADABLE), note];
    nodes.extend(notes.into_iter().flatten().map(crate::menus::placeholder));
    if !nodes.is_empty() {
        nodes.push(Node::Separator);
    }
    nodes.extend([
        Node::Item(Item::new(CommandRef::new("ui.checkScript"), "Check Script…")),
        Node::Item(Item::new(CommandRef::new(OTHER_SCRIPT), "Other Script…")),
    ]);
    nodes
}

/// Is `children` a subfolder's submenu, named after the folder? Its first item is a listed script
/// or another subfolder, and it has no Other Script…, which only File › Scripts itself has.
pub fn is_folder(children: &[Node]) -> bool {
    let listed = match children.first() {
        Some(Node::Item(item)) => item.command.id == COMMAND,
        Some(Node::Submenu { children, .. }) => is_folder(children),
        _ => false,
    };
    listed && !children.iter().any(|c| matches!(c, Node::Item(item) if item.command.id == OTHER_SCRIPT))
}

/// May the request being served read the listed script (or the saved proof setup) `p` names, by its
/// `path` or by its `script` below the folder? Under an automation read root (a control client's
/// request), a script outside the root is left out of `ui.menu.list`, as `script.listInstalled`
/// refuses to list the folder there.
pub fn readable(p: &Value) -> bool {
    let field = |key: &str| p.get(key).and_then(Value::as_str);
    let path = match field("script") {
        Some(script) => state().root.as_deref().map(|root| below(root, script).to_string_lossy().into_owned()),
        None => field("path").map(str::to_string),
    };
    path.is_some_and(|path| vectorcraft_engine::file_access::check_read(&path).is_ok())
}

/// May the request being served see the row of the script saved as `key`? Under an automation read
/// root, `shortcuts.list` and `shortcuts.exportText` leave out what `ui.menu.list` does
/// ([`readable`]). True for every other key.
pub(crate) fn may_list(key: &str) -> bool {
    if !key.starts_with(COMMAND) {
        return true;
    }
    // Only a request under a read root asks where the script is: before the first read no folder is known.
    vectorcraft_engine::file_access::current().is_none() || CommandRef::parse_key(key).is_none_or(|command| readable(&command.params))
}

/// The file that `path`, or `script` below the Scripts folder, names in `p`.
fn asked_file(app: &VectorcraftApp, p: &Value) -> Result<String, String> {
    let given = |key: &str| p.get(key).filter(|value| !value.is_null());
    match (given("path"), given("script")) {
        (Some(_), Some(_)) => Err("give `path` or `script`, not both".into()),
        (None, Some(script)) => {
            let script = script
                .as_str()
                .filter(|script| is_relative(script))
                .ok_or("`script` must be a script's path below the Scripts folder, with / between the folders")?;
            let root = app.session.scripts_dir().ok_or(NOT_LISTED)?;
            Ok(below(root, script).to_string_lossy().into_owned())
        }
        (path, None) => Ok(path.and_then(Value::as_str).ok_or("missing `path`")?.to_string()),
    }
}

/// `ui.runInstalledScript {path | script}`: run the listed script at `path`, or at `script` below the
/// folder. `script.run` reads the file once, checks it as a listed script and runs that text, so its
/// `#include` lines and `$.evalFile` read in the folder that read found. A script that is no longer in
/// the folder is not run, and the folder is read again.
pub fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let path = asked_file(app, p)?;
    // With startup scripts to run first, a script no longer in the folder is found before they run.
    let listed = match app.session.startup_skip() {
        Some(_) => Ok(()),
        None => app.session.installed_script(&path).map(drop).map_err(|e| e.to_string()),
    };
    listed.and_then(|()| crate::script_runs::run_chosen(app, json!({ "path": path, "installed": true }))).inspect_err(|e| {
        if e == NOT_LISTED
            && let Some(ctx) = app.ui_ctx.clone()
        {
            refresh(app, &ctx);
        }
    })
}
