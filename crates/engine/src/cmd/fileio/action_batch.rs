//! `action.batch`: play an action's commands on every file in a folder, or on every data set
//! of the open document (the Actions panel menu's Batch…).
//!
//! Public options follow the Batch dialog: source Folder or Data Sets; destination None,
//! Save and Close, or Folder; Override Open / Save / Export; with a Folder source, Place Object in
//! Same Document, which puts every processed file in one open document. Cited:
//! <https://helpx.adobe.com/illustrator/desktop/automate-visualize-data/automate-actions/batch-options.html>
//!
//! The document that the files go into, their place in it, the group for each file, the single undo
//! step and the choices the option does not work with ([`SameDocument`]) are VectorCraft's own rules.

#[cfg(not(target_arch = "wasm32"))]
use std::{
    borrow::Cow,
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
use super::super::{ParamsPlace, check_switches, find_command, switch_or, text_param};
use super::super::{Result, Session, bad};
#[cfg(not(target_arch = "wasm32"))]
use crate::EngineError;
#[cfg(not(target_arch = "wasm32"))]
use crate::cmd::swatchlib::{concealed_file_name, concealed_library_ids};
#[cfg(not(target_arch = "wasm32"))]
use crate::journal::{Journal, json_heap_bytes, json_member_overhead};
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_doc::cancel;

#[cfg(target_arch = "wasm32")]
pub(super) fn action_batch(_: &mut Session, _: &Value) -> Result<Value> {
    Err(bad("action.batch", "no file system here"))
}

/// Caps on a batch (folders and MCP payloads are untrusted).
#[cfg(not(target_arch = "wasm32"))]
const MAX_BATCH_FILES: usize = 500;
#[cfg(not(target_arch = "wasm32"))]
const MAX_BATCH_DEPTH: usize = 8;

#[cfg(not(target_arch = "wasm32"))]
const RESOLVED_STEPS: &str = "resolvedBatchSteps";

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    static CAPTURE_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(Journal::MAX_BYTES) };
}

/// Resolved values retained for replay across all sources. A missing remainder marks a fatal overflow.
#[cfg(not(target_arch = "wasm32"))]
struct Capture {
    rows: serde_json::Map<String, Value>,
    remaining: Option<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Capture {
    fn default() -> Self {
        #[cfg(test)]
        let limit = CAPTURE_LIMIT.get();
        #[cfg(not(test))]
        let limit = Journal::MAX_BYTES;
        Self { rows: serde_json::Map::new(), remaining: Some(limit) }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Capture {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        charge(&mut self.remaining, bytes)
    }
}

/// Takes `bytes` from the replay capture's `remaining` estimate, or fails and leaves it `None`
/// (a fatal overflow) when it holds less.
fn charge(remaining: &mut Option<usize>, bytes: usize) -> Result<()> {
    *remaining = remaining.and_then(|remaining| remaining.checked_sub(bytes));
    if remaining.is_none() {
        return Err(crate::EngineError::Other(format!(
            "action.batch replay capture exceeds the {} MiB limit. Source edits or files may already have changed",
            crate::journal::Journal::MAX_BYTES >> 20
        )));
    }
    Ok(())
}

/// Keeps what a step of an action batch pass resolved beyond its `requested` params, leaving out
/// the `path` and `folder` that Override Save and Export rewrite. Each value, and the step's key
/// when it keeps any, is charged to the pass's replay capture before it is kept, so a source whose
/// steps resolve large values stops at the step that passes the limit.
pub(super) fn keep_step_note(kept: &mut crate::BatchInputNotes, requested: Option<&Value>, noted: &Value) -> Result<()> {
    let mut step = serde_json::Map::new();
    if let Value::Object(noted) = noted {
        for (key, value) in noted {
            if matches!(key.as_str(), "path" | "folder") || requested.and_then(|p| p.get(key.as_str())) == Some(value) {
                continue;
            }
            if step.is_empty() {
                // The step's key is its place in the action, below 256: at most three digits.
                charge(&mut kept.remaining, crate::journal::json_member_overhead(3))?;
            }
            charge(&mut kept.remaining, crate::journal::json_member_overhead(key.len()) + crate::journal::json_heap_bytes(value))?;
            step.insert(key.clone(), value.clone());
        }
    }
    kept.notes.push(if step.is_empty() { Value::Null } else { Value::Object(step) });
    Ok(())
}

/// Shared Batch options for one run.
#[cfg(not(target_arch = "wasm32"))]
struct Run<'a> {
    label: &'a str,
    steps: &'a [Value],
    stop_on_error: bool,
    override_save: bool,
    override_export: bool,
    destination: &'a str,
    dest_folder: Option<&'a str>,
    dataset_file_naming: &'a str,
    resolved: Option<&'a Value>,
    captured: &'a std::cell::RefCell<Capture>,
    written: &'a std::rc::Rc<std::cell::RefCell<Written>>,
    written_files: &'a std::cell::RefCell<HashSet<FileIdentity>>,
}

/// The text file a batch logs its errors to (`errorLogPath`): the batch's label, a line for each
/// failed file or data set with its error, and how the batch ended.
#[cfg(not(target_arch = "wasm32"))]
struct ErrorLog<'a> {
    path: String,
    label: &'a str,
    /// The lines of the failures so far; none until [`ErrorLog::create`] makes the file.
    failures: std::cell::RefCell<Option<Vec<String>>>,
    /// How many files or data sets have been played, failed ones included.
    played: std::cell::Cell<usize>,
    /// The file or data set being played, which a panic ends.
    playing: std::cell::RefCell<Option<String>>,
    /// The paths concealed from the client when the file was made ([`concealed_paths`]).
    concealed: std::cell::RefCell<Vec<ConcealedPath>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> ErrorLog<'a> {
    fn new(path: String, label: &'a str) -> Self {
        Self { path, label, failures: Default::default(), played: Default::default(), playing: Default::default(), concealed: Default::default() }
    }

    /// Plays the batch `play`, then finishes the log ([`ErrorLog::finish`]), also when `play` panics.
    fn while_playing(&self, s: &mut Session, play: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
        // The panic goes on to the command's own guard, which puts the session back.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play(s))) {
            Ok(mut result) => {
                self.finish(s, &mut result);
                result
            }
            Err(panic) => {
                let msg = crate::guard::panic_message(panic.as_ref());
                if let Some(source) = self.playing.take() {
                    self.add(&source, &msg);
                }
                let mut ended = Err(EngineError::Internal { cmd: "action.batch".into(), msg });
                self.finish(s, &mut ended);
                match ended {
                    // The guard reports this text, which also says when the log was not written.
                    Err(EngineError::Internal { msg, .. }) => std::panic::resume_unwind(Box::new(msg)),
                    _ => std::panic::resume_unwind(panic),
                }
            }
        }
    }

    /// Makes the file, replacing one there, before the batch plays `steps` on `sources` or on the
    /// open document. A log that cannot be written, or that is one of `sources`, the file of an open
    /// document or an existing file a step names, stops the batch before it changes anything.
    fn create(&self, s: &Session, sources: &[String], steps: &[Value]) -> Result<()> {
        let path = Path::new(&self.path);
        let open = s.documents().iter().flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()]).flatten();
        if open.chain(sources.iter().map(String::as_str)).any(|file| same_file(path, Path::new(file))) {
            return Err(bad("action.batch", "`errorLogPath` names a source file or the file of an open document"));
        }
        if step_paths(steps).iter().any(|file| same_file(path, Path::new(&super::absolute_path(file)))) {
            return Err(bad("action.batch", "`errorLogPath` names a file a step of the action uses"));
        }
        // A file that may be written but not read could not be checked, so not finished, later. One
        // there already is refused before it is replaced.
        if path.is_file() {
            std::fs::File::open(path).map_err(|e| EngineError::Other(format!("{}: {e}", self.path)))?;
        }
        super::write_file(&self.path, self.heading().as_bytes())?;
        self.check_unchanged()?;
        *self.failures.borrow_mut() = Some(Vec::new());
        *self.concealed.borrow_mut() = concealed_paths(s);
        Ok(())
    }

    /// The first line of the log, which is all the file holds until the batch ends.
    fn heading(&self) -> String {
        format!("Batch: {}\n", one_line(self.label))
    }

    /// An error when the file does not hold what [`ErrorLog::create`] wrote, or cannot be read to tell. A
    /// file that is gone is no error. This compares contents, so a write of the same bytes is not told.
    fn check_unchanged(&self) -> Result<()> {
        let heading = self.heading();
        let same = match std::fs::metadata(&self.path) {
            Ok(meta) if meta.len() != heading.len() as u64 => Ok(false),
            Ok(_) => std::fs::read(&self.path).map(|bytes| bytes == heading.as_bytes()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(e),
        };
        match same {
            Ok(true) => Ok(()),
            Ok(false) => Err(EngineError::Other(format!("{}: the file was written while the batch ran", self.path))),
            Err(e) => Err(EngineError::Other(format!("{}: {e}", self.path))),
        }
    }

    /// Notes that `source`, a file's path or a data set's name, starts to play.
    fn start(&self, source: &str) {
        self.playing.replace(Some(source.to_owned()));
    }

    /// Counts a file or data set that played without an error.
    fn played(&self) {
        self.playing.take();
        self.played.set(self.played.get() + 1);
    }

    /// Counts and adds the failure of `source`, a file's path or a data set's name.
    fn add(&self, source: &str, error: &str) {
        self.played();
        if let Some(failures) = self.failures.borrow_mut().as_mut() {
            failures.push(format!("{}: {}", one_line(source), one_line(error)));
        }
    }

    /// Writes the failures and the outcome `result` of the batch to the file, and gives a finished
    /// batch's reply `errorLogPath`, or `errorLogError` when the file could not be written. The error of
    /// a batch that ended early then says so too. The file is
    /// left as it is when it was written while the batch ran, as by a step ([`ErrorLog::check_unchanged`]).
    /// Canceling the batch does not stop the write. The client may read the log, so the paths that
    /// replies conceal from it are concealed there too ([`concealed_paths`]). Does nothing when the
    /// batch stopped before [`ErrorLog::create`].
    fn finish(&self, s: &Session, result: &mut Result<Value>) {
        let Some(mut lines) = self.failures.take() else { return };
        match result {
            Ok(r) => {
                if r["stopped"] == true {
                    lines.push("Stop on Errors ended the batch at this error.".into());
                }
                lines.push(format!("{} processed, {} failed", r["count"], r["failed"]));
            }
            Err(e) => {
                let failed = lines.len();
                lines.push(format!("The batch ended early: {}", one_line(&e.to_string())));
                lines.push(format!("{} processed, {failed} failed", self.played.get()));
            }
        }
        let logged = self.check_unchanged().and_then(|()| {
            let mut concealed = self.concealed.take();
            concealed.extend(concealed_paths(s));
            let text = format!("{}{}\n", self.heading(), conceal(&lines.join("\n"), concealed));
            cancel::scope(&cancel::CancelToken::new(), None, || super::write_file(&self.path, text.as_bytes()))
        });
        match (result, logged) {
            (Ok(r), Ok(())) => r["errorLogPath"] = json!(self.path),
            (Ok(r), Err(e)) => r["errorLogError"] = json!(e.to_string()),
            (Err(_), Ok(())) => {}
            (Err(EngineError::Internal { msg, .. }), Err(e)) => msg.push_str(&format!("; the error log was not written: {e}")),
            (Err(ended), Err(e)) => *ended = EngineError::Other(format!("{ended}; the error log was not written: {e}")),
        }
    }
}

/// A path that a client confined to its roots does not get to see.
#[cfg(not(target_arch = "wasm32"))]
struct ConcealedPath {
    path: String,
    /// The text it is shown as.
    shown: String,
    /// Whether the path is concealed only where a text names it whole, not where it begins a longer one.
    whole: bool,
}

/// The paths a reply conceals from the client in force: the libraries of `s` it may not read
/// ([`concealed_library_ids`]), and the recovery folder outside its read roots with each folder on the
/// way there, one of which an error names when it is missing. None without roots in force.
#[cfg(not(target_arch = "wasm32"))]
fn concealed_paths(s: &Session) -> Vec<ConcealedPath> {
    if crate::file_access::current().is_none() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for (id, shown) in concealed_library_ids(s, []) {
        if let (Some(path), Some(name)) = (id.strip_prefix("loaded/"), shown.strip_prefix("loaded/")) {
            paths.push(ConcealedPath { path: path.into(), shown: name.into(), whole: false });
        }
    }
    let recovery = crate::cmd::recovery::folder(s).map(|(folder, _)| folder).filter(|folder| crate::file_access::check_read(folder).is_err());
    for (depth, folder) in recovery.iter().flat_map(|folder| Path::new(folder).ancestors()).enumerate() {
        if folder.file_name().is_some() {
            let path = folder.to_string_lossy().into_owned();
            paths.push(ConcealedPath { shown: concealed_file_name(&path), path, whole: depth > 0 });
        }
    }
    paths
}

/// `text` with each of `paths` written as the text it is shown as, also where a path has the other
/// separator or `\\` for `\`, as quoted text has it.
#[cfg(not(target_arch = "wasm32"))]
fn conceal(text: &str, mut paths: Vec<ConcealedPath>) -> String {
    // The longest first, so a path that starts with another one is replaced whole.
    paths.sort_by_key(|p| std::cmp::Reverse(p.path.len()));
    let mut text = text.to_owned();
    for ConcealedPath { path, shown, whole } in &paths {
        for path in [path.clone(), path.replace('\\', "\\\\"), path.replace('\\', "/"), path.replace('/', "\\")] {
            let mut out = String::with_capacity(text.len());
            let mut rest = text.as_str();
            while let Some(at) = rest.find(&path) {
                let (before, after) = (&rest[..at], &rest[at + path.len()..]);
                let goes_on = after.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '/' | '\\' | '_' | '-'));
                out.push_str(before);
                out.push_str(if *whole && goes_on { &path } else { shown });
                rest = after;
            }
            out.push_str(rest);
            text = out;
        }
    }
    text
}

/// The files and folders the params of `steps` name ([`ParamsPlace`]), at any depth.
#[cfg(not(target_arch = "wasm32"))]
fn step_paths(steps: &[Value]) -> Vec<&str> {
    let mut paths = Vec::new();
    // Each value still to read, with its place in the params and whether it names a file or a folder.
    let mut stack: Vec<_> = steps.iter().map(|step| (step, ParamsPlace::top(None), false)).collect();
    while let Some((value, place, named)) = stack.pop() {
        match value {
            Value::String(path) if named => paths.push(path.as_str()),
            Value::Array(items) => {
                let step = ParamsPlace::step(items);
                stack.extend(items.iter().enumerate().map(|(i, item)| (item, place.item(i, step), named)));
            }
            Value::Object(fields) => {
                let carried = ParamsPlace::carried(fields);
                stack.extend(fields.iter().map(|(key, field)| {
                    let (below, location) = place.member(key, carried);
                    (field, below, location.is_some())
                }));
            }
            _ => {}
        }
    }
    paths
}

/// `text` with its line breaks written as spaces, so it takes one line of a log.
#[cfg(not(target_arch = "wasm32"))]
fn one_line(text: &str) -> String {
    text.split(['\n', '\r']).map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The files a batch run wrote with its steps and its Folder destination, grouped by [`written_key`],
/// each with the path it was written at, the source whose pass wrote it and, when a Save or Save As
/// step or the Folder destination wrote it, the document saved ([`crate::DocState::uid`]).
#[cfg(not(target_arch = "wasm32"))]
type Written = std::collections::HashMap<String, Vec<(std::path::PathBuf, String, Option<u64>)>>;

/// The group a file is kept under in [`Written`]: the file with links followed when it exists, else
/// its folder with links followed (or, when the system cannot give that, as written and made
/// absolute) and its name, all in lower case and then in upper case (`K` and the Kelvin sign, `σ`
/// and `ς` give one group). Names that a folder may open as one file, such as names that differ only
/// in case, fall in one group; [`same_file`] then tells whether they are one file.
#[cfg(not(target_arch = "wasm32"))]
fn written_key(path: &std::path::Path) -> String {
    use crate::cmd::findfiles::real_path;

    let real = real_path(path).unwrap_or_else(|_| {
        let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        let folder = real_path(folder).or_else(|_| std::path::absolute(folder)).unwrap_or_else(|_| folder.to_path_buf());
        folder.join(path.file_name().unwrap_or_default())
    });
    real.to_string_lossy().to_lowercase().to_uppercase()
}

/// Whether `a` and `b` name one existing file now, as the folder holding it opens them: on Unix
/// the same device and inode, on Windows the same volume and file index (the `same-file` crate).
#[cfg(all(not(target_arch = "wasm32"), unix))]
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let identity = |path: &std::path::Path| std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).map(|m| (m.dev(), m.ino()));
    identity(a).is_some_and(|a| identity(b) == Some(a))
}

/// Whether `a` and `b` name one existing file now: the same volume and file index (the `same-file`
/// crate), or, when a file cannot be opened to read its index, the same path with links followed.
/// Each file is opened with no read or write access, so a file that may not be read, or that another
/// program holds open without sharing it, is compared too.
#[cfg(all(not(target_arch = "wasm32"), windows))]
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt as _;
    let identity = |path: &std::path::Path| ::same_file::Handle::from_file(std::fs::OpenOptions::new().access_mode(0).open(path)?);
    match (identity(a), identity(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.is_file() && std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a)),
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(unix), not(windows)))]
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.is_file() && std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
}

/// Whether Override Save or Override Export points step `c` into the destination folder
/// ([`rewrite_paths`]).
#[cfg(not(target_arch = "wasm32"))]
fn redirects(run: &Run<'_>, c: &Value) -> bool {
    let id = c.get("command").and_then(Value::as_str).unwrap_or("");
    run.dest_folder.is_some()
        && ((run.override_save && matches!(id, "document.save" | "file.saveAs"))
            || (run.override_export && (redirects_export_file(id) || exports_folder(id))))
}

/// Play `commands` on each source file or data set.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn action_batch(s: &mut Session, p: &Value) -> Result<Value> {
    use super::{absolute_path, may_write};

    const C: &str = "action.batch";
    let cmds = p.get("commands").and_then(Value::as_array).ok_or_else(|| bad(C, "missing `commands`"))?;
    if cmds.is_empty() {
        return Err(bad(C, "`commands` must not be empty"));
    }
    if cmds.len() > 256 {
        return Err(bad(C, "more than 256 commands"));
    }
    for (i, c) in cmds.iter().enumerate() {
        let id = c.get("command").and_then(Value::as_str).unwrap_or("");
        let refuse = |reason: &str| bad(C, action_step(i, id, reason));
        if id.is_empty() {
            return Err(refuse("missing `command`"));
        }
        if id == "command.batch" || id == "action.batch" {
            return Err(refuse("batches cannot nest"));
        }
        // `command.batch` refuses the batch when it reaches this step, which would fail every file or data set it plays.
        if id == "prefs.import" {
            return Err(refuse("`prefs.import` runs on its own, not as a batch step"));
        }
        if find_command(id).is_none() {
            return Err(refuse(&super::super::params::unknown_command(id).to_string()));
        }
    }
    // Every option is checked before the destination folder is made.
    let source = text_param(p, "source", C)?.unwrap_or("folder");
    if !matches!(source, "folder" | "datasets") {
        return Err(bad(C, "`source` must be `folder` or `datasets`"));
    }
    let destination = text_param(p, "destination", C)?.unwrap_or("none");
    if !matches!(destination, "none" | "saveAndClose" | "folder") {
        return Err(bad(C, "`destination` must be `none`, `saveAndClose` or `folder`"));
    }
    let dest_folder = text_param(p, "destinationFolder", C)?.map(absolute_path);
    text_param(p, "folder", C)?;
    let label = text_param(p, "label", C)?.unwrap_or("Batch").to_string();
    let dataset_file_naming = text_param(p, "datasetFileNaming", C)?.unwrap_or("fileDataSetName");
    if source == "datasets" && !matches!(dataset_file_naming, "fileNumber" | "fileDataSetName" | "dataSetName") {
        return Err(bad(C, "`datasetFileNaming` must be `fileNumber`, `fileDataSetName` or `dataSetName`"));
    }
    let override_open = switch_or(p, "overrideOpen", true, C)?;
    let stop_on_error = switch_or(p, "stopOnError", true, C)?;
    let override_save = switch_or(p, "overrideSave", true, C)?;
    let override_export = switch_or(p, "overrideExport", true, C)?;
    check_switches(p, &["includeSubdirs"], C)?;
    if switch_or(p, PLACE_IN_SAME, false, C)? {
        if source != "folder" {
            return Err(bad(C, "`placeInSameDocument` places the files of a folder: `source` must be `folder`"));
        }
        if destination != "none" {
            return Err(bad(C, "`placeInSameDocument` closes each file without saving it: `destination` must be `none`"));
        }
        // The placed files are one undo step, which a step that begins or ends undo groups would split.
        let steps = p.get("commands").and_then(Value::as_array).into_iter().flatten();
        for (index, step) in steps.enumerate() {
            let id = step.get("command").and_then(Value::as_str).unwrap_or("");
            if id.starts_with("edit.undoGroup.") {
                return Err(bad(C, action_step(index, id, "undo groups do not work with `placeInSameDocument`")));
            }
            // Each would drop the undo step of the files placed so far, and the first two the files too.
            if matches!(id, "file.revert" | "file.closeAll" | "edit.clearHistory") {
                return Err(bad(C, action_step(index, id, "it does not work with `placeInSameDocument`")));
            }
        }
    }
    let log = match text_param(p, "errorLogPath", C)? {
        None => None,
        Some(path) if path.trim().is_empty() => return Err(bad(C, "`errorLogPath` must name a file")),
        Some(path) => {
            let path = absolute_path(path);
            may_write(&path)?;
            Some(ErrorLog::new(path, &label))
        }
    };
    if destination == "folder" {
        let Some(ref folder) = dest_folder else {
            return Err(bad(C, "`destinationFolder` is required when destination is `folder`"));
        };
        may_write(folder)?;
        std::fs::create_dir_all(folder).map_err(|e| bad(C, format!("{folder}: {e}")))?;
    }
    let mut captured = Capture::default();
    captured.charge(json_member_overhead(RESOLVED_STEPS.len()))?;
    // The journal entry also keeps the rows the params give: [`Session::noted`] merges them over
    // the new ones, so a replay that adds sources holds both.
    if let Some(given) = p.get(RESOLVED_STEPS).filter(|rows| !rows.is_null()) {
        captured.charge(json_heap_bytes(given))?;
    }
    let captured = std::cell::RefCell::new(captured);
    let written = std::rc::Rc::new(std::cell::RefCell::new(Written::new()));
    let written_files = std::cell::RefCell::new(HashSet::new());
    let run = Run {
        label: &label,
        steps: cmds,
        stop_on_error,
        override_save,
        override_export,
        destination,
        dest_folder: dest_folder.as_deref(),
        dataset_file_naming,
        resolved: s.replaying().then(|| p.get(RESOLVED_STEPS)).flatten(),
        captured: &captured,
        written: &written,
        written_files: &written_files,
    };
    let play = |s: &mut Session| match source {
        "folder" => batch_folder(s, C, p, override_open, &run, log.as_ref()),
        "datasets" => {
            let one_file = batch_overwrites_one_file(s, p);
            batch_datasets(s, C, &run, log.as_ref()).map(|mut r| {
                if one_file {
                    r["warning"] = json!(ONE_FILE_WARNING);
                }
                r
            })
        }
        _ => Err(bad(C, "`source` must be `folder` or `datasets`")),
    };
    let result = crate::file_access::with_written_contents(|| match &log {
        Some(log) => log.while_playing(s, play),
        None => play(s),
    })?;
    s.note_journal(RESOLVED_STEPS, Value::Object(captured.into_inner().rows));
    Ok(result)
}

/// The `warning` of a Data Sets batch for which [`batch_overwrites_one_file`] holds.
#[cfg(not(target_arch = "wasm32"))]
const ONE_FILE_WARNING: &str = "each data set saves over the same file, which keeps only the last data set";

/// Whether an `action.batch` with params `p` plays on data sets of the open document in `s` and
/// writes each data set to the same file. Save and Close saves the open document over its own file
/// after every data set, unless a Save step that Override Save points into `destinationFolder`
/// first makes each data set's file the document's own. A step that the batch does not point into `destinationFolder` writes the
/// same file every time when it writes one: a Save, Save As, Save a Copy, Save as Template, Export,
/// Export Selection, Export Font, Export Font Features, Export Font Collection, Export Font Specimen, PDF, EPS, DXF, Save for Web, Save for Office
/// Documents or Export Cut File step that gives a `path`; a Save step without a `path` when the
/// document has a file of its own (saved, and not converted from an older version or restored by
/// Data Recovery) and the step gives no `format` or
/// the document's own; a Save step that puts the document back into the library graphic it was opened
/// from ([`super::saves_library_graphic`]); an Export for Screens step whose `folder`, given or from its
/// `exportPreset`, names a folder, or an Export Assets or Export 3D Assets step that gives a
/// `folder`, when Override Export does not give each data set its own folder.
/// Other save steps fail without writing a file, and other export steps return their data.
pub fn batch_overwrites_one_file(s: &Session, p: &Value) -> bool {
    if p.get("source").and_then(Value::as_str) != Some("datasets") {
        return false;
    }
    let folder = p.get("destinationFolder").and_then(Value::as_str).is_some();
    let redirected = |key: &str| folder && p.get(key).and_then(Value::as_bool).unwrap_or(true);
    let (save, export) = (redirected("overrideSave"), redirected("overrideExport"));
    let steps = p.get("commands").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    if p.get("destination").and_then(Value::as_str) == Some("saveAndClose") && !saves_move_to_each_file(steps, save) {
        return true;
    }
    // The format of the open document's own file, which a Save step without a `path` writes.
    let own_format = s.active().filter(|st| st.path.is_some() && !st.converted && !st.recovered).map(|st| st.format);
    let names = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    steps.iter().any(|c| {
        let params = c.get("params").cloned().unwrap_or_else(|| Value::Object(Default::default()));
        let path = names(params.get("path"));
        let own_file = || match params.get("format").and_then(Value::as_str).filter(|f| !f.is_empty()) {
            None => own_format.is_some(),
            Some(f) => own_format.is_some_and(|own| super::format(f).is_some_and(|f| f.id == own)),
        };
        match c.get("command").and_then(Value::as_str).unwrap_or("") {
            "document.save" => !save && (path || own_file() || super::saves_library_graphic(s, super::SaveMode::Save, &params)),
            "file.saveAs" => !save && path,
            "file.saveCopy" | "file.saveAsTemplate" => path,
            id if redirects_export_file(id) => !export && path,
            // The batch does not point these exports into `destinationFolder`.
            "document.exportPdf"
            | "document.exportEps"
            | "document.exportDxf"
            | "document.exportForWeb"
            | "document.exportForOffice"
            | "cut.export" => path,
            // Override Export gives a folder export a folder for each data set; otherwise its `folder` stays.
            "document.exportForScreens" => !export && super::screens::with_preset(s, &params).is_ok_and(|p| names(p.get("folder"))),
            // The asset exports take no preset and write only into a `folder` the step gives.
            "assets.export" | "assets.export3D" => !export && names(params.get("folder")),
            _ => false,
        }
    })
}

/// Is `id` an export that writes one file at its `path`, which Override Export points into the
/// destination folder?
fn redirects_export_file(id: &str) -> bool {
    matches!(
        id,
        "document.export"
            | "document.exportSelection"
            | "document.exportFont"
            | "document.exportFontFeatures"
            | "document.exportFontCollection"
            | crate::font_specimen::COMMAND
    )
}

/// Is `id` a font export, which refuses an open drawing's file as its destination?
#[cfg(not(target_arch = "wasm32"))]
fn exports_font_file(id: &str) -> bool {
    matches!(id, "document.exportFont" | "document.exportFontFeatures" | "document.exportFontCollection" | crate::font_specimen::COMMAND)
}

/// Whether `steps` hold a Save, Save As or `document.save` step that Override Save points at each
/// data set's own file in the destination folder (`redirected`). Such a step makes that file the
/// document's own, so Save and Close then saves each data set to its own file.
fn saves_move_to_each_file(steps: &[Value], redirected: bool) -> bool {
    redirected && steps.iter().any(|c| retargeting_save(c, true))
}

/// Whether step `c` is a Save, Save As or `document.save` that writes a file (its own `path`, or one
/// in the destination folder when `redirected`) and makes that file the document's own: a save in
/// the native template format writes a copy and leaves the document's file as it was.
fn retargeting_save(c: &Value, redirected: bool) -> bool {
    if !matches!(c.get("command").and_then(Value::as_str), Some("document.save" | "file.saveAs")) {
        return false;
    }
    let params = c.get("params");
    let path = params.and_then(|p| p.get("path")).and_then(Value::as_str).filter(|p| !p.is_empty());
    let format_ok = match params.and_then(|p| p.get("format")).and_then(Value::as_str).filter(|f| !f.is_empty()) {
        Some(f) => super::format(f).is_some_and(|f| f.id != "template"),
        // Override Save gives the step a native file name; else its own path names the format.
        None if redirected => true,
        None => path.and_then(super::format_for_name).is_none_or(|f| f.id != "template"),
    };
    format_ok && (redirected || path.is_some())
}

/// The switch that places every processed file in the document open when the batch starts.
#[cfg(not(target_arch = "wasm32"))]
const PLACE_IN_SAME: &str = "placeInSameDocument";

/// The open document that Place Object in Same Document places the files in.
#[cfg(not(target_arch = "wasm32"))]
struct SameDocument {
    /// The document ([`crate::DocState::uid`]).
    uid: u64,
    /// How often the document had been reverted when the batch started ([`crate::DocState::reverts`]).
    reverts: u64,
    /// The document opened for the file being played, until it is closed.
    source: std::cell::Cell<Option<u64>>,
    /// The groups placed so far and their names, in the order of the files.
    placed: std::cell::RefCell<Vec<(vectorcraft_doc::NodeId, String)>>,
    /// The document's [`crate::DocState::history_restores`] when the batch started.
    restores: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl SameDocument {
    /// The active document. An error when none is open, or when no layer in it takes new art.
    fn active(s: &mut Session, cmd: &str) -> Result<Self> {
        if s.active().is_none() {
            return Err(bad(cmd, "`placeInSameDocument` needs an open document to place the files in"));
        }
        // As a step of another batch, the interaction holds that batch's own edits and stays open.
        if !s.previewing && s.batch_stash.is_none() {
            // Typing or a drag in progress is an undo step of its own, before the batch's.
            super::super::edit::settle_interaction(s)?;
        }
        let st = s.doc()?;
        st.target_parent()?;
        Ok(Self { uid: st.uid, reverts: st.reverts, source: Default::default(), placed: Default::default(), restores: st.history_restores })
    }

    /// Makes the document the active one again. An error when a step closed or reverted it.
    fn activate(&self, s: &mut Session) -> Result<()> {
        let index = s.documents().iter().position(|d| d.uid == self.uid);
        if !index.is_some_and(|i| s.set_active(i)) {
            return Err(bad("action.batch", "the action closed the document the files are placed in"));
        }
        if s.doc()?.reverts != self.reverts {
            return Err(bad("action.batch", "the action reverted the document the files are placed in"));
        }
        Ok(())
    }

    /// Closes the document opened for the file being played without saving it, when it is open.
    fn close_source(&self, s: &mut Session) -> Result<()> {
        let source = self.source.take();
        match s.documents().iter().position(|d| Some(d.uid) == source) {
            Some(index) => s.execute("file.close", &json!({"index": index})).map(drop),
            None => Ok(()),
        }
    }

    /// The ids of the placed groups that the document `st` still has. Once an Undo or Redo in it has
    /// restored another state, a new object may have taken a group's id, so from then on only a group
    /// with the name that was placed counts.
    fn still_placed(&self, st: &crate::DocState) -> Vec<vectorcraft_doc::NodeId> {
        let restored = st.history_restores != self.restores;
        let same =
            |n: &vectorcraft_doc::Node, name: &String| matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }) && n.name.as_ref() == Some(name);
        let placed = self.placed.borrow();
        placed.iter().filter(|(id, name)| st.doc.node(*id).is_some_and(|n| !restored || same(n, name))).map(|(id, _)| *id).collect()
    }

    /// Selects the groups placed so far, as placing one does, when there are any: the steps played for
    /// a file that was not placed may have changed the selection of the document, which is active.
    fn select_placed(&self, s: &mut Session) -> Result<()> {
        let st = s.doc()?;
        let ids = self.still_placed(st);
        let mut placed = st.selection.clone();
        placed.set(ids.iter().copied());
        if !ids.is_empty() && placed != st.selection {
            s.select(|_, selection| *selection = placed)?;
        }
        Ok(())
    }

    /// When the steps played on the document opened for the source file at `path` (`played`: the
    /// file's row), adds its art to the document as a group named after the file. The row then gives
    /// the group's id as `placed`. The file's document is closed without saving it either way.
    /// `warnings` are those of opening the file.
    fn place(&self, s: &mut Session, label: &str, path: &str, warnings: &[String], played: Result<Value>) -> Result<Value> {
        const C: &str = "action.batch";
        let art = played.and_then(|row| {
            let file = s.documents().iter().find(|d| Some(d.uid) == self.source.get());
            let file = file.ok_or_else(|| bad(C, "the action closed the file's document, so its art was not placed"))?;
            if file.preview_only {
                return Err(bad(C, "only this Affinity file's embedded preview could be read, so it was not placed"));
            }
            let group = crate::cmd::place::document_group(file, &super::file_name(path), warnings, C)?;
            Ok((row, group))
        });
        let active = self.activate(s);
        let is_active = active.is_ok();
        let placed = art.and_then(|(mut row, group)| {
            active?;
            let before = self.still_placed(s.doc()?);
            let id = crate::cmd::place::add_group(s, label, group, &before, C)?;
            self.placed.borrow_mut().push((id, super::file_name(path)));
            row["placed"] = json!(id.0);
            Ok(row)
        });
        if placed.is_err() && is_active {
            // The file's own error is the one to report.
            let _ = self.select_placed(s);
        }
        // Closed after its art went in: the document then keeps the fonts from the file's own Fonts
        // folder that the art is drawn in.
        self.close_source(s)?;
        placed
    }
}

