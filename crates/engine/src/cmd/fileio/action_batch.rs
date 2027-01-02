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
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
use super::super::{ParamsPlace, check_switches, find_command, switch_or};
use super::super::{Result, Session, bad, text_param};
#[cfg(not(target_arch = "wasm32"))]
use super::screens::fold;
#[cfg(not(target_arch = "wasm32"))]
use crate::EngineError;
#[cfg(not(target_arch = "wasm32"))]
use crate::cmd::swatchlib::{concealed_file_name, concealed_library_ids};
#[cfg(not(target_arch = "wasm32"))]
use crate::cmd::webexport::{COLOR_TABLE_EXT, WebPreset};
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
    /// It replays a batch whose `standalonePaints` steps each updated the last color, the last gradient and the recent
    /// colors ([`super::REMEMBERS_EACH_PAINT`]).
    remembers_each_paint: bool,
    /// The presets a Save for Web step can name, read again before each such step.
    web_presets: &'a std::cell::RefCell<Vec<WebPreset>>,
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
    /// document or an existing file a step names, writes into its folder or writes beside its file
    /// ([`exports_write`]), stops the batch before it changes anything.
    /// So does an artboard file of one of those documents when a step without a `path` or, with `closes`, Save
    /// and Close saves them over their own files ([`saves_in_place`]).
    /// A folder export that `redirected` names writes into a folder the batch makes, not into its own.
    fn create(&self, s: &Session, sources: &[String], steps: &[Value], closes: bool, redirected: impl Fn(&Value) -> bool) -> Result<()> {
        let path = Path::new(&self.path);
        let open = s.documents().iter().flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()]).flatten();
        let documents: Vec<&Path> = open.chain(sources.iter().map(String::as_str)).map(Path::new).collect();
        if documents.iter().any(|file| same_file(path, file)) {
            return Err(bad("action.batch", "`errorLogPath` names a source file or the file of an open document"));
        }
        let named = step_paths(steps).iter().any(|file| same_file(path, Path::new(&super::absolute_path(file))));
        let own_steps = || steps.iter().filter(|step| !redirected(step));
        let beside_document = || {
            (closes || saves_in_place(own_steps()))
                && ExistingFile::at(path).is_some_and(|existing| documents.iter().any(|file| existing.is_named_after(file)))
        };
        if named || exports_write(s, own_steps(), path) || beside_document() {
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

/// The commands among `steps` and the steps inside them whose id `counts` takes, each with its params, or null for
/// a step without any.
#[cfg(not(target_arch = "wasm32"))]
fn commands_of<'a>(steps: impl Iterator<Item = &'a Value>, counts: impl Fn(&str) -> bool) -> Vec<(&'a str, &'a Value)> {
    let mut commands = Vec::new();
    let mut stack: Vec<_> = steps.map(|step| (step, ParamsPlace::top(None))).collect();
    while let Some((value, place)) = stack.pop() {
        if place.holds_names() {
            continue;
        }
        match value {
            Value::Array(items) => {
                if let [Value::String(id), params @ Value::Object(_)] = items.as_slice() {
                    commands.push((id.as_str(), params));
                }
                let step = ParamsPlace::step(items);
                stack.extend(items.iter().enumerate().map(|(i, item)| (item, place.item(i, step))));
            }
            Value::Object(fields) => {
                let id = fields.get("command").or_else(|| fields.get("id")).and_then(Value::as_str);
                commands.extend(id.map(|id| (id, fields.get("params").unwrap_or(&Value::Null))));
                let carried = ParamsPlace::carried(fields);
                stack.extend(fields.iter().map(|(key, field)| (field, place.member(key, carried).0)));
            }
            _ => {}
        }
    }
    commands.retain(|(id, _)| counts(id));
    commands
}

/// Whether `id` is a save or an export that can write other files beside the one at its `path`: a file for
/// each artboard or slice, the images of a page, a style sheet or a drawing, or an image map.
#[cfg(not(target_arch = "wasm32"))]
fn writes_beside_path(id: &str) -> bool {
    matches!(id, "document.save" | "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate" | "css.export")
        || (redirects_export_file(id) && !exports_font_file(id) && id != CUT_EXPORT)
}

/// Whether a save among `steps` gives no `path`, so that it saves the document over its own file, with its artboard
/// files beside it.
#[cfg(not(target_arch = "wasm32"))]
fn saves_in_place<'a>(steps: impl Iterator<Item = &'a Value>) -> bool {
    let named = |params: &Value| params["path"].as_str().is_some_and(|path| !path.is_empty());
    commands_of(steps, |id| id == "document.save").iter().any(|(_, params)| !named(params))
}

/// Whether `id` writes a single file for its `path`, adding an extension of its own when needed.
#[cfg(not(target_arch = "wasm32"))]
fn only_adds_extension(id: &str) -> bool {
    matches!(id, COLOR_TABLE | "links.unembed")
}

/// Whether an export among `steps` can write the existing file `file` in the folder its params or its
/// export preset give, a save or an export beside the file at its `path`, or a step at its `path` with
/// an extension added ([`only_adds_extension`]). Paired PDFs are known by
/// name, and a package by its folder. The other steps name their files after the art of each source, so a file
/// counts there when it has an extension the step writes and is where it puts its files.
#[cfg(not(target_arch = "wasm32"))]
fn exports_write<'a>(s: &Session, steps: impl Iterator<Item = &'a Value>, file: &Path) -> bool {
    use super::{
        mesh3d::EXTENSIONS_3D,
        screens::{PRESET_IMPORT, PRESET_SAVE, writes_extension},
    };
    use crate::cmd::paired_pdf;

    let Some(existing) = ExistingFile::at(file) else { return false };
    let changes_presets = |id: &str| matches!(id, PRESET_SAVE | PRESET_IMPORT);
    let writes = |id: &str| exports_folder(id) || writes_beside_path(id) || only_adds_extension(id) || id == PACKAGE;
    let commands = commands_of(steps, |id| writes(id) || changes_presets(id));
    let (changes, exports): (Vec<_>, Vec<_>) = commands.into_iter().partition(|(id, _)| changes_presets(id));
    exports.into_iter().any(|(id, params)| match id {
        paired_pdf::CMD => paired_pdf::files(params).is_ok_and(|files| files.iter().any(|f| same_file(file, f))),
        "assets.export3D" => existing.is_written(params, 1..=1, &|ext| EXTENSIONS_3D.contains(&ext)),
        // Each source adds the settings it remembers, so any format and any folder layout counts.
        "assets.export" => existing.is_written(params, 1..=3, &writes_extension),
        "document.exportForScreens" => existing.is_written_for_screens(s, params, &changes),
        PACKAGE => existing.is_in_package(params),
        id if only_adds_extension(id) => existing.is_path_with_extension(id, params),
        _ => existing.is_beside_path(params),
    })
}

/// A file that is there, by the path given and by the one with links followed.
#[cfg(not(target_arch = "wasm32"))]
struct ExistingFile {
    names: Vec<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ExistingFile {
    /// The file `file`; `None` when there is none.
    fn at(file: &Path) -> Option<Self> {
        let real = || crate::cmd::findfiles::real_path(file).ok();
        file.is_file().then(|| Self { names: std::iter::once(file.to_path_buf()).chain(real()).collect() })
    }

    /// Whether a name of the file has an extension that `format` takes, in lower case, and is inside
    /// `folder` as deep as `depths` ([`is_in_folder`]). Any folder will do for `None`.
    fn is_in(&self, folder: Option<&Path>, depths: &RangeInclusive<usize>, format: &dyn Fn(&str) -> bool) -> bool {
        self.names.iter().any(|name| {
            let ext = name.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
            format(&ext) && folder.is_none_or(|folder| is_in_folder(name, folder, depths))
        })
    }

    /// Whether an export with the `folder` and `zip` of `params` can write the file. A ZIP is written into
    /// the folder itself, and the files in it are not written.
    fn is_written(&self, params: &Value, depths: RangeInclusive<usize>, format: &dyn Fn(&str) -> bool) -> bool {
        let Some(folder) = path_param(params, "folder") else { return false };
        if params["zip"] == true { self.is_in(Some(&folder), &(1..=1), &|ext| ext == "zip") } else { self.is_in(Some(&folder), &depths, format) }
    }

    /// Whether a `document.exportForScreens` step with `params` can write the file, in a batch whose steps
    /// `changes` save or import export presets.
    fn is_written_for_screens(&self, s: &Session, params: &Value, changes: &[(&str, &Value)]) -> bool {
        use super::screens;

        let Some(possible) = screens::with_changed_presets(s, params, changes) else {
            // An imported preset can give any format, any folder layout and, when the step has no `folder`, any
            // folder. A `folder` of the step wins over the preset's, also one that names none: no file is written then.
            if params.get("folder").is_some() {
                return self.is_written(params, 1..=3, &screens::writes_extension);
            }
            let zip = params["zip"] == true;
            return self.is_in(None, &(1..=3), &|ext| if zip { ext == "zip" } else { screens::writes_extension(ext) });
        };
        possible.iter().any(|params| {
            let (Ok(rows), Ok(depth)) = (screens::row_extensions(s, params), screens::folder_depth(params)) else { return false };
            self.is_written(params, depth..=depth, &|ext| rows.contains(&ext))
        })
    }

    /// Whether the file is one that a save or an export with the `path` of `params` can write beside it, or
    /// in a folder there as a page's images are ([`writes_beside_path`]), or has the name of that
    /// `path` with an extension added or an artboard's name ([`Self::is_named_after`]).
    fn is_beside_path(&self, params: &Value) -> bool {
        let Some(path) = path_param(params, "path") else { return false };
        let template = |ext: &str| super::format(ext).is_some_and(|f| f.id == "template");
        let written = |ext: &str| super::screens::writes_at_path(ext) || template(ext) || matches!(ext, "html" | "map");
        self.names.iter().any(|name| {
            let ext = name.extension().map(|ext| ext.to_string_lossy()).unwrap_or_default();
            same_file(name, Path::new(&format!("{}.{ext}", path.to_string_lossy())))
        }) || path.parent().is_some_and(|folder| self.is_in(Some(folder), &(1..=2), &written))
            || self.is_named_after(&path)
    }

    /// Whether the file is in the folder of `path`, with its extension and its name, then `-` or `_` and more. The
    /// artboard files of an export to `path` are named so, whatever extension that is.
    fn is_named_after(&self, path: &Path) -> bool {
        let folded = |text: &std::ffi::OsStr| fold(&text.to_string_lossy());
        let parts = |file: &Path| Some((folded(file.file_stem()?), file.extension().map(folded)));
        let (Some((stem, ext)), Some(folder)) = (parts(path), path.parent()) else { return false };
        let follows = |name: &Path| {
            parts(name).is_some_and(|(name, of)| of == ext && name.strip_prefix(&stem).is_some_and(|rest| rest.starts_with(['-', '_'])))
        };
        self.names.iter().any(|name| follows(name) && is_in_folder(name, folder, &(1..=1)))
    }

    /// Whether the file is in a package that a `file.package` step with `params` can write: in the folder with its
    /// `name`, else in any `<document> Folder`, or in the `Links` or `Fonts` folder there.
    fn is_in_package(&self, params: &Value) -> bool {
        let Some(folder) = params["folder"].as_str() else { return false };
        if crate::cmd::package::check_name(params).is_err() {
            return false;
        }
        // An empty `folder` is the working directory, as for the step.
        let folder = PathBuf::from(super::absolute_path(if folder.is_empty() { "." } else { folder }));
        let packages: Vec<PathBuf> = match params["name"].as_str() {
            Some(name) => vec![folder.join(name)],
            None => {
                // The packages of a folder that can't be looked through are not known, and one may link to the file.
                if crate::file_access::check_read(&folder.to_string_lossy()).is_err() {
                    return true;
                }
                let entries = match std::fs::read_dir(&folder) {
                    Ok(entries) => entries,
                    // No folder there, so no package in it.
                    Err(e) => return !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory),
                };
                let mut packages = Vec::new();
                for entry in entries {
                    let Ok(entry) = entry else { return true };
                    let name = entry.file_name();
                    if name.to_string_lossy().to_lowercase().ends_with(" folder") {
                        packages.push(folder.join(name));
                    }
                }
                packages
            }
        };
        let holds = |dir: &Path| self.is_in(Some(dir), &(1..=1), &|_| true);
        packages.iter().any(|package| holds(package) || holds(&package.join("Links")) || holds(&package.join("Fonts")))
    }

    /// Whether the file is at the `path` of `params` with an extension the command can add, including
    /// when that path is a link to the file. The path as given is checked separately by the batch.
    fn is_path_with_extension(&self, id: &str, params: &Value) -> bool {
        let Some(path) = params["path"].as_str().filter(|path| !path.trim().is_empty()) else { return false };
        let is_file = |ext| {
            let added = super::absolute_path(&format!("{path}.{ext}"));
            self.names.iter().any(|name| same_file(name, Path::new(&added)))
        };
        match id {
            COLOR_TABLE => Path::new(path).extension().is_none() && is_file(COLOR_TABLE_EXT),
            "links.unembed" => super::extension(path).is_empty() && crate::cmd::links::stored_extensions().any(is_file),
            _ => false,
        }
    }
}

/// The file or folder that the param `key` of `params` names, as an absolute path.
#[cfg(not(target_arch = "wasm32"))]
fn path_param(params: &Value, key: &str) -> Option<PathBuf> {
    params[key].as_str().filter(|path| !path.is_empty()).map(|path| PathBuf::from(super::absolute_path(path)))
}

/// Whether a suffix of `file` with a name count in `depths` opens that file in `folder` too, also
/// through a link to it or to a subfolder.
#[cfg(not(target_arch = "wasm32"))]
fn is_in_folder(file: &Path, folder: &Path, depths: &RangeInclusive<usize>) -> bool {
    let above = file.ancestors().skip(1).take(*depths.end()).skip(*depths.start() - 1);
    above.filter_map(|above| file.strip_prefix(above).ok()).any(|below| same_file(file, &folder.join(below)))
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
/// and `ς` give one group), and with each accent apart from its letter ([`fold`]). Names that a folder
/// may open as one file, such as names that differ only in case, fall in one group; [`same_file`]
/// then tells whether they are one file.
#[cfg(not(target_arch = "wasm32"))]
fn written_key(path: &std::path::Path) -> String {
    use crate::cmd::findfiles::real_path;

    let real = real_path(path).unwrap_or_else(|_| {
        let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        let folder = real_path(folder).or_else(|_| std::path::absolute(folder)).unwrap_or_else(|_| folder.to_path_buf());
        folder.join(path.file_name().unwrap_or_default())
    });
    fold(&real.to_string_lossy().to_lowercase().to_uppercase())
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
    let web_presets = std::cell::RefCell::new(s.web_presets());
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
        remembers_each_paint: s.replaying() && p[super::REMEMBERS_EACH_PAINT] == true,
        web_presets: &web_presets,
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
    if !s.replaying() && !s.previewing && super::batch::has_standalone_paints(cmds) {
        s.note_journal(super::REMEMBERS_EACH_PAINT, json!(true));
    }
    Ok(result)
}

/// The `warning` of a Data Sets batch for which [`batch_overwrites_one_file`] holds.
#[cfg(not(target_arch = "wasm32"))]
const ONE_FILE_WARNING: &str = "each data set saves over the same file, which keeps only the last data set";

/// Save for Web, whose settings give the file its extension.
const WEB_EXPORT: &str = "document.exportForWeb";

/// Save Color Table of Save for Web.
const COLOR_TABLE: &str = "document.exportForWeb.saveColorTable";

/// Export Cut File, whose machine or language gives the file its extension.
const CUT_EXPORT: &str = "cut.export";

/// Package, which names its folder after the document unless it is given a name.
const PACKAGE: &str = "file.package";

/// Whether an `action.batch` with params `p` plays on data sets of the open document in `s` and
/// writes each data set to the same file. Save and Close saves the open document over its own file
/// after every data set, unless a Save step that Override Save points into `destinationFolder`
/// first makes each data set's file the document's own and no step can switch to another document
/// ([`saves_move_to_each_file`]). A step that the batch does not point into `destinationFolder` writes the
/// same file every time when it writes one: a Save, Save As, Save a Copy, Save as Template, Export,
/// Export Selection, Export Font, Export Font Features, Export Font Collection, Export Font Specimen, PDF, EPS, DXF, Save for Web, Save for Office
/// Documents, Export Cut File, Export CSS, Save Color Table, Unembed or Print step that gives a `path` (Print with `maxPages: 0` only counts pages);
/// a Compare with Image step that gives a `diffPath`; a Package step that gives a `folder` (even an empty string),
/// unless it uses the document's name and a Save step before it gives each data set its own document file in the same way;
/// a Save step without a `path` when the document has a file of its own (saved, and not converted from an older version or restored by
/// Data Recovery) and the step gives no `format` or
/// the document's own; a Save step that puts the document back into the library graphic or text item it
/// was opened from ([`super::saves_library_graphic`]); an Export for Screens step whose `folder`, given or from its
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
    let closes = matches!(text_param(p, "destination", "action.batch"), Ok(Some("saveAndClose")));
    if closes && !saves_move_to_each_file(steps, steps.len(), save) {
        return true;
    }
    // The format of the open document's own file, which a Save step without a `path` writes.
    let own_format = s.active().filter(|st| st.path.is_some() && !st.converted && !st.recovered).map(|st| st.format);
    let names = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    steps.iter().enumerate().any(|(at, c)| {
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
            // The batch does not point these into `destinationFolder`: pictures that a style sheet
            // refers to are named after the objects, a color table goes with an image, an unembedded image
            // is linked at its path, and a print is no export.
            "css.export" | COLOR_TABLE | "links.unembed" => path,
            // The picture of the differences from the image at `path`.
            "document.compare" => names(params.get("diffPath")),
            PACKAGE => package_overwrites_one_file(&params, steps, at, save),
            "file.print" => path && params.get("maxPages").and_then(Value::as_u64) != Some(0),
            // Override Export gives a folder export a folder for each data set; otherwise its `folder` stays.
            "document.exportForScreens" => !export && super::screens::with_preset(s, &params).is_ok_and(|p| names(p.get("folder"))),
            // Asset exports use the step's folder. Paired PDFs refuse to replace existing files.
            "assets.export" | "assets.export3D" => !export && names(params.get("folder")),
            _ => false,
        }
    })
}

/// Whether the Package step with `params` at the index `at` of `steps` writes the same folder on disk for each data set:
/// its name is fixed, or no save before it gives the document another file name (`save`: Override Save applies). After a
/// save that comes later, the document still has the last data set's file name when the next one is packaged. A step
/// whose `folder` or `name` the command refuses writes nothing.
fn package_overwrites_one_file(params: &Value, steps: &[Value], at: usize, save: bool) -> bool {
    let (Ok(Some(_)), Ok(name)) = (text_param(params, "folder", PACKAGE), text_param(params, "name", PACKAGE)) else { return false };
    super::super::package::check_name(params).is_ok() && (name.is_some() || !saves_move_to_each_file(steps, at, save))
}