/// The warnings in the result of a `document.open`, with one for each linked file it did not find
/// that no warning names. A warning names a file in single quotes, alone or at the end of a path.
#[cfg(not(target_arch = "wasm32"))]
fn open_warnings(open: &Value) -> Vec<String> {
    let given = open["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let mut warnings: Vec<String> = given.map(str::to_string).collect();
    for name in open["missingLinks"].as_array().into_iter().flatten().filter_map(|row| row["name"].as_str()) {
        // The importers quote the path as the file writes it, spaces around it included.
        let named = |w: &String| {
            w.match_indices(name)
                .any(|(at, _)| w[..at].trim_end().ends_with(['\'', '/', '\\', ':']) && w[at + name.len()..].trim_start().starts_with('\''))
        };
        if !warnings.iter().any(named) {
            warnings.push(format!("linked file '{name}' wasn't found"));
        }
    }
    warnings
}

/// Plays the steps on each file of the source folder. With [`PLACE_IN_SAME`], the files' art goes
/// into the active document as one undo step, which is taken back when the batch as a whole fails,
/// and that document is active again afterwards.
#[cfg(not(target_arch = "wasm32"))]
fn batch_folder(s: &mut Session, cmd: &str, p: &Value, override_open: bool, run: &Run<'_>, log: Option<&ErrorLog<'_>>) -> Result<Value> {
    if !switch_or(p, PLACE_IN_SAME, false, cmd)? {
        return play_folder(s, cmd, p, override_open, run, log, None);
    }
    let same = SameDocument::active(s, cmd)?;
    let mut panic = None;
    // The undo step ends before a panic carries on to the command's guard.
    let result = crate::cmd::library::in_one_step(s, |s| {
        let (result, payload) = super::batch::run_unwinding(s, |s| play_folder(s, cmd, p, override_open, run, log, Some(&same)));
        if payload.is_some() {
            // The panic is what the batch reports, whether or not these work.
            let _ = same.close_source(s);
            let _ = same.activate(s);
        }
        panic = payload;
        result
    });
    if let Some(panic) = panic {
        std::panic::resume_unwind(panic);
    }
    // A document that the action closed has given its error in the files' rows.
    let _ = same.activate(s);
    result
}

#[cfg(not(target_arch = "wasm32"))]
fn play_folder(
    s: &mut Session,
    cmd: &str,
    p: &Value,
    override_open: bool,
    run: &Run<'_>,
    log: Option<&ErrorLog<'_>>,
    same: Option<&SameDocument>,
) -> Result<Value> {
    use super::{absolute_path, may_read};

    let folder = text_param(p, "folder", cmd)?.map(absolute_path).ok_or_else(|| bad(cmd, "missing `folder`"))?;
    may_read(&folder)?;
    let include_subdirs = switch_or(p, "includeSubdirs", false, cmd)?;
    let files = collect_files(&folder, include_subdirs, 0)?;
    if files.len() > MAX_BATCH_FILES {
        return Err(bad(cmd, format!("more than {MAX_BATCH_FILES} files")));
    }
    if files.is_empty() {
        return Err(bad(cmd, "no readable files in the folder"));
    }
    if let Some(log) = log {
        log.create(s, &files, run.steps)?;
    }
    // Each file's name without its extension, through [`source_stem`] (`a..svg` gives `a`, the
    // folder Windows makes for `a.`, and `a\b.svg` keeps `a\b` where `\` is not a separator), with
    // `-2`, `-3`… after a name an earlier file used (`a.svg` and `sub/a.svg`, or `a.svg` and `a.ai`) or after a name whose files or folder an earlier file
    // wrote ([`StemPicker`]), as data set names are numbered. A file's stem is picked once it is
    // open, so its artboard files count ([`dataset_output_paths`]). No output takes the name of a
    // source file in the destination folder, other than that file's own output, of a subfolder of
    // the destination folder that holds source files, or of a file or folder already there
    // ([`dataset_existing_outputs`]), other than the source file itself. A write the picked names do
    // not foresee, such as an artboard file named after an artboard a step renamed, fails instead of
    // replacing a file that was in the folder before ([`KeptFiles`]).
    let (steps, places) = filter_steps(run.steps, override_open);
    let run = Run { steps: &steps, ..*run };
    let in_dest: Vec<Option<(String, bool)>> = files.iter().map(|path| name_in_folder(path, run.dest_folder)).collect();
    let mut picker =
        StemPicker { stems: std::collections::HashSet::new(), written: in_dest.iter().flatten().map(|(name, _)| name.clone()).collect() };
    let kept = KeptFiles::of(run.dest_folder).map(std::rc::Rc::new);
    let mut written = HashSet::new();
    let mut processed = Vec::new();
    let mut failed = 0usize;
    for (path, place) in files.iter().zip(&in_dest) {
        let ext = super::extension(path);
        let base = source_stem(std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or(""));
        let own = place.as_ref().filter(|(_, own)| *own).map(|(name, _)| name.clone());
        let pick = |st: &crate::DocState| {
            if let Some(same) = same {
                same.source.set(Some(st.uid));
            }
            let doc = &st.doc;
            let outputs = dataset_output_extensions(&run, doc, &remembered_options(st, &ext), &ext);
            // Only the source file itself may be replaced by its own output ([`same_entry`]).
            let existing = |stem: &str| {
                dataset_existing_outputs(run.dest_folder, stem, &outputs, doc).iter().any(|out| !same_entry(out, std::path::Path::new(path)))
            };
            picker.pick(&base, |stem| output_names(run.dest_folder, stem, &outputs, doc), existing, own.as_deref())
        };
        let guard = kept.as_ref().map(|kept| KeptFiles::guard(kept, Some(path)));
        if let Some(log) = log {
            log.start(path);
        }
        let (open, result) = process_one_file(s, &run, &places, path, pick, guard, &mut written);
        picker.written.extend(written.iter().cloned());
        // A file that stays open shows its own missing links; a placed one is closed, failed or not.
        let warnings = same.map(|_| open_warnings(&open)).unwrap_or_default();
        let result = match same {
            Some(same) => same.place(s, run.label, path, &warnings, result),
            None => result,
        };
        let with_warnings = |mut row: Value| {
            if !warnings.is_empty() {
                row["warnings"] = json!(warnings);
            }
            row
        };
        match result {
            Ok(row) => {
                processed.push(with_warnings(row));
                if let Some(log) = log {
                    log.played();
                }
            }
            Err(e) => {
                failed += 1;
                let error = e.to_string();
                if let Some(log) = log {
                    log.add(path, &error);
                }
                if run.captured.borrow().remaining.is_none() {
                    return Err(e);
                }
                processed.push(with_warnings(json!({"path": path, "error": error})));
                if run.stop_on_error {
                    return Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": true}));
                }
            }
        }
    }
    Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": false}))
}

#[cfg(not(target_arch = "wasm32"))]
fn batch_datasets(s: &mut Session, cmd: &str, run: &Run<'_>, log: Option<&ErrorLog<'_>>) -> Result<Value> {
    let st = s.doc()?;
    let names: Vec<String> = st.doc.variables.datasets.iter().map(|d| d.name.clone()).collect();
    if names.is_empty() {
        return Err(bad(cmd, "no data sets"));
    }
    if names.len() > MAX_BATCH_FILES {
        return Err(bad(cmd, format!("more than {MAX_BATCH_FILES} data sets")));
    }
    let redirected = run.override_save && run.dest_folder.is_some();
    // A recorded save with a file to write gives the document a file of its own before Save and Close.
    if run.destination == "saveAndClose" && !run.steps.iter().any(|c| retargeting_save(c, redirected)) {
        if st.path.is_none() {
            return Err(bad(cmd, "the document has never been saved"));
        }
        // `save_plan` writes no file for a document converted from an older version or restored by
        // Data Recovery.
        if st.converted || st.recovered {
            return Err(bad(cmd, "save the document with Save As before Save and Close"));
        }
    }
    // Made before the names are picked, so no data set's file takes the log's name.
    if let Some(log) = log {
        log.create(s, &[], run.steps)?;
    }
    let doc_stem = st.path.as_deref().and_then(|p| std::path::Path::new(p).file_stem().and_then(|s| s.to_str())).unwrap_or("Untitled").to_string();
    let saved = remembered_options(st, "vectorcraft");
    let stems = dataset_stems(&names, &doc_stem, run.dataset_file_naming, run, &st.doc, &saved)?;
    let outputs = dataset_output_extensions(run, &st.doc, &saved, "vectorcraft");
    // Reserve every planned stem and output so replacement stems leave later passes room.
    let mut taken: HashSet<_> = stems.iter().map(|stem| stem.to_lowercase()).collect();
    let mut reserved: HashSet<_> = stems.iter().flat_map(|stem| output_names(run.dest_folder, stem, &outputs, &st.doc)).collect();
    let doc_stem = safe_dataset_doc_stem(&doc_stem);
    // The document's own file may be saved over; no other file that was in the destination folder
    // before the batch is replaced ([`KeptFiles`]).
    let own = st.path.clone();
    let kept = KeptFiles::of(run.dest_folder).map(std::rc::Rc::new);
    let (steps, places) = filter_steps(run.steps, true);
    let run = Run { steps: &steps, ..*run };
    let mut written = HashSet::new();
    let mut processed = Vec::new();
    let mut failed = 0usize;
    let keys = capture_keys(&names);
    for (i, ((name, stem), key)) in names.iter().zip(&stems).zip(&keys).enumerate() {
        let mut stem = stem.as_str();
        let replacement;
        if let Some(st) = s.active() {
            let doc = &st.doc;
            let outputs = dataset_output_extensions(&run, doc, &remembered_options(st, "vectorcraft"), "vectorcraft");
            let output_names = |stem: &str| output_names(run.dest_folder, stem, &outputs, doc);
            if output_names(stem).iter().any(|name| written.contains(name)) {
                let base = dataset_stem_base(name, &doc_stem, run.dataset_file_naming, i);
                replacement = free_dataset_stem(&base, |candidate| {
                    candidate == base.as_str()
                        || taken.contains(&candidate.to_lowercase())
                        || output_names(candidate).iter().any(|name| reserved.contains(name) || written.contains(name))
                        || dataset_output_exists(run.dest_folder, candidate, &outputs, doc)
                })?;
                taken.insert(replacement.to_lowercase());
                reserved.extend(output_names(&replacement));
                stem = &replacement;
            }
        }
        if let Some(log) = log {
            log.start(name);
        }
        let mut pass = || process_one_dataset(s, &run, &places, key, name, stem, &mut written);
        let result = match &kept {
            Some(kept) => crate::file_access::with_write_guard(KeptFiles::guard(kept, own.as_deref()), pass),
            None => pass(),
        };
        match result {
            Ok(row) => {
                processed.push(row);
                if let Some(log) = log {
                    log.played();
                }
            }
            Err(e) => {
                failed += 1;
                let error = e.to_string();
                if let Some(log) = log {
                    log.add(name, &error);
                }
                if run.captured.borrow().remaining.is_none() {
                    return Err(e);
                }
                processed.push(json!({"dataset": name, "error": error}));
                if run.stop_on_error {
                    return Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": true}));
                }
            }
        }
    }
    Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": false}))
}

/// Whether `a` and `b` name the same directory entry: the same name listed in the same folder
/// ([`listed_entry`]). A file whose name differs from the other's only in case is another file on
/// a case-sensitive file system, and a link to a file, hard or symbolic, is an entry of its own;
/// two spellings of one name on a case-insensitive volume are the same entry.
#[cfg(not(target_arch = "wasm32"))]
fn same_entry(a: &std::path::Path, b: &std::path::Path) -> bool {
    listed_entry(a).is_some_and(|a| listed_entry(b) == Some(a))
}

/// The folder that holds `path`, with its links followed, and the name that folder lists for the
/// entry `path` names ([`listed_name`]); none when there is no such entry.
#[cfg(not(target_arch = "wasm32"))]
fn listed_entry(path: &std::path::Path) -> Option<(std::path::PathBuf, std::ffi::OsString)> {
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let dir = std::fs::canonicalize(dir).ok()?;
    let name = listed_name(&dir, path.file_name()?)?;
    Some((dir, name))
}

/// The name the folder `dir` lists for the entry `name` names in it: `name` itself when the folder
/// lists it, else the one listed name that differs from it only in case (on a volume that ignores
/// case); none when there is no entry, a link that leads nowhere included, by that name.
#[cfg(not(target_arch = "wasm32"))]
fn listed_name(dir: &std::path::Path, name: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    dir.join(name).symlink_metadata().ok()?;
    let lower = name.to_string_lossy().to_lowercase();
    let mut others = Vec::new();
    for listed in std::fs::read_dir(dir).ok()?.flatten().map(|entry| entry.file_name()) {
        if listed == name {
            return Some(listed);
        }
        if listed.to_string_lossy().to_lowercase() == lower {
            others.push(listed);
        }
    }
    if others.len() == 1 { others.pop() } else { None }
}

/// The files a batch writes into its destination folder. A write of a pass into that folder, or a
/// folder inside it, may replace only the file the pass works on or a file the batch wrote itself
/// ([`KeptFiles::guard`]): a write to any other file there, or to a link there that does not lead
/// to a folder, fails. So a write
/// that the names Batch picks do not foresee fails instead of replacing a file that was in the
/// folder before the batch, such as an artboard file named after an artboard a step renamed. A write
/// through a link is checked at the file the link leads to as well. An image that an SVG, DXF or DWG
/// file links to is not written again when its file can be read and holds its bytes already
/// ([`super::export_names::holds_bytes`]).
#[cfg(not(target_arch = "wasm32"))]
struct KeptFiles {
    /// The destination folder, with its links followed.
    folder: std::path::PathBuf,
    /// The files the batch's writes may create, each as its folder, with its links followed, and
    /// its name as written. A file that was there when the batch first checked a write to it is
    /// not one of them.
    written: std::cell::RefCell<std::collections::HashSet<std::path::PathBuf>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl KeptFiles {
    /// None without a folder. Its links are followed, also when the file access in force does not let
    /// the batch read or write it, so a subfolder the batch may write is still checked; a folder
    /// whose links cannot be followed is taken as written, made absolute. Paths are compared without
    /// the `\\?\` that following links adds on Windows ([`crate::cmd::findfiles::plain`]).
    fn of(folder: Option<&str>) -> Option<Self> {
        let folder = folder?;
        let folder = std::fs::canonicalize(folder).or_else(|_| std::path::absolute(folder)).ok()?;
        Some(Self { folder: crate::cmd::findfiles::plain(folder), written: Default::default() })
    }

    /// The write guard of a pass that may replace `own`, the source file or the document's own file
    /// ([`crate::file_access::with_write_guard`]). When `own` is a link, the file it leads to when
    /// the pass starts may be replaced too.
    fn guard(kept: &std::rc::Rc<Self>, own: Option<&str>) -> crate::file_access::WriteGuard {
        let own_target = own.and_then(|own| crate::file_access::resolve(own).ok());
        let own = own.map(std::path::PathBuf::from);
        let kept = std::rc::Rc::clone(kept);
        std::rc::Rc::new(move |path: &std::path::Path| kept.check(path, own.as_deref(), own_target.as_deref()))
    }

    /// An error when a write to `path`, or to the file a link at `path` leads to, would replace a file
    /// in the destination folder, or a folder inside it, other than `own` that the batch did not
    /// write. The file `own` led to when the pass started (`own_target`) may be replaced too, but not
    /// a link to it there. A target that is not there yet counts as written by the batch from then on.
    fn check(&self, path: &std::path::Path, own: Option<&std::path::Path>, own_target: Option<&std::path::Path>) -> std::result::Result<(), String> {
        let mut targets = vec![path.to_path_buf()];
        targets.extend(crate::file_access::resolve(&path.to_string_lossy()).ok());
        let mut new = Vec::new();
        for target in &targets {
            let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else { continue };
            let dir = if dir.as_os_str().is_empty() { std::path::Path::new(".") } else { dir };
            let dir = std::fs::canonicalize(dir).ok().map(crate::cmd::findfiles::plain);
            let Some(dir) = dir.filter(|dir| dir.starts_with(&self.folder)) else { continue };
            let key = dir.join(name);
            // A folder there, or a link to one, is not replaced: a write into it is checked on its own.
            match target.symlink_metadata() {
                Err(_) => new.push(key),
                Ok(meta) if meta.is_dir() || self.wrote(&key) => {}
                Ok(meta) if meta.is_symlink() && std::fs::metadata(target).is_ok_and(|m| m.is_dir()) => {}
                Ok(_) if own.is_some_and(|own| own == target.as_path() || same_entry(&key, own)) => {}
                Ok(_) if own_target == Some(target.as_path()) => {}
                Ok(_) => {
                    return Err(format!("{} was in the destination folder before the batch, which does not replace it", name.to_string_lossy()));
                }
            }
        }
        self.written.borrow_mut().extend(new);
        Ok(())
    }

    /// Whether the batch wrote the file `key` names: by that name, or by another spelling of it
    /// that differs only in case and names the same entry ([`same_entry`]).
    fn wrote(&self, key: &std::path::Path) -> bool {
        let written = self.written.borrow();
        let lower = |path: &std::path::Path| path.to_string_lossy().to_lowercase();
        written.contains(key) || written.iter().any(|w| lower(w) == lower(key) && same_entry(w, key))
    }
}

/// The output stem for a source file's name without its extension: without trailing periods and
/// spaces and with `-` after a Windows device name ([`super::screens::name_without_device`]), and
/// "file" when nothing is left. Other characters stay, so `a\b` and `a:b` keep their names on Linux
/// and macOS.
#[cfg(not(target_arch = "wasm32"))]
fn source_stem(stem: &str) -> String {
    let stem = super::screens::name_without_device(stem);
    if stem.is_empty() { "file".to_string() } else { stem }
}

/// The names in lower case of the files and folders that a source with the stem `stem` writes
/// into the destination folder ([`dataset_output_paths`]), artboard files included.
#[cfg(not(target_arch = "wasm32"))]
fn output_names(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<String> {
    dataset_output_paths(folder, stem, outputs, doc)
        .iter()
        .filter_map(|path| path.file_name().and_then(|name| name.to_str()).map(str::to_lowercase))
        .collect()
}

/// When the file at `path` is inside `folder`: the name in lower case of the file, when it is
/// directly inside, or of the subfolder of `folder` that holds it, and whether it is the file's own.
#[cfg(not(target_arch = "wasm32"))]
fn name_in_folder(path: &str, folder: Option<&str>) -> Option<(String, bool)> {
    let folder = std::fs::canonicalize(folder?).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    let mut parts = path.strip_prefix(&folder).ok()?.components();
    let first = parts.next()?.as_os_str().to_str()?.to_lowercase();
    Some((first, parts.next().is_none()))
}

/// Picks the stem of each folder source in turn: its name, with `-2`, `-3`… after it when an
/// earlier source used it or when one of the files or the folder it writes has the name of a file
/// or folder an earlier source wrote (`a.svg` writes the file `a.svg`, so the Export for Screens
/// folder of `a.svg.svg` is `a.svg-2`), a name in `written` from the start (the source files and
/// subfolders in the destination folder) other than its own file's, or the name of a file or folder
/// already in the destination folder other than the source file itself. Names are compared without
/// case.
#[cfg(not(target_arch = "wasm32"))]
struct StemPicker {
    stems: std::collections::HashSet<String>,
    written: std::collections::HashSet<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl StemPicker {
    /// `names` gives the names in lower case of what a stem writes, `existing` whether one of them,
    /// other than the source file itself, is already in the destination folder; `own` is the
    /// source's own name.
    fn pick(&mut self, base: &str, names: impl Fn(&str) -> Vec<String>, existing: impl Fn(&str) -> bool, own: Option<&str>) -> String {
        let mut name = base.to_string();
        let mut n = 1usize;
        loop {
            let lower = name.to_lowercase();
            let outputs = names(&name);
            if !self.stems.contains(&lower) && outputs.iter().all(|f| !self.written.contains(f) || own == Some(f.as_str())) && !existing(&name) {
                self.stems.insert(lower);
                self.written.extend(outputs);
                return name;
            }
            n += 1;
            name = format!("{base}-{n}");
        }
    }
}

/// Drop the `document.open` steps when `drop_open` (the batch opens each source file itself) → the
/// steps that stay, and the index of each in `cmds`.
#[cfg(not(target_arch = "wasm32"))]
fn filter_steps(cmds: &[Value], drop_open: bool) -> (Vec<Value>, Vec<usize>) {
    cmds.iter()
        .enumerate()
        .filter(|(_, c)| !(drop_open && c.get("command").and_then(Value::as_str) == Some("document.open")))
        .map(|(i, c)| (c.clone(), i))
        .unzip()
}

/// Plays the steps of `run` as one `command.batch`, in which
/// a save step that writes no file fails, as when the Actions panel plays the action. When a step
/// fails, the error names it by its place in the caller's `commands`, from 1, counting the Open
/// steps the batch skipped (`places` gives the index there of each step of `run`):
/// ``action step 3 (`object.move`) failed: …``. Any other error, such as one about the whole batch,
/// stays as it is. A save step that Override Save points into the destination folder fails before
/// it writes a file when one of its files is a file that an earlier step wrote
/// ([`play_checking_saves`]).
#[cfg(not(target_arch = "wasm32"))]
fn play_steps(
    s: &mut Session,
    run: &Run<'_>,
    places: &[usize],
    source: &str,
    stem: &str,
    default_ext: &str,
    written: &mut HashSet<String>,
) -> Result<Value> {
    use super::batch::{Step, batch_with};

    let mut commands = run.steps.to_vec();
    if let Some(recorded) = run.resolved.and_then(|rows| rows.get(source)) {
        for (command, place) in commands.iter_mut().zip(places) {
            if let Some(additions) = recorded.get(place.to_string()).and_then(Value::as_object) {
                if !command["params"].is_object() {
                    command["params"] = json!({});
                }
                if let Some(params) = command["params"].as_object_mut() {
                    params.extend(additions.iter().map(|(key, value)| (key.clone(), value.clone())));
                }
            }
        }
    }
    // A replayed source's recorded row wins over a new one when the entry merges them, and was
    // charged when the batch started, so its pass keeps no notes. Any other pass charges its
    // source's key now and each step's values and key as the step runs ([`keep_step_note`]).
    let replayed = run.resolved.and_then(|rows| rows.get(source)).is_some_and(|row| !row.is_null());
    let before = run.captured.borrow().remaining;
    let outer = if replayed {
        s.batch_input_notes.take()
    } else {
        run.captured.borrow_mut().charge(json_member_overhead(source.len()))?;
        let remaining = run.captured.borrow().remaining;
        s.batch_input_notes.replace(crate::BatchInputNotes { depth: s.depth + 1, notes: Vec::new(), remaining })
    };
    let params = json!({"label": run.label, "commands": commands, "requireSavePath": true});
    let mut assigned: Option<PathBuf> = None;
    let saved = s.active().map(|st| remembered_options(st, default_ext)).unwrap_or_default();
    let names = PassNames { stem, ext: output_extension(default_ext), saved };
    // The file the steps play on, which keeps its name after a Save As step moves the document.
    let input = s.active().and_then(|st| st.path.clone().or_else(|| st.links_from.clone()));
    // The files the steps put in place, as the file writers report them, until a step completes.
    let step_writes: std::rc::Rc<std::cell::RefCell<Vec<PathBuf>>> = std::rc::Rc::default();
    let keep_writes = |written: &mut HashSet<String>| keep_writes(run, step_writes.borrow_mut().drain(..), written);
    let mut point_steps = |step: Step<'_>| match step {
        Step::Prepare(s, step) => {
            if run.dest_folder.is_none() {
                return;
            }
            assigned = s.active().and_then(|st| {
                let sources = s
                    .documents()
                    .iter()
                    .flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()])
                    .flatten()
                    .chain(input.as_deref())
                    .map(Path::new);
                rewrite_paths(run, &st.doc, &names, step, written, sources)
            });
        }
        Step::Completed(result) => {
            if let Some(path) = assigned.take() {
                written.extend(written_names(&path, result));
            }
            keep_writes(written);
        }
    };
    let recorder = step_writes.clone();
    let record: crate::file_access::WriteRecord = std::rc::Rc::new(move |path: &Path| recorder.borrow_mut().push(path.to_path_buf()));
    let result = crate::file_access::with_write_record(record, || {
        if run.destination == "folder" || run.steps.iter().any(|c| is_save(c) && redirects(run, c)) {
            play_checking_saves(s, run, &params, source, &mut point_steps)
        } else {
            s.execute_with("command.batch", &params, |s, _, p| batch_with(s, p, &mut point_steps))
        }
    });
    // A step that failed may have written files before it stopped.
    keep_writes(written);
    let kept = s.batch_input_notes.take();
    s.batch_input_notes = outer;
    let notes = match kept {
        Some(kept) => {
            run.captured.borrow_mut().remaining = kept.remaining;
            kept.notes
        }
        None => Vec::new(),
    };
    // A failed pass publishes no notes, so its estimate is given back unless it passed the limit.
    if result.is_err() && run.captured.borrow().remaining.is_some() {
        run.captured.borrow_mut().remaining = before;
    }
    let result = result.map_err(|e| {
        let text = e.to_string();
        let Some((n, id, reason)) = batch_step_failure(&text) else { return e };
        let same = run.steps.get(n).and_then(|c| c.get("command")).and_then(Value::as_str) == Some(id);
        match places.get(n) {
            Some(&place) if same => EngineError::Other(action_step(place, id, reason)),
            _ => e,
        }
    })?;
    if replayed {
        return Ok(result);
    }
    let mut captured = run.captured.borrow_mut();
    let mut recorded = serde_json::Map::new();
    for (note, place) in notes.into_iter().zip(places) {
        let Value::Object(step) = note else { continue };
        recorded.insert(place.to_string(), Value::Object(step));
    }
    // A failed child batch publishes no partial notes. A later destination failure does not
    // undo successful child execution, whose per-source values still belong to its journal.
    if let Some(old) = captured.rows.insert(source.to_string(), Value::Object(recorded)) {
        let freed = json_member_overhead(source.len()) + json_heap_bytes(&old);
        captured.remaining = captured.remaining.map(|remaining| remaining + freed);
    }
    Ok(result)
}

/// Counts the files at `paths` as written by the batch: their names in the destination folder in
/// `written`, and the files themselves in [`Run::written_files`].
#[cfg(not(target_arch = "wasm32"))]
fn keep_writes(run: &Run<'_>, paths: impl IntoIterator<Item = PathBuf>, written: &mut HashSet<String>) {
    let mut written_files = run.written_files.borrow_mut();
    for path in paths {
        if let Some(folder) = run.dest_folder.map(Path::new) {
            written.extend(names_in_destination(&path, folder));
        }
        written_files.extend(file_identity(&path));
    }
}

/// Runs the `command.batch` with `params` of the pass over `source`, checking the saves of the steps
/// that Override Save points into the destination folder ([`checking_saves`]). `hook` gets each step
/// as `command.batch` reports it.
#[cfg(not(target_arch = "wasm32"))]
fn play_checking_saves(s: &mut Session, run: &Run<'_>, params: &Value, source: &str, mut hook: impl FnMut(super::batch::Step<'_>)) -> Result<Value> {
    use super::batch::{Step, batch_with};

    let save = std::rc::Rc::new(std::cell::Cell::new(None));
    let saving = save.clone();
    checking_saves(run, source, save, run.override_save && run.dest_folder.is_some(), || {
        s.execute_with("command.batch", params, |s, _, p| {
            batch_with(s, p, |point| {
                if let Step::Prepare(s, command) = &point {
                    saving.set(s.active().filter(|_| is_save(command)).map(|st| st.uid));
                }
                hook(point);
            })
        })
    })
}

/// Runs `f`, a part of the pass over `source`, keeping in [`Run::written`] the files it puts in
/// place, also those at a step's own path, as the file writers report each one
/// ([`crate::file_access::with_write_record`]). `save` holds the document ([`crate::DocState::uid`])
/// that a Save or Save As step or the Folder destination is saving, none while another step runs.
/// With `check`, such a save fails, before it writes a file, when one of its files, named as the
/// save runs (after an artboard rename), is a file that the pass of another source wrote, that a save
/// of another document wrote, or that any other step of the run wrote. A file counts while the name
/// it was written at still opens it ([`same_file`]), also after another step wrote it again, so a
/// name the folder opens as that file matches it. A save may write again the files an earlier save
/// of its document wrote in its own pass. It may also write again an image that an SVG, DXF or DWG
/// file links to when the batch last wrote the same bytes to it and cannot read it back
/// ([`super::export_names::write_image_again`]).
#[cfg(not(target_arch = "wasm32"))]
fn checking_saves<T>(run: &Run<'_>, source: &str, save: std::rc::Rc<std::cell::Cell<Option<u64>>>, check: bool, f: impl FnOnce() -> T) -> T {
    let (saving, written, pass) = (save.clone(), run.written.clone(), source.to_string());
    let guard: crate::file_access::WriteGuard = std::rc::Rc::new(move |path: &std::path::Path| {
        let document = saving.get();
        if !check || document.is_none() || crate::file_access::is_writing_again() {
            return Ok(());
        }
        // A save that makes a new file replaces nothing.
        if !path.is_file() {
            return Ok(());
        }
        let written = written.borrow();
        let earlier = |file: &(std::path::PathBuf, String, Option<u64>)| (file.2 != document || file.1 != pass) && same_file(path, &file.0);
        // The file's group first, then all files: a name outside the group (such as a hard link or
        // another Unicode form of the name) may open this file too, also when a save step of this
        // pass wrote it under this name before.
        let group = written.get(&written_key(path)).map_or(&[][..], Vec::as_slice);
        let replaces = group.iter().any(earlier) || written.values().flatten().any(earlier);
        if replaces {
            let name = path.file_name().map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy());
            return Err(format!("the save would replace {name}, which an earlier step of this batch wrote"));
        }
        Ok(())
    });
    let (written, pass) = (run.written.clone(), source.to_string());
    let record: crate::file_access::WriteRecord = std::rc::Rc::new(move |path: &std::path::Path| {
        let file = (path.to_path_buf(), pass.clone(), save.get());
        let mut written = written.borrow_mut();
        let files = written.entry(written_key(path)).or_default();
        match files.iter_mut().find(|(at, ..)| at == path) {
            Some(kept) => *kept = file,
            None => files.push(file),
        }
    });
    crate::file_access::with_write_guard(guard, || crate::file_access::with_write_record(record, f))
}

/// The text naming the member at `index` of an `action.batch`'s `commands`, counted from 1, with
/// its command id when it has one, and `reason`: ``action step 2 (`object.move`) failed: …``. The
/// checks before a batch runs and the errors of its steps as they run give the same text.
pub(crate) fn action_step(index: usize, id: &str, reason: &str) -> String {
    let n = index.saturating_add(1);
    if id.is_empty() {
        format!("action step {n} failed: {reason}")
    } else {
        format!("action step {n} (`{}`) failed: {reason}", vectorcraft_apischema::shown_key(id))
    }
}

/// The step number, command id and reason in the error `command.batch` gives when one of its steps
/// fails (``batch step 2 (`object.move`) failed: …``); none for any other error.
#[cfg(not(target_arch = "wasm32"))]
fn batch_step_failure(e: &str) -> Option<(usize, &str, &str)> {
    let rest = e.strip_prefix("batch step ")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    let n = rest[..digits].parse().ok()?;
    let (id, reason) = rest[digits..].strip_prefix(" (`")?.split_once("`) failed: ")?;
    Some((n, id, reason))
}

#[cfg(not(target_arch = "wasm32"))]
fn process_one_file(
    s: &mut Session,
    run: &Run<'_>,
    places: &[usize],
    path: &str,
    stem_for: impl FnOnce(&crate::DocState) -> String,
    guard: Option<crate::file_access::WriteGuard>,
    written: &mut HashSet<String>,
) -> (Value, Result<Value>) {
    let opened = match s.execute("document.open", &json!({"path": path})) {
        Ok(opened) => opened,
        Err(e) => return (Value::Null, Err(e)),
    };
    let ext = super::extension(path);
    let pass = || -> Result<Value> {
        let stem = stem_for(s.doc()?);
        let batch = play_steps(s, run, places, path, &stem, &ext, written)?;
        // Folder sources open a file per pass: close after Save and Close / Folder.
        finish_destination(s, run, &stem, &ext, path, true, written)?;
        Ok(json!({"path": path, "result": batch}))
    };
    let row = match guard {
        Some(guard) => crate::file_access::with_write_guard(guard, pass),
        None => pass(),
    };
    (opened, row)
}

/// The key under which each data set's resolved values are kept, in the order of `names`: the name
/// with each `#` doubled, and for each later data set with the same name, `#2`, `#3`… added. A key
/// with a single `#` before its last digits names a repeat, so a data set literally named `Same#2`
/// (keyed `Same##2`) never gets the values of the second data set named `Same`, in any document.
#[cfg(not(target_arch = "wasm32"))]
fn capture_keys(names: &[String]) -> Vec<String> {
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    names
        .iter()
        .map(|name| {
            let key = name.replace('#', "##");
            let n = seen.entry(name.as_str()).or_insert(0);
            *n += 1;
            if *n == 1 { key } else { format!("{key}#{n}") }
        })
        .collect()
}

/// Plays the steps on the data set named `name`, keeping its resolved values under `key`
/// ([`capture_keys`]).
#[cfg(not(target_arch = "wasm32"))]
fn process_one_dataset(
    s: &mut Session,
    run: &Run<'_>,
    places: &[usize],
    key: &str,
    name: &str,
    stem: &str,
    written: &mut HashSet<String>,
) -> Result<Value> {
    s.execute("dataset.select", &json!({"name": name}))?;
    let batch = play_steps(s, run, places, key, stem, "vectorcraft", written)?;
    // Data sets share one open document: write each row out but leave it open for the next.
    finish_destination(s, run, stem, "vectorcraft", key, false, written)?;
    Ok(json!({"dataset": name, "result": batch}))
}