/// Is `id` an export that writes a file at its `path`, which Override Export points into the
/// destination folder? A Save for Web step that writes more files than one gets a folder of its own
/// there ([`web_output`]).
fn redirects_export_file(id: &str) -> bool {
    matches!(
        id,
        "document.export"
            | "document.exportSelection"
            | "document.exportPdf"
            | "document.exportEps"
            | "document.exportDxf"
            | WEB_EXPORT
            | "document.exportForOffice"
            | CUT_EXPORT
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

/// Whether the first `before` of `steps` hold a Save, Save As or `document.save` step that Override
/// Save points at each data set's own file in the destination folder (`redirected`). Such a step makes
/// that file the document's own, so what comes after it, as Save and Close does, uses each data set's own
/// file. Not when any of `steps` can make another document the active one: the save may then be that
/// document's, also for the next data set. The batch skips `document.open` steps.
fn saves_move_to_each_file(steps: &[Value], before: usize, redirected: bool) -> bool {
    let switches = |c: &Value| c["command"].as_str().is_some_and(|id| id != "document.open" && crate::action_art::changes_document(id));
    redirected && steps.iter().take(before).any(|c| retargeting_save(c, true)) && !steps.iter().any(switches)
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
    /// `warnings` starts with the file's opening warnings and also collects placement warnings.
    fn place(&self, s: &mut Session, label: &str, path: &str, warnings: &mut Vec<String>, played: Result<Value>) -> Result<Value> {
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
            let (id, mut added) = crate::cmd::place::add_group(s, label, group, &before, C)?;
            added.retain(|warning| !warnings.contains(warning));
            warnings.append(&mut added);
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
        log.create(s, &files, run.steps, run.destination == "saveAndClose", |step| redirects(run, step))?;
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
        let pick = |st: &crate::DocState, picker: &mut StemPicker| {
            if let Some(same) = same {
                same.source.set(Some(st.uid));
            }
            let doc = &st.doc;
            let outputs = dataset_output_extensions(&run, doc, &remembered_options(st, &ext), &ext);
            // Only the source file itself may be replaced by its own output ([`same_entry`]).
            let existing = |stem: &str| {
                dataset_existing_outputs(run.dest_folder, stem, &outputs, doc).iter().any(|out| !same_entry(out, std::path::Path::new(path)))
            };
            let stem = picker.pick(&base, |stem| output_names(run.dest_folder, stem, &outputs, doc), existing, own.as_deref());
            (stem, outputs.iter().any(|output| output.folder))
        };
        let guard = kept.as_ref().map(|kept| KeptFiles::guard(kept, Some(path)));
        if let Some(log) = log {
            log.start(path);
        }
        let (open, result) = process_one_file(s, &run, &places, path, (&mut picker, pick), guard, &mut written);
        picker.written.extend(written.iter().cloned());
        // A file that stays open shows its own missing links; a placed one is closed, failed or not.
        let mut warnings = same.map(|_| open_warnings(&open)).unwrap_or_default();
        let result = match same {
            Some(same) => same.place(s, run.label, path, &mut warnings, result),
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
        // After a save that Override Save points into the folder, Save and Close saves that file.
        let closes = run.destination == "saveAndClose" && !saves_move_to_each_file(run.steps, run.steps.len(), redirected);
        log.create(s, &[], run.steps, closes, |step| redirects(run, step))?;
    }
    let doc_stem = st.path.as_deref().and_then(|p| std::path::Path::new(p).file_stem().and_then(|s| s.to_str())).unwrap_or("Untitled").to_string();
    let saved = remembered_options(st, "vectorcraft");
    let stems = dataset_stems(&names, &doc_stem, run.dataset_file_naming, run, &st.doc, &saved)?;
    let outputs = dataset_output_extensions(run, &st.doc, &saved, "vectorcraft");
    // Reserve every planned stem and output so replacement stems leave later passes room.
    let mut taken: HashSet<_> = stems.iter().map(|stem| fold(stem)).collect();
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
        let mut planned_folder = outputs.iter().any(|output| output.folder);
        let replacement;
        if let Some(st) = s.active() {
            let doc = &st.doc;
            let outputs = dataset_output_extensions(&run, doc, &remembered_options(st, "vectorcraft"), "vectorcraft");
            let output_names = |stem: &str| output_names(run.dest_folder, stem, &outputs, doc);
            if output_names(stem).iter().any(|name| written.contains(name)) {
                let base = dataset_stem_base(name, &doc_stem, run.dataset_file_naming, i);
                replacement = free_dataset_stem(&base, |candidate| {
                    candidate == base.as_str()
                        || taken.contains(&fold(candidate))
                        || output_names(candidate).iter().any(|name| reserved.contains(name) || written.contains(name))
                        || dataset_output_exists(run.dest_folder, candidate, &outputs, doc)
                })?;
                taken.insert(fold(&replacement));
                reserved.extend(output_names(&replacement));
                stem = &replacement;
                planned_folder = outputs.iter().any(|output| output.folder);
            }
        }
        if let Some(log) = log {
            log.start(name);
        }
        let own_name = fold(stem);
        let reserved_folder =
            |name: &str| (name != own_name && taken.contains(name)) || (reserved.contains(name) && !(name == own_name && planned_folder));
        let mut pass = || process_one_dataset(s, &run, &places, key, name, (stem, &reserved_folder), &mut written);
        let (selected, result) = match &kept {
            Some(kept) => crate::file_access::with_write_guard(KeptFiles::guard(kept, own.as_deref()), pass),
            None => pass(),
        };
        let with_warnings = |mut row: Value| {
            if let Some(warnings) = selected.get("warnings") {
                row["warnings"] = warnings.clone();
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
                    log.add(name, &error);
                }
                if run.captured.borrow().remaining.is_none() {
                    return Err(e);
                }
                processed.push(with_warnings(json!({"dataset": name, "error": error})));
                if run.stop_on_error {
                    return Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": true}));
                }
            }
        }
    }
    Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": false}))
}

/// Whether `a` and `b` name the same directory entry: the same name listed in the same folder
/// ([`listed_name`]). Two names with the same key ([`fold`]) are two files on a file system that
/// tells them apart, and one entry on a volume that takes both for one name. A link to a file, hard
/// or symbolic, is an entry of its own.
#[cfg(not(target_arch = "wasm32"))]
fn same_entry(a: &std::path::Path, b: &std::path::Path) -> bool {
    let (Some((dir, a)), Some((other, b))) = (named_entry(a), named_entry(b)) else { return false };
    if dir != other {
        return false;
    }
    // One name needs no listing, which the folder's permissions may refuse.
    if a == b {
        return dir.join(a).symlink_metadata().is_ok();
    }
    listed_name(&dir, a).is_some_and(|a| listed_name(&dir, b) == Some(a))
}

/// The folder that holds `path`, with its links followed, and the name `path` gives in it.
#[cfg(not(target_arch = "wasm32"))]
fn named_entry(path: &std::path::Path) -> Option<(std::path::PathBuf, &std::ffi::OsStr)> {
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    Some((std::fs::canonicalize(dir).ok()?, path.file_name()?))
}

/// The name the folder `dir` lists for the entry `name` names in it: `name` itself when the folder
/// lists it, else the one listed name with the same key ([`fold`]), on a volume that ignores case or
/// takes a composed and a decomposed accent for one. Where the folder lists several with that key, the
/// one that differs from `name` only in case. None when there is no entry by that name. A link that
/// leads nowhere is an entry.
#[cfg(not(target_arch = "wasm32"))]
fn listed_name(dir: &std::path::Path, name: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    dir.join(name).symlink_metadata().ok()?;
    let key = fold(&name.to_string_lossy());
    let mut others = Vec::new();
    for listed in std::fs::read_dir(dir).ok()?.flatten().map(|entry| entry.file_name()) {
        if listed == name {
            return Some(listed);
        }
        if fold(&listed.to_string_lossy()) == key {
            others.push(listed);
        }
    }
    if others.len() > 1 {
        let lower = name.to_string_lossy().to_lowercase();
        others.retain(|listed| listed.to_string_lossy().to_lowercase() == lower);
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
            // `own_target` has its links followed and `path` may not, so they are compared as entries.
            let names = |file: &std::path::Path| file == target.as_path() || same_entry(&key, file);
            // A folder there, or a link to one, is not replaced: a write into it is checked on its own.
            match target.symlink_metadata() {
                Err(_) => new.push(key),
                Ok(meta) if meta.is_dir() || self.wrote(&key) => {}
                Ok(meta) if meta.is_symlink() && std::fs::metadata(target).is_ok_and(|m| m.is_dir()) => {}
                Ok(_) if own.is_some_and(names) || own_target.is_some_and(names) => {}
                Ok(_) => {
                    return Err(format!("{} was in the destination folder before the batch, which does not replace it", name.to_string_lossy()));
                }
            }
        }
        self.written.borrow_mut().extend(new);
        Ok(())
    }

    /// Whether the batch wrote the file `key` names: by that name, or by another spelling of it
    /// with the same key ([`fold`]) that names the same entry ([`same_entry`]).
    fn wrote(&self, key: &std::path::Path) -> bool {
        let written = self.written.borrow();
        let folded = |path: &std::path::Path| fold(&path.to_string_lossy());
        if written.contains(key) {
            return true;
        }
        let own = folded(key);
        written.iter().any(|w| folded(w) == own && same_entry(w, key))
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

/// The keys ([`fold`]) of the names of the files and folders that a source with the stem `stem`
/// writes into the destination folder ([`dataset_output_paths`]), artboard files included.
#[cfg(not(target_arch = "wasm32"))]
fn output_names(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<String> {
    dataset_output_paths(folder, stem, outputs, doc).iter().filter_map(|path| path.file_name().and_then(|name| name.to_str()).map(fold)).collect()
}

/// When the file at `path` is inside `folder`: the key ([`fold`]) of the name of the file, when it is
/// directly inside, or of the subfolder of `folder` that holds it, and whether it is the file's own.
#[cfg(not(target_arch = "wasm32"))]
fn name_in_folder(path: &str, folder: Option<&str>) -> Option<(String, bool)> {
    let folder = std::fs::canonicalize(folder?).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    let mut parts = path.strip_prefix(&folder).ok()?.components();
    let first = fold(parts.next()?.as_os_str().to_str()?);
    Some((first, parts.next().is_none()))
}

/// Picks the stem of each folder source in turn: its name, with `-2`, `-3`… after it when an
/// earlier source used it or when one of the files or the folder it writes has the name of a file
/// or folder an earlier source wrote (`a.svg` writes the file `a.svg`, so the Export for Screens
/// folder of `a.svg.svg` is `a.svg-2`), a name in `written` from the start (the source files and
/// subfolders in the destination folder) other than its own file's, or the name of a file or folder
/// already in the destination folder other than the source file itself. Names are compared by their
/// keys ([`fold`]).
#[cfg(not(target_arch = "wasm32"))]
struct StemPicker {
    stems: std::collections::HashSet<String>,
    written: std::collections::HashSet<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl StemPicker {
    /// `names` gives the keys ([`fold`]) of the names a stem writes, `existing` whether one of them,
    /// other than the source file itself, is already in the destination folder; `own` is the key of
    /// the source's own name.
    fn pick(&mut self, base: &str, names: impl Fn(&str) -> Vec<String>, existing: impl Fn(&str) -> bool, own: Option<&str>) -> String {
        let mut name = base.to_string();
        let mut n = 1usize;
        loop {
            let key = fold(&name);
            let outputs = names(&name);
            if !self.stems.contains(&key) && outputs.iter().all(|f| !self.written.contains(f) || own == Some(f.as_str())) && !existing(&name) {
                self.stems.insert(key);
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
fn play_steps(s: &mut Session, run: &Run<'_>, places: &[usize], source: &str, names: &PassNames<'_>, written: &mut HashSet<String>) -> Result<Value> {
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
    let mut params = json!({"label": run.label, "commands": commands, "requireSavePath": true});
    if run.remembers_each_paint {
        params[super::REMEMBERS_EACH_PAINT] = json!(true);
    }
    let mut assigned: Option<PathBuf> = None;
    let mut web_folders = WebFolders::default();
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
            if step["command"] == WEB_EXPORT {
                // An earlier step may have saved the preset this one names.
                run.web_presets.replace(s.web_presets());
            }
            assigned = s.active().and_then(|st| {
                let sources = s
                    .documents()
                    .iter()
                    .flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()])
                    .flatten()
                    .chain(input.as_deref())
                    .map(Path::new);
                rewrite_paths(run, &st.doc, names, step, written, sources, &mut web_folders)
            });
        }
        Step::Completed(result) => {
            web_folders.pending = None;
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
    if result.is_err()
        && let Some(folder) = run.dest_folder
        && let Some((path, id)) = web_folders.pending
        && file_identity(&path) == Some(id)
        && super::may_write(&path.to_string_lossy()).is_ok()
        && std::fs::remove_dir(&path).is_ok()
    {
        for name in names_in_destination(&path, Path::new(folder)) {
            written.remove(&name);
        }
    }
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
    (picker, stem_for): (&mut StemPicker, impl FnOnce(&crate::DocState, &mut StemPicker) -> (String, bool)),
    guard: Option<crate::file_access::WriteGuard>,
    written: &mut HashSet<String>,
) -> (Value, Result<Value>) {
    let opened = match s.execute("document.open", &json!({"path": path})) {
        Ok(opened) => opened,
        Err(e) => return (Value::Null, Err(e)),
    };
    let ext = super::extension(path);
    let pass = || -> Result<Value> {
        let (stem, planned_folder) = stem_for(s.doc()?, picker);
        let own_name = fold(&stem);
        let reserved = |name: &str| {
            (name != own_name && picker.stems.contains(name)) || (picker.written.contains(name) && !(name == own_name && planned_folder))
        };
        let names = PassNames::new(s, &stem, &ext, &reserved);
        let batch = play_steps(s, run, places, path, &names, written)?;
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
/// ([`capture_keys`]). Returns the selection reply for its warnings, and the result of the pass.
#[cfg(not(target_arch = "wasm32"))]
fn process_one_dataset(
    s: &mut Session,
    run: &Run<'_>,
    places: &[usize],
    key: &str,
    name: &str,
    (stem, reserved): (&str, &dyn Fn(&str) -> bool),
    written: &mut HashSet<String>,
) -> (Value, Result<Value>) {
    let selected = match s.execute("dataset.select", &json!({"name": name})) {
        Ok(selected) => selected,
        Err(e) => return (Value::Null, Err(e)),
    };
    let mut pass = || -> Result<Value> {
        let names = PassNames::new(s, stem, "vectorcraft", reserved);
        let batch = play_steps(s, run, places, key, &names, written)?;
        // Data sets share one open document: write each row out but leave it open for the next.
        finish_destination(s, run, stem, "vectorcraft", key, false, written)?;
        Ok(json!({"dataset": name, "result": batch}))
    };
    (selected, pass())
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
            taken.contains(&fold(candidate))
                || output_names(run.dest_folder, candidate, &outputs, doc).iter().any(|name| reserved.contains(name))
                || dataset_output_exists(run.dest_folder, candidate, &outputs, doc)
        })?;
        taken.insert(fold(&candidate));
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
    /// A folder export writes into the folder `{stem}`. A Save for Web step that writes several files
    /// writes `{stem}.{ext}` and the others there.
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
/// a step or data set that can change the art, when the document has one anywhere. A folder export reserves the folder `{stem}` ([`rewrite_paths`]). The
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
    matches!(id, "document.exportForScreens" | "assets.export" | "assets.export3D" | super::super::paired_pdf::CMD)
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
        switched |= super::batch::can_switch_document(id);
        if in_format(step) && gives_options(step) {
            artboards = selects(&|k: &str| step_value(step, k).cloned()) || (switched && artboards);
        }
    }
    artboards
}

/// The output of a Save for Web or Export Cut File step, whose settings give the file its extension;
/// `None` for another command `id`.
#[cfg(not(target_arch = "wasm32"))]
fn named_by_settings(run: &Run<'_>, id: &str, step: &Value, doc: &vectorcraft_doc::Document) -> Option<DatasetOutput> {
    let params = step.get("params").unwrap_or(&Value::Null);
    match id {
        WEB_EXPORT => Some(web_output(run, params, doc)),
        CUT_EXPORT => Some(DatasetOutput::plain(crate::cmd::cutjob::file_extension(doc, params).into(), false)),
        _ => None,
    }
}

/// The output of a Save for Web step with `params`: the image, or, when the step writes a page or an
/// image for each slice, the folder `{stem}`, which holds them, so that images named after the
/// document's slices are written once for each source.
#[cfg(not(target_arch = "wasm32"))]
fn web_output(run: &Run<'_>, params: &Value, doc: &vectorcraft_doc::Document) -> DatasetOutput {
    let (ext, several) = crate::cmd::webexport::written_at_path(doc, &run.web_presets.borrow(), params);
    DatasetOutput::plain(ext.into(), several)
}

/// The format a save or export step writes: its command's own, else its `format`. `None` when it
/// gives none. A step whose command refuses its `format` gets the format that the command writes
/// for it in a saved step ([`super::export::own_format`]).
#[cfg(not(target_arch = "wasm32"))]
fn step_format<'a>(id: &str, step: &'a Value) -> Option<&'a str> {
    let format = step.get("params").and_then(|p| p.get("format")).and_then(Value::as_str).filter(|f| !f.is_empty());
    match id {
        "document.exportPdf" => Some("pdf"),
        "document.exportEps" => Some("eps"),
        "document.exportDxf" => Some(format.filter(|f| super::format(f).is_some_and(|f| f.id == "dwg")).map_or("dxf", |_| "dwg")),
        "document.exportForOffice" => Some("png"),
        _ => format,
    }
}

/// The unnumbered output of a step that Batch redirects. `settled`: the step writes the art as it is
/// in `doc`, which no step or data set changes before it runs.
#[cfg(not(target_arch = "wasm32"))]
fn redirected_output(run: &Run<'_>, step: &Value, doc: &vectorcraft_doc::Document, default_ext: &str, settled: bool) -> Option<DatasetOutput> {
    let id = step.get("command").and_then(Value::as_str).unwrap_or("");
    if run.override_export && exports_folder(id) {
        return Some(DatasetOutput::plain(String::new(), true));
    }
    let is_save = is_save(step);
    if !(run.override_save && is_save || run.override_export && redirects_export_file(id)) {
        return None;
    }
    if let Some(output) = named_by_settings(run, id, step, doc) {
        return Some(output);
    }
    let format = step_format(id, step);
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
            && matches!(id, "document.export" | "document.exportEps" | "document.exportDxf")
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
    /// One file with the extension `ext`, or with `folder` the folder `{stem}`.
    fn plain(ext: String, folder: bool) -> Self {
        Self { ext, step_number: 1, artboards: false, joiner: "-", folder, picked: Vec::new(), map: None }
    }

    /// The keys ([`fold`]) of the output file names for collision checks, image maps included.
    fn file_names(&self, stem: &str, parts: &[String]) -> Vec<String> {
        let stems = self.file_stems(stem, parts);
        self.extensions().flat_map(|ext| stems.iter().map(move |stem| fold(&format!("{stem}.{ext}")))).collect()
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
            let base_name = fold(&format!("{}.{}", file_step_stem(stem, self.step_number), self.ext));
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

/// Returns the folder `stem` directly inside the destination folder for a folder export.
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
pub(crate) fn normalized_absolute_path(path: &Path) -> Option<PathBuf> {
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
/// then the linked images and image maps the write put beside them (`linked`), each as its key ([`fold`]).
/// A web font package writes one archive, and its `files` lists the archive's members.
#[cfg(not(target_arch = "wasm32"))]
fn written_names(assigned: &Path, result: &Value) -> Vec<String> {
    let path = normalized_absolute_path(assigned);
    let parent = path.as_deref().and_then(Path::parent);
    let beside = |key: &str| -> Option<Vec<String>> {
        let files = result.get(key)?.as_array()?.iter().filter_map(Value::as_str).map(Path::new).filter_map(normalized_absolute_path);
        let files = files.filter(|path| path.parent().is_some_and(|dir| Some(dir) == parent));
        Some(files.filter_map(|path| path.file_name().and_then(|name| name.to_str()).map(fold)).collect())
    };
    let web_package = result.get("format").and_then(Value::as_str) == Some("web");
    let files = if web_package { None } else { beside("files") };
    let mut names = files.unwrap_or_else(|| {
        let name = assigned.file_name().and_then(|name| name.to_str());
        result.get("path").and_then(Value::as_str).and(name).map(fold).into_iter().collect()
    });
    names.extend(beside("linked").unwrap_or_default());
    names
}

/// The keys ([`fold`]) of the names of the file at `path` and of the file it leads to through links, each
/// when it is directly inside `folder`, the destination folder: the folder holding it is `folder`
/// with links followed ([`same_folder`]).
#[cfg(not(target_arch = "wasm32"))]
fn names_in_destination(path: &Path, folder: &Path) -> Vec<String> {
    let name = |path: &Path| {
        let name = fold(path.file_name()?.to_str()?);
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

/// The key ([`fold`]) of the file name of `source` when it is in `folder`. Font and specimen exports protect
/// each open drawing's own file and the file it was read from.
#[cfg(not(target_arch = "wasm32"))]
fn open_font_source(source: &Path, folder: &str) -> Option<String> {
    let resolve_folder = |path: &Path| std::fs::canonicalize(path).ok().or_else(|| normalized_absolute_path(path));
    let folder = resolve_folder(Path::new(folder))?;
    let parent = source.parent()?;
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let parent = resolve_folder(parent)?;
    (parent == folder).then(|| source.file_name().map(|name| fold(&name.to_string_lossy()))).flatten()
}

/// What the files of a pass are named by: the stem picked for its source file or data set, the
/// extension of the Folder destination, and the save options the document remembered for that
/// extension when the pass started ([`remembered_options`]).
#[cfg(not(target_arch = "wasm32"))]
struct PassNames<'a> {
    stem: &'a str,
    ext: &'a str,
    saved: serde_json::Map<String, Value>,
    /// Whether a folder name, given as its key ([`fold`]), is reserved by another pass.
    reserved: &'a dyn Fn(&str) -> bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> PassNames<'a> {
    /// The names and remembered save options at the start of a pass.
    fn new(s: &Session, stem: &'a str, ext: &'a str, reserved: &'a dyn Fn(&str) -> bool) -> Self {
        let saved = s.active().map(|st| remembered_options(st, ext)).unwrap_or_default();
        Self { stem, ext: output_extension(ext), saved, reserved }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct WebFolders {
    /// The first folder this pass created for Save for Web.
    root: Option<(PathBuf, FileIdentity)>,
    /// The folder the current step created, until the step completes.
    pending: Option<(PathBuf, FileIdentity)>,
}

/// Pick a free folder for a Save for Web page or set of slice images. Later pages go inside the
/// first folder this pass made for them. If creation fails, the export reports the error.
#[cfg(not(target_arch = "wasm32"))]
fn web_folder(folder: &str, pass: &PassNames<'_>, step: &Value, written: &mut HashSet<String>, folders: &mut WebFolders) -> Option<PathBuf> {
    let parent = folders.root.as_ref().filter(|(path, id)| path.is_dir() && file_identity(path).as_ref() == Some(id));
    let nested = parent.is_some();
    let parent = parent.map_or(Cow::Borrowed(folder), |(path, _)| path.to_string_lossy());
    let first = if nested { 2 } else { 1 };
    for number in first.. {
        let stem = file_step_stem(pass.stem, number);
        let name = fold(&stem);
        let path = output_folder(&parent, &stem)?;
        if (!nested && ((pass.reserved)(&name) || written.contains(&name))) || !existing_outputs(folder, vec![path.clone()]).is_empty() {
            continue;
        }
        if step.get("fileAccess") != Some(&Value::Bool(false))
            && super::may_write(&path.to_string_lossy()).is_ok()
            && super::create_dir(folder).is_ok()
        {
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    folders.pending = file_identity(&path).map(|id| (path.clone(), id));
                    if !nested {
                        written.insert(name);
                        folders.root.clone_from(&folders.pending);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                _ => {}
            }
        }
        return Some(path);
    }
    None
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
    written: &mut HashSet<String>,
    sources: impl Iterator<Item = &'a Path>,
    web_folders: &mut WebFolders,
) -> Option<PathBuf> {
    let PassNames { stem, ext, ref saved, .. } = *pass;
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
        // An earlier step may have changed the preset or the marks that pick the extension, so the
        // file it now has may not be the one that was free when the stem was picked.
        let settled_late = step["command"] == WEB_EXPORT || step["command"] == CUT_EXPORT;
        let _ = output.number_export(
            stem,
            &parts,
            Some(folder),
            |name| reserved.contains(name) || written.contains(name) || open.iter().any(|open| open == name),
            |path| leads_to_written(path) || settled_late && !existing_outputs(folder, vec![path.to_path_buf()]).is_empty(),
        );
    }
    if output.folder && step["command"] == WEB_EXPORT {
        let inner = web_folder(folder, pass, step, written, web_folders)?;
        return set_output_path(step, folder, stem, &output, Some(inner));
    }
    set_output_path(step, folder, stem, &output, None)
}

/// Point a step at its destination and return the assigned path for file exports and saves.
/// A planned Save for Web folder uses `stem` until the pass assigns `web_dir`.
#[cfg(not(target_arch = "wasm32"))]
fn set_output_path(step: &mut Value, folder: &str, stem: &str, output: &DatasetOutput, web_dir: Option<PathBuf>) -> Option<PathBuf> {
    let (key, path) = if output.folder && step["command"] == WEB_EXPORT {
        let inner = web_dir.or_else(|| output_folder(folder, stem))?;
        ("path", output_path(&inner.to_string_lossy(), stem, &output.ext))
    } else if output.folder {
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

    include!("../../tests/support/cmd/fileio/action_batch/tests.rs");

    fn planned_steps(run: &Run<'_>, doc: &vectorcraft_doc::Document, stem: &str, default_ext: &str) -> Vec<Value> {
        let mut steps = run.steps.to_vec();
        if let Some(folder) = run.dest_folder {
            let (_, outputs) = allocate_outputs(run, doc, &Default::default(), default_ext);
            for (step, output) in steps.iter_mut().zip(outputs) {
                if let Some(output) = output {
                    let _ = set_output_path(step, folder, stem, &output, None);
                }
            }
        }
        steps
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

    /// A log is not written over a file that a folder export writes, which its params do not name.
    #[test]
    fn the_error_log_does_not_replace_a_file_a_folder_export_writes() {
        let out = vectorcraft_testkit::TempDir::new("log-folder-export");
        let folder = out.to_string_lossy();
        std::fs::create_dir_all(out.join("2x/png")).unwrap();
        std::fs::create_dir(out.join("png")).unwrap();
        std::fs::create_dir(out.join("dxf")).unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        let preset = json!({"name": "Icons", "settings": {"formats": [{"format": "png"}], "folder": folder}});
        s.execute("document.exportPresets.save", &preset).unwrap();
        let pdfs = json!({"command": "cut.exportPdfs", "params": {"folder": folder, "name": "Panel.pdf", "cutSuffix": "-knife"}});
        let nested = json!({"command": "script.run", "params": {"actions": [{"steps": [pdfs]}]}});
        let recorded = json!({"command": "script.run", "params": {"actions": [{"steps": [["cut.exportPdfs", pdfs["params"]]]}]}});
        let screens = json!({"command": "document.exportForScreens", "params": {"folder": folder}});
        let sorted = |layout| json!({"command": "document.exportForScreens", "params": {"folder": folder, "folders": layout}});
        let (rows, by_format, by_item, by_both) = (sorted("rows"), sorted("format"), sorted("item"), sorted("itemFormat"));
        let zipped = json!({"command": "document.exportForScreens", "params": {"folder": folder, "folders": "itemFormat", "zip": true}});
        let saved = json!({"command": "document.exportForScreens", "params": {"exportPreset": "Icons"}});
        let assets = json!({"command": "assets.export", "params": {"folder": folder}});
        let meshes = json!({"command": "assets.export3D", "params": {"folder": folder}});
        // The values of a data set are data, and a step whose params are refused writes nothing.
        let values = json!({"command": "dataset.set", "params": {"values": {"Art": pdfs}}});
        let unnamed = json!({"command": "cut.exportPdfs", "params": {"folder": folder}});
        let unknown_preset = json!({"command": "document.exportForScreens", "params": {"folder": folder, "exportPreset": "Missing"}});
        let in_format = |format, layout| {
            let params = json!({"folder": folder, "folders": layout, "formats": [{"format": format}]});
            json!({"command": "document.exportForScreens", "params": params})
        };
        let (drawings, drawings_by_format, vectors) = (in_format("dxf", "none"), in_format("dxf", "format"), in_format("svg", "none"));
        let at = |command, name| json!({"command": command, "params": {"path": out.join(name).to_string_lossy()}});
        let (plan, page) = (at("document.exportDxf", "Plan.dxf"), at("document.exportForWeb", "Page.png"));
        let (copy, font) = (at("file.saveCopy", "Copy.svg"), at("document.exportFont", "Face.otf"));
        let (printed, template) = (at("file.print", "Proof.pdf"), at("file.saveAsTemplate", "Card"));
        let (image, other) = (at("document.export", "Image.jpeg"), at("document.export", "Image.out"));
        for dir in ["Card Folder/Links", "Card Folder/2x", "Final/Links", "2x/Notes Folder"] {
            std::fs::create_dir_all(out.join(dir)).unwrap();
        }
        let package = |params: Value| json!({"command": "file.package", "params": params});
        let (packed, final_pack) = (package(json!({"folder": folder})), package(json!({"folder": folder, "name": "Final"})));
        let (misnamed, returned) = (package(json!({"folder": folder, "name": "a/b"})), package(json!({"name": "Final"})));
        let cases: &[(&Value, &str, bool)] = &[
            (&pdfs, "Panel_print.pdf", true),
            (&pdfs, "Panel-knife.pdf", true),
            (&pdfs, "Panel_cut.pdf", false),
            (&nested, "Panel_print.pdf", true),
            (&recorded, "Panel_print.pdf", true),
            (&rows, "2x/Logo.png", true),
            (&rows, "Logo.png", false),
            (&rows, "2x/png/Logo.png", false),
            (&screens, "Logo.png", true),
            (&screens, "2x/Logo.png", false),
            (&by_format, "png/Logo.png", true),
            (&by_item, "2x/Logo.png", true),
            (&by_both, "2x/png/Logo.png", true),
            (&by_both, "2x/Logo.png", false),
            (&screens, "Logo.txt", false),
            (&screens, "Logo.zip", false),
            (&zipped, "Logo.zip", true),
            (&zipped, "Logo.png", false),
            (&saved, "Logo.png", true),
            (&screens, "Logo.svg", false),
            (&zipped, "2x/Logo.zip", false),
            (&assets, "Logo.svg", true),
            (&assets, "2x/png/Logo.svg", true),
            (&assets, "Logo.dxf", true),
            (&assets, "Logo.dwg", vectorcraft_cad::dwg::DECODES),
            (&assets, "Logo.txt", false),
            (&meshes, "Box.mtl", true),
            (&meshes, "2x/Box.mtl", false),
            (&values, "Panel_print.pdf", false),
            (&unnamed, "Panel_print.pdf", false),
            (&unknown_preset, "Logo.png", false),
            (&sorted("sideways"), "Logo.png", false),
            // The images that a drawing links to are written beside it, but not beside other files.
            (&drawings, "a1b2.png", true),
            (&drawings, "dxf/a1b2.png", false),
            (&drawings_by_format, "dxf/a1b2.jpg", true),
            (&drawings, "a1b2.svg", false),
            (&vectors, "a1b2.png", false),
            // A save or an export to a path writes artboard files, images and image maps beside its file.
            (&plan, "a1b2.jpg", true),
            (&plan, "Plan-2.dxf", true),
            (&plan, "2x/a1b2.png", true),
            (&plan, "2x/png/a1b2.png", false),
            (&plan, "errors.txt", false),
            (&page, "Page.html", true),
            (&copy, "Copy-2.svg", true),
            (&font, "a1b2.png", false),
            (&printed, "Page.html", false),
            // A path without an extension gets the one of the format.
            (&template, "Card.vctemplate", true),
            (&template, "Card-2.vctemplate", true),
            (&template, "Card.txt", true),
            (&template, "Cards.txt", false),
            // A color table and an unembedded image get theirs too, and are the only files of their steps.
            (&at(COLOR_TABLE, "Palette"), "Palette.act", true),
            (&at(COLOR_TABLE, "Palette"), "Palette.txt", false),
            (&at(COLOR_TABLE, "Palette"), "Palette-2.png", false),
            (&at("links.unembed", "Photo"), "Photo.png", true),
            (&at("links.unembed", "Photo"), "Photo-2.png", false),
            // A file at a path keeps any extension of its format, and artboard files keep one of no format too.
            (&image, "Image-Front.jpeg", true),
            (&image, "a1b2.JPEG", true),
            (&image, "a1b2.tiff", true),
            (&image, "a1b2.epsf", true),
            (&image, "a1b2.vda", true),
            (&image, "a1b2.pict", true),
            (&image, "a1b2.hgl", true),
            (&image, "a1b2.dws", false),
            (&image, "errors.txt", false),
            (&other, "Image-Front.out", true),
            (&other, "Image_Front.OUT", true),
            (&other, "ImageNotes.out", false),
            (&other, "a1b2.out", false),
            (&other, "2x/Image-Front.out", false),
            // Export for Screens and Export Assets name their files with the first extension.
            (&assets, "Logo.jpeg", false),
            // A package has the document's name or its own, with the links and fonts in folders there.
            (&packed, "Card Folder/Card.vectorcraft", true),
            (&packed, "Card Folder/Links/a1b2.raw", true),
            (&packed, "2x/a1b2.png", false),
            (&packed, "Card.vectorcraft", false),
            (&packed, "Card Folder/2x/a1b2.png", false),
            (&packed, "2x/Notes Folder/errors.txt", false),
            (&final_pack, "Final/Links/a1b2.png", true),
            (&final_pack, "Final/Card Report.txt", true),
            (&final_pack, "Card Folder/Card.vectorcraft", false),
            (&misnamed, "Card Folder/Card.vectorcraft", false),
            (&returned, "Final/Card Report.txt", false),
        ];
        for &(step, name, written) in cases {
            let file = out.join(name);
            assert!(!exports_write(&s, std::iter::once(step), &file), "{name} is not there yet: {step}");
            std::fs::write(&file, "kept").unwrap();
            assert_eq!(exports_write(&s, std::iter::once(step), &file), written, "{name}: {step}");
            std::fs::remove_file(&file).unwrap();
        }
        // A folder that automation may write but not read is not looked through, so the step may write any file. The
        // package that a step names is known.
        let write_only = crate::file_access::AutomationRoots::new(&[], &[out.as_path()]).unwrap();
        for (step, name, written) in [
            (&packed, "Card Folder/Links/a1b2.raw", true),
            (&packed, "errors.txt", true),
            (&final_pack, "Final/Links/a1b2.png", true),
            (&final_pack, "errors.txt", false),
        ] {
            let file = out.join(name);
            std::fs::write(&file, "kept").unwrap();
            let found = crate::file_access::confine(write_only.as_ref(), || exports_write(&s, std::iter::once(step), &file));
            assert_eq!(found, written, "{name}: {step}");
            std::fs::remove_file(&file).unwrap();
        }
        // A package folder that is not there yet holds no package.
        let notes = out.join("errors.txt");
        std::fs::write(&notes, "kept").unwrap();
        let later = package(json!({"folder": out.join("later").to_string_lossy()}));
        assert!(!exports_write(&s, std::iter::once(&later), &notes));
        // The system can refuse to list a folder too. A user that no permission stops lists it all the same.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            std::fs::set_permissions(out.as_path(), std::fs::Permissions::from_mode(0o300)).unwrap();
            let listed = std::fs::read_dir(out.as_path()).is_ok();
            let found = exports_write(&s, std::iter::once(&packed), &notes);
            std::fs::set_permissions(out.as_path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(found, !listed);
        }
        std::fs::remove_file(&notes).unwrap();
        // The export writes through a subfolder that is a link, and a link to a file it writes is that file.
        #[cfg(unix)]
        {
            let elsewhere = vectorcraft_testkit::TempDir::new("log-linked-folder");
            std::os::unix::fs::symlink(elsewhere.as_path(), out.join("3x")).unwrap();
            let (inside, alias) = (out.join("3x/Logo.png"), elsewhere.join("errors.txt"));
            std::fs::write(&inside, "kept").unwrap();
            std::fs::write(out.join("Logo.png"), "kept").unwrap();
            std::os::unix::fs::symlink(out.join("Logo.png"), &alias).unwrap();
            let notes = out.join("notes.txt");
            std::fs::write(&notes, "kept").unwrap();
            std::os::unix::fs::symlink(&notes, out.join("Palette.act")).unwrap();
            // A package writes through its Links folder too.
            let shared = elsewhere.join("a1b2.raw");
            std::fs::write(&shared, "kept").unwrap();
            for dir in ["Linked Folder", "Linked"] {
                std::fs::create_dir(out.join(dir)).unwrap();
                std::os::unix::fs::symlink(elsewhere.as_path(), out.join(dir).join("Links")).unwrap();
            }
            let linked = package(json!({"folder": folder, "name": "Linked"}));
            for (step, file) in
                [(&rows, inside), (&screens, alias), (&at(COLOR_TABLE, "Palette"), notes), (&packed, shared.clone()), (&linked, shared)]
            {
                assert!(exports_write(&s, std::iter::once(step), &file), "{}", file.display());
            }
        }
        let print = out.join("Panel_print.pdf");
        std::fs::write(&print, "kept").unwrap();
        let sources = vectorcraft_testkit::TempDir::new("log-folder-export-sources");
        write_svg(&sources, "a.svg", "red");
        let mut p = failing_batch(&sources, &print, true);
        p["commands"] = json!([pdfs]);
        for source in ["folder", "datasets"] {
            p["source"] = json!(source);
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains("names a file a step of the action uses"), "{source}: {e}");
            assert_eq!(std::fs::read(&print).unwrap(), b"kept", "{source}");
        }
        // Override Export gives the step a folder of its own, so the batch plays; the step then fails,
        // as this document has no cut lines, and the log says so.
        let dest = vectorcraft_testkit::TempDir::new("log-folder-export-out");
        p["destinationFolder"] = json!(dest.to_string_lossy());
        let reply = s.execute("action.batch", &p).unwrap();
        assert_eq!((&reply["failed"], &reply["errorLogPath"]), (&json!(1), &json!(print.to_string_lossy())), "{reply}");

        let swatches = out.join("Swatches.act");
        std::fs::write(&swatches, "kept").unwrap();
        let mut p = failing_batch(&sources, &swatches, true);
        p["commands"] = json!([at(COLOR_TABLE, "Swatches")]);
        for source in ["folder", "datasets"] {
            p["source"] = json!(source);
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains("names a file a step of the action uses"), "{source}: {e}");
            assert_eq!(std::fs::read(&swatches).unwrap(), b"kept", "{source}");
        }
    }

    /// A log is not written over a file that an export writes with a preset that a step of the batch saves
    /// or imports.
    #[test]
    fn the_error_log_does_not_replace_a_file_of_a_preset_a_step_changes() {
        let out = vectorcraft_testkit::TempDir::new("log-changed-preset");
        let folder = out.to_string_lossy();
        std::fs::create_dir(out.join("png")).unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        let preset = |name, format| json!({"name": name, "settings": {"formats": [{"format": format}], "folder": folder}});
        s.execute("document.exportPresets.save", &preset("Icons", "svg")).unwrap();
        let save = |name, format| json!({"command": "document.exportPresets.save", "params": preset(name, format)});
        let import = json!({"command": "document.exportPresets.import", "params": {"data": "{}"}});
        let export = |name| json!({"command": "document.exportForScreens", "params": {"exportPreset": name}});
        let here = json!({"command": "document.exportForScreens", "params": {"exportPreset": "New", "folder": out.join("png").to_string_lossy()}});
        let zipped = json!({"command": "document.exportForScreens", "params": {"exportPreset": "New", "zip": true}});
        let zipped_to =
            |folder: Value| json!({"command": "document.exportForScreens", "params": {"exportPreset": "New", "zip": true, "folder": folder}});
        let cases: &[(&[Value], &str, bool)] = &[
            (&[export("New")], "Logo.png", false),
            (&[save("New", "png"), export("New")], "Logo.png", true),
            // The name is kept without the spaces around it.
            (&[save(" New ", "png"), export("New")], "Logo.png", true),
            (&[save("Other", "png"), export("New")], "Logo.png", false),
            // A later source is exported with what the step after the export saved.
            (&[export("Icons"), save("Icons", "png")], "Logo.png", true),
            (&[export("Icons"), save("Icons", "png")], "Logo.svg", true),
            (&[export("Icons"), save("Icons", "png")], "Logo.pdf", false),
            // An imported preset can have any format and folder.
            (&[import.clone(), export("New")], "Logo.pdf", true),
            (&[import.clone(), export("New")], "errors.txt", false),
            (&[import.clone(), here.clone()], "png/Logo.pdf", true),
            (&[import.clone(), here], "Logo.pdf", false),
            (&[import.clone(), zipped.clone()], "Logo.zip", true),
            (&[import.clone(), zipped], "Logo.pdf", false),
            // The ZIP goes into the folder itself, and an empty or null folder of the step brings the data back.
            (&[import.clone(), zipped_to(json!(folder))], "Logo.zip", true),
            (&[import.clone(), zipped_to(json!(folder))], "png/Logo.zip", false),
            (&[import.clone(), zipped_to(json!(""))], "Logo.zip", false),
            (&[import.clone(), zipped_to(Value::Null)], "Logo.zip", false),
            // No step changes a built-in preset.
            (&[import, export("Print-Ready PDF")], "Logo.png", false),
        ];
        for &(steps, name, written) in cases {
            let file = out.join(name);
            std::fs::write(&file, "kept").unwrap();
            assert_eq!(exports_write(&s, steps.iter(), &file), written, "{name}: {steps:?}");
            std::fs::remove_file(&file).unwrap();
        }
        let image = out.join("Logo.png");
        std::fs::write(&image, "kept").unwrap();
        let mut p = failing_batch(Path::new("unused"), &image, true);
        p["source"] = json!("datasets");
        p["commands"] = json!([save("New", "png"), export("New")]);
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("names a file a step of the action uses"), "{e}");
        assert_eq!(std::fs::read(&image).unwrap(), b"kept");
    }

    /// A log is not written over an artboard file that a save over the document's own file writes, which no
    /// step names: a Save step without a `path`, one without params too, or Save and Close.
    #[test]
    fn the_error_log_does_not_replace_an_artboard_file_of_a_save_without_a_path() {
        let out = vectorcraft_testkit::TempDir::new("log-artboard-files");
        let card = out.join("Card.vectorcraft");
        let mut s = saved_with_two_data_sets(&card);
        let unlock = json!({"command": "object.unlockAll", "params": {}});
        let save = json!({"command": "document.save", "params": {}});
        let bare = json!({"command": "document.save"});
        let nested = json!({"command": "script.run", "params": {"actions": [{"steps": [save]}]}});
        let elsewhere = json!({"command": "document.save", "params": {"path": out.join("Other.vectorcraft").to_string_lossy()}});
        let cases: &[(&Value, bool, &str, bool)] = &[
            (&save, false, "Card-Front.vectorcraft", true),
            (&bare, false, "Card-Front.vectorcraft", true),
            (&nested, false, "Card-Front.vectorcraft", true),
            (&unlock, true, "Card-Front.vectorcraft", true),
            (&unlock, false, "Card-Front.vectorcraft", false),
            (&save, false, "Cards.vectorcraft", false),
            (&save, false, "Card-Front.txt", false),
            (&elsewhere, false, "Card-Front.txt", false),
        ];
        for &(step, closes, name, refused) in cases {
            let file = out.join(name);
            std::fs::write(&file, "kept").unwrap();
            let log = ErrorLog::new(file.to_string_lossy().into_owned(), "Center");
            let made = log.create(&s, &[], std::slice::from_ref(step), closes, |_| false);
            assert_eq!(made.is_err(), refused, "{name}, closes: {closes}: {step}");
            assert_eq!(std::fs::read(&file).unwrap() == b"kept", refused, "{name}, closes: {closes}: {step}");
            std::fs::remove_file(&file).unwrap();
        }
        // The files of a folder are saved over themselves too.
        let front = out.join("Card-Front.vectorcraft");
        std::fs::write(&front, "kept").unwrap();
        let log = ErrorLog::new(front.to_string_lossy().into_owned(), "Center");
        let sources = [card.to_string_lossy().into_owned()];
        assert!(log.create(&Session::new(), &sources, std::slice::from_ref(&unlock), true, |_| false).is_err());
        let mut p = failing_batch(Path::new("unused"), &front, true);
        p["source"] = json!("datasets");
        p["destination"] = json!("saveAndClose");
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("names a file a step of the action uses"), "{e}");
        assert_eq!(std::fs::read(&front).unwrap(), b"kept");
    }

    /// Save and Close leaves the document's own file and its artboard files as they are when Override Save points
    /// a save of the action into the folder, so the log may take the name of one. Without Override Save it may not.
    #[test]
    fn the_error_log_may_be_named_like_an_artboard_file_when_saves_go_to_the_folder() {
        let out = vectorcraft_testkit::TempDir::new("log-redirected-save");
        let card = out.join("Card.vectorcraft");
        let mut s = saved_with_two_data_sets(&card);
        let front = out.join("Card-Front.vectorcraft");
        std::fs::write(&front, "kept").unwrap();
        let bytes = std::fs::read(&card).unwrap();
        let dest = out.join("out");
        std::fs::create_dir(&dest).unwrap();
        let mut p = json!({
            "source": "datasets", "label": "Save", "destination": "saveAndClose", "destinationFolder": dest.to_string_lossy(),
            "overrideSave": false, "errorLogPath": front.to_string_lossy(), "commands": [{"command": "document.save", "params": {}}],
        });
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("names a file a step of the action uses"), "{e}");
        assert_eq!(std::fs::read(&front).unwrap(), b"kept");
        p["overrideSave"] = json!(true);
        let r = s.execute("action.batch", &p).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(0)), "{r}");
        assert_eq!(std::fs::read_to_string(&front).unwrap(), "Batch: Save\n2 processed, 0 failed\n");
        assert_eq!(file_names(&dest), ["Card_A.vectorcraft", "Card_B.vectorcraft"], "{r}");
        assert_eq!(std::fs::read(&card).unwrap(), bytes, "the document's own file stays as it was");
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
        log.create(&Session::new(), &[], &[], false, |_| false).unwrap();
        log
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
        assert!(log.create(&Session::new(), &[], &[], false, |_| false).is_err());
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

    /// Each missing file has one line, also when its name ends another missing file's name.
    #[test]
    fn open_warnings_name_each_missing_file_once() {
        for path in ["11.png", "img/11.png", r"C:\img\11.png", "Disk:Art:11.png", " 11.png "] {
            let given = format!("linked image '{path}' not found: a placeholder keeps its place until it is relinked");
            let open = json!({"warnings": [&given], "missingLinks": [{"name": "11.png"}, {"name": "1.png"}]});
            assert_eq!(open_warnings(&open), [given.as_str(), "linked file '1.png' wasn't found"]);
        }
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
        let row = same.place(s, "Icons", &path, &mut vec![], Ok(json!({}))).unwrap();
        vectorcraft_doc::NodeId(row["placed"].as_u64().unwrap())
    }

    #[test]
    fn batch_placing_reports_cross_layer_text_wrap_in_the_file_row() {
        use crate::cmd::library::layers::FLOWS_BETWEEN_LAYERS;

        let dir = vectorcraft_testkit::TempDir::new("batch-place-wrap");
        let mut source = target();
        let area = json!({"x": 0, "y": 0, "text": "word ".repeat(100), "size": 12, "area": {"width": 200, "height": 200}});
        source.execute("text.create", &area).unwrap();
        source.execute("layer.new", &json!({"name": "Art"})).unwrap();
        // The wrap changes the lines of its own layer's type, so it stays when the layers join.
        source.execute("text.create", &area).unwrap();
        let art = source.execute("shape.rectangle", &json!({"x": 50, "y": 60, "width": 60, "height": 60})).unwrap();
        source.execute("object.textWrap.make", &json!({"ids": [art["id"]]})).unwrap();
        let path = dir.join("wrap.vectorcraft");
        source.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();

        let reply = place_batch(&mut target(), &dir, json!({})).unwrap();
        let row = &reply["processed"][0];
        assert!(row["placed"].is_u64(), "{reply}");
        assert!(row["warnings"].as_array().is_some_and(|warnings| warnings.contains(&json!(FLOWS_BETWEEN_LAYERS))), "{reply}");
        for field in ["warning", "previewWarning"] {
            assert!(!reply[field].as_str().is_some_and(|w| w.contains(FLOWS_BETWEEN_LAYERS)), "{reply}");
        }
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
        let names = output.number_export("a", &[], Some(&dest.to_string_lossy()), |name| name == "A.JPG", |_| false);
        assert_eq!(output.step_number, next);
        assert_eq!(names, [format!("A-{next}.JPG"), format!("A-{next}.HTML")]);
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

    /// Override Export gives each source drawing its own folder for the paired PDFs.
    #[test]
    fn batch_override_export_gives_paired_pdfs_a_folder_per_drawing() {
        let source = vectorcraft_testkit::TempDir::new("batch-paired-pdf-source");
        let own = vectorcraft_testkit::TempDir::new("batch-paired-pdf-own");
        let dest = vectorcraft_testkit::TempDir::new("batch-paired-pdf-out");
        for stem in ["a", "b"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
            s.execute("layer.new", &json!({"name": "Knife", "top": true})).unwrap();
            let line = s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 50, "height": 50})).unwrap()["id"].clone();
            s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
            s.execute("file.saveAs", &json!({"path": source.join(format!("{stem}.vectorcraft"))})).unwrap();
        }
        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": source.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "overrideExport": true,
                    "commands": [{"command": "cut.exportPdfs", "params": {"folder": own.to_string_lossy(), "name": "Panel"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(file_names(&dest), ["a", "b"], "{result}");
        for stem in ["a", "b"] {
            assert_eq!(file_names(&dest.join(stem)), ["Panel_cut.pdf", "Panel_print.pdf"], "{result}");
        }
        assert!(file_names(&own).is_empty(), "{result}");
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

    /// A replay of the whole entry remembers the paint of each `standalonePaints` step, as the run did.
    #[test]
    fn a_replay_remembers_the_paint_of_each_standalone_step() {
        let mut s = with_data_sets(&["First"]);
        let (before, active) = (s.docs.clone(), s.active);
        let stops = json!([{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]);
        let commands = json!([
            {"command": "paint.setFill", "params": {"gradient": {"stops": stops}}, "standalonePaints": true},
            {"command": "paint.setFill", "params": {"color": "#ff0000"}, "standalonePaints": true}
        ]);
        let result = s.execute("action.batch", &json!({"source": "datasets", "commands": commands})).unwrap();
        assert_eq!(result["failed"], 0);
        let entry = last_batch_entry(&s);
        assert_eq!(entry["remembersEachPaint"], true);
        let mut replay = Session::new();
        assert_ne!(replay.last_gradient, s.last_gradient);
        (replay.docs, replay.active) = (before.clone(), active);
        replay.replay("action.batch", &entry).unwrap();
        assert_eq!((&replay.last_gradient, replay.last_solid), (&s.last_gradient, s.last_solid));
        assert_eq!(replay.recent_colors, s.recent_colors);

        // A preview remembers only its last paint, when it is kept.
        let mut previewed = Session::new();
        (previewed.docs, previewed.active) = (before, active);
        previewed.begin_interaction("Batch").unwrap();
        previewed.preview("action.batch", &json!({"source": "datasets", "commands": commands})).unwrap();
        let it = previewed.active().unwrap().interaction.as_ref().unwrap();
        assert!(it.preview.as_ref().unwrap().1.get("remembersEachPaint").is_none());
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let st = s.doc().unwrap();
        assert_eq!(dataset_stems(&[String::new()], "Untitled", "dataSetName", &run, &st.doc, &st.save_options).unwrap(), ["Untitled001"]);
        assert_eq!(dataset_stems(&["   ".to_string()], "Untitled", "dataSetName", &run, &st.doc, &st.save_options).unwrap(), ["Untitled001"]);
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
                remembers_each_paint: false,
                web_presets: &std::cell::RefCell::default(),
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
                remembers_each_paint: false,
                web_presets: &std::cell::RefCell::default(),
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
            assert_eq!(output_names(Some(&folder), "Alpha", &outputs, &doc), [fold(&format!("Alpha.{ext}"))], "{id} {ext}");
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
                remembers_each_paint: false,
                web_presets: &std::cell::RefCell::default(),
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
            assert_eq!(written_names(&assigned, &result), ["PROOF.PDF"], "{assigned:?}: {result}");
        }
    }

    #[test]
    fn written_names_uses_the_assigned_file_name_for_a_single_write() {
        let result = json!({"path": "Exports/Proof.pdf"});
        assert_eq!(written_names(Path::new("exports/Proof.pdf"), &result), ["PROOF.PDF"]);
    }

    #[test]
    fn written_names_include_linked_files_in_the_same_folder() {
        let folder = Path::new("out");
        let single = json!({"path": folder.join("a.svg"), "linked": [folder.join("Img1.png"), Path::new("other").join("img2.png")]});
        assert_eq!(written_names(&folder.join("a.svg"), &single), ["A.SVG", "IMG1.PNG"]);
        let several = json!({"files": [folder.join("a-X.svg"), folder.join("a-Y.svg")], "linked": [folder.join("img1.png")]});
        assert_eq!(written_names(&folder.join("a.svg"), &several), ["A-X.SVG", "A-Y.SVG", "IMG1.PNG"]);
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

    /// Save a copy over the document's own file or its target, then rename an artboard to collide with that write.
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
                        {"command": "file.saveCopy", "params": {"path": earlier, "format": "svg"}},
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
        assert!(String::from_utf8_lossy(&bytes).contains("<svg"), "{result}");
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
        assert_eq!(names_in_destination(&alias, &dest), ["ALIAS.SVG", "ALPHA-A.SVG"]);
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

    /// A step may write the file the document's own link leads to when the destination folder is
    /// given through a link as well.
    #[cfg(unix)]
    #[test]
    fn batch_replaces_the_target_of_its_own_link_in_a_folder_behind_a_link() {
        let base = vectorcraft_testkit::TempDir::new("batch-linked-folder");
        std::fs::create_dir(base.join("real")).unwrap();
        let dest = base.join("linked");
        std::os::unix::fs::symlink(base.join("real"), &dest).unwrap();
        let alias = dest.join("Alpha-A.svg");
        let target = dest.join("proof.svg");
        let mut s = batch_document_with_link(&alias, &target);
        batch_export_after_link_write(&mut s, &dest, &target);
        assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
        assert_eq!(file_names(&dest), ["Alpha-2-A.svg", "Alpha-2-C.svg", "Alpha-A.svg", "proof.svg"]);
    }

    /// In a destination folder given through a link, a pass may replace the file its own link leads
    /// to, and neither another link to that file, symbolic or hard, nor another file. The same holds
    /// in a folder that may be written but not listed.
    #[cfg(unix)]
    #[test]
    fn kept_files_in_a_folder_behind_a_link_allow_only_the_own_file() {
        let base = vectorcraft_testkit::TempDir::new("batch-linked-folder-kept");
        std::fs::create_dir(base.join("real")).unwrap();
        let dest = base.join("linked");
        std::os::unix::fs::symlink(base.join("real"), &dest).unwrap();
        for name in ["proof.svg", "other.svg"] {
            std::fs::write(dest.join(name), b"old").unwrap();
        }
        for name in ["own.svg", "second.svg"] {
            std::os::unix::fs::symlink(dest.join("proof.svg"), dest.join(name)).unwrap();
        }
        std::fs::hard_link(dest.join("proof.svg"), dest.join("hard.svg")).unwrap();
        let own = dest.join("own.svg");
        let kept = std::rc::Rc::new(KeptFiles::of(dest.to_str()).unwrap());
        let guard = KeptFiles::guard(&kept, own.to_str());
        let checks = || {
            [dest.clone(), base.join("real")]
                .map(|folder| ["own.svg", "proof.svg", "second.svg", "hard.svg", "other.svg"].map(|name| guard(&folder.join(name)).is_ok()))
        };
        let listed = checks();
        let mode = |mode| std::fs::set_permissions(base.join("real"), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        mode(0o300);
        let unlisted = checks();
        mode(0o700);
        assert_eq!(listed, [[true, true, false, false, false]; 2]);
        assert_eq!(unlisted, listed);
    }

    /// One name in one folder is the same entry only while the folder has it; a link that leads
    /// nowhere is an entry.
    #[cfg(unix)]
    #[test]
    fn same_entry_needs_an_entry() {
        let dir = vectorcraft_testkit::TempDir::new("batch-same-entry");
        std::os::unix::fs::symlink(dir.join("missing"), dir.join("dangling")).unwrap();
        let same = |name: &str| same_entry(&dir.join(name), &dir.join(name));
        assert_eq!(["missing", "dangling"].map(same), [false, true]);
    }

    /// A folder on Windows can hold one name with a composed and one with a decomposed accent. Each is
    /// found by its own spelling in other letter case.
    #[cfg(windows)]
    #[test]
    fn same_entry_tells_two_spellings_of_an_accent_apart() {
        let dir = vectorcraft_testkit::TempDir::new("batch-same-entry-accent");
        for name in ["\u{e9}.SVG", "e\u{301}.SVG"] {
            std::fs::write(dir.join(name), b"old").unwrap();
        }
        let same = |a: &str, b: &str| same_entry(&dir.join(a), &dir.join(b));
        assert!(same("\u{e9}.svg", "\u{e9}.SVG"));
        assert!(same("e\u{301}.svg", "e\u{301}.SVG"));
        assert!(!same("\u{e9}.svg", "e\u{301}.SVG"));
    }

    /// The file the document's link leads to may be replaced when its real path is spelled
    /// differently from the path written, as with the `\\?\` that following links adds on Windows.
    #[test]
    fn kept_files_allow_the_own_target_by_its_real_path() {
        let dest = vectorcraft_testkit::TempDir::new("batch-own-real-path");
        for name in ["proof.svg", "other.svg"] {
            std::fs::write(dest.join(name), b"old").unwrap();
        }
        let kept = KeptFiles::of(dest.to_str()).unwrap();
        let own_target = std::fs::canonicalize(dest.join("proof.svg")).unwrap();
        let allowed = |name: &str| kept.check(&dest.join(name), None, Some(&own_target)).is_ok();
        assert_eq!(["proof.svg", "other.svg"].map(allowed), [true, false]);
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
        assert_eq!(written_names(&dest.join("Alpha.pdf"), &results[0]), ["ALPHA.PDF"]);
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
        assert_eq!(written_names(&dest.join("Alpha.zip"), &results[0]), ["ALPHA.ZIP"]);
    }

    #[test]
    fn a_step_is_named_after_the_format_of_its_command_whatever_format_it_gives() {
        let format = |id: &str, params: Value| step_format(id, &json!({"command": id, "params": params})).map(str::to_string);
        for (id, given, want) in [
            ("document.exportPdf", "svg", "pdf"),
            ("document.exportEps", "svg", "eps"),
            ("document.exportDxf", "svg", "dxf"),
            ("document.exportDxf", "DWG", "dwg"),
            ("document.exportForOffice", "svg", "png"),
            ("document.export", "svg", "svg"),
        ] {
            assert_eq!(format(id, json!({"format": given})).as_deref(), Some(want), "{id} {given}");
        }
        assert_eq!(format("document.exportDxf", json!({})).as_deref(), Some("dxf"));
        assert_eq!(format("document.export", json!({})), None);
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
            captured: &std::cell::RefCell::new(Capture::default()),
            written: &Default::default(),
            written_files: &Default::default(),
        };
        let doc = vectorcraft_doc::Document::new(100., 80.);
        let rewritten = planned_steps(&run, &doc, "Alpha", "pdf");
        assert_eq!(rewritten[0]["params"]["path"], json!(std::path::Path::new("out").join("Alpha-2.pdf")));
        let outputs = dataset_output_extensions(&run, &doc, &Default::default(), "pdf");
        assert_eq!(output_names(run.dest_folder, "Alpha", &outputs, &doc), ["ALPHA.PDF", "ALPHA-2.PDF"]);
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
            remembers_each_paint: false,
            web_presets: &std::cell::RefCell::default(),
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
    fn batch_save_and_close_over_data_sets_saves_each_over_the_template_and_warns() {
        let path = tmp("save-close-sets").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        let before = std::fs::read(&path).unwrap();
        s.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
        let r = save_and_close_over_data_sets(&mut s).unwrap();
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
        assert_eq!(r["warning"], ONE_FILE_WARNING, "{r}");
        let after = std::fs::read(&path).unwrap();
        assert_ne!(after, before, "the template's file is saved over");
        let written = vectorcraft_format::load(&after).unwrap();
        assert_eq!(written.variables.active_dataset.as_deref(), Some("B"), "the template's file has the last data set");
        assert_eq!(file_names(path.parent().unwrap()), ["template.vectorcraft"], "{r}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc.variables.active_dataset.as_deref(), Some("B"), "the last data set is applied");
        assert_eq!(st.path.as_deref(), Some(path.to_string_lossy().as_ref()), "the template stays open");
        assert!(!st.is_dirty(), "the last data set is saved");
    }

    /// The batch asks nobody: it stops at a template that another program changed and leaves that version.
    #[test]
    fn batch_save_and_close_keeps_another_programs_version_of_the_template() {
        let path = tmp("save-close-changed").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        std::fs::write(&path, b"another program's version").unwrap();
        let r = save_and_close_over_data_sets(&mut s).unwrap();
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(1), Some(1)), "{r}");
        assert_eq!(r["processed"][0]["error"], crate::EngineError::ChangedOnDisk.to_string(), "{r}");
        assert_eq!(std::fs::read(&path).unwrap(), b"another program's version");
    }

    #[test]
    fn batch_save_and_close_over_data_sets_keeps_a_template_that_another_program_changed() {
        let path = tmp("save-close-other-version").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        std::fs::write(&path, b"another program's version").unwrap();
        let r = save_and_close_over_data_sets(&mut s).unwrap();
        assert!(r["failed"].as_u64() > Some(0), "{r}");
        assert!(r["processed"][0]["error"].as_str().is_some_and(|e| e.contains(crate::CHANGED_ON_DISK)), "{r}");
        assert_eq!(std::fs::read(&path).unwrap(), b"another program's version");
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

    #[test]
    fn batch_does_not_warn_when_print_only_counts_pages() {
        let path = tmp("count-print-pages").join("print.pdf");
        let mut s = with_data_sets(&["A", "B"]);
        let mut p = json!({
            "source": "datasets",
            "commands": [{"command": "file.print", "params": {"path": path, "maxPages": 0}}]
        });
        let r = s.execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r.get("warning").is_none(), "{r}");
        assert!(!path.exists());
        p["commands"][0]["params"]["maxPages"] = json!(1);
        assert!(batch_overwrites_one_file(&s, &p));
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