/// Writes the pass over `source` to the batch's destination: a file source, given by its path, is
/// closed after it (`close`), and a data set, given by its key ([`capture_keys`]), leaves the
/// document open. The Folder destination's save or export fails instead of replacing a file that a
/// step, or the pass of another source, wrote ([`checking_saves`]), and its files count as written
/// for the passes after it ([`keep_writes`]).
#[cfg(not(target_arch = "wasm32"))]
fn finish_destination(s: &mut Session, run: &Run<'_>, stem: &str, ext: &str, source: &str, close: bool, written: &mut HashSet<String>) -> Result<()> {
    match run.destination {
        "none" => Ok(()),
        "saveAndClose" => {
            if close {
                s.execute("document.save", &json!({"path": source}))?;
            } else {
                s.execute("document.save", &json!({}))?;
            }
            if close {
                s.execute("file.close", &json!({}))?;
            }
            Ok(())
        }
        "folder" => {
            let folder = run.dest_folder.ok_or_else(|| bad("action.batch", "missing destination folder"))?;
            let out_ext = output_extension(ext);
            let out = output_path(folder, stem, out_ext).ok_or_else(|| bad("action.batch", "unsafe destination file name"))?;
            let out = out.to_string_lossy().into_owned();
            // When `close` is false (data sets), write a copy so the template keeps its path.
            let writes: std::rc::Rc<std::cell::RefCell<Vec<PathBuf>>> = std::rc::Rc::default();
            let recorder = writes.clone();
            let record: crate::file_access::WriteRecord = std::rc::Rc::new(move |path: &Path| recorder.borrow_mut().push(path.to_path_buf()));
            let document = std::rc::Rc::new(std::cell::Cell::new(Some(s.doc()?.uid)));
            let result = crate::file_access::with_write_record(record, || {
                checking_saves(run, source, document, true, || write_result(s, &out, out_ext, !close))
            });
            // A save that failed may have written files before it stopped.
            keep_writes(run, writes.take(), written);
            result?;
            if close {
                s.execute("file.close", &json!({}))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Builds the three data set naming forms, replaces unsafe name characters, and adds `-2`, `-3`
/// suffixes when a stem was used earlier or its output already exists in a folder the batch may
/// write.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_stems(
    names: &[String],
    doc_stem: &str,
    naming: &str,
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    saved: &serde_json::Map<String, Value>,
) -> Result<Vec<String>> {
    let doc_stem = safe_dataset_doc_stem(doc_stem);
    let outputs = dataset_output_extensions(run, doc, saved, "vectorcraft");
    let mut taken = HashSet::new();
    let mut reserved = HashSet::new();
    let mut stems = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let base = dataset_stem_base(name, &doc_stem, naming, i);
        let candidate = free_dataset_stem(&base, |candidate| {
            taken.contains(&candidate.to_lowercase())
                || output_names(run.dest_folder, candidate, &outputs, doc).iter().any(|name| reserved.contains(name))
                || dataset_output_exists(run.dest_folder, candidate, &outputs, doc)
        })?;
        taken.insert(candidate.to_lowercase());
        reserved.extend(output_names(run.dest_folder, &candidate, &outputs, doc));
        stems.push(candidate);
    }
    Ok(stems)
}

/// The document stem data set names build on: `Untitled` when the safe name is empty, `.` or `..`.
#[cfg(not(target_arch = "wasm32"))]
fn safe_dataset_doc_stem(doc_stem: &str) -> String {
    let stem = super::screens::safe_file_name(doc_stem);
    if stem.is_empty() || matches!(stem.as_str(), "." | "..") { "Untitled".to_string() } else { stem }
}

/// The unnumbered stem of the data set `name` at `index` under the `naming` option.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_stem_base(name: &str, doc_stem: &str, naming: &str, index: usize) -> String {
    use super::screens::{file_part, safe_file_name};

    let safe = file_part(name);
    let safe_data_set = safe_file_name(&safe);
    let ordinal = format!("{doc_stem}{:03}", index + 1);
    match naming {
        "fileNumber" => ordinal,
        "dataSetName" if !safe_data_set.is_empty() => safe_data_set,
        "dataSetName" => ordinal,
        // Without trailing periods and spaces, which Windows drops from a folder name, so the
        // Export for Screens folders of `Set.` and `Set` are numbered apart.
        _ => safe_file_name(&format!("{doc_stem}_{safe}")),
    }
}

/// `base`, or the first `-2` to `-10000` suffix of it that `taken` does not refuse.
#[cfg(not(target_arch = "wasm32"))]
fn free_dataset_stem(base: &str, taken: impl Fn(&str) -> bool) -> Result<String> {
    if !taken(base) {
        return Ok(base.to_string());
    }
    for suffix in 2..=10_000 {
        let candidate = format!("{base}-{suffix}");
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err(bad("action.batch", "no free data set file name in destination folder"))
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct DatasetOutput {
    ext: String,
    /// The file suffix number, with 1 for the unnumbered path.
    step_number: usize,
    artboards: bool,
    joiner: &'static str,
    /// An Export for Screens or Export Assets step writes into the folder `{stem}` instead.
    folder: bool,
    /// The artboard name suffixes of the artboards an export picks, in the order it writes them.
    picked: Vec<String>,
    /// The extension of the image map a JPEG export writes beside each image (`imageMap`).
    map: Option<&'static str>,
}

/// Lists numbered step outputs and reserves artboard file names for saves with any artboard or
/// exports with multiple artboards. Per-artboard names count for VectorCraft, template, AI and AIT
/// saves unless the step gives `separateArtboards: false`, EPS saves of two or more artboards unless
/// it gives `useArtboards: false`, and SVG, SVGZ, EPS, raster, DXF, EMF, WMF and AI exports unless
/// the step writes one file ([`writes_one_file`]). A legacy AI save counts them for two or more
/// artboards whatever `separateArtboards` says ([`writes_legacy_ai`]). A JPEG export whose `imageMap`
/// is `client` or `server` also reserves the `.html` or `.map` file beside each image, when the
/// export shows an object with a URL and an Image Map shape ([`image_map`]), or, for an export after
/// a step or data set that can change the art, when the document has one anywhere. An Export for Screens or Export Assets step reserves the folder `{stem}` ([`rewrite_paths`]). The
/// Folder destination writes `default_ext` (`vectorcraft` when it is empty), with the artboard files
/// [`destination_writes_artboards`] counts; `saved` holds the options the document remembers.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_output_extensions(
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    saved: &serde_json::Map<String, Value>,
    default_ext: &str,
) -> Vec<DatasetOutput> {
    let (destination, steps) = allocate_outputs(run, doc, saved, default_ext);
    destination.into_iter().chain(steps.into_iter().flatten()).collect()
}

/// Predict redirected outputs from the starting artboards to choose a source or data set stem. `saved`
/// is as [`dataset_output_extensions`] reads it. An export shows the starting art when only saves and
/// exports come before it and the document has no data sets.
#[cfg(not(target_arch = "wasm32"))]
fn allocate_outputs(
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    saved: &serde_json::Map<String, Value>,
    default_ext: &str,
) -> (Option<DatasetOutput>, Vec<Option<DatasetOutput>>) {
    let destination_ext = output_extension(default_ext);
    let destination = destination_output(run, doc, saved, destination_ext);
    let mut settled = doc.variables.datasets.is_empty();
    let mut steps: Vec<_> = run
        .steps
        .iter()
        .map(|step| {
            let output = redirected_output(run, step, doc, destination_ext, settled);
            settled &= is_save(step) || step.get("command").and_then(Value::as_str).is_some_and(|id| exports_folder(id) || redirects_export_file(id));
            output
        })
        .collect();
    let parts = if destination.iter().chain(steps.iter().flatten()).any(|output| output.artboards) { artboard_output_parts(doc) } else { Vec::new() };
    // Every name shares the same source stem, so compare only the suffixes that follow it.
    let mut reserved: HashSet<_> = destination
        .iter()
        .chain(run.steps.iter().zip(&steps).filter(|(step, _)| is_save(step)).filter_map(|(_, output)| output.as_ref()))
        .flat_map(|output| output.file_names("", &parts))
        .collect();
    for (step, output) in run.steps.iter().zip(&mut steps) {
        let Some(output) = output.as_mut().filter(|output| !output.folder && !is_save(step)) else { continue };
        let names = output.number_export("", &parts, None, |name| reserved.contains(name), |_| false);
        reserved.extend(names);
    }
    (destination, steps)
}

/// Whether `step` is a Save or Save As step.
#[cfg(not(target_arch = "wasm32"))]
fn is_save(step: &Value) -> bool {
    matches!(step.get("command").and_then(Value::as_str), Some("document.save" | "file.saveAs"))
}

/// Whether `id` is an export that writes its files into a folder.
#[cfg(not(target_arch = "wasm32"))]
fn exports_folder(id: &str) -> bool {
    matches!(id, "document.exportForScreens" | "assets.export" | "assets.export3D")
}

/// The Folder destination's final output in extension `ext`.
#[cfg(not(target_arch = "wasm32"))]
fn destination_output(run: &Run<'_>, doc: &vectorcraft_doc::Document, saved: &serde_json::Map<String, Value>, ext: &str) -> Option<DatasetOutput> {
    let format_id = super::format(ext).filter(|_| run.destination == "folder")?.id;
    Some(DatasetOutput {
        ext: ext.into(),
        step_number: 1,
        artboards: destination_writes_artboards(run.steps, doc, saved, format_id),
        joiner: if format_id == "eps" { "_" } else { "-" },
        folder: false,
        picked: Vec::new(),
        map: None,
    })
}

/// Whether the Folder destination's save in the format `format_id` writes artboard files. It saves
/// without options, so the save takes the options the document remembers: its artboard files count
/// when the document remembers `separateArtboards` on (`saved`; for EPS `useArtboards`, or artboards
/// named without `useArtboards: false`; for AI also the legacy version), or when the last save step
/// in that format that gives options (or `useRememberedOptions: false`) turns it on. A save step
/// after one that can make another document active may save that document instead, so it can turn
/// them on but not off.
#[cfg(not(target_arch = "wasm32"))]
fn destination_writes_artboards(steps: &[Value], doc: &vectorcraft_doc::Document, saved: &serde_json::Map<String, Value>, format_id: &str) -> bool {
    let (key, least) = match format_id {
        "vectorcraft" | "template" | "ai" | "ait" => ("separateArtboards", 1),
        "eps" => ("useArtboards", 2),
        _ => return false,
    };
    if doc.artboards.len() < least {
        return false;
    }
    // A legacy AI save writes a file for each of two or more artboards ([`writes_legacy_ai`]), and
    // an EPS save that names artboards without `useArtboards` a file for each of them.
    let selects = |get: &dyn Fn(&str) -> Option<Value>| match get(key) {
        _ if writes_legacy_ai("document.save", format_id, get("aiVersion").as_ref()) => doc.artboards.len() > 1,
        Some(Value::Bool(on)) => on,
        _ => format_id == "eps" && ["artboard", "artboards", "range"].iter().any(|k| get(k).is_some_and(|v| !v.is_null())),
    };
    // Remembered options apply to a save in the format they were saved in. A save in that format
    // that gives options the format reads replaces them; one that gives none keeps them, as the
    // save does ([`super::save::reads_option`]).
    let reads = |k: &str| super::format(format_id).is_some_and(|f| super::save::reads_option(f, k));
    let gives_options = |step: &Value| {
        let params = step.get("params").and_then(Value::as_object);
        params.is_some_and(|params| {
            params.iter().any(|(k, v)| match k.as_str() {
                "path" => false,
                // A save that does not use the remembered options saves with the ones it gives.
                "useRememberedOptions" => v.as_bool() == Some(false),
                // A null in `options` counts as given, but one beside the path does not.
                "options" => v.as_object().is_some_and(|o| o.keys().any(|k| reads(k))),
                _ => !v.is_null() && reads(k),
            })
        })
    };
    let in_format = |step: &Value| {
        let format = match step_value(step, "format").and_then(Value::as_str).filter(|f| !f.is_empty()) {
            Some(format) => super::format(format).map(|f| f.id),
            None => step_value(step, "path").and_then(Value::as_str).and_then(super::format_for_name).map(|f| f.id),
        };
        is_save(step) && format.is_none_or(|format| format == format_id)
    };
    let mut artboards = selects(&|k: &str| saved.get(k).cloned());
    let mut switched = false;
    for step in steps {
        let id = step.get("command").and_then(Value::as_str).unwrap_or("");
        switched |= super::batch::opens_or_activates(id) || matches!(id, "file.close" | "file.closeAll");
        if in_format(step) && gives_options(step) {
            artboards = selects(&|k: &str| step_value(step, k).cloned()) || (switched && artboards);
        }
    }
    artboards
}

/// The unnumbered output of a step that Batch redirects. `settled`: the step writes the art as it is
/// in `doc`, which no step or data set changes before it runs.
#[cfg(not(target_arch = "wasm32"))]
fn redirected_output(run: &Run<'_>, step: &Value, doc: &vectorcraft_doc::Document, default_ext: &str, settled: bool) -> Option<DatasetOutput> {
    let id = step.get("command").and_then(Value::as_str).unwrap_or("");
    if run.override_export && exports_folder(id) {
        return Some(DatasetOutput {
            ext: String::new(),
            step_number: 1,
            artboards: false,
            joiner: "-",
            folder: true,
            picked: Vec::new(),
            map: None,
        });
    }
    let is_save = is_save(step);
    if !(run.override_save && is_save || run.override_export && redirects_export_file(id)) {
        return None;
    }
    let format = step.get("params").and_then(|p| p.get("format")).and_then(Value::as_str).filter(|f| !f.is_empty());
    let ext = step_extension(id, format, default_ext)?;
    let format_id = super::format(format.unwrap_or(default_ext)).map_or("vectorcraft", |f| f.id);
    let given = |key: &str| step_value(step, key).and_then(Value::as_bool);
    let artboards = if is_save && writes_legacy_ai(id, format_id, step_value(step, "aiVersion")) {
        doc.artboards.len() > 1
    } else if is_save {
        // An EPS save with Use Artboards writes `<name>_<artboard>.eps` for two or more artboards; a
        // step that turns the option off writes no artboard files. A step that gives neither counts
        // them, since a save without options takes the ones the document was last saved with.
        match format_id {
            "vectorcraft" | "template" | "ai" | "ait" => !doc.artboards.is_empty() && given("separateArtboards") != Some(false),
            "eps" => doc.artboards.len() > 1 && given("useArtboards") != Some(false),
            _ => false,
        }
    } else {
        doc.artboards.len() > 1
            && id == "document.export"
            && matches!(
                format_id,
                "svg"
                    | "svgz"
                    | "eps"
                    | "png"
                    | "jpg"
                    | "webp"
                    | "jxl"
                    | "gif"
                    | "png8"
                    | "tiff"
                    | "bmp"
                    | "tga"
                    | "psd"
                    | "dxf"
                    | "dwg"
                    | "emf"
                    | "wmf"
                    | "pict"
                    | "hpgl"
                    | "ai"
            )
            && !writes_one_file(format_id, step)
    };
    let picked = if artboards { picked_artboard_parts(step, doc) } else { Vec::new() };
    // Export Selection writes no map.
    let map = if id == "document.export" && format_id == "jpg" { image_map(step, doc, settled) } else { None };
    Some(DatasetOutput { ext, step_number: 1, artboards, joiner: if format_id == "eps" { "_" } else { "-" }, folder: false, picked, map })
}

/// The extension of the image map (`{image stem}.html` or `.map`) that the JPEG export `step` writes
/// beside an image that shows an object the map makes an area of ([`super::imagemap::has_areas`]).
/// Unless `settled` ([`redirected_output`]), such an object anywhere in `doc` counts, as it can be in
/// the exported area when the step runs.
#[cfg(not(target_arch = "wasm32"))]
fn image_map(step: &Value, doc: &vectorcraft_doc::Document, settled: bool) -> Option<&'static str> {
    use super::imagemap::{MapKind, has_areas};

    let kind = step_value(step, "imageMap").and_then(Value::as_str).and_then(MapKind::from_id)?;
    if kind == MapKind::None {
        return None;
    }
    let regions = if settled { super::encode::raster_regions(doc, super::format("jpg")?, step.get("params")?) } else { None };
    has_areas(doc, regions.as_deref()).then(|| kind.ext())
}

/// Whether the options of the `document.export` step `step` in format `format_id` make it write one file
/// for any number of artboards: it names one artboard by index, turns `useArtboards` off, or leaves out
/// what the format needs to write a file per artboard. SVG needs named artboards, EPS named artboards or
/// `useArtboards`, and the other formats `useArtboards`. An AI export counts as several files because a
/// version 7 file holds one artboard. Options that do not read count as several files too.
#[cfg(not(target_arch = "wasm32"))]
fn writes_one_file(format_id: &str, step: &Value) -> bool {
    use serde::Deserialize;
    let empty = json!({});
    let params = step.get("params").filter(|p| p.is_object()).unwrap_or(&empty);
    let svg = matches!(format_id, "svg" | "svgz");
    // SVG also reads its options, the artboards included, from its `svg` object.
    let params = if svg { super::svg::options_map(params).map(|map| Cow::Owned(Value::Object(map))) } else { Ok(Cow::Borrowed(params)) };
    let Ok(params) = params else { return false };
    let Ok(pick) = super::ArtboardPick::deserialize(&*params) else { return false };
    let use_artboards = params.get("useArtboards").and_then(Value::as_bool);
    let one_named = pick.range.is_none() && pick.artboards.as_ref().map_or(pick.artboard.is_some(), |boards| boards.len() == 1);
    let named = pick.range.is_some() || pick.artboards.is_some() || pick.artboard.is_some();
    one_named
        || use_artboards == Some(false)
        || match format_id {
            "svg" | "svgz" => !named,
            "eps" => !named && use_artboards != Some(true),
            "ai" => false,
            _ => use_artboards != Some(true),
        }
}

/// The artboard name suffixes of the artboards `step` picks, in the order the export writes them, so a
/// repeated name's `-2`, `-3` follows that order. Empty when the step picks fewer than two artboards
/// or `useArtboards` is false, since the export then writes one file.
#[cfg(not(target_arch = "wasm32"))]
fn picked_artboard_parts(step: &Value, doc: &vectorcraft_doc::Document) -> Vec<String> {
    use serde::Deserialize;
    let params = step.get("params").filter(|p| p.is_object() && p.get("useArtboards") != Some(&Value::Bool(false)));
    let pick = params.and_then(|p| super::ArtboardPick::deserialize(p).ok());
    let boards = pick.and_then(|pick| pick.resolve(doc.artboards.len()).ok().flatten()).filter(|boards| boards.len() > 1);
    boards.map_or_else(Vec::new, |boards| super::artboard_file_names(doc, &boards))
}

/// The save options `st` remembers for a save without options in the format of `ext` (`vectorcraft`
/// when it is empty): those it was last saved with when that is its format, else none.
#[cfg(not(target_arch = "wasm32"))]
fn remembered_options(st: &crate::DocState, ext: &str) -> serde_json::Map<String, Value> {
    let format = super::format(if ext.is_empty() { "vectorcraft" } else { ext }).map(|f| f.id);
    if format == Some(st.format) { st.save_options.clone() } else { serde_json::Map::new() }
}

/// The value of `key` a step gives, beside the path or, when there is none or null there, in its
/// `options`, as a save reads it ([`super::save::save_plan`]).
#[cfg(not(target_arch = "wasm32"))]
fn step_value<'a>(step: &'a Value, key: &str) -> Option<&'a Value> {
    let params = step.get("params")?;
    params.get(key).filter(|v| !v.is_null()).or_else(|| params.get("options").and_then(|o| o.get(key)))
}

/// Whether a save (`command`) in the format `format_id` with `version` as its `aiVersion` writes
/// legacy `.ai` files, which hold one artboard each: with two or more artboards it writes a file
/// for each, whatever `separateArtboards` says.
#[cfg(not(target_arch = "wasm32"))]
fn writes_legacy_ai(command: &str, format_id: &str, version: Option<&Value>) -> bool {
    super::format(format_id).is_some_and(|f| super::save::legacy_file(command, f, &json!({"aiVersion": version})))
}

#[cfg(not(target_arch = "wasm32"))]
fn dataset_output_exists(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> bool {
    !dataset_existing_outputs(folder, stem, outputs, doc).is_empty()
}

/// The files and folders of [`dataset_output_paths`] that already exist ([`existing_outputs`]), each
/// output under its unnumbered name. An export planned with a number may still write that name, after
/// an export that wrote only artboard files; one that gets a number skips the files already there as
/// it runs ([`rewrite_paths`]).
#[cfg(not(target_arch = "wasm32"))]
fn dataset_existing_outputs(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<std::path::PathBuf> {
    let Some(folder) = folder else { return Vec::new() };
    let unnumbered: Vec<_> = outputs.iter().map(|output| DatasetOutput { step_number: 1, ..output.clone() }).collect();
    existing_outputs(folder, dataset_output_paths(Some(folder), stem, &unnumbered, doc))
}

/// The `paths`, files and folders directly inside `folder`, that already exist, in a folder the batch
/// may write, each one a path the batch may write: a write would replace them, so the write access
/// is what this checks, without reading them. A link counts whether or not it leads anywhere. The
/// write guard of the pass is not asked: it refuses the very files this looks for.
#[cfg(not(target_arch = "wasm32"))]
fn existing_outputs(folder: &str, mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    use crate::file_access::check_write_unguarded;

    if check_write_unguarded(folder).is_err() {
        return Vec::new();
    }
    paths.retain(|path| {
        // A link is an entry of the folder checked above, whatever it leads to; the file access
        // checks a write to it as it is written.
        let link = path.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink());
        link || check_write_unguarded(&path.to_string_lossy()).is_ok() && path.exists()
    });
    paths
}

#[cfg(not(target_arch = "wasm32"))]
fn dataset_output_paths(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<std::path::PathBuf> {
    let Some(folder) = folder else { return Vec::new() };
    let parts = if outputs.iter().any(|output| output.artboards) { artboard_output_parts(doc) } else { Vec::new() };
    let mut paths = Vec::new();
    for output in outputs {
        if output.folder {
            paths.extend(output_folder(folder, stem));
        } else {
            paths.extend(output.paths(folder, stem, &parts));
        }
    }
    paths
}

/// The artboard name suffixes an export for all artboards or for one artboard adds to a file name.
#[cfg(not(target_arch = "wasm32"))]
fn artboard_output_parts(doc: &vectorcraft_doc::Document) -> Vec<String> {
    let boards: Vec<_> = (0..doc.artboards.len()).collect();
    let mut parts = super::artboard_file_names(doc, &boards);
    for board in boards {
        parts.extend(super::artboard_file_names(doc, &[board]));
    }
    parts
}

#[cfg(not(target_arch = "wasm32"))]
impl DatasetOutput {
    /// The output file names in lower case for collision checks, image maps included.
    fn file_names(&self, stem: &str, parts: &[String]) -> Vec<String> {
        let stems = self.file_stems(stem, parts);
        self.extensions().flat_map(|ext| stems.iter().map(move |stem| format!("{stem}.{ext}").to_lowercase())).collect()
    }

    /// The paths of the output files in `folder`, image maps included.
    fn paths(&self, folder: &str, stem: &str, parts: &[String]) -> Vec<PathBuf> {
        let stems = self.file_stems(stem, parts);
        self.extensions().flat_map(|ext| stems.iter().filter_map(move |stem| output_path(folder, stem, ext))).collect()
    }

    /// The extension of the files this output writes, then the one of the image map beside each.
    fn extensions(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.ext.as_str()).chain(self.map)
    }

    /// Assign the first number whose file names are all free. In `folder`, a number is also skipped
    /// when `taken_path` holds for the path of one of its files.
    fn number_export(
        &mut self,
        stem: &str,
        parts: &[String],
        folder: Option<&str>,
        taken: impl Fn(&str) -> bool,
        taken_path: impl Fn(&Path) -> bool,
    ) -> Vec<String> {
        loop {
            let base_name = format!("{}.{}", file_step_stem(stem, self.step_number), self.ext).to_lowercase();
            if taken(&base_name) {
                self.step_number += 1;
                continue;
            }
            let names = self.file_names(stem, parts);
            let paths = folder.map_or_else(Vec::new, |folder| self.paths(folder, stem, parts));
            let exists = |folder: &str| !existing_outputs(folder, paths.clone()).is_empty();
            if !names.iter().any(|name| taken(name))
                && !folder.filter(|_| self.step_number > 1).is_some_and(exists)
                && !paths.iter().any(|path| taken_path(path))
            {
                return names;
            }
            self.step_number += 1;
        }
    }

    /// The file stems this output writes: the numbered `stem`, then one per artboard part, the parts of
    /// the artboards it picks included.
    fn file_stems(&self, stem: &str, parts: &[String]) -> Vec<String> {
        let stem = file_step_stem(stem, self.step_number);
        let mut stems = vec![stem.to_string()];
        if self.artboards {
            stems.extend(parts.iter().chain(&self.picked).map(|part| format!("{stem}{}{part}", self.joiner)));
        }
        stems
    }
}

/// Returns whether an extension is safe to use in an output file name.
#[cfg(not(target_arch = "wasm32"))]
fn safe_extension(ext: &str) -> bool {
    !ext.is_empty() && !ext.contains(['/', '\\', ':']) && !ext.contains("..")
}

/// Returns a path inside the destination folder for a safe stem and extension.
#[cfg(not(target_arch = "wasm32"))]
fn output_path(folder: &str, stem: &str, ext: &str) -> Option<std::path::PathBuf> {
    use std::path::Path;
    if stem.is_empty() || matches!(stem, "." | "..") || stem.contains(std::path::is_separator) || !safe_extension(ext) {
        return None;
    }
    let name = format!("{stem}.{ext}");
    if name.contains(std::path::is_separator) {
        return None;
    }
    let path = Path::new(folder).join(name);
    (path.parent() == Some(Path::new(folder))).then_some(path)
}

/// Returns the folder `stem` directly inside the destination folder, where an Export for Screens or
/// Export Assets step writes, for a safe stem.
#[cfg(not(target_arch = "wasm32"))]
fn output_folder(folder: &str, stem: &str) -> Option<std::path::PathBuf> {
    use std::path::Path;
    if stem.is_empty() || matches!(stem, "." | "..") || stem.contains(std::path::is_separator) {
        return None;
    }
    let path = Path::new(folder).join(stem);
    (path.parent() == Some(Path::new(folder))).then_some(path)
}

/// Save when the extension is a Save format; otherwise export (PNG, JPEG…).
/// `as_copy`: `file.saveCopy` so the open document keeps its path (data-set batches).
#[cfg(not(target_arch = "wasm32"))]
fn write_result(s: &mut Session, path: &str, ext: &str, as_copy: bool) -> Result<()> {
    use super::SAVE_FORMATS;
    let id = if ext == "drawcraft" { "vectorcraft" } else { ext };
    if SAVE_FORMATS.contains(&id) {
        let cmd = if as_copy { "file.saveCopy" } else { "document.save" };
        s.execute(cmd, &json!({"path": path}))?;
    } else {
        s.execute("document.export", &json!({"path": path, "format": id}))?;
    }
    Ok(())
}

/// Make a path absolute and resolve `.` and `..` components lexically.
#[cfg(not(target_arch = "wasm32"))]
fn normalized_absolute_path(path: &Path) -> Option<PathBuf> {
    use std::path::Component;

    let mut normalized = PathBuf::new();
    for component in std::path::absolute(path).ok()?.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component),
        }
    }
    Some(normalized)
}

/// The assigned file name for a single write, or the reported files beside it for a multi-artboard write,
/// then the linked images and image maps the write put beside them (`linked`).
/// A web font package writes one archive, and its `files` lists the archive's members.
#[cfg(not(target_arch = "wasm32"))]
fn written_names(assigned: &Path, result: &Value) -> Vec<String> {
    let path = normalized_absolute_path(assigned);
    let parent = path.as_deref().and_then(Path::parent);
    let beside = |key: &str| -> Option<Vec<String>> {
        let files = result.get(key)?.as_array()?.iter().filter_map(Value::as_str).map(Path::new).filter_map(normalized_absolute_path);
        let files = files.filter(|path| path.parent().is_some_and(|dir| Some(dir) == parent));
        Some(files.filter_map(|path| path.file_name().and_then(|name| name.to_str()).map(str::to_lowercase)).collect())
    };
    let web_package = result.get("format").and_then(Value::as_str) == Some("web");
    let files = if web_package { None } else { beside("files") };
    let mut names = files.unwrap_or_else(|| {
        let name = assigned.file_name().and_then(|name| name.to_str());
        result.get("path").and_then(Value::as_str).and(name).map(str::to_lowercase).into_iter().collect()
    });
    names.extend(beside("linked").unwrap_or_default());
    names
}

/// The names in lower case of the file at `path` and of the file it leads to through links, each
/// when it is directly inside `folder`, the destination folder: the folder holding it is `folder`
/// with links followed ([`same_folder`]).
#[cfg(not(target_arch = "wasm32"))]
fn names_in_destination(path: &Path, folder: &Path) -> Vec<String> {
    let name = |path: &Path| {
        let name = path.file_name()?.to_str()?.to_lowercase();
        let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
        same_folder(parent, folder).then_some(name)
    };
    let target = crate::cmd::findfiles::real_path(path).ok();
    let mut names: Vec<String> = name(path).into_iter().chain(target.as_deref().and_then(name)).collect();
    names.dedup();
    names
}

/// Whether `a` and `b` name one existing folder now: on Unix the same device and inode.
#[cfg(all(not(target_arch = "wasm32"), unix))]
fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let identity = |path: &Path| std::fs::metadata(path).ok().filter(std::fs::Metadata::is_dir).map(|m| (m.dev(), m.ino()));
    identity(a).is_some_and(|a| identity(b) == Some(a))
}

/// Whether `a` and `b` name one existing folder now: the same path with links followed, in the
/// letter case the volume stores.
#[cfg(all(not(target_arch = "wasm32"), not(unix)))]
fn same_folder(a: &Path, b: &Path) -> bool {
    use crate::cmd::findfiles::real_path;
    match (real_path(a), real_path(b)) {
        (Ok(a), Ok(b)) => a.is_dir() && a == b,
        _ => false,
    }
}

/// What tells one existing file from another ([`file_identity`]): on Unix its device and inode.
#[cfg(all(not(target_arch = "wasm32"), unix))]
type FileIdentity = (u64, u64);

/// The real path of an existing file, stored for comparison with [`same_file`].
#[cfg(all(not(target_arch = "wasm32"), not(unix)))]
type FileIdentity = PathBuf;

/// The device and inode of an existing file, with links followed.
#[cfg(all(not(target_arch = "wasm32"), unix))]
fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// The real path of an existing file, compared by [`same_file`].
#[cfg(all(not(target_arch = "wasm32"), not(unix)))]
fn file_identity(path: &Path) -> Option<FileIdentity> {
    std::fs::metadata(path).ok()?;
    crate::cmd::findfiles::real_path(path).ok()
}

/// The lowercase file name of `source` when it is in `folder`. Font and specimen exports protect
/// each open drawing's own file and the file it was read from.
#[cfg(not(target_arch = "wasm32"))]
fn open_font_source(source: &Path, folder: &str) -> Option<String> {
    let resolve_folder = |path: &Path| std::fs::canonicalize(path).ok().or_else(|| normalized_absolute_path(path));
    let folder = resolve_folder(Path::new(folder))?;
    let parent = source.parent()?;
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let parent = resolve_folder(parent)?;
    (parent == folder).then(|| source.file_name().map(|name| name.to_string_lossy().to_lowercase())).flatten()
}

/// What the files of a pass are named by: the stem picked for its source file or data set, the
/// extension of the Folder destination, and the save options the document remembered for that
/// extension when the pass started ([`remembered_options`]).
#[cfg(not(target_arch = "wasm32"))]
struct PassNames<'a> {
    stem: &'a str,
    ext: &'a str,
    saved: serde_json::Map<String, Value>,
}

/// Number a redirected export against current artboard names, reserved saves, prior writes, and existing files.
/// A font or specimen export also skips the names of `sources` in the destination folder: each open drawing's own file,
/// the file each drawing was read from, and the original batch input file.
#[cfg(not(target_arch = "wasm32"))]
fn rewrite_paths<'a>(
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    pass: &PassNames<'_>,
    step: &mut Value,
    written: &HashSet<String>,
    sources: impl Iterator<Item = &'a Path>,
) -> Option<PathBuf> {
    let PassNames { stem, ext, ref saved } = *pass;
    let folder = run.dest_folder?;
    let mut output = redirected_output(run, step, doc, ext, true)?;
    if !output.folder && !is_save(step) {
        let saves = run.steps.iter().filter(|step| is_save(step)).filter_map(|step| redirected_output(run, step, doc, ext, true));
        let reserved: Vec<_> = destination_output(run, doc, saved, ext).into_iter().chain(saves).collect();
        let parts = if output.artboards || reserved.iter().any(|output| output.artboards) { artboard_output_parts(doc) } else { Vec::new() };
        let reserved: HashSet<_> = reserved.iter().flat_map(|output| output.file_names(stem, &parts)).collect();
        let open: Vec<_> = if step["command"].as_str().is_some_and(exports_font_file) {
            sources.filter_map(|source| open_font_source(source, folder)).collect()
        } else {
            Vec::new()
        };
        // Skip an existing file Batch may write in the destination folder that an earlier
        // step wrote, also through a link or under another spelling of its name.
        let leads_to_written = |path: &Path| {
            if crate::file_access::check_write_unguarded(&path.to_string_lossy()).is_err() {
                return false;
            }
            let Some(identity) = file_identity(path) else { return false };
            let files = run.written_files.borrow();
            #[cfg(unix)]
            let already_written = files.contains(&identity);
            #[cfg(not(unix))]
            let already_written = files.iter().any(|file| same_file(&identity, file));
            already_written || names_in_destination(path, Path::new(folder)).iter().any(|name| written.contains(name))
        };
        let _ = output.number_export(
            stem,
            &parts,
            Some(folder),
            |name| reserved.contains(name) || written.contains(name) || open.iter().any(|open| open == name),
            leads_to_written,
        );
    }
    set_output_path(step, folder, stem, &output)
}

/// Point a step at its destination and return the assigned path for file exports and saves.
#[cfg(not(target_arch = "wasm32"))]
fn set_output_path(step: &mut Value, folder: &str, stem: &str, output: &DatasetOutput) -> Option<PathBuf> {
    let (key, path) = if output.folder {
        ("folder", output_folder(folder, stem))
    } else {
        ("path", output_path(folder, &file_step_stem(stem, output.step_number), &output.ext))
    };
    let path = path?;
    let step = step.as_object_mut()?;
    let mut params = step.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
    params.insert(key.into(), json!((path.to_string_lossy())));
    step.insert("params".into(), Value::Object(params));
    (!output.folder).then_some(path)
}

/// The extension of the Folder destination and the default for redirected steps.
#[cfg(not(target_arch = "wasm32"))]
fn output_extension(ext: &str) -> &str {
    if ext.is_empty() { "vectorcraft" } else { ext }
}

/// The unnumbered stem or the stem with its assigned file number.
#[cfg(not(target_arch = "wasm32"))]
fn file_step_stem(stem: &str, number: usize) -> Cow<'_, str> {
    if number == 1 { Cow::Borrowed(stem) } else { Cow::Owned(format!("{stem}-{number}")) }
}

/// The output extension for an overridden save or file export.
#[cfg(not(target_arch = "wasm32"))]
fn step_extension(id: &str, format: Option<&str>, default_ext: &str) -> Option<String> {
    match id {
        crate::font_specimen::COMMAND => Some("pdf".into()),
        "document.exportFontFeatures" => Some("fea".into()),
        "document.exportFontCollection" => format.filter(|f| matches!(*f, "ttc" | "otc")).map(str::to_owned),
        // A web font package is one ZIP archive.
        "document.exportFont" => format.filter(|f| crate::font_export::is_export_format(f)).map(|f| if f == "web" { "zip" } else { f }.to_owned()),
        _ => match format {
            Some(f) => format_extension(f),
            None => safe_extension(default_ext).then(|| default_ext.to_owned()),
        },
    }
}

/// The extension of the file a step writes in `format` (an id or extension, as [`super::format`]
/// reads it: any case, a leading dot allowed): the extension as written, in lower case and without
/// the dot, when it is one of the format's (`SVG` → `svg`, `.JPEG` → `jpeg`), else the format's
/// first (`png8` → `png`, `template` → `vctemplate`). Returns `None` for an unknown format.
#[cfg(not(target_arch = "wasm32"))]
fn format_extension(format: &str) -> Option<String> {
    let f = super::format(format)?;
    let written = format.trim_start_matches('.').to_ascii_lowercase();
    Some(if f.extensions.contains(&written.as_str()) { written } else { f.extensions.first().map_or(written, |e| (*e).to_string()) })
}

/// Readable files under `folder` (and optionally its subfolders), capped.
#[cfg(not(target_arch = "wasm32"))]
fn collect_files(folder: &str, include_subdirs: bool, depth: usize) -> Result<Vec<String>> {
    use std::path::PathBuf;

    use super::list_dir;

    if depth > MAX_BATCH_DEPTH {
        return Err(bad("action.batch", format!("folders deeper than {MAX_BATCH_DEPTH} levels")));
    }
    let (entries, _) = list_dir(folder, MAX_BATCH_FILES.saturating_mul(2))?;
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    for e in entries {
        let name = e.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("");
        let path = PathBuf::from(folder).join(name);
        let path = path.to_string_lossy().into_owned();
        match kind {
            "file" if is_openable(&path) => files.push(path),
            "folder" if include_subdirs => subdirs.push(path),
            _ => {}
        }
    }
    files.sort();
    // Names that are not valid text come back lossily, so different names can give one path: each
    // folder is listed once.
    files.dedup();
    subdirs.sort();
    subdirs.dedup();
    for sub in subdirs {
        let mut nested = collect_files(&sub, true, depth + 1)?;
        files.append(&mut nested);
        if files.len() > MAX_BATCH_FILES {
            break;
        }
    }
    Ok(files)
}

#[cfg(not(target_arch = "wasm32"))]
fn is_openable(path: &str) -> bool {
    use super::{FORMATS, extension, open_extensions};
    let ext = extension(path);
    if ext.is_empty() {
        return false;
    }
    open_extensions().iter().any(|e| *e == ext) || FORMATS.iter().any(|f| super::formats::reads(f) && f.extensions.iter().any(|e| *e == ext))
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("vc-action-batch-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn planned_steps(run: &Run<'_>, doc: &vectorcraft_doc::Document, stem: &str, default_ext: &str) -> Vec<Value> {
        let mut steps = run.steps.to_vec();
        if let Some(folder) = run.dest_folder {
            let (_, outputs) = allocate_outputs(run, doc, &Default::default(), default_ext);
            for (step, output) in steps.iter_mut().zip(outputs) {
                if let Some(output) = output {
                    let _ = set_output_path(step, folder, stem, &output);
                }
            }
        }
        steps
    }

    /// The params of a batch over the files of `src` that aligns with nothing selected, which fails
    /// on every file, logging to `log`.
    fn failing_batch(src: &Path, log: &Path, stop: bool) -> Value {
        json!({
            "folder": src.to_string_lossy(), "label": "Center", "stopOnError": stop, "errorLogPath": log.to_string_lossy(),
            "commands": [{"command": "object.align", "params": {}}],
        })
    }

    #[test]
    fn the_error_log_lists_each_failed_file() {
        let src = tmp("log-src");
        let bad = src.join("b.svg");
        write_svg(&src, "a.svg", "#f00");
        std::fs::write(&bad, "not an svg").unwrap();
        let log = tmp("log-out").join("errors.txt");
        std::fs::write(&log, "an earlier log").unwrap();
        let mut p = failing_batch(&src, &log, false);
        p["commands"] = json!([{"command": "object.unlockAll", "params": {}}]);
        let r = Session::new().execute("action.batch", &p).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(1)), "{r}");
        assert_eq!(r["errorLogPath"], json!(log.to_string_lossy()));
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!((lines[0], lines[2]), ("Batch: Center", "2 processed, 1 failed"));
        assert!(lines[1].starts_with(&format!("{}: ", bad.display())), "{text}");
    }

    #[test]
    fn the_error_log_of_a_stopped_batch_says_it_stopped() {
        let log = tmp("log-stop").join("errors.txt");
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        for (stop, failed) in [(true, vec!["Alpha"]), (false, vec!["Alpha", "Beta"])] {
            let mut p = failing_batch(Path::new("unused"), &log, stop);
            p["source"] = json!("datasets");
            s.execute("action.batch", &p).unwrap();
            let text = std::fs::read_to_string(&log).unwrap();
            for name in ["Alpha", "Beta"] {
                let line = format!("\n{name}: action step 1 (`object.align`) failed: ");
                assert_eq!(text.contains(&line), failed.contains(&name), "{text}");
            }
            assert_eq!(text.contains("\nStop on Errors ended the batch at this error.\n"), stop, "{text}");
            assert!(text.ends_with(&format!("\n{0} processed, {0} failed\n", failed.len())), "{text}");
        }
    }

    /// The reply of a batch without failures names the log, which gives the counts alone.
    #[test]
    fn a_batch_without_errors_still_writes_its_log() {
        let log = tmp("log-clean").join("errors.txt");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["label"] = json!("Two\nlines");
        p["commands"] = json!([{"command": "object.unlockAll", "params": {}}]);
        with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "Batch: Two lines\n1 processed, 0 failed\n");
    }

    #[test]
    fn an_error_log_that_cannot_be_written_stops_the_batch_before_it_opens_a_file() {
        let src = tmp("log-refused-src");
        let source = write_svg(&src, "a.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let missing = src.join("missing").join("errors.txt");
        for (path, message) in [
            (json!(5), "`errorLogPath` must be a string"),
            (json!(" "), "`errorLogPath` must name a file"),
            (json!(source.to_string_lossy()), "`errorLogPath` names a source file or the file of an open document"),
            (json!(missing.to_string_lossy()), "errors.txt"),
        ] {
            let mut s = Session::new();
            let mut p = failing_batch(&src, &missing, true);
            p["errorLogPath"] = path;
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains(message), "{e}");
            assert!(s.active().is_none(), "no file was opened");
        }
        assert_eq!(std::fs::read(&source).unwrap(), before, "the source file is kept");
    }

    /// A log is not written over the file of an open document, nor made when the batch is refused.
    #[test]
    fn the_error_log_keeps_an_open_documents_file_and_waits_for_the_checks() {
        let dir = tmp("log-open");
        let file = dir.join("open.vectorcraft");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("file.saveAs", &json!({"path": file.to_string_lossy()})).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut p = failing_batch(Path::new("unused"), &file, true);
        p["source"] = json!("datasets");
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("the file of an open document"), "{e}");
        assert_eq!(std::fs::read(&file).unwrap(), before);

        let log = dir.join("errors.txt");
        std::fs::write(&log, "keep").unwrap();
        p["errorLogPath"] = json!(log.to_string_lossy());
        assert!(Session::new().execute("action.batch", &p).is_err(), "no document is open");
        assert_eq!(std::fs::read(&log).unwrap(), b"keep");
        p["datasetFileNaming"] = json!("filenumber");
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("`datasetFileNaming` must be"), "{e}");
        assert_eq!(std::fs::read(&log).unwrap(), b"keep");
    }

    /// A log is not written over a file that a step reads, at any depth of the step's params.
    #[test]
    fn the_error_log_does_not_replace_a_file_a_step_names() {
        let notes = tmp("log-notes").join("notes.txt");
        std::fs::write(&notes, "notes").unwrap();
        let place = json!({"command": "file.place", "params": {"path": notes.to_string_lossy()}});
        let mut p = failing_batch(Path::new("unused"), &notes, true);
        p["source"] = json!("datasets");
        p["commands"] = json!([{"command": "object.unlockAll", "params": {}}, place]);
        let e = with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("names a file a step of the action uses"), "{e}");
        assert_eq!(std::fs::read(&notes).unwrap(), b"notes");
        // A step inside an action that a script plays names its files; a path of the document's art is no file.
        let script = json!({"command": "script.run", "params": {"actions": [{"steps": [place]}]}});
        let art = json!({"command": "text.createInPath", "params": {"path": "M0 0"}});
        assert_eq!(step_paths(&[script, art]), [notes.to_string_lossy()]);
        // Each external reference names a file, also one called as a key of a step.
        let xrefs = json!({"Plan": "/x/plan.dxf", "params": "/x/doors.dxf"});
        let drawing = json!({"command": "document.open", "params": {"path": "/x/a.dxf", "dxf": {"xrefPaths": xrefs}}});
        // A file given by its bytes is named, not read.
        let placed = json!({"command": "file.place", "params": {"files": [{"name": "notes.txt", "dataBase64": "AAAA"}]}});
        let steps = [drawing, placed];
        let mut paths = step_paths(&steps);
        paths.sort_unstable();
        assert_eq!(paths, ["/x/a.dxf", "/x/doors.dxf", "/x/plan.dxf"]);
    }

    /// Canceling the batch keeps the failures before it: the log is written to its end.
    #[test]
    fn a_canceled_batch_still_writes_its_log() {
        let log = open_log("log-cancel");
        log.add("a.svg", "no selection");
        let token = cancel::CancelToken::new();
        token.cancel();
        let mut result = Ok(json!({"count": 1, "failed": 1, "stopped": false}));
        cancel::scope(&token, None, || log.finish(&Session::new(), &mut result));
        assert_eq!(result.unwrap()["errorLogPath"], json!(log.path));
        assert_eq!(std::fs::read_to_string(&log.path).unwrap(), "Batch: Center\na.svg: no selection\n1 processed, 1 failed\n");
    }

    /// A file written at the log's path outside the commands, as a script writes one, is kept too,
    /// also when it is as long as what the log held.
    #[test]
    fn the_error_log_keeps_a_file_written_while_the_batch_ran() {
        for text in ["a script's report", "BATCH: CENTER\n"] {
            let log = open_log("log-kept");
            std::fs::write(&log.path, text).unwrap();
            let mut result = Ok(json!({"count": 1, "failed": 0, "stopped": false}));
            log.finish(&Session::new(), &mut result);
            assert!(result.unwrap()["errorLogError"].as_str().unwrap().contains("written while the batch ran"));
            assert_eq!(std::fs::read_to_string(&log.path).unwrap(), text);
        }
    }

    /// A client that may not read a loaded library's folder does not find the folder in the log: the
    /// library is named as replies name it.
    #[test]
    fn the_error_log_hides_the_folder_of_a_library_the_client_may_not_read() {
        use crate::file_access::{AutomationRoots, confine};

        let base = tmp("log-library");
        let (inside, outside) = (base.join("in"), base.join("kept-out"));
        for f in [&inside, &outside] {
            std::fs::create_dir_all(f).unwrap();
        }
        let library = outside.join("Kit.gpl").to_string_lossy().into_owned();
        std::fs::write(&library, "GIMP Palette\nName: Kit\n#\n255 0 0\tRed\n").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("swatch.library.load", &json!({"path": library})).unwrap();
        let mut p = failing_batch(Path::new("unused"), &inside.join("errors.txt"), true);
        p["source"] = json!("datasets");
        // There is no brush library of that id, so the step's error names it.
        let id = format!("loaded/{library}");
        p["commands"] = json!([{"command": "brush.addFromLibrary", "params": {"library": id, "name": "Dots"}}]);
        let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
        let r = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap();
        assert!(r["processed"][0]["error"].as_str().unwrap().contains("Kit.gpl"), "{r}");
        let text = std::fs::read_to_string(inside.join("errors.txt")).unwrap();
        assert!(text.contains("`loaded/Kit.gpl`"), "{text}");
        assert!(!text.contains("kept-out"), "{text}");
    }

    /// An error that names the recovery folder, a folder on the way to it or a file in it shows none of
    /// them in full to a confined client; other paths stay.
    #[test]
    fn the_error_log_hides_the_recovery_folder_from_a_confined_client() {
        use crate::file_access::{AutomationRoots, confine};

        let base = tmp("log-recovery");
        let inside = base.join("in");
        std::fs::create_dir_all(&inside).unwrap();
        let client = base.join("client");
        let recovery = client.join("Recovery");
        let mut s = Session::new();
        s.recovery.set_default_folder(Some(recovery.to_string_lossy().into_owned()));
        let source = client.join("other").join("a.svg");
        let text = format!("{} is missing; {}; {}; {}", client.display(), recovery.display(), recovery.join("b.vc").display(), source.display());
        let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
        let shown = confine(roots.as_ref(), || conceal(&text, concealed_paths(&s)));
        let copy = Path::new("Recovery").join("b.vc");
        assert_eq!(shown, format!("client is missing; Recovery; {}; {}", copy.display(), source.display()));
        assert_eq!(conceal(&text, concealed_paths(&s)), text, "a client without roots reads everything");
        let quoted = ConcealedPath { path: r"C:\Ana\Kit.gpl".into(), shown: "Kit.gpl".into(), whole: false };
        assert_eq!(conceal(r#""C:\\Ana\\Kit.gpl" and C:/Ana/Kit.gpl"#, vec![quoted]), r#""Kit.gpl" and Kit.gpl"#);
    }

    /// A step that panics leaves the failures before it in the log, and the panic goes on to the
    /// command's guard.
    #[test]
    fn the_error_log_keeps_the_failures_before_a_panic() {
        let log = open_log("log-panic");
        let r = crate::guard::catch_panic(|| {
            log.while_playing(&mut Session::new(), |_| {
                log.add("a.svg", "no selection");
                log.start("b.svg");
                panic!("boom")
            })
        });
        assert_eq!(r.unwrap_err(), "boom");
        let text = std::fs::read_to_string(&log.path).unwrap();
        let start = "Batch: Center\na.svg: no selection\nb.svg: boom\nThe batch ended early: internal error in `action.batch`: boom";
        assert!(text.starts_with(start) && text.ends_with("\n2 processed, 2 failed\n"), "{text}");

        // The panic's message says when the log was not written.
        let log = open_log("log-panic");
        let r = crate::guard::catch_panic(|| {
            log.while_playing(&mut Session::new(), |_| {
                std::fs::write(&log.path, "another file").unwrap();
                panic!("boom")
            })
        });
        let msg = r.unwrap_err();
        assert!(msg.starts_with("boom; the error log was not written: "), "{msg}");
    }

    /// The log of a batch labeled `Center`, made in a new folder `tag`.
    fn open_log(tag: &str) -> ErrorLog<'static> {
        let log = ErrorLog::new(tmp(tag).join("errors.txt").to_string_lossy().into_owned(), "Center");
        log.create(&Session::new(), &[], &[]).unwrap();
        log
    }

    /// A file that a step wrote at the log's path is kept, and the reply says the log was not written.
    #[test]
    fn the_error_log_does_not_replace_a_file_a_step_wrote() {
        let log = tmp("log-step").join("art.svg");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["commands"] = json!([{"command": "document.export", "params": {"format": "svg", "path": log.to_string_lossy()}}]);
        let r = with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r.get("errorLogPath").is_none(), "{r}");
        assert!(r["errorLogError"].as_str().unwrap().contains("the file was written while the batch ran"), "{r}");
        assert!(std::fs::read_to_string(&log).unwrap().contains("<svg"));
    }

    /// The log exists before the output names are picked, so a data set's file is numbered past it.
    #[test]
    fn a_data_set_file_does_not_take_the_name_of_the_error_log() {
        let dest = tmp("log-name");
        let log = dest.join("Alpha.svg");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["datasetFileNaming"] = json!("dataSetName");
        p["destinationFolder"] = json!(dest.to_string_lossy());
        p["commands"] = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let r = with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Alpha-2.svg", "Alpha.svg"]);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "Batch: Center\n1 processed, 0 failed\n");
    }

    /// A batch that passes the limit on kept values ends with an error, and its log keeps the
    /// failures before it and the reason.
    #[test]
    fn the_error_log_of_a_batch_that_ends_early_gives_the_reason() {
        let log = open_log("log-early");
        log.played();
        log.add("a.svg", "no\r\nselection");
        let mut result = Err(bad("action.batch", "too much"));
        log.finish(&Session::new(), &mut result);
        let ended = "invalid parameters for `action.batch`: too much";
        assert_eq!(result.unwrap_err().to_string(), ended);
        let text = std::fs::read_to_string(&log.path).unwrap();
        assert_eq!(text, format!("Batch: Center\na.svg: no selection\nThe batch ended early: {ended}\n2 processed, 1 failed\n"));

        // When the log is not written either, the error says both.
        let log = open_log("log-early");
        std::fs::write(&log.path, "another file").unwrap();
        let mut result = Err(bad("action.batch", "too much"));
        log.finish(&Session::new(), &mut result);
        let e = result.unwrap_err().to_string();
        assert!(e.starts_with(&format!("{ended}; the error log was not written: ")) && e.contains("written while the batch ran"), "{e}");
    }

    /// A log that a step deleted is written again.
    #[test]
    fn a_deleted_error_log_is_written_again() {
        let log = open_log("log-deleted");
        std::fs::remove_file(&log.path).unwrap();
        let mut result = Ok(json!({"count": 1, "failed": 0, "stopped": false}));
        log.finish(&Session::new(), &mut result);
        assert_eq!(result.unwrap()["errorLogPath"], json!(log.path));
        assert_eq!(std::fs::read_to_string(&log.path).unwrap(), "Batch: Center\n1 processed, 0 failed\n");
    }

    /// A file that may be written but not read stops the batch before it plays, and one that took the
    /// log's path meanwhile is kept, with the read error as the reason.
    #[cfg(unix)]
    #[test]
    fn an_error_log_that_cannot_be_read_is_an_error() {
        use std::os::unix::fs::PermissionsExt as _;
        let log = open_log("log-unreadable");
        let mode = |mode| std::fs::set_permissions(&log.path, std::fs::Permissions::from_mode(mode)).unwrap();
        std::fs::write(&log.path, "BATCH: CENTER\n").unwrap();
        mode(0o200);
        if std::fs::read(&log.path).is_ok() {
            return; // The administrator reads every file.
        }
        let mut result = Ok(json!({"count": 1, "failed": 0, "stopped": false}));
        log.finish(&Session::new(), &mut result);
        let e = result.unwrap()["errorLogError"].as_str().unwrap().to_string();
        assert!(e.starts_with(&log.path) && !e.contains("while the batch ran"), "{e}");
        assert!(log.create(&Session::new(), &[], &[]).is_err());
        mode(0o600);
        assert_eq!(std::fs::read_to_string(&log.path).unwrap(), "BATCH: CENTER\n");
    }

    #[cfg(unix)]
    #[test]
    fn folders_whose_names_alias_after_lossy_conversion_are_listed_once() {
        use std::os::unix::ffi::OsStrExt;
        let root = tmp("alias");
        // `a\u{FFFD}` is a real folder; two others with bytes that aren't text give the same name.
        let real = root.join("a\u{FFFD}");
        std::fs::create_dir_all(&real).unwrap();
        write_svg(&real, "x.svg", "red");
        for bad in [b"a\xFF", b"a\xFE"] {
            let _ = std::fs::create_dir_all(root.join(std::ffi::OsStr::from_bytes(bad)));
        }
        let files = collect_files(&root.to_string_lossy(), true, 0).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
    }

    fn write_svg(dir: &std::path::Path, name: &str, fill: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(
            &p,
            format!(
                r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
                <rect x="10" y="10" width="40" height="30" fill="{fill}"/></svg>"#
            ),
        )
        .unwrap();
        p
    }

    #[test]
    fn batch_folder_runs_action_and_saves_to_destination() {
        let src = tmp("src");
        let dest = tmp("dest");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let mut s = Session::new();
        // Need a document so command.batch's has_doc passes after the first open leaves one.
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}],
                    "label": "Unlock"
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 2);
        assert_eq!(r["failed"], 0);
        assert!(dest.join("a.svg").is_file(), "a.svg written");
        assert!(dest.join("b.svg").is_file(), "b.svg written");
    }

    /// A 600 by 400 document, for the files a batch places.
    fn target() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        s
    }

    /// Plays Unlock All on the files of `folder` with Place Object in Same Document, `options` added.
    fn place_batch(s: &mut Session, folder: &std::path::Path, options: Value) -> Result<Value> {
        let mut p = json!({
            "folder": folder.to_string_lossy(),
            "placeInSameDocument": true,
            "label": "Icons",
            "commands": [{"command": "object.unlockAll"}],
        });
        if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
            p.extend(options.clone());
        }
        s.execute("action.batch", &p)
    }

    /// The name and geometric bounds of each object in the first layer of the active document,
    /// bottom first.
    fn placed_groups(s: &Session) -> Vec<(String, craft_geom::Rect)> {
        let layer = &s.active().unwrap().doc.layers[0];
        layer.children().unwrap().iter().map(|n| (n.name.clone().unwrap_or_default(), n.geometric_bounds().unwrap())).collect()
    }

    /// Each file's art, with what the steps drew, is a group centered on the first artboard, and the
    /// files are closed and unchanged.
    #[test]
    fn batch_places_every_file_in_the_open_document() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place");
        let files = [write_svg(&dir, "a.svg", "#f00"), write_svg(&dir, "b.svg", "#0f0")];
        let before = files.each_ref().map(|f| std::fs::read(f).unwrap());
        let mut s = target();
        let uid = s.active().unwrap().uid;
        // Without a stroke, the drawn art the group is centered by has the bounds of the paths.
        let square = json!([
            {"command": "paint.setStroke", "params": {"none": true}},
            {"command": "shape.rectangle", "params": {"x": 60, "y": 10, "width": 30, "height": 30}},
        ]);
        let r = place_batch(&mut s, &dir, json!({"commands": square})).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(0)), "{r}");
        assert_eq!(s.documents().len(), 1, "the files are closed");
        assert_eq!(s.active().unwrap().uid, uid);
        let groups = placed_groups(&s);
        assert_eq!(groups.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["a.svg", "b.svg"]);
        for (name, bounds) in &groups {
            assert!((bounds.width() - 80.0).abs() < 1e-6 && (bounds.height() - 30.0).abs() < 1e-6, "{name}: {bounds:?}");
            let center = bounds.center();
            assert!((center.x - 300.0).abs() < 1e-6 && (center.y - 200.0).abs() < 1e-6, "{name}: {bounds:?}");
        }
        let st = s.active().unwrap();
        let ids: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(st.selection.objects, ids);
        assert_eq!([&r["processed"][0]["placed"], &r["processed"][1]["placed"]], [&json!(ids[0].0), &json!(ids[1].0)]);
        assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), before, "the files on disk are unchanged");
    }

    #[test]
    fn batch_placing_is_one_undo_step() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-undo");
        write_svg(&dir, "a.svg", "#f00");
        write_svg(&dir, "b.svg", "#0f0");
        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        place_batch(&mut s, &dir, json!({})).unwrap();
        let history = &s.active().unwrap().history.undo;
        assert_eq!(history.len(), steps + 1);
        assert_eq!(history.last().unwrap().label, "Icons");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(placed_groups(&s).is_empty());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(placed_groups(&s).len(), 2);
    }

    /// A file that cannot be opened, one without art and one whose document a step closed are errors
    /// in their rows; Stop on Errors ends the batch there and keeps what was placed.
    #[test]
    fn batch_placing_reports_files_it_cannot_place() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-errors");
        write_svg(&dir, "a.svg", "#f00");
        std::fs::write(dir.join("b.svg"), "not an svg").unwrap();
        std::fs::write(dir.join("c.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        write_svg(&dir, "d.svg", "#0f0");
        for (stop, count, failed, names) in [(true, 2, 1, &["a.svg"][..]), (false, 4, 2, &["a.svg", "d.svg"][..])] {
            let mut s = target();
            let r = place_batch(&mut s, &dir, json!({"stopOnError": stop})).unwrap();
            assert_eq!((&r["count"], &r["failed"], &r["stopped"]), (&json!(count), &json!(failed), &json!(stop)), "{r}");
            assert_eq!(placed_groups(&s).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), names);
            assert_eq!(s.documents().len(), 1, "the files that failed are closed too");
            if !stop {
                let error = r["processed"][2]["error"].as_str().unwrap();
                assert!(error.contains("`c.svg` has no art to place"), "{error}");
            }
        }

        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        let r = place_batch(&mut s, &dir, json!({"commands": [{"command": "file.close"}]})).unwrap();
        let error = r["processed"][0]["error"].as_str().unwrap();
        assert!(error.contains("the action closed the file's document"), "{error}");
        assert_eq!(s.documents().len(), 1);
        assert_eq!(s.active().unwrap().history.undo.len(), steps, "a batch that places nothing adds no undo step");
    }

    /// A file that opens but has no art to place is in the error log. A batch refused because no
    /// document is open leaves an earlier log as it is.
    #[test]
    fn batch_placing_logs_files_it_cannot_place() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-log");
        let out = vectorcraft_testkit::TempDir::new("batch-place-log-out");
        write_svg(&dir, "a.svg", "#f00");
        let empty = dir.join("b.svg");
        std::fs::write(&empty, r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        let log = out.join("errors.txt");
        std::fs::write(&log, "an earlier log").unwrap();
        let options = json!({"stopOnError": false, "errorLogPath": log.to_string_lossy()});
        assert!(place_batch(&mut Session::new(), &dir, options.clone()).is_err());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "an earlier log");

        let r = place_batch(&mut target(), &dir, options).unwrap();
        assert_eq!((&r["failed"], &r["errorLogPath"]), (&json!(1), &json!(log.to_string_lossy())), "{r}");
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!((lines[0], lines[2]), ("Batch: Icons", "2 processed, 1 failed"));
        assert!(lines[1].starts_with(&format!("{}: ", empty.display())) && lines[1].contains("has no art to place"), "{text}");
    }

    /// The refusals come before a file is opened and leave the document as it is.
    #[test]
    fn batch_placing_refuses_what_it_cannot_do() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-refused");
        write_svg(&dir, "a.svg", "#f00");
        let error = place_batch(&mut Session::new(), &dir, json!({})).unwrap_err().to_string();
        assert!(error.contains("needs an open document"), "{error}");

        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        for (options, expected) in [
            (json!({"placeInSameDocument": "yes"}), "`placeInSameDocument` must be true or false"),
            (json!({"source": "datasets"}), "`source` must be `folder`"),
            (json!({"destination": "saveAndClose"}), "`destination` must be `none`"),
            (json!({"destination": "folder", "destinationFolder": dir.to_string_lossy()}), "`destination` must be `none`"),
            (json!({"folder": dir.join("missing").to_string_lossy()}), "missing"),
            (
                json!({"commands": [{"command": "object.unlockAll"}, {"command": "edit.undoGroup.end"}]}),
                "action step 2 (`edit.undoGroup.end`) failed: ",
            ),
            (json!({"commands": [{"command": "file.revert"}]}), "action step 1 (`file.revert`) failed: it does not work with"),
            (json!({"commands": [{"command": "file.closeAll"}]}), "action step 1 (`file.closeAll`) failed: it does not work with"),
            (json!({"commands": [{"command": "edit.clearHistory"}]}), "action step 1 (`edit.clearHistory`) failed: it does not work with"),
        ] {
            let error = place_batch(&mut s, &dir, options.clone()).unwrap_err().to_string();
            assert!(error.contains(expected), "{options}: {error}");
        }
        assert_eq!(s.active().unwrap().history.undo.len(), steps);
        let layer = s.active().unwrap().doc.layers[0].id;
        s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
        assert!(place_batch(&mut s, &dir, json!({})).is_err(), "the layer that takes new art is locked");
        assert_eq!(s.documents().len(), 1);
        assert!(placed_groups(&s).is_empty());
    }

    /// The group holds the art of every artboard and the artboards' background colors.
    #[test]
    fn batch_placing_takes_the_art_of_every_artboard() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-artboards");
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        source.execute("artboard.setProps", &json!({"index": 0, "color": "#ff0000"})).unwrap();
        source.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 100, "height": 80})).unwrap();
        source.execute("shape.rectangle", &json!({"x": 210, "y": 10, "width": 20, "height": 20})).unwrap();
        source.execute("document.save", &json!({"path": dir.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let groups = placed_groups(&s);
        assert_eq!(groups.len(), 1);
        let bounds = groups[0].1;
        assert!((bounds.width() - 230.0).abs() < 1e-6 && (bounds.height() - 80.0).abs() < 1e-6, "{bounds:?}");
    }

    /// A layer's opacity stays on its art, on a group with the layer's name.
    #[test]
    fn batch_placing_keeps_the_look_of_a_layer() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-layer-look");
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        source.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let layer = source.active().unwrap().doc.layers[0].clone();
        source.execute("transparency.set", &json!({"ids": [layer.id.0], "opacity": 50})).unwrap();
        source.execute("document.save", &json!({"path": dir.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let children = s.active().unwrap().doc.layers[0].children().unwrap();
        assert_eq!(children.len(), 1);
        let members = children[0].children().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!((members[0].name.as_ref(), members[0].opacity), (layer.name.as_ref(), 0.5));
        assert!(matches!(members[0].kind, vectorcraft_doc::NodeKind::Group { .. }));
    }

    /// Undo takes back the edits that came before a placing batch in the same `command.batch`.
    #[test]
    fn a_placing_batch_keeps_the_undo_of_the_steps_before_it() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-nested");
        write_svg(&dir, "a.svg", "#f00");
        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        let place = json!({"folder": dir.to_string_lossy(), "placeInSameDocument": true, "commands": [{"command": "object.unlockAll"}]});
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 20, "height": 20}},
            {"command": "action.batch", "params": place},
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        assert_eq!(placed_groups(&s).len(), 2, "the rectangle and the file's group");
        while s.active().unwrap().history.undo.len() > steps {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert!(placed_groups(&s).is_empty());
    }

    /// The row of a placed file names the linked file that was not found; other rows have no warnings.
    #[test]
    fn batch_placing_gives_the_warnings_of_each_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-warnings");
        write_svg(&dir, "a.svg", "#f00");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="gone.png" width="20" height="20"/></svg>"#;
        std::fs::write(dir.join("b.svg"), svg).unwrap();
        let r = place_batch(&mut target(), &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r["processed"][0].get("warnings").is_none(), "{r}");
        let warnings = r["processed"][1]["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("gone.png")).count(), 1, "{warnings:?}");
    }

    /// Each missing file has one line, also when its name ends another missing file's name.
    #[test]
    fn open_warnings_name_each_missing_file_once() {
        for path in ["11.png", "img/11.png", r"C:\img\11.png", "Disk:Art:11.png", " 11.png "] {
            let given = format!("linked image '{path}' not found: a placeholder keeps its place until it is relinked");
            let open = json!({"warnings": [&given], "missingLinks": [{"name": "11.png"}, {"name": "1.png"}]});
            assert_eq!(open_warnings(&open), [given.as_str(), "linked file '1.png' wasn't found"]);
        }
    }

    /// A clip that shows no art does not move the group off center, as with File › Place.
    #[test]
    fn batch_placing_centers_an_svg_without_its_empty_clips() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-empty-clip");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
            <defs><clipPath id="window"><rect x="225" y="155" width="100" height="80"/></clipPath></defs>
            <rect x="10" y="10" width="10" height="20"/>
            <g clip-path="url(#window)"><rect x="240" y="170" width="30" height="40" style="display:none"/></g>
        </svg>"#;
        std::fs::write(dir.join("a.svg"), svg).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let layer = &s.active().unwrap().doc.layers[0];
        let mut centers = Vec::new();
        for node in layer.children().unwrap() {
            node.walk(&mut |n| {
                if let Some(b) = n.geometric_bounds().filter(|b| n.children().is_none() && b.width() == 10.0) {
                    centers.push(b.center());
                }
            });
        }
        assert_eq!(centers.len(), 1, "the visible rectangle");
        assert!((centers[0].x - 300.0).abs() < 1e-6 && (centers[0].y - 200.0).abs() < 1e-6, "{centers:?}");
    }

    /// A file whose steps fail is closed too, so its row keeps the warnings of opening it.
    #[test]
    fn batch_placing_keeps_the_warnings_of_a_failed_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-failed-warnings");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="gone.png" width="20" height="20"/></svg>"#;
        std::fs::write(dir.join("a.svg"), svg).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({"commands": [{"command": "object.align", "params": {}}]})).unwrap();
        let row = &r["processed"][0];
        assert!(row["error"].as_str().unwrap().contains("`object.align`"), "{r}");
        let warnings = row["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("gone.png")), "{r}");
        assert_eq!(s.documents().len(), 1);
    }

    /// A reverted document has lost the files placed in it, so no more go in.
    #[test]
    fn batch_placing_stops_when_its_document_is_reverted() {
        let mut s = target();
        let same = SameDocument::active(&mut s, "action.batch").unwrap();
        same.activate(&mut s).unwrap();
        s.doc_mut().unwrap().reverts += 1;
        let error = same.activate(&mut s).unwrap_err().to_string();
        assert!(error.contains("the action reverted the document"), "{error}");
    }

    /// Opens the file at `path` and places its art through `same`, as the batch does → the group's id.
    fn place_file(s: &mut Session, same: &SameDocument, path: &std::path::Path) -> vectorcraft_doc::NodeId {
        let path = path.to_string_lossy();
        s.execute("document.open", &json!({"path": path})).unwrap();
        same.source.set(Some(s.active().unwrap().uid));
        let row = same.place(s, "Icons", &path, &[], Ok(json!({}))).unwrap();
        vectorcraft_doc::NodeId(row["placed"].as_u64().unwrap())
    }

    /// An object that took the id of a group that Undo removed is not selected with the groups
    /// placed since. A group that Redo brought back is, also when it was moved.
    #[test]
    fn batch_placing_selects_only_its_own_groups_after_undo() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-undone");
        let (a, b) = (write_svg(&dir, "a.svg", "#f00"), write_svg(&dir, "b.svg", "#0f0"));
        for redo in [false, true] {
            let mut s = target();
            let same = SameDocument::active(&mut s, "action.batch").unwrap();
            let first = place_file(&mut s, &same, &a);
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            if redo {
                s.execute("edit.redo", &json!({})).unwrap();
            } else {
                s.execute("edit.undo", &json!({})).unwrap();
                assert!(s.active().unwrap().doc.node(first).is_none());
                let square = json!({"x": 0, "y": 0, "width": 20, "height": 20});
                for _ in 0..10 {
                    if s.active().unwrap().doc.node(first).is_none() {
                        s.execute("shape.rectangle", &square).unwrap();
                    }
                }
            }
            assert!(s.active().unwrap().doc.node(first).is_some(), "the id is in use again");
            let second = place_file(&mut s, &same, &b);
            let expected = if redo { vec![first, second] } else { vec![second] };
            assert_eq!(s.active().unwrap().selection.objects, expected, "redo: {redo}");
            assert_eq!(s.documents().len(), 1, "the files are closed");
        }
    }

    /// Once an Undo has restored another state, a group renamed after a later placement is left out
    /// too.
    #[test]
    fn batch_placing_leaves_out_a_group_renamed_after_an_undo() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-renamed");
        let [a, b, c] = ["a.svg", "b.svg", "c.svg"].map(|name| write_svg(&dir, name, "#f00"));
        let mut s = target();
        let same = SameDocument::active(&mut s, "action.batch").unwrap();
        let first = place_file(&mut s, &same, &a);
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let second = place_file(&mut s, &same, &b);
        assert_eq!(s.active().unwrap().selection.objects, [first, second]);
        s.execute("layer.setProps", &json!({"id": first.0, "name": "Renamed"})).unwrap();
        let third = place_file(&mut s, &same, &c);
        assert_eq!(s.active().unwrap().selection.objects, [second, third]);
    }

    /// A file that is not placed leaves the groups placed before it selected, not what its steps
    /// selected in their document.
    #[test]
    fn batch_placing_selects_its_groups_after_a_failed_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-failed-selection");
        write_svg(&dir, "a.svg", "#f00");
        std::fs::write(dir.join("b.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        let mut s = target();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        let steps = json!([{"command": "document.activate", "params": {"index": 0}}, {"command": "select.all"}]);
        let r = place_batch(&mut s, &dir, json!({"commands": steps})).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(1)), "{r}");
        let placed = r["processed"][0]["placed"].as_u64().unwrap();
        assert_eq!(s.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(placed)]);
    }

    /// The frames of a thread are one thread in the document they are placed in, by a batch, by
    /// File › Place without Link and by Break Link, and the second frame's list goes on counting.
    #[test]
    fn batch_placing_keeps_threaded_type_threaded() {
        // The text and list count of each frame of the active document's one thread.
        let thread = |s: &Session| {
            let doc = &s.active().unwrap().doc;
            assert_eq!(doc.text_threads.len(), 1);
            let texts = doc.text_threads[0].iter().map(|id| match &doc.node(*id).unwrap().kind {
                vectorcraft_doc::NodeKind::Text(t) => (t.plain_text(), t.list_count),
                _ => panic!("a thread joins text frames"),
            });
            texts.collect::<Vec<_>>()
        };
        let dir = vectorcraft_testkit::TempDir::new("batch-place-threads");
        let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
        let area = json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}});
        let a = source.execute("text.create", &area).unwrap()["id"].clone();
        let b = source.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].clone();
        source.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        source.execute("text.thread.create", &json!({})).unwrap();
        source.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
        source.execute("document.save", &json!({"path": path})).unwrap();
        let expected = thread(&source);
        assert!(expected.len() == 2 && expected[1].1 > 0, "{expected:?}");

        let mut batch = target();
        let r = place_batch(&mut batch, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(thread(&batch), expected, "the batch");
        let mut placed = target();
        placed.execute("file.place", &json!({"path": path, "link": false})).unwrap();
        assert_eq!(thread(&placed), expected, "File › Place");
        let mut linked = target();
        let ids = linked.execute("file.place", &json!({"path": path, "link": true})).unwrap()["ids"].clone();
        assert!(linked.active().unwrap().doc.text_threads.is_empty());
        linked.execute("links.embed", &json!({"ids": ids})).unwrap();
        assert_eq!(thread(&linked), expected, "Break Link");
    }

    /// A 100×80 pt document at `path` that shows `art`.
    fn write_document(path: &std::path::Path, art: impl FnOnce(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node) {
        let mut doc = vectorcraft_doc::Document::new(100.0, 80.0);
        let art = art(&mut doc);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, art).unwrap();
        std::fs::write(path, vectorcraft_format::save_file(&doc)).unwrap();
    }

    /// A 20×20 pt square of `doc` with its left edge at `x`.
    fn square_at(doc: &mut vectorcraft_doc::Document, x: f64) -> vectorcraft_doc::Node {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 10.0, x + 20.0, 30.0));
        vectorcraft_doc::Node::path(doc.alloc_id(), path, Default::default())
    }

    /// The template layers in a group and the hidden layers in an opacity mask are not placed, and
    /// art on them near the edge of the canvas does not keep the file out.
    #[test]
    fn batch_placing_leaves_out_template_layers_in_groups() {
        use vectorcraft_doc::{Document, LayerColor, Node, NodeKind, OpacityMask};

        /// A group of a square and a layer that is a template, or else hidden, its art far out.
        fn group(doc: &mut Document, is_template: bool) -> Node {
            let shown = square_at(doc, 10.0);
            let far = square_at(doc, 3_999_900.0);
            let mut left_out = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
            left_out.visible = is_template;
            if let NodeKind::Layer { children, template, .. } = &mut left_out.kind {
                children.push(far.into());
                *template = is_template;
            }
            Node::group(doc.alloc_id(), vec![shown.into(), left_out.into()])
        }
        let dir = vectorcraft_testkit::TempDir::new("batch-place-template-in-group");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mask = group(doc, false);
            let mut art = group(doc, true);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let (mut paths, mut layers) = (0, 0);
        for node in s.active().unwrap().doc.layers[0].children().unwrap() {
            vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| {
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                layers += usize::from(n.is_layer());
            });
        }
        assert_eq!((paths, layers), (2, 0), "the square and the one in its mask");
    }

    /// [`square_at`] made into a guide.
    fn guide_at(doc: &mut vectorcraft_doc::Document, x: f64) -> vectorcraft_doc::Node {
        let mut path = square_at(doc, x);
        if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut path.kind {
            *guide = true;
        }
        path
    }

    /// The guides in a group and in an opacity mask are not placed, and a guide near the edge of the
    /// canvas does not keep the file out. The clipping path of a group stays, and so does a path of
    /// a compound path that is a guide, because the compound path draws it.
    #[test]
    fn batch_placing_leaves_out_guides_in_groups() {
        use vectorcraft_doc::{Node, NodeKind, OpacityMask};

        const FAR: f64 = 3_999_900.0;
        let dir = vectorcraft_testkit::TempDir::new("batch-place-guide-in-group");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mask = vec![square_at(doc, 10.0).into(), guide_at(doc, FAR).into()];
            let mask = Node::group(doc.alloc_id(), mask);
            let compound = vec![square_at(doc, 10.0).into(), guide_at(doc, 40.0).into()];
            let compound = Node::new(doc.alloc_id(), NodeKind::Compound { children: compound, rule: Default::default() });
            let mut clipping = square_at(doc, 10.0);
            if let NodeKind::Path { clipping, .. } = &mut clipping.kind {
                *clipping = true;
            }
            let clipped = vec![clipping.into(), square_at(doc, 10.0).into(), guide_at(doc, FAR).into()];
            let clipped = Node::new(doc.alloc_id(), NodeKind::Group { children: clipped, clip: true });
            let members = vec![compound.into(), clipped.into(), guide_at(doc, FAR).into()];
            let mut art = Node::group(doc.alloc_id(), members);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let (mut paths, mut guides, mut clipping_paths) = (0, 0, 0);
        for node in s.active().unwrap().doc.layers[0].children().unwrap() {
            vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| {
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                guides += usize::from(n.is_guide());
                clipping_paths += usize::from(matches!(n.kind, NodeKind::Path { clipping: true, .. }));
            });
        }
        // The mask's square, the compound path's square and guide, and the clipped square and its clipping path.
        assert_eq!((paths, guides, clipping_paths), (5, 1, 1));
    }

    /// A guide stays in a group or layer whose gradient spans it, and in a group inside that one, so
    /// the gradient runs over the same box as in the file.
    #[test]
    fn batch_placing_keeps_a_guide_that_a_gradient_spans() {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer, Node};

        // The gradient is on a group with a guide, or on the layer, with a guide beside the group.
        for on_layer in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("batch-place-gradient-guide");
            write_document(&dir.join("a.vectorcraft"), |doc| {
                let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
                let fill = vec![AppearanceItem::Fill(FillLayer::new(gradient))];
                let inner = vec![square_at(doc, 10.0).into(), guide_at(doc, 40.0).into()];
                let inner = Node::group(doc.alloc_id(), inner);
                let guide = guide_at(doc, 70.0);
                if on_layer {
                    let layer = doc.layers[0].id;
                    doc.insert(Some(layer), 0, guide).unwrap();
                    std::sync::Arc::make_mut(&mut doc.layers[0]).appearance.items = fill;
                    return inner;
                }
                let mut group = Node::group(doc.alloc_id(), vec![inner.into(), guide.into()]);
                group.appearance.items = fill;
                group
            });
            let mut s = target();
            let r = place_batch(&mut s, &dir, json!({})).unwrap();
            assert_eq!(r["failed"], 0, "{r}");
            let bounds = placed_groups(&s)[0].1;
            assert!((bounds.width() - 80.0).abs() < 1e-6, "on_layer {on_layer}, from the square to the far guide: {bounds:?}");
        }
    }

    /// A file whose opacity-mask art would leave the canvas is not placed.
    #[test]
    fn batch_placing_checks_where_opacity_masks_lie() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-far-mask");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mut art = square_at(doc, 10.0);
            let mask = square_at(doc, 3_999_900.0);
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        let error = r["processed"][0]["error"].as_str().unwrap();
        assert!(error.contains("placed art lies outside the canvas"), "{error}");
        assert!(placed_groups(&s).is_empty());
    }

    /// A step that panics ends the batch and its undo step: the file's document is closed, the
    /// document the files go into is active, and the edits made later are steps of their own.
    #[test]
    fn a_panic_in_a_placing_batch_ends_its_undo_step() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-panic");
        write_svg(&dir, "a.svg", "#f00");
        let mut s = target();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.set_active(0);
        let (uid, steps) = (s.active().unwrap().uid, s.active().unwrap().history.undo.len());
        crate::cmd::PANIC_IN.set(Some("view.capsLock"));
        let e = place_batch(&mut s, &dir, json!({"commands": [{"command": "view.capsLock", "params": {"on": true}}]})).unwrap_err();
        assert!(matches!(&e, EngineError::Internal { msg, .. } if msg == "view.capsLock panicked"), "{e}");
        assert_eq!((s.documents().len(), s.active().unwrap().uid), (2, uid));
        assert!(s.active().unwrap().undo_group.is_none());
        for x in [0, 50] {
            s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        assert_eq!(s.active().unwrap().history.undo.len(), steps + 2);
    }

    /// With Override Open off, the document a step opens stays open and the file is still placed.
    #[test]
    fn batch_placing_leaves_the_documents_a_step_opens() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-opens");
        let other = vectorcraft_testkit::TempDir::new("batch-place-opens-other");
        write_svg(&dir, "a.svg", "#f00");
        let extra = write_svg(&other, "extra.svg", "#00f");
        let mut s = target();
        let uid = s.active().unwrap().uid;
        let open = json!([{"command": "document.open", "params": {"path": extra.to_string_lossy()}}]);
        let r = place_batch(&mut s, &dir, json!({"overrideOpen": false, "commands": open})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(s.documents().len(), 2);
        assert_eq!(s.active().unwrap().uid, uid);
        assert_eq!(placed_groups(&s).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["a.svg"]);
    }

    #[test]
    fn batch_numbers_a_font_export_that_would_replace_its_open_source() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-source");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A drawing with a file of its own still holds the name of the file it was read from, which the
    /// font exports refuse as a destination, also when that file is no longer on disk.
    #[test]
    fn batch_numbers_font_exports_past_the_file_a_saved_drawing_was_read_from() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-read-from");
        let other = vectorcraft_testkit::TempDir::new("batch-font-read-from-saved");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let state = s.active_mut().unwrap();
        state.path = Some(other.join("Saved.vectorcraft").to_string_lossy().into_owned());
        state.links_from = Some(dest.join("Alpha.svg").to_string_lossy().into_owned());

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dest.join("Alpha-2.svg"))), "{result}");
    }

    #[test]
    fn batch_numbers_font_exports_past_another_open_drawings_file() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-other-drawing");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        s.active_mut().unwrap().path = Some(dest.join("Alpha.svg").to_string_lossy().into_owned());
        assert!(s.set_active(0));

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dest.join("Alpha-2.svg"))), "{result}");
        assert!(dest.join("Alpha-2.svg").is_file());
    }

    /// A session whose active drawing has data sets `Alpha` and `Beta` and the Regular face of the
    /// `Proof` family, beside a second open drawing with its Bold face.
    fn font_family_with_data_sets() -> Session {
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        for style in ["regular", "bold"] {
            if style != "regular" {
                s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
            }
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            s.execute("document.setFontSettings", &json!({"family": "Proof", "sequence": "A", "features": {"style": style}})).unwrap();
        }
        assert!(s.set_active(0));
        s
    }

    /// Override Export points a font collection step at the destination folder, so each data set
    /// writes its own collection instead of replacing the recorded file.
    #[test]
    fn batch_redirects_font_collection_exports_for_each_data_set() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-collection");
        let elsewhere = vectorcraft_testkit::TempDir::new("batch-font-collection-recorded");
        let recorded = elsewhere.join("Recorded.ttc");
        let mut s = font_family_with_data_sets();

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [
                        {"command": "document.exportFontCollection", "params": {"format": "ttc", "path": (recorded.to_string_lossy())}},
                        {"command": "document.exportFontCollection", "params": {"format": "ttc", "path": (recorded.to_string_lossy())}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        for (index, name) in ["Alpha", "Beta"].into_iter().enumerate() {
            let results = &result["processed"][index]["result"]["results"];
            assert_eq!(results[0]["path"], json!((dest.join(format!("{name}.ttc")))), "{name} collection: {result}");
            assert_eq!(results[1]["path"], json!((dest.join(format!("{name}-2.ttc")))), "{name} second collection: {result}");
            assert!(dest.join(format!("{name}.ttc")).is_file(), "{name}.ttc written");
        }
        assert!(!recorded.exists(), "the recorded collection path is not written");
    }

    /// A redirected font collection is numbered past the file of an open drawing in the
    /// destination folder, which the collection refuses as its destination.
    #[test]
    fn batch_numbers_font_collection_exports_past_an_open_drawings_file() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-collection-open-drawing");
        let mut s = font_family_with_data_sets();
        s.docs[1].path = Some(dest.join("Alpha.otc").to_string_lossy().into_owned());

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFontCollection", "params": {"format": "otc"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dest.join("Alpha-2.otc"))), "{result}");
        assert!(dest.join("Alpha-2.otc").is_file());
    }

    /// A Save As step that moves the document elsewhere does not free its input file's name.
    #[test]
    fn batch_numbers_a_font_export_over_its_input_after_a_save_as() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-input-after-save-as");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let other = vectorcraft_testkit::TempDir::new("batch-font-save-as-elsewhere");
        let moved = other.join("Moved.vectorcraft");

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideSave": false,
                    "overrideExport": true,
                    "commands": [
                        {"command": "file.saveAs", "params": {"path": (moved.to_string_lossy())}},
                        {"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert!(moved.exists(), "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][1]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A redirected font export gets a numbered path and preserves its imported source.
    #[test]
    fn batch_numbers_a_font_export_that_would_replace_its_imported_source() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-imported-source");
        let source = dir.join("A.svg");
        let mut drawing = Session::new();
        drawing.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        drawing.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        // The embedded template opens untitled and retains the vector outline for the glyph.
        std::sync::Arc::make_mut(&mut drawing.doc_mut().unwrap().doc).template = true;
        drawing.execute("document.export", &json!({"path": source, "format": "svg", "preserveEditing": true})).unwrap();
        let before = std::fs::read(&source).unwrap();

        let mut session = Session::new();
        let result = session
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let opened = session.doc().unwrap();
        assert!(opened.path.is_none());
        assert_eq!(opened.links_from.as_deref().map(Path::new), Some(source.as_path()));
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A linked destination folder gets a numbered font export and preserves the source drawing.
    #[cfg(unix)]
    #[test]
    fn batch_numbers_a_font_export_through_a_linked_destination_folder() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-linked-source");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let link_dir = vectorcraft_testkit::TempDir::new("batch-font-linked-destination");
        let link = link_dir.join("linked");
        std::os::unix::fs::symlink(&dir, &link).unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (link.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((link.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    #[test]
    fn batch_folder_reserves_the_actual_numbered_export() {
        let root = vectorcraft_testkit::TempDir::new("batch-folder-numbered-export");
        let (src, dest) = (root.join("src"), root.join("dest"));
        let sub = src.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(&dest).unwrap();
        write_svg(&src, "A.svg", "#f00");
        write_svg(&sub, "A-3.svg", "#0f0");
        let existing = dest.join("A-2.svg");
        std::fs::write(&existing, b"keep").unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": src,
                    "includeSubdirs": true,
                    "destination": "folder",
                    "destinationFolder": dest,
                    "overrideExport": true,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        let first_export = &result["processed"][0]["result"]["results"][0]["path"];
        assert_eq!(first_export, &json!((dest.join("A-3.svg"))));
        assert_eq!(file_names(&dest).len(), 5, "expected four distinct batch outputs and the existing file: {result}");
    }

    #[test]
    fn batch_refuses_options_of_the_wrong_type_before_it_writes() {
        let src = tmp("types-src");
        let dest = tmp("types-dest");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let cases = [
            ("stopOnError", json!("false"), "`stopOnError` must be true or false"),
            ("overrideOpen", json!(0), "`overrideOpen` must be true or false"),
            ("overrideSave", json!("true"), "`overrideSave` must be true or false"),
            ("overrideExport", json!([]), "`overrideExport` must be true or false"),
            ("includeSubdirs", json!(1), "`includeSubdirs` must be true or false"),
            ("source", json!(1), "`source` must be a string"),
            ("source", json!("files"), "`source` must be `folder` or `datasets`"),
            ("destination", json!(true), "`destination` must be a string"),
            ("destination", json!("nowhere"), "`destination` must be `none`, `saveAndClose` or `folder`"),
            ("folder", json!(5), "`folder` must be a string"),
            ("label", json!(5), "`label` must be a string"),
            ("datasetFileNaming", json!(3), "`datasetFileNaming` must be a string"),
        ];
        for (key, value, message) in cases {
            let out = dest.join(key);
            let mut p = json!({
                "folder": src.to_string_lossy(),
                "destination": "folder",
                "destinationFolder": out.to_string_lossy(),
                "commands": [{"command": "object.unlockAll", "params": {}}],
            });
            p[key] = value;
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains(message), "{key}: {e}");
            assert!(!out.exists(), "{key}: the destination folder was created");
        }
        let e = s
            .execute("action.batch", &json!({"folder": src.to_string_lossy(), "destination": "folder", "destinationFolder": 7, "commands": [{"command": "object.unlockAll"}]}))
            .unwrap_err()
            .to_string();
        assert!(e.contains("`destinationFolder` must be a string"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
        // Saving to a folder needs the folder.
        let e = s
            .execute(
                "action.batch",
                &json!({"folder": src.to_string_lossy(), "destination": "folder", "commands": [{"command": "object.unlockAll"}]}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("`destinationFolder` is required when destination is `folder`"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
        assert_eq!(std::fs::read_dir(&src).unwrap().count(), 1, "nothing was written next to the source file");
    }

    #[cfg(unix)]
    #[test]
    fn batch_folder_keeps_backslash_in_source_file_name() {
        let src = tmp("backslash-src");
        let dest = tmp("backslash-dest");
        write_svg(&src, "a\\b.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "folder",
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": true,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["stopped"], false, "{r}");
        assert!(dest.join("a\\b.svg").is_file(), "{r}");
    }

    #[cfg(unix)]
    #[test]
    fn batch_folder_override_export_keeps_backslash_in_source_file_name() {
        let src = tmp("backslash-export-src");
        let dest = tmp("backslash-export-dest");
        write_svg(&src, "a\\b.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "folder",
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": true,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["stopped"], false, "{r}");
        assert_eq!(file_names(&dest), ["a\\b-2.svg", "a\\b.svg"], "{r}");
    }

    /// A source stem keeps `\`, `:` and the other characters Windows does not allow in a name, which
    /// only reach the batch where the file system allows them, and loses trailing periods and spaces.
    #[test]
    fn source_stem_keeps_characters_the_file_system_allowed() {
        for (stem, want) in [("a\\b", "a\\b"), ("a:b", "a:b"), ("a.", "a"), ("a. ", "a"), ("CON", "CON-"), ("...", "file"), ("", "file")] {
            assert_eq!(source_stem(stem), want, "{stem:?}");
        }
    }

    #[test]
    fn output_path_accepts_only_platform_file_name_separators() {
        let folder = tmp("output-path");
        let folder = folder.to_string_lossy();
        let backslash = output_path(&folder, "a\\b", "svg");
        #[cfg(windows)]
        assert!(backslash.is_none());
        #[cfg(not(windows))]
        assert_eq!(backslash, Some(std::path::Path::new(folder.as_ref()).join("a\\b.svg")));
        for stem in ["a/b", ".", "..", ""] {
            assert!(output_path(&folder, stem, "svg").is_none(), "{stem:?}");
        }
        #[cfg(windows)]
        assert_eq!(std::path::Path::new("a\\b.svg").file_stem(), Some(std::ffi::OsStr::new("b")));
    }

    #[test]
    fn batch_skips_open_steps_when_override_open() {
        let src = tmp("open");
        let dest = tmp("open-out");
        write_svg(&src, "only.svg", "#00f");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "overrideOpen": true,
                    "commands": [
                        {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
                        {"command": "object.unlockAll", "params": {}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("only.svg").is_file());
    }

    /// Override Export names each file with the extension of the format the step names, however
    /// the step spells it; a format given by one of its extensions keeps that extension.
    #[test]
    fn batch_override_export_names_files_with_the_format_s_extension() {
        let src = tmp("ext-src");
        write_svg(&src, "a.svg", "#f00");
        let cases = [(".svg", "a.svg"), ("SVG", "a.svg"), ("svg", "a.svg"), ("png8", "a.png"), ("template", "a.vctemplate"), (".JPEG", "a.jpeg")];
        for (i, (format, want)) in cases.into_iter().enumerate() {
            let dest = tmp(&format!("ext-out-{i}"));
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "document.export", "params": {"format": format}}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{format}: {r}");
            assert_eq!(file_names(&dest), [want], "{format}: {r}");
        }
        // An unknown format keeps its spelling, and the step fails with the export's error.
        let dest = tmp("ext-out-unknown");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "xyz"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        assert!(r["processed"][0]["error"].as_str().is_some_and(|e| e.contains("unknown format `xyz`")), "{r}");
        assert!(file_names(&dest).is_empty(), "{r}");
    }

    /// Override Export writes an Export for Screens step's files into a folder for each source file
    /// inside the destination folder, under the names the export gives them, whether the step names
    /// a folder of its own, takes one from an export preset or names none. With Override Export off,
    /// the files go to the step's folder.
    #[test]
    fn batch_override_export_sends_export_for_screens_files_to_the_destination_folder() {
        let src = tmp("screens-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let own = tmp("screens-own");
        let svg = json!([{"format": "svg"}]);
        let preset = json!({"name": "Own Folder", "settings": {"formats": svg, "folder": own.to_string_lossy()}});
        let steps = [json!({"folder": own.to_string_lossy(), "formats": svg}), json!({"exportPreset": "Own Folder"}), json!({"formats": svg})];
        for (i, params) in steps.into_iter().enumerate() {
            let dest = tmp(&format!("screens-out-{i}"));
            let mut s = Session::new();
            s.execute("document.exportPresets.save", &preset).unwrap();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "document.exportForScreens", "params": params}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{params}: {r}");
            assert_eq!(file_names(&dest), ["a", "b"], "{params}: {r}");
            for stem in ["a", "b"] {
                assert_eq!(file_names(&dest.join(stem)), ["Artboard-1.svg"], "{params}: {r}");
            }
            assert!(file_names(&own).is_empty(), "{params}: {r}");
        }
        let dest = tmp("screens-out-off");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "overrideExport": false,
                    "commands": [{"command": "document.exportForScreens", "params": {"folder": own.to_string_lossy(), "formats": svg}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&own), ["Artboard-1.svg"], "{r}");
        assert!(file_names(&dest).is_empty(), "{r}");
    }

    /// Two source files with the same name in different subfolders get Export for Screens folders of
    /// their own: the second one's folder is numbered, as a repeated data set name is.
    #[test]
    fn batch_override_export_numbers_export_for_screens_folders_of_files_with_the_same_name() {
        let src = tmp("screens-same-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "a.svg", "#0f0");
        let dest = tmp("screens-same-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        for folder in file_names(&dest) {
            println!("{folder}/: {:?}", file_names(&dest.join(&folder)));
        }
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2"], "{r}");
        for (folder, fill) in [("a", "#ff0000"), ("a-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// Source file names that differ only in case (`a.svg` and `sub/A.svg`) get Export for Screens
    /// folders of their own: names are compared without case, so the second folder is numbered,
    /// since Windows and macOS would make `a` and `A` one folder.
    #[test]
    fn batch_override_export_numbers_folders_that_differ_only_in_case() {
        let src = tmp("screens-case-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "A.svg", "#0f0");
        let dest = tmp("screens-case-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["A-2", "a"], "{r}");
        for (folder, fill) in [("a", "#ff0000"), ("A-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// A source file with nothing left of its name without its extension (` .svg`) gets the folder
    /// `file`, numbered before a source file named `file.svg` takes it.
    #[test]
    fn batch_override_export_names_the_folder_of_an_empty_name_file() {
        let src = tmp("screens-empty-src");
        write_svg(&src, " .svg", "#f00");
        write_svg(&src, "file.svg", "#0f0");
        let dest = tmp("screens-empty-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["file", "file-2"], "{r}");
        for (folder, fill) in [("file", "#ff0000"), ("file-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// A source file whose name without its extension ends in a period (`a..svg`) gets the folder
    /// name without it, numbered after the folder of `a.svg`: Windows drops the period from a folder
    /// name, so `a.` and `a` would be one folder there.
    #[test]
    fn batch_override_export_numbers_folders_that_differ_by_a_trailing_period() {
        let src = tmp("screens-period-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "a..svg", "#0f0");
        let dest = tmp("screens-period-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2"], "{r}");
        for folder in ["a", "a-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
        }
    }

    /// A source file's Export for Screens folder does not take the name of a file the Folder
    /// destination saved for an earlier source: `a.svg` is saved as `a.svg`, so the folder of
    /// `a.svg.svg` is numbered.
    #[test]
    fn batch_override_export_numbers_folders_named_like_a_saved_file() {
        let src = tmp("screens-file-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "a.svg.svg", "#0f0");
        let dest = tmp("screens-file-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a.svg", "a.svg-2", "a.svg-2.svg"], "{r}");
        for folder in ["a", "a.svg-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
        }
    }

    /// With the destination folder the same as the source folder, a file's output does not replace
    /// another source file before Batch opens it: `a..svg` would be saved as `a.svg`, so it is saved
    /// as `a-2.svg`, and `a.svg` is saved over itself.
    #[test]
    fn batch_does_not_save_over_another_source_file_in_the_destination_folder() {
        let src = tmp("in-place");
        write_svg(&src, "a..svg", "#f00");
        write_svg(&src, "a.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&src), ["a-2.svg", "a..svg", "a.svg"], "{r}");
        for (file, fill) in [("a-2.svg", "#ff0000"), ("a.svg", "#00ff00")] {
            let svg = std::fs::read_to_string(src.join(file)).unwrap();
            assert!(svg.contains(fill), "{file}: {svg}");
        }
    }

    /// With the destination folder the same as the source folder and `includeSubdirs`, an Export for
    /// Screens folder does not take the name of a subfolder that holds source files: the folder of
    /// `a.svg` is `a-2`, so `a/Artboard-1.svg` is opened as it was.
    #[test]
    fn batch_does_not_export_into_a_source_subfolder() {
        let src = tmp("in-place-sub");
        std::fs::create_dir_all(src.join("a")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("a"), "Artboard-1.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let source = std::fs::read_to_string(src.join("a").join("Artboard-1.svg")).unwrap();
        assert!(source.contains("fill=\"#0f0\""), "{r}: {source}");
        let export = std::fs::read_to_string(src.join("a-2").join("Artboard-1.svg")).unwrap();
        assert!(export.contains("#ff0000"), "{r}: {export}");
    }

    /// With the destination folder the same as the source folder, a save's artboard files do not
    /// replace another source file: `a.vectorcraft` would also write `a-Artboard-1.vectorcraft`, so
    /// it is saved as `a-2`.
    #[test]
    fn batch_does_not_save_artboard_files_over_another_source_file() {
        let src = tmp("in-place-artboards");
        let mut s = Session::new();
        for (name, width) in [("a.vectorcraft", 20), ("a-Artboard-1.vectorcraft", 30)] {
            s.execute("file.new", &json!({"width": width, "height": 20, "artboards": 1})).unwrap();
            s.execute("document.save", &json!({"path": src.join(name).to_string_lossy()})).unwrap();
        }
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&src),
            ["a-2-Artboard-1.vectorcraft", "a-2.vectorcraft", "a-Artboard-1-Artboard-1.vectorcraft", "a-Artboard-1.vectorcraft", "a.vectorcraft"],
            "{r}"
        );
        s.execute("document.open", &json!({"path": src.join("a-Artboard-1.vectorcraft").to_string_lossy()})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.width(), 30.0, "{r}");
    }

    /// Data sets whose names differ only by a trailing period (`a` and `a.`) get Export Assets
    /// folders of their own: the second one's folder is numbered.
    #[test]
    fn batch_override_export_numbers_data_set_folders_that_differ_by_a_trailing_period() {
        let dest = tmp("assets-period-out");
        let mut s = with_data_sets(&["a", "a."]);
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "assets.export", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a", "Untitled_a-2"], "{r}");
        for folder in ["Untitled_a", "Untitled_a-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Logo.svg"], "{r}");
        }
    }

    /// Two source files with the same name in different subfolders are saved under names of their
    /// own, by Override Save and by the Folder destination: the second one's name is numbered.
    #[test]
    fn batch_numbers_saved_files_of_source_files_with_the_same_name() {
        let src = tmp("save-same-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "a.svg", "#0f0");
        let save = json!([{"command": "file.saveAs", "params": {"format": "svg"}}]);
        let unlock = json!([{"command": "object.unlockAll", "params": {}}]);
        for (tag, destination, commands) in [("save", "none", save), ("folder", "folder", unlock)] {
            let dest = tmp(&format!("save-same-{tag}"));
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "includeSubdirs": true,
                        "destination": destination,
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": commands
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{tag}: {r}");
            for (file, fill) in [("a.svg", "#ff0000"), ("a-2.svg", "#00ff00")] {
                let svg = std::fs::read_to_string(dest.join(file)).unwrap();
                assert!(svg.contains(fill), "{tag}: {file}: {svg}");
            }
        }
    }

    /// A file that was in the destination folder before the batch keeps its contents: Override
    /// Export, Override Save and the Folder destination number the source file's name as they do
    /// over data sets, so `a.svg` writes `a-2.svg`.
    #[test]
    fn batch_keeps_a_file_already_in_the_destination_folder() {
        let src = tmp("keep-existing-src");
        write_svg(&src, "a.svg", "#f00");
        let export = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let save = json!([{"command": "file.saveAs", "params": {"format": "svg"}}]);
        let unlock = json!([{"command": "object.unlockAll", "params": {}}]);
        for (tag, destination, commands) in [("export", "none", export), ("save", "none", save), ("folder", "folder", unlock)] {
            let dest = tmp(&format!("keep-existing-{tag}"));
            std::fs::write(dest.join("a.svg"), b"keep").unwrap();
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destination": destination,
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": commands
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.svg")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{tag}: {r}");
            let svg = std::fs::read_to_string(dest.join("a-2.svg")).unwrap();
            assert!(svg.contains("#ff0000"), "{tag}: {svg}");
        }
    }

    /// On a case-sensitive file system, `a.SVG` saved in place as `a.svg` does not replace the other
    /// source file `a.svg`: only the source file itself may take its output's name.
    #[cfg(target_os = "linux")]
    #[test]
    fn batch_does_not_save_over_a_source_file_whose_name_differs_only_in_case() {
        let src = tmp("in-place-case");
        write_svg(&src, "a.SVG", "#f00");
        if src.join("a.svg").exists() {
            // The temporary folder is on a case-insensitive volume.
            return;
        }
        write_svg(&src, "a.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&src), ["a-2.svg", "a.SVG", "a.svg"], "{r}");
        for (file, fill) in [("a-2.svg", "#ff0000"), ("a.svg", "#00ff00")] {
            let svg = std::fs::read_to_string(src.join(file)).unwrap();
            assert!(svg.contains(fill), "{file}: {svg}");
        }
    }

    /// A link in the destination folder to the source file is a file of its own there: Batch
    /// exports `a-2.svg` and leaves the link in place.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_link_to_the_source_file_in_the_destination_folder() {
        let src = tmp("keep-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-link-out");
        std::os::unix::fs::symlink(src.join("a.svg"), dest.join("a.svg")).unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("a.svg").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// Saves `a.vectorcraft`, with `artboards` artboards and a rectangle, into a new source folder
    /// named for `tag`.
    fn native_source(tag: &str, artboards: u32) -> std::path::PathBuf {
        let src = tmp(tag);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": artboards})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        src
    }

    /// An EPS save of two artboards with Use Artboards also writes `<name>_<artboard>.eps`, so a
    /// number whose artboard file is already in the destination folder is skipped too.
    #[test]
    fn batch_skips_a_number_whose_eps_artboard_file_already_exists() {
        let src = native_source("keep-eps-src", 2);
        let dest = tmp("keep-eps-out");
        for name in ["a.eps", "a-2_Artboard-1.eps"] {
            std::fs::write(dest.join(name), b"keep").unwrap();
        }
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "file.saveAs", "params": {"format": "eps", "useArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        for name in ["a.eps", "a-2_Artboard-1.eps"] {
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), b"keep", "{name}: {r}");
        }
        assert!(dest.join("a-3.eps").exists(), "{r}");
    }

    /// A JPEG export with a client-side image map also writes `a.html`, so an `a.html` already in the
    /// destination folder numbers the source file's name.
    #[test]
    fn batch_keeps_an_existing_file_named_like_an_image_map() {
        let src = tmp("keep-map-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 1})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let dest = tmp("keep-map-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.html", "a-2.jpg", "a.html"], "{r}");
        // Export Selection writes the image alone (it refuses art with a map area), so the `a.html`
        // does not number the name of an object without one.
        let dest = tmp("keep-map-selection-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 4, "y": 4, "width": 5, "height": 5}},
            {"command": "document.exportSelection", "params": {"format": "jpg", "imageMap": "client"}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a.html", "a.jpg"], "{r}");

        // Two exports whose images differ in extension each keep the image map they write.
        let dest = tmp("keep-map-steps");
        let step = |format: &str| json!({"command": "document.export", "params": {"format": format, "imageMap": "client"}});
        let r = batch_into(&src, &dest, json!({}), json!([step("jpg"), step("jpeg")]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a-2.html", "a-2.jpeg", "a.html", "a.jpg"], "{r}");
    }

    /// An export after one that wrote only artboard files takes the unnumbered name, so a file
    /// already there with the name of its image map numbers the source file's or data set's name.
    #[test]
    fn batch_keeps_an_existing_image_map_when_a_later_export_is_unnumbered() {
        let src = tmp("keep-map-later-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let dest = tmp("keep-map-later-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let boards = json!({"command": "document.export", "params": {"format": "jpg", "useArtboards": true}});
        let mapped = json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}});
        let r = batch_into(&src, &dest, json!({}), json!([boards.clone(), mapped.clone()]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        let written = ["a-2-Artboard-1.jpg", "a-2-Artboard-2.jpg", "a-2.html", "a-2.jpg", "a.html"];
        assert_eq!(file_names(&dest), written, "{r}");

        let dest = tmp("keep-map-later-data-set-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "a"})).unwrap();
        let p = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName",
            "destinationFolder": dest.to_string_lossy(),
            "commands": [boards, mapped]
        });
        let r = s.execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), written, "{r}");
    }

    /// A JPEG export writes an image map only for an image that shows an object with a URL and an Image
    /// Map shape, so an `a.html` in the destination folder numbers the source file's name when the step
    /// exports the artboard or the `rect` that shows the object, and not when it exports another one.
    /// After a step that can change the art, an object anywhere in the document numbers the name.
    #[test]
    fn batch_reserves_an_image_map_only_where_the_export_shows_a_mapped_object() {
        let src = tmp("keep-map-region-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let select = json!({"command": "select.all", "params": {}});
        let shift = json!({"command": "object.move", "params": {"dx": 100, "dy": 100}});
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, before, options, expected) in [
            ("first", vec![], json!({}), numbered),
            ("second", vec![], json!({"artboard": 1}), plain),
            ("range", vec![], json!({"range": "2"}), plain),
            ("rect-on", vec![], json!({"rect": [0, 0, 10, 10]}), numbered),
            ("rect-off", vec![], json!({"rect": [10, 10, 10, 10]}), plain),
            ("art", vec![], json!({"useArtboards": false}), numbered),
            // A step before the export moves the object into the exported area.
            ("moved", vec![select, shift], json!({"rect": [100, 100, 10, 10]}), numbered),
        ] {
            let dest = tmp(&format!("keep-map-region-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            let mut params = json!({"format": "jpg", "imageMap": "client"});
            params.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
            let mut commands = before;
            commands.push(json!({"command": "document.export", "params": params}));
            let r = batch_into(&src, &dest, json!({}), Value::Array(commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// A symbol instance with a URL and an Image Map shape counts where its symbol's art shows: a
    /// `rect` that shows only the stroke in the art numbers the name, and one past the stroke does not.
    #[test]
    fn batch_reserves_an_image_map_where_the_export_shows_the_art_of_a_mapped_symbol_instance() {
        let src = tmp("keep-map-symbol-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        // The path ends at 8 pt and its 4 pt stroke at 10 pt.
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, rect, expected) in [("stroke", [9, 2, 10, 10], numbered), ("past", [11, 2, 9, 10], plain)] {
            let dest = tmp(&format!("keep-map-symbol-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            let export = json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client", "rect": rect}});
            let r = batch_into(&src, &dest, json!({}), json!([export]));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// An object whose URL an image map leaves out does not count: no map is written, so an `a.html` in
    /// the destination folder does not number the source file's name. It does count after a step that
    /// can give it another URL.
    #[test]
    fn batch_reserves_no_image_map_for_an_object_whose_url_the_map_leaves_out() {
        let src = tmp("keep-map-refused-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("attributes.set", &json!({"url": "javascript:alert(1)", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let select = json!({"command": "select.all", "params": {}});
        let relink = json!({"command": "attributes.set", "params": {"url": "https://example.com/a"}});
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, mut commands, expected) in [("as-saved", vec![], plain), ("relinked", vec![select, relink], numbered)] {
            let dest = tmp(&format!("keep-map-refused-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            commands.push(json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}}));
            let r = batch_into(&src, &dest, json!({}), Value::Array(commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// A later number of an export counts what is already in the destination folder as the first one
    /// does: a file with the name of its image map and a link that leads nowhere.
    #[test]
    fn a_numbered_export_skips_an_existing_image_map_and_a_dangling_link() {
        let dest = tmp("number-existing");
        std::fs::write(dest.join("a-2.html"), b"keep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dest.join("missing.jpg"), dest.join("a-3.jpg")).unwrap();
        let next = if cfg!(unix) { 4 } else { 3 };
        let mut output =
            DatasetOutput { ext: "jpg".into(), step_number: 1, artboards: false, joiner: "-", folder: false, picked: Vec::new(), map: Some("html") };
        let names = output.number_export("a", &[], Some(&dest.to_string_lossy()), |name| name == "a.jpg", |_| false);
        assert_eq!(output.step_number, next);
        assert_eq!(names, [format!("a-{next}.jpg"), format!("a-{next}.html")]);
    }

    /// A destination folder the batch may write but not read still keeps its files: the write
    /// access alone decides whether a name there is taken.
    #[test]
    fn batch_keeps_a_file_in_a_destination_folder_it_may_only_write() {
        let src = tmp("write-only-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("write-only-out");
        std::fs::write(dest.join("a.svg"), b"keep").unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[dest.as_path()]).unwrap();
        let commands = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, json!({}), commands));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.svg")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// An export step that gives `useArtboards: false` writes one file, so an artboard file already
    /// in the destination folder does not number the source file's name.
    #[test]
    fn batch_export_without_artboard_files_ignores_an_existing_artboard_file() {
        let src = native_source("keep-one-png-src", 2);
        let dest = tmp("keep-one-png-out");
        std::fs::write(dest.join("a-Artboard-1.png"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "png", "useArtboards": false}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.png")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Artboard-1.png", "a.png"], "{r}");
    }

    /// A save step that gives `separateArtboards: false` writes no artboard files, so an artboard
    /// file already in the destination folder does not number the source file's name.
    #[test]
    fn batch_save_without_artboard_files_ignores_an_existing_artboard_file() {
        let src = native_source("keep-separate-src", 1);
        let dest = tmp("keep-separate-out");
        std::fs::write(dest.join("a-Artboard-1.vectorcraft"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": false}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.vectorcraft")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Artboard-1.vectorcraft", "a.vectorcraft"], "{r}");
    }

    /// Runs a folder batch of `commands` on `src` into `dest` with `options` → the batch's reply.
    fn batch_into(src: &std::path::Path, dest: &std::path::Path, options: Value, commands: Value) -> Value {
        let mut p = json!({"folder": src.to_string_lossy(), "destinationFolder": dest.to_string_lossy(), "commands": commands});
        if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
            p.extend(options.clone());
        }
        Session::new().execute("action.batch", &p).unwrap()
    }

    /// A folder with `a.vectorcraft`, whose one artboard is the glyph `A` of a font.
    fn font_source(tag: &str) -> std::path::PathBuf {
        let src = tmp(tag);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        src
    }

    /// A step saves the source file as `a.pdf` in the destination folder, so the specimen after it
    /// takes a number. The number skips `a-2.pdf`, which was in the folder before the batch.
    #[test]
    fn batch_numbered_specimen_skips_a_file_already_in_the_destination_folder() {
        let src = font_source("specimen-number-src");
        let dest = tmp("specimen-number-out");
        std::fs::write(dest.join("a-2.pdf"), b"keep").unwrap();
        let commands = json!([
            {"command": "document.save", "params": {"path": dest.join("a.pdf").to_string_lossy(), "format": "pdf"}},
            {"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12]}}
        ]);
        let r = batch_into(&src, &dest, json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-2.pdf")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.pdf", "a-3.pdf", "a.pdf"], "{r}");
        assert!(std::fs::read(dest.join("a-3.pdf")).unwrap().starts_with(b"%PDF-"), "{r}");
    }

    /// With Override Export off, a specimen step keeps its recorded path: it fails instead of
    /// replacing a file that was in the destination folder before the batch.
    #[test]
    fn batch_specimen_with_its_own_path_keeps_a_file_already_in_the_destination_folder() {
        let src = font_source("specimen-own-path-src");
        let dest = tmp("specimen-own-path-out");
        std::fs::write(dest.join("proof.pdf"), b"keep").unwrap();
        let params = json!({"family": "Proof", "sample": "A", "sizes": [12], "path": dest.join("proof.pdf").to_string_lossy()});
        let commands = json!([{"command": crate::font_specimen::COMMAND, "params": params}]);
        let r = batch_into(&src, &dest, json!({"overrideExport": false}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("proof.pdf was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("proof.pdf")).unwrap(), b"keep", "{r}");
    }

    /// The destination folder is a link to a folder the batch may write only a subfolder of: an
    /// export into that subfolder fails instead of replacing a file that was there before the batch.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_file_in_the_writable_subfolder_of_a_linked_destination_folder() {
        let src = tmp("linked-dest-src");
        write_svg(&src, "a.svg", "#f00");
        let real = tmp("linked-dest-real");
        let sub = real.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.svg"), b"keep").unwrap();
        let dest = tmp("linked-dest-links").join("out");
        std::os::unix::fs::symlink(&real, &dest).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[sub.as_path()]).unwrap();
        let params = json!({"path": dest.join("sub").join("a.svg").to_string_lossy()});
        let commands = json!([{"command": "document.export", "params": params}]);
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, json!({"overrideExport": false}), commands));
        assert_eq!(std::fs::read(sub.join("a.svg")).unwrap(), b"keep", "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a.svg was in the destination folder before the batch"), "{r}");
    }

    /// A step that renames an artboard changes the names of the artboard files a later export
    /// writes, after Batch picked the file's name: the export fails instead of replacing a file
    /// that was in the destination folder before the batch.
    #[test]
    fn batch_keeps_a_file_named_like_an_artboard_a_step_renamed() {
        let src = native_source("keep-renamed-src", 2);
        let dest = tmp("keep-renamed-out");
        std::fs::write(dest.join("a-Cover.png"), b"keep").unwrap();
        let commands = json!([
            {"command": "artboard.setProps", "params": {"index": 0, "name": "Cover"}},
            {"command": "document.export", "params": {"format": "png", "useArtboards": true}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a-Cover.png was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("a-Cover.png")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Cover.png"], "{r}");
    }

    /// A save step that Override Save points into the destination folder checks the later steps'
    /// writes for files of earlier steps; the export after it still fails instead of replacing a file
    /// that was in the destination folder before the batch.
    #[test]
    fn batch_with_a_redirected_save_keeps_a_file_named_like_a_renamed_artboard() {
        let src = native_source("keep-renamed-save-src", 2);
        let dest = tmp("keep-renamed-save-out");
        std::fs::write(dest.join("a-Cover.png"), b"keep").unwrap();
        let commands = json!([
            {"command": "artboard.setProps", "params": {"index": 0, "name": "Cover"}},
            {"command": "document.save", "params": {}},
            {"command": "document.export", "params": {"format": "png", "useArtboards": true}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a-Cover.png was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("a-Cover.png")).unwrap(), b"keep", "{r}");
    }

    /// An SVG export that links its images writes each beside the SVG, named after its bytes: a
    /// file by that name with other bytes stays and the export fails, and a file with the same bytes
    /// is written again.
    #[test]
    fn batch_keeps_a_file_named_like_an_image_an_svg_links_to() {
        let src = tmp("keep-linked-src");
        let mut s = super::super::tests_svg::image_session();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let probe = tmp("keep-linked-probe");
        let r = s.execute("document.export", &json!({"path": probe.join("a.svg").to_string_lossy(), "images": "link"})).unwrap();
        let linked = std::path::PathBuf::from(r["linked"][0].as_str().unwrap());
        let name = linked.file_name().unwrap();
        let commands = json!([{"command": "document.export", "params": {"format": "svg", "images": "link"}}]);
        for (tag, existing, failed) in [("other", b"keep".to_vec(), 1), ("same", std::fs::read(&linked).unwrap(), 0)] {
            let dest = tmp(&format!("keep-linked-{tag}"));
            std::fs::write(dest.join(name), &existing).unwrap();
            let r = batch_into(&src, &dest, json!({}), commands.clone());
            assert_eq!(r["failed"], failed, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), existing, "{tag}: {r}");
        }
    }

    /// A step that saves the source file with `separateArtboards` makes the Folder destination's
    /// save write artboard files too, so an artboard file already in the destination folder numbers
    /// the name.
    #[test]
    fn batch_folder_save_counts_remembered_artboard_files() {
        let src = native_source("keep-remembered-src", 2);
        let dest = tmp("keep-remembered-out");
        std::fs::write(dest.join("a-Artboard-1.vectorcraft"), b"keep").unwrap();
        let options = json!({"destination": "folder", "overrideSave": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.save", "params": {"separateArtboards": true}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.vectorcraft")).unwrap(), b"keep", "{r}");
        assert_eq!(
            file_names(&dest),
            ["a-2-Artboard-1.vectorcraft", "a-2-Artboard-2.vectorcraft", "a-2.vectorcraft", "a-Artboard-1.vectorcraft"],
            "{r}"
        );
    }

    /// A legacy `.ai` save writes a file for each artboard whatever `separateArtboards` says, so an
    /// artboard file already in the destination folder numbers the name. A null beside the path
    /// leaves the version its `options` give.
    #[test]
    fn batch_counts_the_artboard_files_of_a_legacy_ai_save() {
        let src = native_source("keep-legacy-ai-src", 2);
        for (tag, params) in [
            ("beside", json!({"format": "ai", "aiVersion": "7", "separateArtboards": false})),
            ("nested", json!({"format": "ai", "aiVersion": null, "options": {"aiVersion": "7", "separateArtboards": false}})),
        ] {
            let dest = tmp(&format!("keep-legacy-ai-{tag}"));
            std::fs::write(dest.join("a-Artboard-1.ai"), b"keep").unwrap();
            let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.save", "params": params}]));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a-Artboard-1.ai")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2-Artboard-1.ai", "a-2-Artboard-2.ai", "a-Artboard-1.ai"], "{tag}: {r}");
        }
    }

    /// A hard link in the destination folder to the source file is a file of its own there: Batch
    /// exports `a-2.svg` and leaves the link in place.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_hard_link_to_the_source_file_in_the_destination_folder() {
        use std::os::unix::fs::MetadataExt;
        let src = tmp("keep-hard-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-hard-link-out");
        std::fs::hard_link(src.join("a.svg"), dest.join("a.svg")).unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.export", "params": {"format": "svg"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
        assert_eq!(dest.join("a.svg").metadata().unwrap().ino(), src.join("a.svg").metadata().unwrap().ino(), "{r}");
    }

    /// A link in the destination folder that leads nowhere keeps its name: Batch exports `a-2.svg`
    /// instead of writing through or over the link.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_dangling_link_in_the_destination_folder() {
        let src = tmp("keep-dangling-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-dangling-out");
        std::os::unix::fs::symlink(dest.join("missing.svg"), dest.join("a.svg")).unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.export", "params": {"format": "svg"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("a.svg").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// An Export for Screens step whose folder is a link in the destination folder to a folder there
    /// writes into that folder: a link to a folder is not a file the batch would replace.
    #[cfg(unix)]
    #[test]
    fn batch_export_for_screens_into_a_link_to_a_folder_in_the_destination_folder() {
        let src = tmp("screens-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("screens-link-out");
        std::fs::create_dir(dest.join("real")).unwrap();
        std::os::unix::fs::symlink(dest.join("real"), dest.join("shots")).unwrap();
        let params = json!({"folder": dest.join("shots").to_string_lossy(), "formats": [{"format": "svg"}]});
        let commands = json!([{"command": "document.exportForScreens", "params": params}]);
        let r = batch_into(&src, &dest, json!({"overrideExport": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert!(!file_names(&dest.join("real")).is_empty(), "{r}");
        assert!(dest.join("shots").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
    }

    /// A data set document opened through a link to a file in the destination folder saves through
    /// that link: the file the link leads to is the document's own file.
    #[cfg(unix)]
    #[test]
    fn batch_saves_a_document_opened_through_a_link_into_the_destination_folder() {
        let dest = tmp("own-link-out");
        let links = tmp("own-link-links");
        with_data_sets(&["Alpha"]).execute("document.save", &json!({"path": dest.join("doc.vectorcraft").to_string_lossy()})).unwrap();
        std::os::unix::fs::symlink(dest.join("doc.vectorcraft"), links.join("doc.vectorcraft")).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": links.join("doc.vectorcraft").to_string_lossy()})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "saveAndClose",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "shape.rectangle", "params": {"x": 2, "y": 2, "width": 10, "height": 10}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(links.join("doc.vectorcraft").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
    }

    /// Runs a data set batch of `commands` on a document saved with `separateArtboards`, with
    /// `Alpha-Artboard-1.vectorcraft` already in the destination folder → the batch's reply and the
    /// names in that folder.
    fn remembered_artboards_batch(tag: &str, options: Value, commands: Value) -> (Value, Vec<String>) {
        let own = tmp(&format!("{tag}-own"));
        let dest = tmp(&format!("{tag}-out"));
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("document.save", &json!({"path": own.join("doc.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        std::fs::write(dest.join("Alpha-Artboard-1.vectorcraft"), b"keep").unwrap();
        let mut p = json!({
            "source": "datasets",
            "destination": "folder",
            "destinationFolder": dest.to_string_lossy(),
            "datasetFileNaming": "dataSetName",
            "commands": commands
        });
        if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
            p.extend(options.clone());
        }
        let r = s.execute("action.batch", &p).unwrap();
        (r, file_names(&dest))
    }

    /// A save step that gives options to another open document leaves the remembered options of the
    /// data set document as they are, so an artboard file already in the destination folder numbers
    /// the name.
    #[test]
    fn batch_folder_save_after_saving_another_document_counts_artboard_files() {
        let other = tmp("another-document").join("other.vectorcraft");
        let commands = json!([
            {"command": "file.new", "params": {"width": 20, "height": 20}},
            {"command": "document.save", "params": {"path": other.to_string_lossy(), "options": {"preview": null}}},
            {"command": "document.activate", "params": {"index": 0}}
        ]);
        let (r, names) = remembered_artboards_batch("another", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft"], "{r}");
    }

    /// A save step with `useRememberedOptions: false` and no options leaves the Folder destination's
    /// save no options, so an artboard file already in the destination folder does not number the name.
    #[test]
    fn batch_folder_save_without_remembered_options_ignores_artboard_files() {
        let commands = json!([{"command": "document.save", "params": {"useRememberedOptions": false}}]);
        let (r, names) = remembered_artboards_batch("forget", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-Artboard-1.vectorcraft", "Alpha.vectorcraft"], "{r}");
    }

    /// A save step whose `options` give a null replaces the remembered options, as the save does, so
    /// an artboard file already in the destination folder does not number the name.
    #[test]
    fn batch_folder_save_after_a_null_option_ignores_artboard_files() {
        let commands = json!([{"command": "document.save", "params": {"options": {"preview": null}}}]);
        let (r, names) = remembered_artboards_batch("null-option", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-Artboard-1.vectorcraft", "Alpha.vectorcraft"], "{r}");
    }

    /// After a step saves the source file as legacy `.ai` files, the Folder destination's save
    /// writes one for each artboard too, so an artboard file already there numbers the name.
    #[test]
    fn batch_folder_save_counts_the_artboard_files_of_a_remembered_legacy_ai() {
        let src = tmp("remembered-legacy-ai-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.ai").to_string_lossy()})).unwrap();
        let dest = tmp("remembered-legacy-ai-out");
        std::fs::write(dest.join("a-Artboard-1.ai"), b"keep").unwrap();
        let options = json!({"destination": "folder", "overrideSave": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.save", "params": {"aiVersion": "7"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.ai")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2-Artboard-1.ai", "a-2-Artboard-2.ai", "a-Artboard-1.ai"], "{r}");
    }

    /// Override Export writes an Export Assets step's files into a folder for each data set inside
    /// the destination folder, under the assets' names.
    #[test]
    fn batch_override_export_sends_asset_export_files_to_the_destination_folder() {
        let own = tmp("assets-own");
        let dest = tmp("assets-out");
        let mut s = with_data_sets(&["a", "b"]);
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "assets.export", "params": {"folder": own.to_string_lossy(), "formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a", "Untitled_b"], "{r}");
        for stem in ["Untitled_a", "Untitled_b"] {
            assert_eq!(file_names(&dest.join(stem)), ["Logo.svg"], "{r}");
        }
        assert!(file_names(&own).is_empty(), "{r}");
    }

    /// A new document with an empty data set for each of `names` and an extruded rectangle collected
    /// as the 3D asset `Box` and as the picture asset `Logo`.
    fn with_3d_asset(names: &[&str]) -> Session {
        let mut s = with_data_sets(names);
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "threeD.extrude", "params": {"depth": 20.0}})).unwrap();
        s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
        s.execute("layer.setProps", &json!({"id": id, "name": "Box"})).unwrap();
        s.execute("assets.add3D", &json!({"ids": [id], "format": "obj"})).unwrap();
        s
    }

    /// Override Export writes an Export 3D Assets step's mesh files into a folder for each data set
    /// inside the destination folder, the one the pass's Export Assets step writes its pictures
    /// into. With Override Export off, the files go to the step's folder and the batch warns that
    /// every data set writes them there.
    #[test]
    fn batch_override_export_sends_3d_asset_files_to_the_destination_folder() {
        for redirected in [true, false] {
            let own = vectorcraft_testkit::TempDir::new("batch-assets-3d-own");
            let dest = vectorcraft_testkit::TempDir::new("batch-assets-3d-out");
            let mut s = with_3d_asset(&["a", "b"]);
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets",
                        "destinationFolder": dest.to_string_lossy(),
                        "overrideExport": redirected,
                        "commands": [
                            {"command": "assets.export3D", "params": {"folder": own.to_string_lossy()}},
                            {"command": "assets.export", "params": {"folder": own.to_string_lossy(), "formats": [{"format": "svg"}]}}
                        ]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{r}");
            let files = ["Box.mtl", "Box.obj", "Logo.svg"];
            if redirected {
                assert_eq!(file_names(&dest), ["Untitled_a", "Untitled_b"], "{r}");
                for stem in ["Untitled_a", "Untitled_b"] {
                    assert_eq!(file_names(&dest.join(stem)), files, "{r}");
                }
                assert!(file_names(&own).is_empty(), "{r}");
                assert!(r.get("warning").is_none(), "{r}");
            } else {
                assert_eq!(file_names(&own), files, "{r}");
                assert!(file_names(&dest).is_empty(), "{r}");
                assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
            }
        }
    }

    /// Over a folder of files, an Export 3D Assets step without a `folder` of its own writes into a
    /// folder for each source file, and one that is already in the destination folder keeps its
    /// contents: the source file's folder is numbered.
    #[test]
    fn batch_override_export_gives_each_source_file_a_folder_of_3d_assets() {
        let src = vectorcraft_testkit::TempDir::new("batch-assets-3d-src");
        for name in ["a.vectorcraft", "b.vectorcraft"] {
            with_3d_asset(&[]).execute("document.save", &json!({"path": src.join(name).to_string_lossy()})).unwrap();
        }
        let dest = vectorcraft_testkit::TempDir::new("batch-assets-3d-src-out");
        std::fs::create_dir(dest.join("a")).unwrap();
        std::fs::write(dest.join("a").join("Box.obj"), b"keep").unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "assets.export3D", "params": {}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2", "b"], "{r}");
        assert_eq!(std::fs::read(dest.join("a").join("Box.obj")).unwrap(), b"keep", "{r}");
        for folder in ["a-2", "b"] {
            assert_eq!(file_names(&dest.join(folder)), ["Box.mtl", "Box.obj"], "{r}");
        }
    }

    /// Two Export 3D Assets steps with folders of their own share the data set's folder, and the
    /// later one writes over the files of the earlier one instead of numbering its own.
    #[test]
    fn batch_override_export_gives_two_3d_asset_steps_one_folder() {
        let first = vectorcraft_testkit::TempDir::new("batch-assets-3d-first");
        let second = vectorcraft_testkit::TempDir::new("batch-assets-3d-second");
        let dest = vectorcraft_testkit::TempDir::new("batch-assets-3d-shared");
        let r = with_3d_asset(&["a"])
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "assets.export3D", "params": {"folder": first.to_string_lossy()}},
                        {"command": "assets.export3D", "params": {"folder": second.to_string_lossy()}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a"], "{r}");
        assert_eq!(file_names(&dest.join("Untitled_a")), ["Box.mtl", "Box.obj"], "{r}");
    }

    /// Override Save names each file with the extension of the format the step names, also over
    /// data sets.
    #[test]
    fn batch_override_save_names_files_with_the_format_s_extension() {
        for (i, format) in [".svg", "SVG", ".PDF"].into_iter().enumerate() {
            let dest = tmp(&format!("ext-save-{i}"));
            let mut s = with_data_sets(&["a"]);
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets",
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "file.saveAs", "params": {"format": format}}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{format}: {r}");
            let want = format!("Untitled_a.{}", format.trim_start_matches('.').to_ascii_lowercase());
            assert_eq!(file_names(&dest), [want], "{format}: {r}");
        }
    }

    #[test]
    fn batch_datasets_applies_each_row() {
        let dest = tmp("sets");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "A"})).unwrap()["id"].as_u64().unwrap();
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
        s.execute("dataset.capture", &json!({})).unwrap();
        s.execute("text.setText", &json!({"ids": [id], "text": "B"})).unwrap();
        s.execute("dataset.capture", &json!({})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}],
                    "label": "Per set"
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 2, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        let written: Vec<_> = std::fs::read_dir(&dest).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(written.len(), 2, "{written:?}");
    }

    #[test]
    fn batch_data_sets_reserve_the_actual_numbered_export() {
        let dest = vectorcraft_testkit::TempDir::new("batch-data-set-numbered-export");
        let existing = dest.join("A-2-4.svg");
        std::fs::write(&existing, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
        for name in ["A", "A-3-3"] {
            s.execute("dataset.new", &json!({"name": name})).unwrap();
        }

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destination": "folder",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "overrideSave": true,
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "3"}},
                        {"command": "artboard.rename", "params": {"index": 1, "name": "4"}},
                        {"command": "document.export", "params": {"format": "svg", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "file.saveAs", "params": {"format": "svg", "useArtboards": false, "modified": null}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        let first_exports = result["processed"][0]["result"]["results"][2]["files"].as_array().unwrap();
        let second_save = &result["processed"][1]["result"]["results"][3]["path"];
        assert!(first_exports.contains(&json!((dest.join("A-3-3.svg")))), "{result}");
        assert!(!first_exports.contains(second_save), "the second data set overwrote the first export: {result}");
        assert_eq!(file_names(&dest).len(), 9, "expected eight distinct batch outputs and the existing file: {result}");
    }

    /// A Data Sets batch whose Save step has no path saves the document's own file. When that file is
    /// outside the client's read and write roots, each row's error keeps the write root and names the
    /// file by its file name, with Stop on Error on and off. A source folder the client gives stays
    /// whole in the error.
    #[test]
    fn dataset_batch_step_error_hides_document_path() {
        use crate::file_access::{AutomationRoots, confine};

        let base = tmp("roots-error");
        let (inside, outside) = (base.join("in"), base.join("kept-out"));
        for f in [&inside, &outside] {
            std::fs::create_dir_all(f).unwrap();
        }
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        let own = outside.join("doc.vectorcraft").to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": own})).unwrap();
        let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
        let root = crate::cmd::findfiles::plain(std::fs::canonicalize(&inside).unwrap()).display().to_string();
        let hidden = outside.to_string_lossy().into_owned();
        for (stop, rows) in [(true, 1), (false, 2)] {
            let p = json!({"source": "datasets", "stopOnError": stop, "commands": [{"command": "document.save", "params": {}}]});
            let r = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap();
            assert_eq!((r["failed"].as_u64(), r["processed"].as_array().map(Vec::len)), (Some(rows), Some(rows as usize)), "{r}");
            for row in r["processed"].as_array().unwrap() {
                let e = row["error"].as_str().unwrap_or_default();
                let want =
                    format!("action step 1 (`document.save`) failed: automation path rejected: outside the write root {root}: doc.vectorcraft");
                assert_eq!(e, want, "{r}");
            }
            assert!(!r.to_string().contains(&hidden), "{r}");
        }
        let p = json!({"source": "folder", "folder": hidden, "commands": [{"command": "object.unlockAll", "params": {}}]});
        let e = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap_err().to_string();
        assert!(e.contains(&hidden), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    /// The names of the files in `dir`, sorted.
    fn file_names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A new document with an empty data set for each of `names`.
    fn with_data_sets(names: &[&str]) -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        for name in names {
            s.execute("dataset.new", &json!({"name": name})).unwrap();
        }
        s
    }

    #[test]
    fn action_batch_replay_preserves_the_preferences_its_steps_used() {
        let mut s = with_data_sets(&["First"]);
        s.prefs.ease_arc_ends = true;
        let before = s.docs.clone();
        let active = s.active;
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "commands": [
                        {"command": "document.open", "params": {"path": "skipped.vectorcraft"}},
                        {"command": "shape.arc", "params": {"x1": 10, "y1": 10, "x2": 15, "y2": 70, "slope": 50}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0);
        let entry = s.journal.iter().rev().find(|(id, _)| id == "action.batch").expect("the batch is journaled").1.clone();
        let mut replay = Session::new();
        replay.docs = before;
        replay.active = active;
        replay.prefs.ease_arc_ends = false;
        let result = replay.replay("action.batch", &entry).unwrap();
        assert_eq!(result["failed"], 0);
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "replaying the recorded action keeps its arc geometry after preferences change");
    }

    #[test]
    fn action_batch_replay_keeps_each_data_sets_distinct_resolved_values() {
        let mut s = with_data_sets(&["First", "Second"]);
        s.prefs.ease_arc_ends = true;
        let before = s.docs.clone();
        let active = s.active;
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "commands": [
                        {"command": "shape.arc", "params": {"x1": 10, "y1": 10, "x2": 15, "y2": 70, "slope": 50}},
                        {"command": "prefs.set", "params": {"key": "easeArcEnds", "value": false}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["failed"], 0);
        let entry = s.journal.iter().rev().find(|(id, _)| id == "action.batch").unwrap().1.clone();
        let mut replay = Session::new();
        replay.docs = before;
        replay.active = active;
        replay.prefs.ease_arc_ends = false;
        let result = replay.replay("action.batch", &entry).unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["failed"], 0);
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "the first data set uses eased ends and the second uses plain ends");
    }

    #[test]
    fn capture_keys_keep_unique_names_and_number_repeats() {
        let names: Vec<String> = ["A", "B", "A", "A#2", "A"].iter().map(|n| n.to_string()).collect();
        assert_eq!(capture_keys(&names), ["A", "B", "A#2", "A##2", "A#3"]);
    }

    #[test]
    fn capture_keys_of_a_repeat_never_match_a_data_set_named_like_it_in_another_document() {
        let repeated: Vec<String> = ["Same", "Same"].iter().map(|n| n.to_string()).collect();
        let literal: Vec<String> = ["Same", "Same#2"].iter().map(|n| n.to_string()).collect();
        let (repeated, literal) = (capture_keys(&repeated), capture_keys(&literal));
        assert_ne!(repeated[1], literal[1], "the second `Same` pass and a data set named `Same#2` keep their own values");
    }

    #[test]
    fn action_batch_replay_keeps_each_pass_of_data_sets_with_one_name_apart() {
        let mut s = with_data_sets(&["Same", "Other"]);
        // `dataset.new` refuses a name in use, but a document read from a file can hold two.
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables.datasets[1].name = "Same".to_string();
        s.prefs.ease_arc_ends = true;
        let before = s.docs.clone();
        let active = s.active;
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "commands": [
                        {"command": "shape.arc", "params": {"x1": 10, "y1": 10, "x2": 15, "y2": 70, "slope": 50}},
                        {"command": "prefs.set", "params": {"key": "easeArcEnds", "value": false}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["failed"], 0);
        let entry = s.journal.iter().rev().find(|(id, _)| id == "action.batch").unwrap().1.clone();
        let keys: Vec<&String> = entry[RESOLVED_STEPS].as_object().map(|rows| rows.keys().collect()).unwrap_or_default();
        assert_eq!(keys, ["Same", "Same#2"], "each pass keeps its own values: {entry}");
        let mut replay = Session::new();
        replay.docs = before;
        replay.active = active;
        replay.prefs.ease_arc_ends = false;
        let result = replay.replay("action.batch", &entry).unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["failed"], 0);
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "the first pass uses eased ends and the second uses plain ends");
    }

    #[test]
    fn folder_batch_stops_when_graphic_captures_exceed_the_shared_limit() {
        let root = tmp("capture-limit");
        let src = root.join("sources");
        std::fs::create_dir(&src).unwrap();
        write_svg(&src, "a.svg", "red");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let shape = s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        s.execute("select.set", &json!({"ids": [shape["id"]]})).unwrap();
        let graphic = s.execute("library.add", &json!({"kind": "graphic"})).unwrap();
        let mut params = json!({
            "folder": src.to_string_lossy(), "destination": "folder", "destinationFolder": root.join("single").to_string_lossy(),
            "stopOnError": false,
            "commands": [{"command": "library.use", "params": {"kind": "graphic", "library": graphic["library"], "item": graphic["id"]}}]
        });
        let single = s.execute("action.batch", &params).unwrap();
        assert_eq!(single["failed"], 0);
        let (_, entry) = s.journal.last().unwrap();
        let captured = &entry[RESOLVED_STEPS];
        let rows = captured.as_object().unwrap();
        assert_eq!(rows.len(), 1);
        let (source, row) = rows.iter().next().unwrap();
        assert!(row["0"]["recorded"]["data"].as_str().is_some_and(|data| !data.is_empty()));
        let one_source = json_member_overhead(RESOLVED_STEPS.len()) + json_heap_bytes(captured);

        // All three sources use the same graphic and have equal-length path keys. Each capture
        // fits on its own. The second source's keys fit, but its graphic exceeds the budget.
        let limit = one_source + json_member_overhead(source.capacity()) + json_member_overhead("0".len()) + json_member_overhead("recorded".len());
        write_svg(&src, "b.svg", "green");
        write_svg(&src, "c.svg", "blue");
        let dest = root.join("limited");
        params["destinationFolder"] = json!(dest.to_string_lossy());
        let log = root.join("errors.txt");
        params["errorLogPath"] = json!(log.to_string_lossy());
        let before = s.journal.len();
        let saved_limit = CAPTURE_LIMIT.replace(limit);
        let result = s.execute("action.batch", &params);
        CAPTURE_LIMIT.set(saved_limit);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("replay capture exceeds") && err.contains("Source edits or files may already have changed"), "{err}");
        assert_eq!(file_names(&dest), ["a.svg"], "the first source fits and writes its destination");
        let path = s.doc().unwrap().links_from.as_deref().unwrap();
        assert!(std::path::Path::new(path).ends_with("b.svg"), "the third source must never run: {path}");
        assert!(s.journal.since(before).iter().all(|(id, _)| id != "action.batch"), "no incomplete outer replay is journaled");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("b.svg: ") && text.ends_with("\n2 processed, 1 failed\n"), "the log has the source that passed the limit: {text}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Adds a library graphic made from a new ellipse → a `library.use` step that places it, whose
    /// recorded data the batch keeps for replay.
    fn graphic_step(s: &mut Session) -> Value {
        let shape = s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        s.execute("select.set", &json!({"ids": [shape["id"]]})).unwrap();
        let graphic = s.execute("library.add", &json!({"kind": "graphic"})).unwrap();
        json!({"command": "library.use", "params": {"kind": "graphic", "library": graphic["library"], "item": graphic["id"]}})
    }

    fn last_batch_entry(s: &Session) -> Value {
        s.journal.iter().rev().find(|(id, _)| id == "action.batch").expect("the batch is journaled").1.clone()
    }

    #[test]
    fn a_source_stops_at_the_step_whose_capture_passes_the_limit() {
        let mut s = with_data_sets(&["First"]);
        let place = graphic_step(&mut s);
        let single = s.execute("action.batch", &json!({"source": "datasets", "commands": [place]})).unwrap();
        assert_eq!(single["failed"], 0);
        let step = json_heap_bytes(&last_batch_entry(&s)[RESOLVED_STEPS]["First"]["0"]);
        assert!(step > 0, "the step keeps the graphic's data");
        // The limit holds one step's values and half of another's.
        let limit = json_member_overhead(RESOLVED_STEPS.len()) + step + step / 2;
        s.prefs.ease_arc_ends = false;
        let commands = json!([place, place, {"command": "prefs.set", "params": {"key": "easeArcEnds", "value": true}}]);
        let saved_limit = CAPTURE_LIMIT.replace(limit);
        let result = s.execute("action.batch", &json!({"source": "datasets", "commands": commands, "stopOnError": false}));
        CAPTURE_LIMIT.set(saved_limit);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("action step 2 (`library.use`) failed:"), "{err}");
        assert!(err.contains("replay capture exceeds"), "{err}");
        assert!(!s.prefs.ease_arc_ends, "the step after the one that passed the limit never runs");
    }

    #[test]
    fn a_replay_that_adds_sources_counts_the_recorded_rows_too() {
        let mut s = with_data_sets(&["First"]);
        let place = graphic_step(&mut s);
        let single = s.execute("action.batch", &json!({"source": "datasets", "commands": [place]})).unwrap();
        assert_eq!(single["failed"], 0);
        let entry = last_batch_entry(&s);
        let recorded = json_member_overhead(RESOLVED_STEPS.len()) + json_heap_bytes(&entry[RESOLVED_STEPS]);
        s.execute("dataset.new", &json!({"name": "Second"})).unwrap();
        // The recorded rows fit, and so do the new data set's, but not both in one entry.
        let saved_limit = CAPTURE_LIMIT.replace(recorded + recorded / 2);
        let result = s.replay("action.batch", &entry);
        CAPTURE_LIMIT.set(saved_limit);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("replay capture exceeds"), "{err}");
    }

    #[test]
    fn action_batch_replay_does_not_freeze_rewritten_save_paths() {
        for (tag, path) in [("omitted", None), ("null", Some(Value::Null)), ("given", Some(json!("original.vectorcraft")))] {
            let first = tmp(&format!("journal-first-{tag}"));
            let second = tmp(&format!("journal-second-{tag}"));
            let mut params = json!({});
            if let Some(path) = path {
                params["path"] = path;
            }
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            let before = s.docs.clone();
            let active = s.active;
            let requested = json!({
                "source": "datasets", "destinationFolder": first.to_string_lossy(), "datasetFileNaming": "dataSetName",
                "commands": [{"command": "document.save", "params": params}]
            });
            let result = s.execute("action.batch", &requested).unwrap();
            assert_eq!(result["failed"], 0);
            assert_eq!(file_names(&first), ["Alpha.vectorcraft", "Beta.vectorcraft"]);
            let mut entry = s.journal.iter().rev().find(|(id, _)| id == "action.batch").unwrap().1.clone();
            assert_eq!(entry["commands"], requested["commands"], "original paths, null and omission survive unchanged");
            let action = s.journal_for_action(0);
            let recorded = &action.iter().rev().find(|(id, _)| id == "action.batch").unwrap().1;
            assert!(recorded.get("resolvedBatchSteps").is_none(), "reusable actions leave out per-source replay metadata");
            entry["destinationFolder"] = json!(second.to_string_lossy());
            let mut replay = Session::new();
            replay.docs = before;
            replay.active = active;
            let result = replay.replay("action.batch", &entry).unwrap();
            assert_eq!(result["failed"], 0);
            assert_eq!(file_names(&second), ["Alpha.vectorcraft", "Beta.vectorcraft"], "replay uses its current destination");
            let _ = std::fs::remove_dir_all(first);
            let _ = std::fs::remove_dir_all(second);
        }
    }

    fn named_batch(s: &mut Session, dest: &std::path::Path, naming: Option<&str>) -> Value {
        let mut p = json!({
            "source": "datasets", "destination": "folder", "destinationFolder": dest.to_string_lossy(),
            "commands": [{"command": "object.unlockAll", "params": {}}]
        });
        if let Some(naming) = naming {
            p["datasetFileNaming"] = json!(naming);
        }
        s.execute("action.batch", &p).unwrap()
    }

    #[test]
    fn batch_data_set_naming_choices_and_omitted_default() {
        for (i, (naming, want)) in [
            (Some("fileNumber"), ["source001.vectorcraft", "source002.vectorcraft"]),
            (Some("fileDataSetName"), ["source_Alpha.vectorcraft", "source_Beta.vectorcraft"]),
            (Some("dataSetName"), ["Alpha.vectorcraft", "Beta.vectorcraft"]),
            (None, ["source_Alpha.vectorcraft", "source_Beta.vectorcraft"]),
        ]
        .into_iter()
        .enumerate()
        {
            let dest = tmp(&format!("choice-{i}"));
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            let saved = tmp(&format!("saved-{i}")).join("source.vectorcraft");
            s.execute("document.save", &json!({"path": saved.to_string_lossy()})).unwrap();
            let r = named_batch(&mut s, &dest, naming);
            assert_eq!(r["failed"], 0, "{r}");
            assert_eq!(file_names(&dest), want, "{naming:?}: {r}");
        }
    }

    #[test]
    fn batch_file_number_uses_three_digits_through_500() {
        let names: Vec<String> = (1..=500).map(|n| format!("Set {n}")).collect();
        let run = Run {
            label: "Test",
            steps: &[],
            stop_on_error: true,
            override_save: true,
            override_export: true,
            destination: "none",
            dest_folder: None,
            dataset_file_naming: "fileDataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let stems = dataset_stems(&names, "source", "fileNumber", &run, &vectorcraft_doc::Document::new(100.0, 80.0), &Default::default()).unwrap();
        for n in [1, 2, 10, 100, 500] {
            assert_eq!(stems[n - 1], format!("source{n:03}"));
        }
    }

    #[test]
    fn batch_unsaved_data_set_names_and_empty_fallback() {
        let dest = tmp("unsaved-number");
        let mut s = with_data_sets(&["Alpha"]);
        assert_eq!(named_batch(&mut s, &dest, Some("fileNumber"))["failed"], 0);
        assert_eq!(file_names(&dest), ["Untitled001.vectorcraft"]);
        let dest = tmp("unsaved-name");
        assert_eq!(named_batch(&mut s, &dest, Some("fileDataSetName"))["failed"], 0);
        assert_eq!(file_names(&dest), ["Untitled_Alpha.vectorcraft"]);
        let run = Run {
            label: "Test",
            steps: &[],
            stop_on_error: true,
            override_save: true,
            override_export: true,
            destination: "none",
            dest_folder: None,
            dataset_file_naming: "fileDataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let st = s.doc().unwrap();
        assert_eq!(dataset_stems(&[String::new()], "Untitled", "dataSetName", &run, &st.doc, &st.save_options).unwrap(), ["Untitled001"]);
        assert_eq!(dataset_stems(&["   ".to_string()], "Untitled", "dataSetName", &run, &st.doc, &st.save_options).unwrap(), ["Untitled001"]);
    }

    #[test]
    fn batch_data_set_name_collisions_and_existing_files() {
        let clear = tmp("choice-collision-clear");
        let mut s = with_data_sets(&["a:b", "a-b"]);
        let r = named_batch(&mut s, &clear, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&clear), ["a-b-2.vectorcraft", "a-b.vectorcraft"]);
        let dest = tmp("choice-collision");
        std::fs::write(dest.join("a-b.vectorcraft"), b"keep").unwrap();
        let mut s = with_data_sets(&["a:b", "a-b"]);
        let r = named_batch(&mut s, &dest, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-b.vectorcraft")).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["a-b-2.vectorcraft", "a-b-3.vectorcraft", "a-b.vectorcraft"]);
    }

    #[test]
    fn batch_data_set_name_avoids_windows_device_files() {
        let dest = tmp("choice-device");
        let mut s = with_data_sets(&["CON"]);
        let r = named_batch(&mut s, &dest, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["CON-.vectorcraft"]);
    }

    #[test]
    fn batch_override_export_keeps_existing_output() {
        let dest = tmp("choice-existing-export");
        std::fs::write(dest.join("Alpha.svg"), b"keep").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("Alpha.svg")).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-2.svg", "Alpha.svg"]);
    }

    #[test]
    fn batch_artboard_export_keeps_existing_output() {
        let dest = tmp("choice-existing-artboard-export");
        let existing = dest.join("Alpha-Artboard-1.png");
        std::fs::write(&existing, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "png", "useArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-2-Artboard-1.png", "Alpha-2-Artboard-2.png", "Alpha-Artboard-1.png"]);
    }

    #[test]
    fn batch_remembered_separate_artboards_keeps_existing_output() {
        let source = tmp("choice-remembered-separate-source");
        let dest = tmp("choice-remembered-separate-dest");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("document.save", &json!({"path": source.join("source.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        assert!(source.join("source-Artboard-1.vectorcraft").exists());
        let existing = dest.join("Alpha-Artboard-1.vectorcraft");
        std::fs::write(&existing, b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save"}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(
            file_names(&dest),
            ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2-Artboard-2.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft",]
        );
    }

    #[test]
    fn batch_single_artboard_save_keeps_existing_artboard_file() {
        let source = tmp("choice-single-artboard-source");
        let dest = tmp("choice-single-artboard-dest");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 1})).unwrap();
        s.execute(
            "document.save",
            &json!({
                "path": source.join("source.vectorcraft").to_string_lossy(),
                "separateArtboards": true
            }),
        )
        .unwrap();
        assert!(source.join("source-Artboard-1.vectorcraft").exists());

        let existing = dest.join("Alpha-Artboard-1.vectorcraft");
        std::fs::write(&existing, b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft"]);
    }

    #[test]
    fn batch_pdf_export_ignores_artboard_named_file() {
        let dest = tmp("choice-pdf-artboard-name");
        let existing = dest.join("Alpha-Artboard-1.pdf");
        std::fs::write(&existing, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "pdf"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-Artboard-1.pdf", "Alpha.pdf"]);
    }

    #[test]
    fn batch_separate_artboards_ignores_unrelated_extension() {
        let dest = tmp("choice-separate-unrelated-extension");
        let unrelated = dest.join("Alpha-photo.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-Artboard-1.vectorcraft", "Alpha-Artboard-2.vectorcraft", "Alpha-photo.png", "Alpha.vectorcraft"]);
    }

    #[test]
    fn batch_separate_artboards_reserves_prior_output_names() {
        let dest = tmp("choice-separate-reserved");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha-Artboard-1"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("Alpha-Artboard-1.vectorcraft").exists());
        assert!(dest.join("Alpha-Artboard-1-2.vectorcraft").exists());
    }

    #[test]
    fn batch_redirected_save_does_not_replace_an_earlier_redirected_export() {
        let dest = tmp("save-over-export");
        let mut s = with_data_sets(&["Alpha"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.export", "params": {"format": "pdf"}},
                        {"command": "file.saveAs", "params": {"format": "pdf"}}
                    ]
                }),
            )
            .unwrap();
        // The export numbers its name past the save's, so the save writes its own file.
        assert_eq!(r["failed"], 0, "{r}");
        let results = &r["processed"][0]["result"]["results"];
        assert!(results[0]["path"].as_str().is_some_and(|p| p.ends_with("Alpha-2.pdf")), "{r}");
        assert!(results[1]["path"].as_str().is_some_and(|p| p.ends_with("Alpha.pdf")), "{r}");
        assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf"]);
    }

    #[test]
    fn batch_redirected_save_checks_artboard_files_named_after_a_rename() {
        let dest = tmp("save-after-rename");
        let mut s = with_data_sets(&["Alpha", "Alpha-Notes"]);
        // The stems are planned with the artboard named `Artboard 1`, so `Alpha-Notes` keeps its name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                        {"command": "file.saveAs", "params": {"separateArtboards": true}}
                    ]
                }),
            )
            .unwrap();
        // As the `Alpha-Notes` pass runs, its save is numbered past the files the `Alpha` pass wrote.
        assert_eq!(r["failed"], 0, "{r}");
        let files = r["processed"][1]["result"]["results"][1]["files"].as_array().cloned().unwrap_or_default();
        let files: Vec<_> = files.iter().filter_map(Value::as_str).filter_map(|p| std::path::Path::new(p).file_name()?.to_str()).collect();
        assert_eq!(files, ["Alpha-Notes-2.vectorcraft", "Alpha-Notes-2-Notes.vectorcraft"], "{r}");
        assert_eq!(
            file_names(&dest),
            ["Alpha-Notes-2-Notes.vectorcraft", "Alpha-Notes-2.vectorcraft", "Alpha-Notes.vectorcraft", "Alpha.vectorcraft"]
        );
        let mut opened = Session::new();
        opened.execute("document.open", &json!({"path": dest.join("Alpha-Notes.vectorcraft").to_string_lossy()})).unwrap();
        assert_eq!(opened.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn batch_redirected_save_checks_an_export_another_step_wrote_again() {
        let dest = tmp("save-after-copy-over-export");
        let mut s = with_data_sets(&["Alpha"]);
        // The export numbers its name past the save's to `Alpha-2.ai`; the rename then gives the
        // save's artboard file that name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.export", "params": {"format": "ai"}},
                        {"command": "file.saveCopy", "params": {"path": dest.join("Alpha-2.ai").to_string_lossy()}},
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "file.saveAs", "params": {"format": "ai", "separateArtboards": true}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("action step 4 (`file.saveAs`) failed: the save would replace Alpha-2.ai"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-2.ai"]);
    }

    #[test]
    fn batch_redirected_save_checks_a_file_the_destination_save_wrote_again() {
        let dest = tmp("save-after-destination-save");
        let mut s = with_data_sets(&["Alpha-Notes", "Alpha"]);
        // The first pass writes `Alpha-Notes.vectorcraft` with its Save As step and again as its
        // destination file; the second pass's Save As names its artboard file the same. Each pass
        // starts with the artboard named `Artboard 1`, so `Alpha` keeps its stem.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                        {"command": "file.saveAs", "params": {"separateArtboards": true}},
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Artboard 1"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha-Notes.vectorcraft"), "{error}");
        assert!(!dest.join("Alpha.vectorcraft").exists());
    }

    #[test]
    fn batch_redirected_save_checks_files_that_steps_wrote_at_their_own_paths() {
        let steps = [
            (false, json!({"command": "document.export", "params": {"format": "pdf"}})),
            (true, json!({"command": "document.exportPdf", "params": {}})),
            (true, json!({"command": "file.saveCopy", "params": {"format": "pdf"}})),
        ];
        for (n, (override_export, mut step)) in steps.into_iter().enumerate() {
            let dest = tmp(&format!("save-over-own-path-{n}"));
            let own = dest.join("Alpha.pdf");
            step["params"]["path"] = json!(own.to_string_lossy());
            let batch = |commands: Value| {
                with_data_sets(&["Alpha"])
                    .execute(
                        "action.batch",
                        &json!({
                            "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                            "destinationFolder": dest.to_string_lossy(), "overrideExport": override_export, "commands": commands
                        }),
                    )
                    .unwrap()
            };
            let r = batch(json!([step, {"command": "file.saveAs", "params": {"format": "pdf"}}]));
            assert_eq!(r["failed"], 1, "{r}");
            let error = r["processed"][0]["error"].as_str().unwrap_or_default();
            assert!(error.contains("action step 2 (`file.saveAs`) failed: the save would replace Alpha.pdf"), "{error}");
            assert_eq!(file_names(&dest), ["Alpha.pdf"]);
        }
    }

    /// Plays `commands` on the data set `Alpha` with the Folder destination → the batch's reply.
    fn alpha_into(dest: &std::path::Path, override_save: bool, commands: Value) -> Value {
        with_data_sets(&["Alpha"])
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "overrideSave": override_save, "commands": commands
                }),
            )
            .unwrap()
    }

    /// The number of objects on the first layer of the document in the file at `path`.
    fn saved_objects(path: &std::path::Path) -> usize {
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
        s.doc().unwrap().doc.layers[0].children().map_or(0, |children| children.len())
    }

    #[test]
    fn batch_folder_save_keeps_a_copy_a_step_saved_at_its_own_path() {
        let dest = tmp("folder-save-over-copy");
        let own = dest.join("Alpha.vectorcraft");
        let r = alpha_into(
            &dest,
            true,
            json!([
                {"command": "file.saveCopy", "params": {"path": own.to_string_lossy()}},
                {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}
            ]),
        );
        assert_eq!(saved_objects(&own), 0, "the copy saved before the rectangle is kept: {r}");
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha.vectorcraft, which an earlier step of this batch wrote"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha.vectorcraft"]);
    }

    /// The Folder destination exports a source in a format that Save does not write; the export keeps a
    /// file that a step wrote too.
    #[test]
    fn batch_folder_export_keeps_a_file_a_step_wrote_at_its_own_path() {
        let (src, dest) = (tmp("folder-export-over-step-src"), tmp("folder-export-over-step"));
        let export = |path: &std::path::Path, scale: f64| json!({"path": path.to_string_lossy(), "format": "png", "scale": scale});
        with_data_sets(&[]).execute("document.export", &export(&src.join("a.png"), 1.0)).unwrap();
        let options = json!({"destination": "folder", "overrideExport": false, "stopOnError": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.export", "params": export(&dest.join("a.png"), 2.0)}]));
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace a.png, which an earlier step of this batch wrote"), "{error}");
        assert_eq!(file_names(&dest), ["a.png"]);
    }

    /// The Folder destination writes the document again to the file that a save step of the same pass
    /// saved it to, with the changes made since.
    #[test]
    fn batch_folder_save_writes_again_the_file_a_save_step_saved_the_document_to() {
        for override_save in [true, false] {
            let dest = tmp(&format!("folder-save-after-save-{override_save}"));
            let own = dest.join("Alpha.vectorcraft");
            let r = alpha_into(
                &dest,
                override_save,
                json!([
                    {"command": "file.saveAs", "params": {"path": own.to_string_lossy()}},
                    {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}
                ]),
            );
            assert_eq!(r["failed"], 0, "{r}");
            assert_eq!(saved_objects(&own), 1, "{r}");
            assert_eq!(file_names(&dest), ["Alpha.vectorcraft"]);
        }
    }

    /// A save step on another document, which the action opened, wrote the file that the destination
    /// save, or a later save step on the data set's document, would write.
    #[test]
    fn batch_saves_keep_a_file_a_step_saved_another_document_to() {
        for (n, last) in [None, Some(json!({"command": "file.saveAs", "params": {}}))].into_iter().enumerate() {
            let dest = tmp(&format!("save-over-another-document-{n}"));
            let own = dest.join("Alpha.vectorcraft");
            let mut commands = vec![
                json!({"command": "file.new", "params": {"width": 20, "height": 20}}),
                json!({"command": "shape.rectangle", "params": {"x": 2, "y": 2, "width": 5, "height": 5}}),
                json!({"command": "document.save", "params": {"path": own.to_string_lossy()}}),
                json!({"command": "document.activate", "params": {"index": 0}}),
            ];
            commands.extend(last);
            let r = alpha_into(&dest, true, json!(commands));
            assert_eq!(saved_objects(&own), 1, "the other document's file is kept: {r}");
            assert_eq!(r["failed"], 1, "{r}");
            let error = r["processed"][0]["error"].as_str().unwrap_or_default();
            assert!(error.contains("the save would replace Alpha.vectorcraft, which an earlier step of this batch wrote"), "{error}");
        }
    }

    /// Two source files link the same image in a folder that the batch may write but not read:
    /// the later source's save writes the same image again.
    #[test]
    fn batch_saves_link_one_image_in_a_folder_the_batch_may_only_write() {
        use vectorcraft_testkit::TempDir;

        let src = TempDir::new("write-only-linked-src");
        let mut s = super::super::tests_svg::image_session();
        for name in ["a.svg", "b.svg"] {
            s.execute("file.saveCopy", &json!({"path": src.join(name).to_string_lossy(), "format": "svg", "images": "embed"})).unwrap();
        }
        let probe = TempDir::new("write-only-linked-probe");
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": src.join("a.svg").to_string_lossy()})).unwrap();
        let r = s.execute("document.export", &json!({"path": probe.join("a.svg").to_string_lossy(), "images": "link"})).unwrap();
        let image = std::path::PathBuf::from(r["linked"][0].as_str().unwrap());
        let name = image.file_name().unwrap();
        let steps = TempDir::new("write-only-linked-steps");
        let step = steps.join("step.svg");
        let step = step.to_string_lossy();
        for (tag, options, params) in [
            ("step", json!({"stopOnError": false}), json!({"format": "svg", "images": "link"})),
            // The step's options are the ones the Folder destination's save uses.
            (
                "folder",
                json!({"destination": "folder", "overrideSave": false, "stopOnError": false}),
                json!({"path": step, "format": "svg", "images": "link"}),
            ),
        ] {
            let dest = TempDir::new(&format!("write-only-linked-{tag}"));
            let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[dest.as_path(), steps.as_path()]).unwrap();
            let commands = json!([{"command": "file.saveAs", "params": params}]);
            let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, options, commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            let mut expected = vec!["a.svg".to_string(), "b.svg".to_string(), name.to_string_lossy().into_owned()];
            expected.sort();
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), std::fs::read(&image).unwrap(), "{tag}: {r}");
        }
    }

    /// The Folder destination exports DXF sources with their images beside them: two drawings with
    /// the same images are both written to a folder that the batch may write but not read.
    #[test]
    fn batch_exports_dxf_sources_with_one_image_into_a_folder_the_batch_may_only_write() {
        use vectorcraft_testkit::TempDir;

        let linked = super::super::tests_dxfimport::Linked::new("batch-write-only");
        let plan = std::path::PathBuf::from(linked.drawing());
        let src = plan.parent().unwrap();
        std::fs::copy(&plan, src.join("second.dxf")).unwrap();
        let probe = TempDir::new("write-only-dxf-probe");
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": plan.to_string_lossy()})).unwrap();
        let r = s.execute("document.export", &json!({"path": probe.join("plan.dxf").to_string_lossy(), "format": "dxf"})).unwrap();
        let images: Vec<_> = r["linked"].as_array().unwrap().iter().map(|p| std::path::PathBuf::from(p.as_str().unwrap())).collect();
        assert!(!images.is_empty(), "{r}");

        let dest = TempDir::new("write-only-dxf");
        let roots = crate::file_access::AutomationRoots::new(&[src], &[dest.as_path()]).unwrap();
        let options = json!({"destination": "folder", "stopOnError": false});
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(src, &dest, options, json!([{"command": "object.unlockAll"}])));
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
        let mut expected = file_names(&probe);
        expected.push("second.dxf".into());
        expected.sort();
        assert_eq!(file_names(&dest), expected, "{r}");
        for image in &images {
            assert_eq!(std::fs::read(dest.join(image.file_name().unwrap())).unwrap(), std::fs::read(image).unwrap(), "{r}");
        }
    }

    /// The Folder destination's files count as written: when an artboard renamed by a step gives a
    /// later file's artboard file the name of an earlier file's save, the later save fails.
    #[test]
    fn batch_folder_save_keeps_the_file_it_wrote_for_an_earlier_source() {
        let (src, dest) = (tmp("folder-save-over-earlier-src"), tmp("folder-save-over-earlier"));
        for name in ["Alpha-Notes", "Alpha"] {
            let path = src.join(format!("{name}.vectorcraft"));
            with_data_sets(&[]).execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
        }
        let copies = tmp("folder-save-over-earlier-steps");
        let r = batch_into(
            &src,
            &dest,
            json!({"destination": "folder", "overrideSave": false, "stopOnError": false}),
            json!([
                {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                {"command": "document.save", "params": {"path": copies.join("step.vectorcraft").to_string_lossy(), "separateArtboards": true}}
            ]),
        );
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha-Notes.vectorcraft"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-Notes.vectorcraft", "Alpha-Notes.vectorcraft"], "{r}");
    }

    /// A data set whose name gives the file of an earlier data set's destination save, as an artboard
    /// has been renamed since the names were picked, takes the next suffix.
    #[test]
    fn batch_data_set_named_like_an_earlier_folder_save_takes_the_next_name() {
        let (own, dest) = (tmp("folder-save-earlier-set-own"), tmp("folder-save-earlier-set"));
        let mut s = with_data_sets(&["Alpha-Notes", "Alpha"]);
        s.execute("document.save", &json!({"path": own.join("doc.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&dest),
            ["Alpha-2-Notes.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Notes-Notes.vectorcraft", "Alpha-Notes.vectorcraft"],
            "{r}"
        );
    }

    // test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
    #[cfg(windows)]
    #[test]
    fn a_hard_link_is_one_file_while_another_handle_denies_reading_it() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = tmp("same-file-unshared");
        let (a, b, other) = (dir.join("a.svg"), dir.join("b.pdf"), dir.join("other.svg"));
        std::fs::write(&a, b"one").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::write(&other, b"one").unwrap();
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&a).unwrap();
        assert!(std::fs::File::open(&b).is_err(), "the file cannot be opened for reading");
        assert!(same_file(&a, &b));
        assert!(!same_file(&a, &other));
    }

    #[cfg(unix)]
    #[test]
    fn batch_redirected_save_checks_an_export_that_wrote_its_earlier_file_under_another_name() {
        use std::os::unix::fs::PermissionsExt as _;
        /// Gives a folder mode 0o755 again when dropped, also when an assertion fails, so the test
        /// folder can be removed.
        struct Unlock(std::path::PathBuf);
        impl Drop for Unlock {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }
        let dest = tmp("save-after-linked-export");
        let other = tmp("save-after-linked-export-other");
        let own = other.join("a.pdf");
        write_svg(&dest, "a.svg", "red");
        // The source file, which the batch may save over in its folder, has a second name in another
        // folder. Neither folder takes a new file, so each step writes into the one file.
        std::fs::hard_link(dest.join("a.svg"), &own).unwrap();
        let _unlock = [Unlock(dest.clone()), Unlock(other.clone())];
        for folder in [&dest, &other] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        if std::fs::write(dest.join("probe"), b"").is_ok() {
            return; // An account that may write anyway (root) replaces each name with its own file.
        }
        let mut s = with_data_sets(&[]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": dest.to_string_lossy(), "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(), "overrideExport": false,
                    "commands": [
                        {"command": "file.saveAs", "params": {"format": "svg"}},
                        {"command": "document.export", "params": {"format": "pdf", "path": own.to_string_lossy()}},
                        {"command": "file.saveAs", "params": {"format": "svg"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("action step 3 (`file.saveAs`) failed: the save would replace a.svg"), "{error}");
        assert!(std::fs::read(&own).unwrap().starts_with(b"%PDF"), "the export is kept");
    }

    /// Whether the folder `dir` opens a name in another case as the same file.
    fn folder_ignores_case(dir: &std::path::Path) -> bool {
        let probe = dir.join("case-probe");
        std::fs::write(&probe, b"").unwrap();
        let ignores = dir.join("CASE-PROBE").exists();
        std::fs::remove_file(probe).unwrap();
        ignores
    }

    /// Plays a Save As of each artboard with the artboard renamed to `notes` for the save on the data
    /// sets `Alpha-Notes` and `alpha`: the first pass writes `Alpha-Notes.vectorcraft`, and the second
    /// saves its artboard file as `alpha-notes.vectorcraft`. The artboard gets its name back after the
    /// save, so the second pass is named before the batch can tell that the two names meet.
    fn save_over_a_name_in_another_case(dest: &std::path::Path) -> Value {
        let mut s = with_data_sets(&["Alpha-Notes", "alpha"]);
        s.execute(
            "action.batch",
            &json!({
                "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                "destinationFolder": dest.to_string_lossy(),
                "commands": [
                    {"command": "artboard.rename", "params": {"index": 0, "name": "notes"}},
                    {"command": "file.saveAs", "params": {"separateArtboards": true}},
                    {"command": "artboard.rename", "params": {"index": 0, "name": "Artboard 1"}}
                ]
            }),
        )
        .unwrap()
    }

    #[test]
    fn batch_redirected_save_checks_a_name_in_another_case_in_a_folder_that_ignores_case() {
        let dest = tmp("save-case-ignored");
        if !folder_ignores_case(&dest) {
            return; // The folder tells names in another case apart; the next test covers it.
        }
        let r = save_over_a_name_in_another_case(&dest);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace alpha-notes.vectorcraft"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-notes.vectorcraft", "Alpha-Notes.vectorcraft"]);
    }

    #[test]
    fn batch_redirected_save_keeps_a_name_in_another_case_in_a_folder_that_tells_case_apart() {
        let dest = tmp("save-case-kept");
        if folder_ignores_case(&dest) {
            return; // The folder opens names in another case as one file; the test before covers it.
        }
        let r = save_over_a_name_in_another_case(&dest);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-notes.vectorcraft", "Alpha-Notes.vectorcraft", "alpha-notes.vectorcraft", "alpha.vectorcraft"]);
    }

    #[test]
    fn batch_does_not_probe_a_denied_destination() {
        let allowed = tmp("probe-allowed");
        let denied = tmp("probe-denied");
        std::fs::write(denied.join("Alpha.svg"), b"private").unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[allowed.as_path()], &[allowed.as_path()]).unwrap().unwrap();
        let steps = [json!({"command": "document.export", "params": {"format": "svg"}})];
        let folder = denied.to_string_lossy().into_owned();
        let run = Run {
            label: "Test",
            steps: &steps,
            stop_on_error: true,
            override_save: true,
            override_export: true,
            destination: "none",
            dest_folder: Some(&folder),
            dataset_file_naming: "fileDataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        crate::file_access::confine(Some(&roots), || {
            assert_eq!(
                dataset_stems(&["Alpha".into()], "source", "dataSetName", &run, &vectorcraft_doc::Document::new(100.0, 80.0), &Default::default())
                    .unwrap(),
                ["Alpha"]
            );
            let mut s = with_data_sets(&["Alpha"]);
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets", "datasetFileNaming": "dataSetName", "destination": "none",
                        "destinationFolder": folder, "overrideExport": true,
                        "commands": steps,
                    }),
                )
                .unwrap();
            assert!(!result.to_string().contains("Alpha-2"), "{result}");
        });
    }

    #[test]
    fn batch_does_not_probe_unknown_format_paths() {
        let root = tmp("probe-format");
        let folder = root.join("out");
        let doc = vectorcraft_doc::Document::new(100.0, 80.0);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("outside"), b"private").unwrap();
        for format in ["../outside", "x/../../outside", "..\\..\\outside"] {
            let steps = [json!({"command": "document.export", "params": {"format": format}})];
            let folder = folder.to_string_lossy().into_owned();
            let run = Run {
                label: "Test",
                steps: &steps,
                stop_on_error: true,
                override_save: true,
                override_export: true,
                destination: "none",
                dest_folder: Some(&folder),
                dataset_file_naming: "fileDataSetName",
                resolved: None,
                captured: &std::cell::RefCell::new(Capture::default()),
                written: &Default::default(),
                written_files: &Default::default(),
            };
            assert_eq!(
                dataset_stems(&["Alpha".into()], "source", "dataSetName", &run, &doc, &Default::default())
                    .unwrap_or_else(|e| panic!("{format}: {e}")),
                ["Alpha"],
                "{format}"
            );
            assert_eq!(planned_steps(&run, &doc, "Alpha", "vectorcraft"), steps, "{format}");
        }
    }

    #[test]
    fn batch_rewrites_and_reserves_recorded_font_export_paths() {
        let dest = tmp("recorded-font-exports");
        let folder = dest.to_string_lossy();
        let doc = vectorcraft_doc::Document::new(100., 80.);
        for (id, format, ext) in [(crate::font_specimen::COMMAND, None, "pdf"), ("document.exportFontFeatures", None, "fea")]
            .into_iter()
            .chain(["ttf", "otf", "woff", "woff2", "svg", "ufoz", "png"].map(|ext| ("document.exportFont", Some(ext), ext)))
            .chain(["ttc", "otc"].map(|ext| ("document.exportFontCollection", Some(ext), ext)))
        {
            let recorded = format!("original/Recorded.{ext}");
            let mut params = json!({"path": recorded, "family": "Proof"});
            if let Some(format) = format {
                params["format"] = json!(format);
            }
            let steps = [json!({"command": id, "params": params})];
            let run = Run {
                label: "Test",
                steps: &steps,
                stop_on_error: true,
                override_save: false,
                override_export: true,
                destination: "none",
                dest_folder: Some(&folder),
                dataset_file_naming: "dataSetName",
                resolved: None,
                captured: &std::cell::RefCell::new(Capture::default()),
                written: &Default::default(),
                written_files: &Default::default(),
            };
            let expected = dest.join(format!("Alpha.{ext}"));
            let mut redirected = steps.clone();
            redirected[0]["params"]["path"] = json!(expected.to_string_lossy());
            assert_eq!(planned_steps(&run, &doc, "Alpha", "vectorcraft"), redirected, "{id} {ext}");
            assert_eq!(planned_steps(&Run { override_export: false, ..run }, &doc, "Alpha", "vectorcraft"), steps);
            let outputs = dataset_output_extensions(&run, &doc, &Default::default(), "vectorcraft");
            assert_eq!(output_names(Some(&folder), "Alpha", &outputs, &doc), [format!("alpha.{ext}")], "{id} {ext}");
            std::fs::write(&expected, b"keep").unwrap();
            let stems = dataset_stems(&["Alpha".into()], "source", "dataSetName", &run, &doc, &Default::default());
            assert_eq!(stems.unwrap(), ["Alpha-2"], "{id} {ext}");
        }
    }

    #[test]
    fn batch_numbers_redirected_steps_with_the_same_extension() {
        use std::path::Path;

        let doc = vectorcraft_doc::Document::new(100., 80.);
        for (steps, names) in [
            (
                vec![
                    json!({"command": "document.export", "params": {"format": "png"}}),
                    json!({"command": "document.export", "params": {"format": "PNG"}}),
                    json!({"command": "document.export", "params": {"format": "png"}}),
                ],
                vec!["Alpha.png", "Alpha-2.png", "Alpha-3.png"],
            ),
            (
                vec![
                    json!({"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sizes": [12]}}),
                    json!({"command": "document.export", "params": {"format": "pdf"}}),
                ],
                vec!["Alpha.pdf", "Alpha-2.pdf"],
            ),
            (
                vec![
                    json!({"command": "document.save", "params": {"format": "svg"}}),
                    json!({"command": "file.saveAs", "params": {"format": "svg"}}),
                    json!({"command": "document.export", "params": {"format": "svg"}}),
                ],
                vec!["Alpha.svg", "Alpha.svg", "Alpha-2.svg"],
            ),
        ] {
            let run = Run {
                label: "Test",
                steps: &steps,
                stop_on_error: true,
                override_save: true,
                override_export: true,
                destination: "none",
                dest_folder: Some("out"),
                dataset_file_naming: "dataSetName",
                resolved: None,
                captured: &std::cell::RefCell::new(Capture::default()),
                written: &Default::default(),
                written_files: &Default::default(),
            };
            let redirected = planned_steps(&run, &doc, "Alpha", "vectorcraft");
            for (step, name) in redirected.iter().zip(names) {
                assert_eq!(step["params"]["path"], json!(Path::new("out").join(name)));
            }
        }
    }

    #[test]
    fn batch_skips_numbered_paths_used_by_artboard_exports() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "2"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let steps = [
            json!({"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": [0, 1]}}),
            json!({"command": "document.exportFont", "params": {"format": "png"}}),
        ];
        let run = Run {
            label: "Test",
            steps: &steps,
            stop_on_error: true,
            override_save: false,
            override_export: true,
            destination: "none",
            dest_folder: Some("out"),
            dataset_file_naming: "dataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let rewritten = planned_steps(&run, doc, "Alpha", "vectorcraft");
        let folder = std::path::Path::new("out");
        assert_eq!(rewritten[0]["params"]["path"], json!(folder.join("Alpha.png")));
        assert_eq!(rewritten[1]["params"]["path"], json!(folder.join("Alpha-3.png")));

        let outputs = dataset_output_extensions(&run, doc, &Default::default(), "vectorcraft");
        let artboard_paths = dataset_output_paths(run.dest_folder, "Alpha", &outputs[..1], doc);
        let proof_paths = dataset_output_paths(run.dest_folder, "Alpha", &outputs[1..], doc);
        assert!(artboard_paths.contains(&folder.join("Alpha-2.png")));
        assert!(proof_paths.iter().all(|path| !artboard_paths.contains(path)));
        assert_eq!(proof_paths, [folder.join("Alpha-3.png")]);
    }

    #[test]
    fn written_names_matches_paths_with_parent_components_on_either_side() {
        let dest = vectorcraft_testkit::TempDir::new("write-path-parent-components");
        let detour = dest.join("detour");
        std::fs::create_dir(&detour).unwrap();
        let via_parent = detour.join("..");
        std::fs::write(dest.join("Proof.pdf"), b"specimen").unwrap();

        for (assigned, path) in [(via_parent.join("Batch.pdf"), dest.join("Proof.pdf")), (dest.join("Batch.pdf"), via_parent.join("Proof.pdf"))] {
            let result = json!({"files": [path]});
            assert_eq!(written_names(&assigned, &result), ["proof.pdf"], "{assigned:?}: {result}");
        }
    }

    #[test]
    fn written_names_uses_the_assigned_file_name_for_a_single_write() {
        let result = json!({"path": "Exports/Proof.pdf"});
        assert_eq!(written_names(Path::new("exports/Proof.pdf"), &result), ["proof.pdf"]);
    }

    /// A later source named like the image an SVG export links to does not export over that image.
    #[test]
    fn batch_folder_reserves_the_linked_images_of_an_svg_export() {
        let root = vectorcraft_testkit::TempDir::new("batch-linked-image-names");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        let png = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
        s.execute("document.open", &json!({"name": "dot.png", "dataBase64": png["dataBase64"]})).unwrap();
        let first = root.join("a.vectorcraft");
        s.execute("document.save", &json!({"path": first})).unwrap();
        let probe = root.join("probe");
        std::fs::create_dir(&probe).unwrap();
        let alone = s.execute("document.export", &json!({"path": probe.join("a.svg"), "images": "link"})).unwrap();
        let image = Path::new(alone["linked"][0].as_str().unwrap()).file_name().unwrap().to_owned();
        assert_eq!(Path::new(&image).extension().unwrap(), "png");

        // `z/img….vectorcraft` comes after `a.vectorcraft`, and its PNG export would take the image's name.
        let src = root.join("src");
        let sub = src.join("z");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::copy(&first, src.join("a.vectorcraft")).unwrap();
        std::fs::copy(&first, sub.join(Path::new(&image).with_extension("vectorcraft"))).unwrap();
        let dest = root.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": src, "includeSubdirs": true, "destinationFolder": dest,
                    "commands": [
                        {"command": "document.export", "params": {"format": "svg", "images": "link"}},
                        {"command": "document.export", "params": {"format": "png"}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        let rows = result["processed"].as_array().unwrap();
        assert_eq!(rows[0]["result"]["results"][0]["linked"], json!([dest.join(&image)]), "{result}");
        let png = rows[1]["result"]["results"][1]["path"].as_str().unwrap();
        assert_ne!(Path::new(png), dest.join(&image), "the PNG export replaced the linked image: {result}");
        assert_eq!(std::fs::read(dest.join(&image)).unwrap(), std::fs::read(probe.join(&image)).unwrap());
    }

    #[test]
    fn written_names_include_linked_files_in_the_same_folder() {
        let folder = Path::new("out");
        let single = json!({"path": folder.join("a.svg"), "linked": [folder.join("Img1.png"), Path::new("other").join("img2.png")]});
        assert_eq!(written_names(&folder.join("a.svg"), &single), ["a.svg", "img1.png"]);
        let several = json!({"files": [folder.join("a-X.svg"), folder.join("a-Y.svg")], "linked": [folder.join("img1.png")]});
        assert_eq!(written_names(&folder.join("a.svg"), &several), ["a-x.svg", "a-y.svg", "img1.png"]);
    }

    /// An export that writes one file takes the unnumbered name after an export that wrote only artboard
    /// files, and an export of every artboard is numbered past an earlier one.
    #[test]
    fn batch_gives_a_single_export_the_free_name_beside_artboard_exports() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        for (index, name) in ["A", "B"].into_iter().enumerate() {
            s.execute("artboard.rename", &json!({"index": index, "name": name})).unwrap();
        }
        s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let export = |params: Value| json!({"command": "document.export", "params": params});
        let png = || export(json!({"format": "png", "useArtboards": true}));
        let svg = || export(json!({"format": "svg", "artboards": [0, 1]}));
        for (first, second, want) in [
            (png(), export(json!({"format": "png", "useArtboards": false})), ["Alpha-A.png", "Alpha-B.png", "Alpha.png"].as_slice()),
            (png(), export(json!({"format": "png"})), &["Alpha-A.png", "Alpha-B.png", "Alpha.png"]),
            (png(), export(json!({"format": "png", "useArtboards": true, "artboards": [1]})), &["Alpha-A.png", "Alpha-B.png", "Alpha.png"]),
            (svg(), export(json!({"format": "svg"})), &["Alpha-A.svg", "Alpha-B.svg", "Alpha.svg"]),
            (svg(), export(json!({"format": "svg", "svg": {"useArtboards": false}})), &["Alpha-A.svg", "Alpha-B.svg", "Alpha.svg"]),
            (png(), png(), &["Alpha-2-A.png", "Alpha-2-B.png", "Alpha-A.png", "Alpha-B.png"]),
            (svg(), export(json!({"format": "svg", "svg": {"range": "all"}})), &["Alpha-2-A.svg", "Alpha-2-B.svg", "Alpha-A.svg", "Alpha-B.svg"]),
        ] {
            let dest = vectorcraft_testkit::TempDir::new("batch-single-beside-artboards");
            let commands = json!([first, second]);
            let params = json!({
                "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": commands
            });
            let result = s.execute("action.batch", &params).unwrap();
            assert_eq!(result["failed"], 0, "{result}");
            assert_eq!(file_names(&dest), want, "{commands}");
        }
    }

    /// [`writes_one_file`] gives what each format's export writes for the same options.
    #[test]
    fn one_file_exports_are_told_from_artboard_exports_as_the_encoders_write_them() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        // One raster format stands for them all: they share an encoder, as EMF, WMF and PICT do.
        for format in ["svg", "eps", "png", "dxf", "emf", "hpgl"] {
            for params in [
                json!({}),
                json!({"useArtboards": true}),
                json!({"useArtboards": false}),
                json!({"artboard": 1}),
                json!({"artboards": [1]}),
                json!({"useArtboards": true, "artboards": [1]}),
                json!({"useArtboards": true, "artboards": [0, 1]}),
                json!({"useArtboards": true, "range": "all"}),
            ] {
                let files = super::super::encode::encode_all(&doc, format, &params).unwrap().files.len();
                let step = json!({"command": "document.export", "params": params});
                assert_eq!(writes_one_file(format, &step), files == 1, "{format} {params}: {files} files");
            }
        }
    }

    #[test]
    fn batch_numbers_a_specimen_past_a_pdf_an_earlier_step_wrote_at_its_own_path() {
        let dest = vectorcraft_testkit::TempDir::new("batch-explicit-pdf");
        let recorded = dest.join("Alpha.pdf");
        let unrelated = dest.join("Alpha-2.pdf");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "document.exportPdf", "params": {"path": recorded}},
                        {"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12]}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_eq!(results[0]["path"], json!(recorded));
        assert_eq!(results[1]["path"], json!((dest.join("Alpha-3.pdf"))), "the specimen keeps the PDF the earlier step wrote: {result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
    }

    /// A step that writes into the destination folder at a path of its own (a PDF export, a print
    /// to a file) makes its file count as written: a later redirected export of the same pass takes
    /// the next number, and a later data set whose name would write that file takes the next suffix.
    #[test]
    fn batch_redirected_export_keeps_files_other_steps_wrote_at_their_own_paths() {
        for (command, extra) in [("document.exportPdf", json!({})), ("file.print", json!({"format": "pdf"}))] {
            let dest = vectorcraft_testkit::TempDir::new("batch-own-path-pdf");
            let own = dest.join("Alpha.pdf");
            let mut params = json!({"path": own});
            params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets",
                        "datasetFileNaming": "dataSetName",
                        "destinationFolder": (dest.to_string_lossy()),
                        "commands": [
                            {"command": command, "params": params},
                            {"command": "document.export", "params": {"format": "pdf"}}
                        ],
                    }),
                )
                .unwrap();
            assert_eq!(result["failed"], 0, "{command}: {result}");
            for (index, name) in ["Alpha-2.pdf", "Beta.pdf"].into_iter().enumerate() {
                let export = &result["processed"][index]["result"]["results"][1];
                assert_eq!(export["path"], json!((dest.join(name))), "{command}: the export keeps the file the earlier step wrote: {result}");
            }
            assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf", "Beta.pdf"], "{command}: {result}");
        }
    }

    /// Save a data set document through a link, with artboard names that leave the planned exports free.
    #[cfg(unix)]
    fn batch_document_with_link(alias: &Path, target: &Path) -> Session {
        std::fs::write(target, b"old").unwrap();
        std::os::unix::fs::symlink(target, alias).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        for (index, name) in ["B", "C"].into_iter().enumerate() {
            s.execute("artboard.rename", &json!({"index": index, "name": name})).unwrap();
        }
        s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        s.execute("file.saveAs", &json!({"path": alias, "format": "svg"})).unwrap();
        assert_eq!(s.doc().unwrap().path.as_deref(), alias.to_str());
        s
    }

    /// Export over the document's own file or its target, then rename an artboard to collide with that write.
    #[cfg(unix)]
    fn batch_export_after_link_write(s: &mut Session, dest: &Path, earlier: &Path) {
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let snapshot = saved.clone();
        let target = std::fs::canonicalize(earlier).unwrap();
        let record: crate::file_access::WriteRecord = std::rc::Rc::new(move |path| {
            if path == target.as_path() && snapshot.borrow().is_none() {
                *snapshot.borrow_mut() = Some(std::fs::read(path).unwrap());
            }
        });
        let result = crate::file_access::with_write_record(record, || {
            s.execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest,
                    "commands": [
                        {"command": "document.exportPdf", "params": {"path": earlier}},
                        {"command": "artboard.rename", "params": {"index": 0, "name": "A"}},
                        {"command": "document.export", "params": {"format": "svg", "artboards": [0, 1]}}
                    ],
                }),
            )
            .unwrap()
        });
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_eq!(results[0]["path"], json!(earlier));
        assert_eq!(results[2]["path"], json!(dest.join("Alpha-2-A.svg")), "{result}");
        assert_eq!(results[2]["files"], json!([dest.join("Alpha-2-A.svg"), dest.join("Alpha-2-C.svg")]));
        let bytes = std::fs::read(earlier).unwrap();
        assert!(bytes.starts_with(b"%PDF"), "{result}");
        assert_eq!(bytes, saved.borrow_mut().take().unwrap());
    }

    /// A link and its target directly in the destination folder both count as written names.
    #[cfg(unix)]
    #[test]
    fn batch_redirected_export_keeps_a_file_an_earlier_step_wrote_through_a_link() {
        let dest = vectorcraft_testkit::TempDir::new("batch-own-path-link");
        let alias = dest.join("alias.svg");
        let target = dest.join("Alpha-A.svg");
        let mut s = batch_document_with_link(&alias, &target);
        batch_export_after_link_write(&mut s, &dest, &alias);
        // Unix checked writes report the resolved path; also check the names from the link itself.
        assert_eq!(names_in_destination(&alias, &dest), ["alias.svg", "alpha-a.svg"]);
        assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
        assert_eq!(file_names(&dest), ["Alpha-2-A.svg", "Alpha-2-C.svg", "Alpha-A.svg", "alias.svg"]);
    }

    /// A renamed artboard's output skips a link to a file an earlier step wrote directly.
    #[cfg(unix)]
    #[test]
    fn batch_redirected_export_does_not_write_through_a_link_to_a_file_an_earlier_step_wrote() {
        let dest = vectorcraft_testkit::TempDir::new("batch-link-to-written");
        let alias = dest.join("Alpha-A.svg");
        let target = dest.join("proof.svg");
        let mut s = batch_document_with_link(&alias, &target);
        batch_export_after_link_write(&mut s, &dest, &target);
        assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
        assert_eq!(file_names(&dest), ["Alpha-2-A.svg", "Alpha-2-C.svg", "Alpha-A.svg", "proof.svg"]);
    }

    /// A redirected export skips a link whose target in a subfolder received a checked write.
    #[cfg(unix)]
    #[test]
    fn batch_redirected_export_keeps_a_checked_write_to_a_link_target_in_a_subfolder() {
        let dest = vectorcraft_testkit::TempDir::new("batch-checked-link");
        let sub = dest.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let alias = dest.join("Alpha-A.svg");
        let target = sub.join("proof.svg");
        let mut s = batch_document_with_link(&alias, &target);
        batch_export_after_link_write(&mut s, &dest, &alias);
        assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
        assert_eq!(file_names(&dest), ["Alpha-2-A.svg", "Alpha-2-C.svg", "Alpha-A.svg", "sub"]);
        assert_eq!(file_names(&sub), ["proof.svg"]);
    }

    /// A step that writes `Beta.pdf` at a path of its own while the first data set plays moves the
    /// data set named Beta to the next free name, so its redirected export does not replace it.
    #[test]
    fn batch_data_set_named_like_a_file_an_earlier_pass_wrote_takes_the_next_name() {
        let dest = vectorcraft_testkit::TempDir::new("batch-own-path-later-set");
        let own = dest.join("Beta.pdf");
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "document.exportPdf", "params": {"path": own}},
                        {"command": "document.export", "params": {"format": "pdf"}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let export = |index: usize| result["processed"][index]["result"]["results"][1]["path"].clone();
        assert_eq!(export(0), json!((dest.join("Alpha.pdf"))), "{result}");
        assert_eq!(export(1), json!((dest.join("Beta-2.pdf"))), "the second data set keeps the file the first pass wrote: {result}");
    }

    /// In a pass with a redirected save step, whose checks keep their own write record, a file a later
    /// step writes at a path of its own still counts as written: the redirected export after it takes
    /// the next number.
    #[test]
    fn batch_redirected_export_after_a_redirected_save_keeps_a_file_written_at_its_own_path() {
        let dest = vectorcraft_testkit::TempDir::new("batch-save-then-own-path");
        let own = dest.join("Alpha.pdf");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "file.saveAs", "params": {"format": "svg"}},
                        {"command": "document.exportPdf", "params": {"path": own}},
                        {"command": "document.export", "params": {"format": "pdf"}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_eq!(results[0]["path"], json!((dest.join("Alpha.svg"))), "{result}");
        assert_eq!(results[2]["path"], json!((dest.join("Alpha-2.pdf"))), "the export keeps the PDF the earlier step wrote: {result}");
        assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf", "Alpha.svg"], "{result}");
    }

    /// A step that fails after it wrote one of its files keeps that file counted as written: a later
    /// data set whose redirected export would write it takes the next number.
    #[test]
    fn batch_keeps_the_files_a_failed_step_wrote_before_it_stopped() {
        let dest = vectorcraft_testkit::TempDir::new("batch-failed-step-writes");
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        // The copy's artboard file is refused once as it is written, after the copy itself is in
        // place; later writes of it are allowed.
        let (copy, artboard) = (dest.join("Beta.ai"), dest.join("Beta-A.ai"));
        let refused = std::rc::Rc::new(std::cell::Cell::new(false));
        let once = refused.clone();
        let guard: crate::file_access::WriteGuard = std::rc::Rc::new(move |path: &Path| {
            if once.get() || path.file_name() != artboard.file_name() || !copy.is_file() {
                return Ok(());
            }
            once.set(true);
            Err("refused".to_string())
        });
        let result = crate::file_access::with_write_guard(guard, || {
            s.execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "stopOnError": false,
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "document.export", "params": {"format": "ai"}},
                        {"command": "file.saveCopy", "params": {"path": (dest.join("Beta.ai")), "separateArtboards": true}}
                    ],
                }),
            )
            .unwrap()
        });
        assert!(refused.get(), "{result}");
        assert_eq!(result["failed"], 1, "{result}");
        let error = result["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.starts_with("action step 2 (`file.saveCopy`) failed:"), "{result}");
        let export = &result["processed"][1]["result"]["results"][0];
        assert_eq!(export["path"], json!((dest.join("Beta-2.ai"))), "the export keeps the file the failed step wrote: {result}");
    }

    #[test]
    fn batch_writes_distinct_specimen_pdfs_in_a_folder_with_parent_components() {
        let dest = vectorcraft_testkit::TempDir::new("batch-specimen-parent-components");
        let detour = dest.join("detour");
        std::fs::create_dir(&detour).unwrap();
        let folder = detour.join("..");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let specimen = json!({"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12]}});
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": folder,
                    "commands": [specimen, specimen],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_ne!(results[0]["path"], results[1]["path"], "both steps wrote to the same path");
        for (index, name) in ["Alpha.pdf", "Alpha-2.pdf"].into_iter().enumerate() {
            assert_eq!(results[index]["path"], json!((folder.join(name))));
            assert!(std::fs::read(dest.join(name)).unwrap().starts_with(b"%PDF-"), "{name}");
        }
        assert_eq!(written_names(&dest.join("Alpha.pdf"), &results[0]), ["alpha.pdf"]);
    }

    #[test]
    fn batch_numbers_a_second_web_font_package_by_its_archive() {
        let dest = vectorcraft_testkit::TempDir::new("batch-web-font-packages");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let web = |family: &str| json!({"command": "document.exportFont", "params": {"format": "web", "family": family, "sample": "A"}});
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [web("Proof"), web("Other")],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        for (index, name) in ["Alpha.zip", "Alpha-2.zip"].into_iter().enumerate() {
            assert_eq!(results[index]["path"], json!((dest.join(name))), "{result}");
            assert!(std::fs::read(dest.join(name)).unwrap().starts_with(b"PK"), "{name}");
        }
        assert_eq!(written_names(&dest.join("Alpha.zip"), &results[0]), ["alpha.zip"]);
    }

    #[test]
    fn batch_font_proof_keeps_artboard_exports_after_a_rename() {
        let dest = vectorcraft_testkit::TempDir::new("batch-renamed-artboard");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 500, "artboards": 2})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("artboard.rename", &json!({"index": 1, "name": "B"})).unwrap();
        let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect();
        for board in boards {
            s.execute("shape.rectangle", &json!({"x": board.x0 + 20., "y": board.y0 + 50., "width": 100, "height": 300})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        let exported = results[1]["files"].as_array().unwrap();
        assert_eq!(exported.len(), 2);
        assert!(exported.iter().any(|path| std::path::Path::new(path.as_str().unwrap()).ends_with("Alpha-2.png")));
        let proof = &results[2]["path"];
        assert!(proof.is_string());
        assert!(exported.iter().all(|path| path != proof), "the proof at {proof} overwrites an artboard export: {exported:?}");
        let second = &results[3]["path"];
        assert!(second.is_string());
        assert_ne!(second, proof, "the second proof overwrites the first");
        assert!(exported.iter().all(|path| path != second), "the second proof at {second} overwrites an artboard export: {exported:?}");
        assert!(std::path::Path::new(second.as_str().unwrap()).ends_with("Alpha-3.png"), "{second}");
    }

    #[test]
    fn batch_font_proof_skips_an_existing_numbered_file_after_artboard_renames() {
        let dest = vectorcraft_testkit::TempDir::new("batch-existing-numbered-proof");
        let unrelated = dest.join("Alpha-4.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 500, "artboards": 2})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("artboard.rename", &json!({"index": 1, "name": "B"})).unwrap();
        let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect();
        for board in boards {
            s.execute("shape.rectangle", &json!({"x": board.x0 + 20., "y": board.y0 + 50., "width": 100, "height": 300})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha-5"})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "artboard.rename", "params": {"index": 1, "name": "3"}},
                        {"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
        let processed = result["processed"].as_array().unwrap();
        assert_eq!(processed.len(), 2);
        assert_eq!(processed[0]["result"]["results"][4]["path"], json!((dest.join("Alpha-5.png"))));
        let mut paths = HashSet::new();
        for row in processed {
            let results = &row["result"]["results"];
            let artboards = results[2]["files"].as_array().unwrap();
            assert_eq!(artboards.len(), 2);
            for path in artboards.iter().chain([&results[3]["path"], &results[4]["path"]]) {
                assert!(paths.insert(path.as_str().unwrap().to_lowercase()), "multiple steps wrote {path}: {result}");
            }
        }
    }

    #[test]
    fn batch_skips_an_existing_file_named_in_the_export_artboard_order() {
        let dest = vectorcraft_testkit::TempDir::new("batch-picked-artboard-order");
        // Artboards 0, 2, 1 named X, X-2, X write `-X`, `-X-2` and `-X-3`; document order never gives `X-3`.
        let unrelated = dest.join("Alpha-2-X-3.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
        for (index, name) in ["X", "X", "X-2"].into_iter().enumerate() {
            s.execute("artboard.rename", &json!({"index": index, "name": name})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let export = |order: [usize; 3]| json!({"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": order}});
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [export([0, 1, 2]), export([0, 2, 1])]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
        let files = result["processed"][0]["result"]["results"][1]["files"].as_array().unwrap();
        assert_eq!(files.len(), 3, "{result}");
        assert!(files.iter().all(|file| file != &json!(unrelated)), "{result}");
    }

    #[test]
    fn picked_artboard_parts_follow_the_pick_only_when_the_export_writes_artboard_files() {
        let mut doc = vectorcraft_doc::Document::new(100., 100.);
        for name in ["X", "X", "X-2"] {
            let mut board = doc.artboards[0].clone();
            board.id = doc.next_artboard_id();
            board.name = name.into();
            doc.artboards.push(board);
        }
        doc.artboards.remove(0);
        let parts = |params: Value| picked_artboard_parts(&json!({"command": "document.export", "params": params}), &doc);
        assert_eq!(parts(json!({"format": "png", "useArtboards": true, "artboards": [0, 2, 1]})), ["X", "X-2", "X-3"]);
        assert!(parts(json!({"format": "svg", "useArtboards": false, "artboards": [0, 2, 1]})).is_empty());
        assert!(parts(json!({"format": "png", "useArtboards": true, "artboards": [2]})).is_empty());
        assert!(parts(json!({"format": "png"})).is_empty());
    }

    #[test]
    fn batch_reserves_the_save_path_before_an_export_of_the_same_extension() {
        let dest = vectorcraft_testkit::TempDir::new("batch-save-path-reservation");
        let folder = dest.to_string_lossy();
        let steps = [
            json!({"command": "document.export", "params": {"format": "svg", "path": "original/export.svg"}}),
            json!({"command": "file.saveAs", "params": {"format": "SVG", "path": "original/save.svg"}}),
        ];
        let run = Run {
            label: "Test",
            steps: &steps,
            stop_on_error: true,
            override_save: true,
            override_export: true,
            destination: "none",
            dest_folder: Some(&folder),
            dataset_file_naming: "dataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let doc = vectorcraft_doc::Document::new(100., 80.);
        let rewritten = planned_steps(&run, &doc, "Alpha", "vectorcraft");
        assert_eq!(rewritten[0]["params"]["path"], json!(dest.join("Alpha-2.svg")));
        assert_eq!(rewritten[1]["params"]["path"], json!(dest.join("Alpha.svg")));
        let names = ["Alpha".into(), "Alpha-2".into()];
        let stems = dataset_stems(&names, "source", "dataSetName", &run, &doc, &Default::default());
        assert_eq!(stems.unwrap(), ["Alpha", "Alpha-2-2"]);
    }

    #[test]
    fn batch_reserves_the_folder_pdf_path_before_a_specimen_export() {
        let steps = [json!({"command": crate::font_specimen::COMMAND, "params": {"family": "Proof"}})];
        let run = Run {
            label: "Test",
            steps: &steps,
            stop_on_error: true,
            override_save: false,
            override_export: true,
            destination: "folder",
            dest_folder: Some("out"),
            dataset_file_naming: "dataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let doc = vectorcraft_doc::Document::new(100., 80.);
        let rewritten = planned_steps(&run, &doc, "Alpha", "pdf");
        assert_eq!(rewritten[0]["params"]["path"], json!(std::path::Path::new("out").join("Alpha-2.pdf")));
        let outputs = dataset_output_extensions(&run, &doc, &Default::default(), "pdf");
        assert_eq!(output_names(run.dest_folder, "Alpha", &outputs, &doc), ["alpha.pdf", "alpha-2.pdf"]);
    }

    #[test]
    fn batch_reserves_numbered_step_paths_for_later_data_sets() {
        let dest = vectorcraft_testkit::TempDir::new("batch-numbered-step-reservations");
        let folder = dest.to_string_lossy();
        let steps = ["png", "PNG"].map(|format| json!({"command": "document.export", "params": {"format": format, "useArtboards": true}}));
        let run = Run {
            label: "Test",
            steps: &steps,
            stop_on_error: true,
            override_save: false,
            override_export: true,
            destination: "none",
            dest_folder: Some(&folder),
            dataset_file_naming: "dataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let names = ["Alpha".into(), "alpha-2".into(), "Alpha-2-Artboard-1".into()];
        let stems = dataset_stems(&names, "source", "dataSetName", &run, doc, &Default::default());
        assert_eq!(stems.unwrap(), ["Alpha", "alpha-2-2", "Alpha-2-Artboard-1-2"]);
    }

    #[test]
    fn batch_probe_and_dot_names_stay_in_destination() {
        let root = tmp("probe-parent");
        let folder = root.join("out");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("outside.svg"), b"private").unwrap();
        let folder = folder.to_string_lossy().into_owned();
        let run = Run {
            label: "Test",
            steps: &[],
            stop_on_error: true,
            override_save: true,
            override_export: true,
            destination: "none",
            dest_folder: Some(&folder),
            dataset_file_naming: "fileDataSetName",
            resolved: None,
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        assert_eq!(
            dataset_stems(&[".".into(), "..".into()], ".", "dataSetName", &run, &vectorcraft_doc::Document::new(100.0, 80.0), &Default::default())
                .unwrap(),
            ["Untitled001", "Untitled002"]
        );
        assert_eq!(
            dataset_stems(&["Alpha".into()], "..", "fileNumber", &run, &vectorcraft_doc::Document::new(100.0, 80.0), &Default::default()).unwrap(),
            ["Untitled001"]
        );
        let output = root.join("named");
        let mut s = with_data_sets(&[".", ".."]);
        let r = named_batch(&mut s, &output, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&output), ["Untitled001.vectorcraft", "Untitled002.vectorcraft"]);
    }

    #[test]
    fn batch_probe_rejects_parent_escape() {
        let root = tmp("probe-parent-only");
        let folder = root.join("out");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("outside.svg"), b"private").unwrap();
        let folder = folder.to_string_lossy().into_owned();
        assert!(!dataset_output_exists(
            Some(&folder),
            "../outside",
            &[DatasetOutput { ext: "svg".into(), step_number: 1, artboards: false, joiner: "-", folder: false, picked: Vec::new(), map: None }],
            &vectorcraft_doc::Document::new(100.0, 80.0),
        ));
    }

    #[test]
    fn batch_rejects_unknown_data_set_naming_but_ignores_it_for_folders() {
        let mut s = with_data_sets(&["Alpha"]);
        let e = s
            .execute("action.batch", &json!({"source": "datasets", "datasetFileNaming": "other", "commands": [{"command": "object.unlockAll"}]}))
            .unwrap_err();
        let msg = e.to_string();
        for value in ["fileNumber", "fileDataSetName", "dataSetName"] {
            assert!(msg.contains(value), "{msg}");
        }
        assert!(
            s.execute("action.batch", &json!({"source": "datasets", "datasetFileNaming": 7, "commands": [{"command": "object.unlockAll"}]})).is_err()
        );
        let src = tmp("folder-ignore-src");
        write_svg(&src, "one.svg", "#f00");
        let r = s.execute("action.batch", &json!({"source": "folder", "folder": src.to_string_lossy(), "datasetFileNaming": "other", "commands": [{"command": "object.unlockAll"}]})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
    }

    #[test]
    fn batch_keeps_data_set_files_inside_the_destination_folder() {
        let root = tmp("set-names-root");
        let dest = root.join("out");
        // The folder that `a/../../x` would pass through on its way out of `out`.
        std::fs::create_dir_all(dest.join("Untitled_a")).unwrap();
        let mut s = with_data_sets(&["a/../../x", "../y"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_..-y.vectorcraft", "Untitled_a", "Untitled_a-..-..-x.vectorcraft"], "{r}");
        assert_eq!(file_names(&root), ["out"], "nothing is written outside the destination folder");
    }

    #[test]
    fn batch_saves_data_sets_named_with_separators() {
        let dest = tmp("set-names-sep");
        let exports = tmp("set-names-sep-export");
        let mut s = with_data_sets(&["a/b", "c\\d", "e:f"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a-b.vectorcraft", "Untitled_c-d.vectorcraft", "Untitled_e-f.vectorcraft"], "{r}");
        // Override Export points each data set's export at the destination folder under the same name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": exports.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&exports), ["Untitled_a-b.svg", "Untitled_c-d.svg", "Untitled_e-f.svg"], "{r}");
    }

    /// Windows does not allow `<`, `>`, `"`, `|`, `?`, `*` or control characters in a file name:
    /// Batch writes them as `-` in a data set's name, on every platform.
    #[test]
    fn batch_saves_data_sets_named_with_characters_windows_does_not_allow() {
        let dest = tmp("set-names-win");
        let mut s = with_data_sets(&["a?b", "c*d<e>", "f\"g|h", "i\u{7}j"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&dest),
            ["Untitled_a-b.vectorcraft", "Untitled_c-d-e-.vectorcraft", "Untitled_f-g-h.vectorcraft", "Untitled_i-j.vectorcraft"],
            "{r}"
        );
    }

    #[test]
    fn batch_gives_each_data_set_a_file_of_its_own() {
        let dest = tmp("set-names-same");
        let mut s = with_data_sets(&["a:b", "a-b", "A-B"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_A-B-3.vectorcraft", "Untitled_a-b-2.vectorcraft", "Untitled_a-b.vectorcraft"], "{r}");
    }

    /// A saved document with a text object bound to `Name` and two data sets, `A` and `B`.
    fn saved_with_two_data_sets(path: &std::path::Path) -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "A"})).unwrap()["id"].as_u64().unwrap();
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
        s.execute("dataset.capture", &json!({"name": "A"})).unwrap();
        s.execute("text.setText", &json!({"ids": [id], "text": "B"})).unwrap();
        s.execute("dataset.capture", &json!({"name": "B"})).unwrap();
        s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
        s
    }

    fn save_and_close_over_data_sets(s: &mut Session) -> Result<Value> {
        s.execute(
            "action.batch",
            &json!({"source": "datasets", "destination": "saveAndClose", "commands": [{"command": "object.unlockAll", "params": {}}]}),
        )
    }

    #[test]
    fn batch_save_and_close_over_data_sets_saves_each_over_the_template_and_warns() {
        let path = tmp("save-close-sets").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        std::fs::write(&path, b"stale").unwrap();
        let r = save_and_close_over_data_sets(&mut s).unwrap();
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
        assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
        assert_ne!(std::fs::read(&path).unwrap(), b"stale", "the template's file is saved over");
        assert_eq!(file_names(path.parent().unwrap()), ["template.vectorcraft"], "{r}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc.variables.active_dataset.as_deref(), Some("B"), "the last data set is applied");
        assert_eq!(st.path.as_deref(), Some(path.to_string_lossy().as_ref()), "the template stays open");
        assert!(!st.is_dirty(), "the last data set is saved");
    }

    /// A save step with no file to write to fails its data set instead of counting as done, and
    /// Stop on Errors stops there.
    #[test]
    fn a_save_step_that_writes_no_file_fails_its_data_set() {
        let own = "the document has no file of its own to save to";
        let given = "no file to save to was given";
        for (id, reason) in [("document.save", own), ("file.saveAs", given), ("file.saveCopy", given), ("file.saveAsTemplate", given)] {
            for (stop, rows) in [(true, 1), (false, 2)] {
                let mut s = with_data_sets(&["A", "B"]);
                let steps = json!([{"command": "object.unlockAll"}, {"command": id, "params": {}}]);
                let r = s.execute("action.batch", &json!({"source": "datasets", "stopOnError": stop, "commands": steps})).unwrap();
                assert_eq!((r["count"].as_u64(), r["failed"].as_u64(), r["stopped"].as_bool()), (Some(rows), Some(rows), Some(stop)), "{r}");
                for row in r["processed"].as_array().unwrap() {
                    assert_eq!(row["error"], format!("action step 2 (`{id}`) failed: {reason}"), "{r}");
                }
                assert!(s.doc().unwrap().path.is_none(), "{id}");
            }
        }
        // A document restored by Data Recovery keeps its path, and Save writes no file for it.
        let path = tmp("recovered-save-step").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        let bytes = std::fs::read(&path).unwrap();
        s.doc_mut().unwrap().recovered = true;
        let r = s.execute("action.batch", &json!({"source": "datasets", "commands": [{"command": "document.save"}]})).unwrap();
        assert_eq!(r["processed"], json!([{"dataset": "A", "error": format!("action step 1 (`document.save`) failed: {own}")}]), "{r}");
        assert_eq!(r["stopped"], true, "{r}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file stays as it was");
    }

    #[test]
    fn batch_warns_when_a_recorded_save_writes_one_file_for_every_data_set() {
        let path = tmp("recorded-save-sets").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        let save = json!([{"command": "document.save", "params": {}}]);
        let r = s.execute("action.batch", &json!({"source": "datasets", "commands": save})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
        let dest = tmp("recorded-save-dest");
        let p = json!({"source": "datasets", "destination": "folder", "destinationFolder": dest.to_string_lossy(), "commands": save});
        let r = s.execute("action.batch", &p).unwrap();
        assert!(r.get("warning").is_none(), "Override Save points each save into the folder: {r}");
        let unlock = json!({"source": "datasets", "commands": [{"command": "object.unlockAll", "params": {}}]});
        let r = s.execute("action.batch", &unlock).unwrap();
        assert!(r.get("warning").is_none(), "{r}");
    }

    /// The same for a document opened from a library graphic, which each data set's save replaces.
    #[test]
    fn batch_warns_when_a_recorded_save_puts_every_data_set_in_one_library_graphic() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        s.execute("library.create", &json!({"name": "Brand"})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
        let g = s.execute("library.add", &json!({"kind": "graphic", "ids": [id], "name": "Logo"})).unwrap()["id"].clone();
        s.execute("library.editGraphic", &json!({"item": g})).unwrap();
        for name in ["A", "B"] {
            s.execute("dataset.new", &json!({"name": name})).unwrap();
        }
        let save = json!([{"command": "document.save", "params": {}}]);
        let r = s.execute("action.batch", &json!({"source": "datasets", "commands": save})).unwrap();
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
        assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
        let folder = json!({"source": "datasets", "destination": "folder", "destinationFolder": "/out", "commands": save});
        assert!(!batch_overwrites_one_file(&s, &folder), "Override Save points each save into the folder");
    }

    #[test]
    fn batch_save_and_close_after_a_redirected_save_writes_each_data_set_to_its_own_file() {
        let save_close = |dest: &std::path::Path| {
            json!({
                "source": "datasets",
                "destination": "saveAndClose",
                "destinationFolder": dest.to_string_lossy(),
                "commands": [{"command": "document.save", "params": {}}]
            })
        };
        let path = tmp("redirected-save-close").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        let bytes = std::fs::read(&path).unwrap();
        let dest = tmp("redirected-save-close-dest");
        let p = save_close(&dest);
        let mut kept = p.clone();
        kept["overrideSave"] = json!(false);
        assert!(batch_overwrites_one_file(&s, &kept), "without Override Save the save stays on the template");
        let r = s.execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r.get("warning").is_none(), "{r}");
        assert_eq!(file_names(&dest), ["template_A.vectorcraft", "template_B.vectorcraft"], "{r}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the template's file stays as it was");
        // A document never saved gets its files from the redirected save too.
        let mut unsaved = with_data_sets(&["a", "b"]);
        let dest = tmp("redirected-save-close-unsaved");
        let r = unsaved.execute("action.batch", &save_close(&dest)).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r.get("warning").is_none(), "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a.vectorcraft", "Untitled_b.vectorcraft"], "{r}");
        // A template save writes a copy: Save and Close still saves over the document's own file.
        let mut template = save_close(&dest);
        template["commands"] = json!([{"command": "document.save", "params": {"format": "template"}}]);
        assert!(batch_overwrites_one_file(&s, &template), "{template}");
        let mut never = with_data_sets(&["a", "b"]);
        let msg = never.execute("action.batch", &template).unwrap_err().to_string();
        assert!(msg.ends_with("the document has never been saved"), "{msg}");
        // A recorded Save As with its own path gives a never-saved document its file, the same one
        // for every data set.
        let one = tmp("save-as-then-close").join("one.vectorcraft");
        let p = json!({
            "source": "datasets",
            "destination": "saveAndClose",
            "commands": [{"command": "file.saveAs", "params": {"path": one.to_string_lossy()}}]
        });
        let r = never.execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
        assert!(one.exists(), "{r}");
    }

    #[test]
    fn one_file_rule_covers_save_and_close_and_steps_left_in_place() {
        let saved = saved_with_two_data_sets(&tmp("one-file-rule").join("template.vectorcraft"));
        let unsaved = with_data_sets(&["a"]);
        let with = |extra: Value| {
            let mut p = json!({"source": "datasets", "commands": [{"command": "document.export", "params": {"path": "/x/a.png"}}]});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            batch_overwrites_one_file(&saved, &p)
        };
        assert!(with(json!({})), "an export with its own path");
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out"})));
        assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "overrideExport": false})));
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out", "overrideSave": false})));
        assert!(!with(json!({"source": "folder"})), "a folder source opens a file per pass");
        assert!(with(json!({"destination": "saveAndClose", "commands": [{"command": "object.unlockAll"}]})));
        let saved_as = json!({"commands": [{"command": "file.saveAs", "params": {"path": "/x/a.svg"}}]});
        assert!(with(saved_as.clone()));
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out", "commands": saved_as["commands"]})));
        assert!(!with(json!({"commands": [{"command": "file.saveAs", "params": {}}]})), "no path: the step writes no file");
        assert!(!with(json!({"commands": [{"command": "document.export", "params": {"format": "png"}}]})), "no path: the data comes back");
        let copy = json!([{"command": "file.saveCopy", "params": {"path": "/x/a.vectorcraft"}}]);
        assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "commands": copy})), "Override Save leaves copies alone");
        let save = |format: Option<&str>| {
            let params = format.map_or(json!({}), |f| json!({"format": f}));
            json!({"source": "datasets", "commands": [{"command": "document.save", "params": params}]})
        };
        assert!(batch_overwrites_one_file(&saved, &save(None)), "the document's own file");
        assert!(batch_overwrites_one_file(&saved, &save(Some("vectorcraft"))), "the document's own format");
        assert!(!batch_overwrites_one_file(&unsaved, &save(None)), "a document never saved has no file to write");
        assert!(!batch_overwrites_one_file(&saved, &save(Some("svg"))), "another format without a path: the data comes back");
        assert!(!with(json!({"commands": [{"command": "file.saveCopy", "params": {"folder": "/x"}}]})), "a folder alone: the data comes back");
        let screens = json!([{"command": "document.exportForScreens", "params": {"folder": "/x"}}]);
        assert!(
            !with(json!({"destination": "folder", "destinationFolder": "/out", "commands": screens})),
            "Override Export gives each data set its own folder"
        );
        assert!(
            with(json!({"destination": "folder", "destinationFolder": "/out", "overrideExport": false, "commands": screens})),
            "without Override Export the step keeps its folder"
        );
        assert!(with(json!({"commands": screens})), "without a destination folder the step keeps its folder");
        assert!(!with(json!({"commands": [{"command": "document.exportForScreens", "params": {}}]})));
        let preset = json!([{"command": "document.exportForScreens", "params": {"exportPreset": "Logo Package"}}]);
        assert!(!with(json!({"commands": preset})), "a preset without a folder: the data comes back");
        for id in
            ["document.exportPdf", "document.exportEps", "document.exportDxf", "document.exportForWeb", "document.exportForOffice", "cut.export"]
        {
            let step = json!([{"command": id, "params": {"path": "/x/a.out"}}]);
            assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "commands": step})), "{id} keeps its path");
            assert!(!with(json!({"commands": [{"command": id, "params": {}}]})), "{id} without a path: the data comes back");
        }
    }

    /// An asset export that names a folder writes every data set there unless Override Export gives
    /// each its own; one that names none returns its files.
    #[test]
    fn batch_warns_for_a_fixed_folder_in_recorded_asset_exports() {
        let session = with_data_sets(&["A", "B"]);
        for id in ["assets.export", "assets.export3D"] {
            let warns = |batch: Value, params: Value| {
                let mut p = json!({"source": "datasets", "commands": [{"command": id, "params": params}]});
                p.as_object_mut().unwrap().extend(batch.as_object().unwrap().clone());
                batch_overwrites_one_file(&session, &p)
            };
            let kept = json!({"folder": "/x"});
            assert!(warns(json!({}), kept.clone()), "{id} keeps its folder without a destination folder");
            assert!(warns(json!({"destinationFolder": "/out", "overrideExport": false}), kept.clone()), "{id} keeps its folder");
            assert!(!warns(json!({"destinationFolder": "/out"}), kept), "{id} gets a folder for each data set");
            for none in [json!({}), json!({"folder": ""}), json!({"folder": null})] {
                assert!(!warns(json!({}), none.clone()), "{id} {none}: the data comes back");
            }
        }
    }

    #[test]
    fn batch_warns_for_fixed_paths_in_recorded_font_exports() {
        let session = with_data_sets(&["A", "B"]);
        for (id, step) in [
            (crate::font_specimen::COMMAND, json!({"path": "/x/example.pdf"})),
            ("document.exportFont", json!({"path": "/x/example.woff2", "format": "woff2"})),
            ("document.exportFontFeatures", json!({"path": "/x/example.fea"})),
            ("document.exportFontCollection", json!({"path": "/x/example.ttc", "format": "ttc"})),
        ] {
            let mut params = json!({
                "source": "datasets", "destination": "folder", "destinationFolder": "/out", "overrideExport": false,
                "commands": [{"command": id, "params": step}]
            });
            assert!(batch_overwrites_one_file(&session, &params), "{id} keeps its recorded path with Override Export off");
            params["overrideExport"] = json!(true);
            assert!(!batch_overwrites_one_file(&session, &params), "{id} writes separate files with Override Export on");
        }
    }

    #[test]
    fn batch_refuses_save_and_close_over_data_sets_of_a_converted_or_recovered_document() {
        for converted in [true, false] {
            let path = tmp(if converted { "converted-sets" } else { "recovered-sets" }).join("template.vectorcraft");
            let mut s = saved_with_two_data_sets(&path);
            let bytes = std::fs::read(&path).unwrap();
            let (active, revision) = {
                let st = s.doc_mut().unwrap();
                if converted {
                    st.converted = true;
                } else {
                    st.recovered = true;
                }
                (st.doc.variables.active_dataset.clone(), st.revision)
            };
            let msg = save_and_close_over_data_sets(&mut s).unwrap_err().to_string();
            assert!(msg.ends_with("save the document with Save As before Save and Close"), "{msg}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file is not written");
            let st = s.doc().unwrap();
            assert_eq!(st.doc.variables.active_dataset, active, "no data set is selected");
            assert_eq!(st.revision, revision, "no step runs");
        }
    }

    #[test]
    fn batch_refuses_save_and_close_over_data_sets_of_an_unsaved_document() {
        let mut s = with_data_sets(&["a", "b"]);
        let (active, revision) = {
            let st = s.doc().unwrap();
            (st.doc.variables.active_dataset.clone(), st.revision)
        };
        let msg = save_and_close_over_data_sets(&mut s).unwrap_err().to_string();
        assert!(msg.ends_with("the document has never been saved"), "{msg}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc.variables.active_dataset, active, "no data set is selected");
        assert_eq!(st.revision, revision, "no step runs");
        assert!(st.path.is_none());
    }

    #[test]
    fn batch_save_and_close_saves_and_closes_each_source_file() {
        let src = tmp("save-close-src");
        let a = write_svg(&src, "a.svg", "#f00");
        let before = std::fs::read(&a).unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({"folder": src.to_string_lossy(), "destination": "saveAndClose", "commands": [{"command": "object.unlockAll", "params": {}}]}),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_ne!(std::fs::read(&a).unwrap(), before, "the source file is saved over");
        assert_eq!(file_names(&src), ["a.svg"], "{r}");
        assert!(s.doc().is_err(), "the source file is closed");
    }

    #[test]
    fn batch_refuses_nesting_and_empty_commands() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        assert!(s.execute("action.batch", &json!({"commands": []})).is_err());
        assert!(
            s.execute(
                "action.batch",
                &json!({
                    "folder": ".",
                    "commands": [{"command": "command.batch", "params": {"commands": []}}]
                })
            )
            .is_err()
        );
    }

    /// The steps of the step-number tests: an Open the batch skips, a step that works, and one that
    /// fails (an Align with nothing selected).
    fn open_then_failing_align() -> Value {
        json!([
            {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
            {"command": "object.unlockAll", "params": {}},
            {"command": "object.align", "params": {}}
        ])
    }

    /// The step a source's error names, after `action step ` and before ` failed: `.
    fn named_step(r: &Value, row: usize) -> String {
        let e = r["processed"][row]["error"].as_str().unwrap_or_default();
        assert!(!e.contains("batch step"), "{r}");
        e.strip_prefix("action step ").and_then(|e| e.split_once(" failed: ")).map(|(step, _)| step.to_string()).unwrap_or_else(|| e.to_string())
    }

    /// A failed step of a folder batch is named by its place in the `commands` sent, from 1, with the
    /// Open step that Override Open skips counted; the reason follows unchanged.
    #[test]
    fn a_folder_batch_error_names_the_step_in_the_commands_sent() {
        let src = tmp("step-number-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        // `command.batch` itself still numbers its steps from 0.
        let reason = s
            .execute(
                "command.batch",
                &json!({"commands": [{"command": "object.unlockAll", "params": {}}, {"command": "object.align", "params": {}}]}),
            )
            .unwrap_err()
            .to_string();
        let reason = reason.strip_prefix("batch step 1 (`object.align`) failed: ").unwrap_or_else(|| panic!("{reason}")).to_string();
        for (stop, rows) in [(true, 1), (false, 2)] {
            let r = s
                .execute("action.batch", &json!({"folder": src.to_string_lossy(), "stopOnError": stop, "commands": open_then_failing_align()}))
                .unwrap();
            assert_eq!(r["failed"], rows, "{r}");
            for row in 0..rows {
                assert_eq!(r["processed"][row]["error"], format!("action step 3 (`object.align`) failed: {reason}"), "{r}");
            }
        }
    }

    /// With Override Open off, a recorded Open step runs, and its failure is named as the first step.
    #[test]
    fn a_recorded_open_that_fails_is_the_first_step() {
        let src = tmp("step-number-open-src");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute("action.batch", &json!({"folder": src.to_string_lossy(), "overrideOpen": false, "commands": open_then_failing_align()}))
            .unwrap();
        assert_eq!(named_step(&r, 0), "1 (`document.open`)", "{r}");
    }

    /// A data set batch, which always skips Open steps, names a failed step by its place in the
    /// `commands` sent for every data set it fails on.
    #[test]
    fn a_data_set_batch_error_names_the_step_in_the_commands_sent() {
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        for (stop, rows) in [(true, 1), (false, 2)] {
            let r = s.execute("action.batch", &json!({"source": "datasets", "stopOnError": stop, "commands": open_then_failing_align()})).unwrap();
            assert_eq!(r["failed"], rows, "{r}");
            for row in 0..rows {
                assert_eq!(named_step(&r, row), "3 (`object.align`)", "{r}");
            }
        }
    }

    /// A recorded export that Override Export points into the destination folder keeps its place in
    /// the `commands` sent when it fails.
    #[test]
    fn a_redirected_export_that_fails_keeps_its_place() {
        let src = tmp("step-number-export-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("step-number-export-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
                        {"command": "object.unlockAll", "params": {}},
                        // Nothing is selected, so the export of the selection fails.
                        {"command": "document.exportForScreens", "params": {"selection": "one", "formats": [{"format": "svg"}]}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        assert_eq!(named_step(&r, 0), "3 (`document.exportForScreens`)", "{r}");
    }

    /// A source file that does not open, which the batch opens itself, gives the open's own error
    /// with no step number.
    #[test]
    fn a_source_that_does_not_open_names_no_step() {
        let src = tmp("step-number-bad-src");
        std::fs::write(src.join("a.svg"), "not an svg").unwrap();
        let mut s = Session::new();
        let r = s.execute("action.batch", &json!({"folder": src.to_string_lossy(), "commands": open_then_failing_align()})).unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let e = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(!e.is_empty() && !e.contains("action step") && !e.contains("batch step"), "{r}");
    }

    /// A `prefs.import` step, which `command.batch` does not run, is refused before any file opens.
    #[test]
    fn a_prefs_import_step_is_refused_before_any_file_opens() {
        let src = tmp("step-number-prefs-src");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let p = json!({"folder": src.to_string_lossy(), "commands": [{"command": "object.unlockAll"}, {"command": "prefs.import", "params": {}}]});
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("action step 2 (`prefs.import`) failed: `prefs.import` runs on its own, not as a batch step"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
    }

    #[test]
    fn invalid_specimen_sizes_are_refused_before_any_batch_step_runs() {
        let src = tmp("invalid-specimen-sizes-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = vectorcraft_testkit::TempDir::new("invalid-specimen-sizes-dest");
        let first_output = dest.join("art.svg");
        let mut s = Session::new();
        let specimen = json!({"sizes": [12, 12]});
        let own = crate::font_specimen::command(&mut s, &specimen).unwrap_err();
        let p = json!({
            "folder": src,
            "commands": [
                {"command": "document.export", "params": {"format": "svg", "path": first_output}},
                {"command": crate::font_specimen::COMMAND, "params": specimen},
            ],
        });
        let result = s.execute("action.batch", &p);
        assert!(!first_output.exists(), "the earlier export ran");
        assert!(s.active().is_none(), "a source file was opened");
        assert_eq!(
            result.unwrap_err().to_string(),
            format!("invalid parameters for `action.batch`: action step 2 (`document.exportFontSpecimen`) failed: {own}")
        );
    }

    #[test]
    fn batch_accepts_null_and_omitted_specimen_params() {
        for step in [json!({"command": crate::font_specimen::COMMAND, "params": null}), json!({"command": crate::font_specimen::COMMAND})] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
            let params = json!({"source": "datasets", "commands": [step]});
            let result = s.execute("action.batch", &params);
            assert!(result.is_ok(), "{step}: {result:?}");
            let result = result.unwrap();
            assert_eq!(
                result["processed"][0]["error"],
                "action step 1 (`document.exportFontSpecimen`) failed: invalid parameters for `document.exportFontSpecimen`: Specify a font family."
            );
        }
    }

    #[test]
    fn invalid_font_options_are_refused_before_any_batch_step_runs() {
        let src = tmp("invalid-font-options-src");
        let drawing = write_svg(&src, "a.svg", "#f00");
        let dest = vectorcraft_testkit::TempDir::new("invalid-font-options-dest");
        let first_output = dest.join("art.svg");
        let mut direct = Session::new();
        direct.execute("document.open", &json!({"path": drawing})).unwrap();
        for (command, params, message) in [
            (crate::font_specimen::COMMAND, json!({"baseline": 1001}), "Use an integer baseline from 0 to 1,000."),
            (crate::font_specimen::COMMAND, json!({"margin": "50"}), "Use an integer margin from 0 to 500."),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\n"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            ("document.exportFont", json!({"format": "ttf", "margin": 501}), "Use an integer margin from 0 to 500."),
            ("document.exportFont", json!({"format": "ttf", "autoSpace": 1}), "autoSpace must be a boolean."),
            ("document.exportFont", json!({"format": "ttf", "acknowledgeLoss": "true"}), "acknowledgeLoss must be a boolean."),
            ("document.exportFont", json!({"format": "unknown"}), "Unknown font format."),
            (
                "document.exportFont",
                json!({"format": "web", "family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\r"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                "document.exportFont",
                json!({"format": "png", "family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\n"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                "document.exportFont",
                json!({"format": "csv", "family": "Proof", "sequence": "A", "sample": ("A".repeat(81))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Bad/Name", "sequence": "A"}),
                "Use 1 to 48 letters A to Z, digits, spaces or hyphens for the family.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "pairs": "AV nope"}),
                "Enter pairs as AV -60, To -30 using mapped characters.",
            ),
            ("document.exportFontFeatures", json!({"sequence": "A", "pairs": "AV nope"}), "Enter pairs as AV -60, To -30 using mapped characters."),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewWeight": 399}}),
                "Use a preview weight from 400 to 900 and an alternate index from 0 to 32.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewAlternate": 33}}),
                "Use a preview weight from 400 to 900 and an alternate index from 0 to 32.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewWidth": 74}}),
                "Use a preview width from 75 to 100 and a slant from -12 to 0. Start a slant axis with upright outlines.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewSlant": 1}}),
                "Use a preview width from 75 to 100 and a slant from -12 to 0. Start a slant axis with upright outlines.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewFeatures": ["liga"]}}),
                "Choose distinct OpenType preview tags.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewFeatures": ["smcp", "smcp"]}}),
                "Choose distinct OpenType preview tags.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"italicAngle": -12}}),
                "Use an angle from -45 to 45 degrees for italic styles.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"metadata": {"vendorUrl": "ftp://example.com"}}}),
                "Use absolute HTTP or HTTPS URLs in font metadata.",
            ),
            ("document.exportFont", json!({"format": "ttf", "family": "Proof", "path": " "}), "Specify a nonempty path."),
            (crate::font_specimen::COMMAND, json!({"family": "Proof", "path": ""}), "Specify a nonempty path."),
            ("document.exportFontCollection", json!({}), "Specify a font collection format."),
            ("document.exportFontCollection", json!({"format": "ttf"}), "Choose TTC or OTC for a font collection."),
            ("document.exportFontCollection", json!({"format": "ttc", "acknowledgeLoss": "true"}), "acknowledgeLoss must be a boolean."),
            ("document.exportFontCollection", json!({"format": "otc", "documents": [0, 0]}), "List each drawing once."),
            ("document.exportFontCollection", json!({"format": "ttc", "path": " "}), "Specify a nonempty path."),
        ] {
            let mut batch = Session::new();
            let result = batch.execute(
                "action.batch",
                &json!({
                    "folder": src,
                    "commands": [
                        {"command": "document.export", "params": {"format": "svg", "path": first_output}},
                        {"command": command, "params": params},
                    ],
                }),
            );
            assert!(!first_output.exists(), "the earlier export ran before rejecting {command} with {params}");
            assert!(batch.active().is_none(), "a source file was opened");
            let own = direct.execute(command, &params).unwrap_err().to_string();
            assert_eq!(own, format!("invalid parameters for `{command}`: {message}"));
            assert_eq!(result.unwrap_err().to_string(), format!("invalid parameters for `action.batch`: action step 2 (`{command}`) failed: {own}"));
        }
    }

    #[test]
    fn a_blank_font_path_passes_the_batch_checks_only_when_override_export_replaces_it() {
        use super::super::super::params::check_params;
        for (command, params) in [
            ("document.exportFont", json!({"format": "ttf", "family": "Proof", "path": " "})),
            (crate::font_specimen::COMMAND, json!({"family": "Proof", "path": " "})),
            ("document.exportFontCollection", json!({"format": "ttc", "path": " "})),
        ] {
            let step = json!({"command": command, "params": params});
            let batch = |extra: Value| {
                let mut p = json!({"source": "datasets", "commands": [step.clone()]});
                p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                check_params("action.batch", &p)
            };
            assert!(batch(json!({"destinationFolder": "out"})).is_ok(), "{command}");
            assert!(batch(json!({"destinationFolder": "out", "overrideExport": true})).is_ok(), "{command}");
            assert!(batch(json!({"destinationFolder": "out", "overrideExport": false})).is_err(), "{command}");
            assert!(batch(json!({})).is_err(), "{command}");
        }
    }

    #[test]
    fn batch_writes_a_specimen_whose_blank_path_override_export_replaces() {
        let dest = vectorcraft_testkit::TempDir::new("batch-specimen-blank-path");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let specimen = json!({"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12], "path": " "}});
        let result = s
            .execute(
                "action.batch",
                &json!({"source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": [specimen]}),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert!(std::fs::read(dest.join("Alpha.pdf")).unwrap().starts_with(b"%PDF-"), "{result}");
    }

    /// Each step the checks before the batch refuse is named by its place in `commands`, from 1,
    /// as a step that fails as it runs is, and no source file is opened.
    #[test]
    fn a_refused_step_is_named_by_its_place_from_1() {
        let src = tmp("step-number-refused-src");
        write_svg(&src, "a.svg", "#f00");
        let prefix = "invalid parameters for `action.batch`: ";
        let cases = [
            (json!({"params": {}}), "action step 2 failed: missing `command`"),
            (json!({"command": "select.al"}), "action step 2 (`select.al`) failed: unknown command `select.al`; did you mean `select.all`?"),
            (json!({"command": "command.batch", "params": {"commands": []}}), "action step 2 (`command.batch`) failed: batches cannot nest"),
            (json!({"command": "action.batch", "params": {}}), "action step 2 (`action.batch`) failed: batches cannot nest"),
            (
                json!({"command": "view.saved.new", "params": {"center": [0, 0], "zoom": 0}}),
                "action step 2 (`view.saved.new`) failed: invalid parameters for `view.saved.new`: `zoom` must be a number > 0, not 0",
            ),
        ];
        for (step, want) in cases {
            let mut s = Session::new();
            let p = json!({"folder": src.to_string_lossy(), "commands": [{"command": "object.unlockAll"}, step]});
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert_eq!(e, format!("{prefix}{want}"), "{step}");
            assert!(s.active().is_none(), "{step}: a file was opened");
            assert!(s.journal.is_empty(), "{step}: a step ran");
        }
    }

    /// The parameter check of an `action.batch` names the step whose params it refuses, from 1;
    /// that of a `command.batch` passes the step's error on as it is.
    #[test]
    fn the_parameter_check_names_the_refused_step() {
        let bad_view = json!({"command": "view.saved.new", "params": {"center": [0, 0], "zoom": 0}});
        let commands = json!([{"command": "object.unlockAll"}, {"command": "select.all"}, bad_view]);
        let own = "invalid parameters for `view.saved.new`: `zoom` must be a number > 0, not 0";
        let e = crate::cmd::params::check_params("action.batch", &json!({"commands": commands})).unwrap_err().to_string();
        assert_eq!(e, format!("invalid parameters for `action.batch`: action step 3 (`view.saved.new`) failed: {own}"));
        let e = crate::cmd::params::check_params("command.batch", &json!({"commands": commands})).unwrap_err().to_string();
        assert_eq!(e, own);
    }

    /// The ids of the File menu's Open… and Save in the app (`file.open`, `file.save`) and
    /// `document.close` are not engine commands, so a step with one is refused before the batch
    /// starts, with Override Open and Override Save on or off.
    #[test]
    fn steps_with_ids_that_are_not_engine_commands_are_refused() {
        let src = tmp("step-number-aliases-src");
        write_svg(&src, "a.svg", "#f00");
        for id in ["file.open", "file.save", "document.close"] {
            for overrides in [true, false] {
                let mut s = Session::new();
                let p = json!({
                    "folder": src.to_string_lossy(),
                    "overrideOpen": overrides,
                    "overrideSave": overrides,
                    "commands": [{"command": "object.unlockAll"}, {"command": id, "params": {}}],
                });
                let e = s.execute("action.batch", &p).unwrap_err().to_string();
                assert!(
                    e.starts_with(&format!("invalid parameters for `action.batch`: action step 2 (`{id}`) failed: unknown command `{id}`")),
                    "{e}"
                );
                assert!(s.active().is_none(), "{id}: a file was opened");
            }
        }
    }

    /// `command.batch` keeps its own numbering, from 0, for a step that fails.
    #[test]
    fn command_batch_keeps_its_own_step_numbers() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let e = s
            .execute("command.batch", &json!({"commands": [{"command": "object.unlockAll"}, {"command": "object.align", "params": {}}]}))
            .unwrap_err();
        assert!(e.to_string().starts_with("batch step 1 (`object.align`) failed: "), "{e}");
    }

    /// A step's id in the error is cut short, as an unknown key's is.
    #[test]
    fn a_long_step_id_is_cut_short() {
        let id = "x".repeat(10_000);
        let shown = action_step(0, &id, "why");
        assert!(shown.len() < 1_000, "{}", shown.len());
        assert!(shown.starts_with("action step 1 (`xxx") && shown.ends_with("…`) failed: why"), "{shown}");
        assert_eq!(action_step(usize::MAX, "", "why"), format!("action step {} failed: why", usize::MAX));
    }

    /// Only the error `command.batch` gives for a failed step is read as one.
    #[test]
    fn batch_step_failure_reads_only_a_step_error() {
        assert_eq!(batch_step_failure("batch step 12 (`object.move`) failed: no selection"), Some((12, "object.move", "no selection")));
        for e in [
            "batch step (`object.move`) failed: no selection",
            "batch step 99999999999999999999999 (`object.move`) failed: x",
            "batch step 1 `object.move` failed: x",
            "invalid parameters for `command.batch`: batches cannot nest",
            "batch step 1",
        ] {
            assert_eq!(batch_step_failure(e), None, "{e}");
        }
    }
}
