//! `action.batch`: play an action's commands on every file in a folder, or on every data set
//! of the open document (the Actions panel menu's Batch…).
//!
//! Public options follow the Batch dialog: source Folder or Data Sets; destination None,
//! Save and Close, or Folder; Override Open / Save / Export. Cited:
//! <https://helpx.adobe.com/illustrator/desktop/automate-visualize-data/automate-actions/batch-options.html>

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

use super::super::{Result, Session, bad};
#[cfg(not(target_arch = "wasm32"))]
use super::super::{check_switches, find_command, switch_or, text_param};
#[cfg(not(target_arch = "wasm32"))]
use crate::EngineError;
#[cfg(not(target_arch = "wasm32"))]
use crate::journal::{Journal, json_heap_bytes, json_member_overhead};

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
}

/// The files the redirected steps of a batch run wrote, by [`written_key`], each with the source
/// whose pass wrote it and whether a save step wrote it.
#[cfg(not(target_arch = "wasm32"))]
type Written = std::collections::HashMap<String, (String, bool)>;

/// What the write guard of a pass knows about the step that runs: whether Override Save or Export
/// points it into the destination folder, whether it is a save, and the files it has asked to
/// write, by key, each with its path and the [`stamp`] of the file before the step wrote it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct StepWrites {
    redirected: bool,
    save: bool,
    seen: std::collections::HashMap<String, (std::path::PathBuf, Stamp)>,
}

/// A file's modification time, length and, on Unix, inode number, which a file written in place
/// of it by renaming a new file over it changes; `None` when there is no file at the path.
#[cfg(not(target_arch = "wasm32"))]
type Stamp = Option<(Option<std::time::SystemTime>, u64, u64)>;

#[cfg(not(target_arch = "wasm32"))]
fn stamp(path: &std::path::Path) -> Stamp {
    #[cfg(unix)]
    let inode = |m: &std::fs::Metadata| std::os::unix::fs::MetadataExt::ino(m);
    #[cfg(not(unix))]
    let inode = |_: &std::fs::Metadata| 0;
    std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).map(|m| (m.modified().ok(), m.len(), inode(&m)))
}

/// The key a file is compared by in [`Written`]: the file with links followed when it exists, else
/// its folder with links followed and its name, with the name in lower case, as the data set and
/// source file names are compared ([`dataset_stems`], [`StemPicker`]).
#[cfg(not(target_arch = "wasm32"))]
fn written_key(path: &std::path::Path) -> String {
    let real = std::fs::canonicalize(path).ok().or_else(|| Some(std::fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)));
    let real = real.unwrap_or_else(|| path.to_path_buf());
    match (real.parent(), real.file_name()) {
        (Some(folder), Some(name)) => folder.join(name.to_string_lossy().to_lowercase()).to_string_lossy().into_owned(),
        _ => real.to_string_lossy().into_owned(),
    }
}

/// Whether step `c` is a Save or Save As step.
#[cfg(not(target_arch = "wasm32"))]
fn is_save(c: &Value) -> bool {
    matches!(c.get("command").and_then(Value::as_str), Some("document.save" | "file.saveAs"))
}

/// Whether Override Save or Override Export points step `c` into the destination folder
/// ([`rewrite_paths`]).
#[cfg(not(target_arch = "wasm32"))]
fn redirects(run: &Run<'_>, c: &Value) -> bool {
    let id = c.get("command").and_then(Value::as_str).unwrap_or("");
    run.dest_folder.is_some()
        && ((run.override_save && matches!(id, "document.save" | "file.saveAs"))
            || (run.override_export && matches!(id, "document.export" | "document.exportForScreens" | "document.exportSelection" | "assets.export")))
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
    let override_open = switch_or(p, "overrideOpen", true, C)?;
    let stop_on_error = switch_or(p, "stopOnError", true, C)?;
    let override_save = switch_or(p, "overrideSave", true, C)?;
    let override_export = switch_or(p, "overrideExport", true, C)?;
    check_switches(p, &["includeSubdirs"], C)?;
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
    };
    let result = match source {
        "folder" => batch_folder(s, C, p, override_open, &run),
        "datasets" => {
            let one_file = batch_overwrites_one_file(s, p);
            let mut r = batch_datasets(s, C, &run)?;
            if one_file {
                r["warning"] = json!(ONE_FILE_WARNING);
            }
            Ok(r)
        }
        _ => Err(bad(C, "`source` must be `folder` or `datasets`")),
    }?;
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
/// Export Selection, PDF, EPS, DXF, Save for Web, Save for Office Documents or Export Cut File step that gives a
/// `path`; a Save step without a `path` when the document has a file of its own (saved, and not
/// converted from an older version or restored by Data Recovery) and the step gives no `format` or
/// the document's own; an Export for Screens step whose `folder`, given or from its
/// `exportPreset`, names a folder, when Override Export does not give each data set its own folder.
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
            "document.save" => !save && (path || own_file()),
            "file.saveAs" => !save && path,
            "file.saveCopy" | "file.saveAsTemplate" => path,
            "document.export" | "document.exportSelection" => !export && path,
            // The batch does not point these exports into `destinationFolder`.
            "document.exportPdf"
            | "document.exportEps"
            | "document.exportDxf"
            | "document.exportForWeb"
            | "document.exportForOffice"
            | "cut.export" => path,
            // Override Export gives Export for Screens a folder for each data set; otherwise its `folder` stays.
            "document.exportForScreens" => !export && super::screens::with_preset(s, &params).is_ok_and(|p| names(p.get("folder"))),
            _ => false,
        }
    })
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

#[cfg(not(target_arch = "wasm32"))]
fn batch_folder(s: &mut Session, cmd: &str, p: &Value, override_open: bool, run: &Run<'_>) -> Result<Value> {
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
    let mut processed = Vec::new();
    let mut failed = 0usize;
    for (path, place) in files.iter().zip(&in_dest) {
        let ext = super::extension(path);
        let base = source_stem(std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or(""));
        let own = place.as_ref().filter(|(_, own)| *own).map(|(name, _)| name.clone());
        let pick = |st: &crate::DocState| {
            let doc = &st.doc;
            let outputs = dataset_output_extensions(&run, doc, &remembered_options(st, &ext), &ext);
            // Only the source file itself may be replaced by its own output ([`same_entry`]).
            let existing = |stem: &str| {
                dataset_existing_outputs(run.dest_folder, stem, &outputs, doc).iter().any(|out| !same_entry(out, std::path::Path::new(path)))
            };
            picker.pick(&base, |stem| output_names(run.dest_folder, stem, &outputs, doc), existing, own.as_deref())
        };
        let guard = kept.as_ref().map(|kept| KeptFiles::guard(kept, Some(path)));
        match process_one_file(s, &run, &places, path, &ext, pick, guard) {
            Ok(row) => processed.push(row),
            Err(e) if run.captured.borrow().remaining.is_none() => return Err(e),
            Err(e) => {
                failed += 1;
                processed.push(json!({"path": path, "error": e.to_string()}));
                if run.stop_on_error {
                    return Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": true}));
                }
            }
        }
    }
    Ok(json!({"processed": processed, "count": processed.len(), "failed": failed, "stopped": false}))
}

#[cfg(not(target_arch = "wasm32"))]
fn batch_datasets(s: &mut Session, cmd: &str, run: &Run<'_>) -> Result<Value> {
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
    let doc_stem = st.path.as_deref().and_then(|p| std::path::Path::new(p).file_stem().and_then(|s| s.to_str())).unwrap_or("Untitled").to_string();
    let stems = dataset_stems(&names, &doc_stem, run.dataset_file_naming, run, &st.doc, &remembered_options(st, "vectorcraft"))?;
    // The document's own file may be saved over; no other file that was in the destination folder
    // before the batch is replaced ([`KeptFiles`]).
    let own = st.path.clone();
    let kept = KeptFiles::of(run.dest_folder).map(std::rc::Rc::new);
    let (steps, places) = filter_steps(run.steps, true);
    let run = Run { steps: &steps, ..*run };
    let mut processed = Vec::new();
    let mut failed = 0usize;
    let keys = capture_keys(&names);
    for ((name, stem), key) in names.iter().zip(&stems).zip(&keys) {
        let result = match &kept {
            Some(kept) => crate::file_access::with_write_guard(KeptFiles::guard(kept, own.as_deref()), || {
                process_one_dataset(s, &run, &places, key, name, stem)
            }),
            None => process_one_dataset(s, &run, &places, key, name, stem),
        };
        match result {
            Ok(row) => processed.push(row),
            Err(e) if run.captured.borrow().remaining.is_none() => return Err(e),
            Err(e) => {
                failed += 1;
                processed.push(json!({"dataset": name, "error": e.to_string()}));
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
/// through a link is checked at the file the link leads to as well. An image an SVG links to whose
/// file holds its bytes already is not written again ([`super::export_names::holds_bytes`]).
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
    /// None without a folder. Its links are followed only when the file access in force lets the
    /// batch read or write it; otherwise the folder is taken as written, made absolute, so a
    /// subfolder the batch may write is still checked. Paths are compared without the `\\?\` that
    /// following links adds on Windows ([`crate::cmd::findfiles::plain`]).
    fn of(folder: Option<&str>) -> Option<Self> {
        let folder = folder?;
        let allowed = crate::file_access::check_write_unrecorded(folder).is_ok() || crate::file_access::check_read(folder).is_ok();
        let folder = if allowed { std::fs::canonicalize(folder).ok()? } else { std::path::absolute(folder).ok()? };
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

/// Plays `commands`, the steps of `run` with their paths rewritten, as one `command.batch`, in which
/// a save step that writes no file fails, as when the Actions panel plays the action. When a step
/// fails, the error names it by its place in the caller's `commands`, from 1, counting the Open
/// steps the batch skipped (`places` gives the index there of each step of `run`):
/// ``action step 3 (`object.move`) failed: …``. Any other error, such as one about the whole batch,
/// stays as it is. A save step that Override Save points into the destination folder fails before
/// it writes a file when one of its files is a file that an earlier step wrote
/// ([`play_checking_saves`]).
#[cfg(not(target_arch = "wasm32"))]
fn play_steps(s: &mut Session, run: &Run<'_>, places: &[usize], mut commands: Vec<Value>, source: &str) -> Result<Value> {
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
    let result = if run.steps.iter().any(|c| is_save(c) && redirects(run, c)) {
        play_checking_saves(s, run, &params, source)
    } else {
        s.execute("command.batch", &params)
    };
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

/// Runs the `command.batch` with `params` of the pass over `source`, keeping in [`Run::written`] the
/// files that the steps Override Save or Override Export points into the destination folder make or
/// change. Such a save step fails, before it writes a file, when one of its files, named as the step
/// runs (after an artboard rename), is a file that such an export step of the run wrote, or that
/// such a save step of another source's pass wrote. A save step may write again the files an earlier
/// save step of its own pass wrote.
#[cfg(not(target_arch = "wasm32"))]
fn play_checking_saves(s: &mut Session, run: &Run<'_>, params: &Value, source: &str) -> Result<Value> {
    use super::batch::batch_with;

    let step = std::rc::Rc::new(std::cell::RefCell::new(StepWrites::default()));
    let (checked, written, pass) = (step.clone(), run.written.clone(), source.to_string());
    let guard: crate::file_access::WriteGuard = std::rc::Rc::new(move |path: &std::path::Path| {
        let mut step = checked.borrow_mut();
        if !step.redirected {
            return Ok(());
        }
        let key = written_key(path);
        let earlier = |(by, by_save): &(String, bool)| !*by_save || *by != pass;
        if step.save && written.borrow().get(&key).is_some_and(earlier) {
            let name = path.file_name().map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy());
            return Err(format!("the save would replace {name}, which an earlier step of this batch wrote"));
        }
        step.seen.entry(key).or_insert_with(|| (path.to_path_buf(), stamp(path)));
        Ok(())
    });
    // The files the step that ran last made or changed. A file it only checked, or one it did not
    // write after all (an export that asks before it replaces a file), keeps its stamp.
    let keep_writes = || {
        let mut step = step.borrow_mut();
        let save = step.save;
        let wrote = step.seen.drain().filter(|(_, (path, before))| stamp(path).is_some_and(|now| Some(now) != *before));
        run.written.borrow_mut().extend(wrote.map(|(key, _)| (key, (source.to_string(), save))));
    };
    let result = crate::file_access::with_write_guard(guard, || {
        s.execute_with("command.batch", params, |s, _, p| {
            batch_with(s, p, |command| {
                keep_writes();
                *step.borrow_mut() = StepWrites { redirected: redirects(run, command), save: is_save(command), seen: Default::default() };
            })
        })
    });
    keep_writes();
    result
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
    ext: &str,
    stem_for: impl FnOnce(&crate::DocState) -> String,
    guard: Option<crate::file_access::WriteGuard>,
) -> Result<Value> {
    s.execute("document.open", &json!({"path": path}))?;
    // The name is picked before `guard` is in force: the guard refuses the names it looks at.
    let stem = stem_for(s.doc()?);
    let rewritten = rewrite_paths(run.steps, run.override_save, run.override_export, run.dest_folder, &stem, ext);
    let pass = |s: &mut Session| -> Result<Value> {
        let batch = play_steps(s, run, places, rewritten, path)?;
        // Folder sources open a file per pass: close after Save and Close / Folder.
        finish_destination(s, run, &stem, ext, path, true)?;
        Ok(batch)
    };
    let batch = match guard {
        Some(guard) => crate::file_access::with_write_guard(guard, || pass(s))?,
        None => pass(s)?,
    };
    Ok(json!({"path": path, "result": batch}))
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
fn process_one_dataset(s: &mut Session, run: &Run<'_>, places: &[usize], key: &str, name: &str, stem: &str) -> Result<Value> {
    s.execute("dataset.select", &json!({"name": name}))?;
    let rewritten = rewrite_paths(run.steps, run.override_save, run.override_export, run.dest_folder, stem, "vectorcraft");
    let batch = play_steps(s, run, places, rewritten, key)?;
    // Data sets share one open document: write each row out but leave it open for the next.
    finish_destination(s, run, stem, "vectorcraft", "", false)?;
    Ok(json!({"dataset": name, "result": batch}))
}

#[cfg(not(target_arch = "wasm32"))]
fn finish_destination(s: &mut Session, run: &Run<'_>, stem: &str, ext: &str, source_path: &str, close: bool) -> Result<()> {
    match run.destination {
        "none" => Ok(()),
        "saveAndClose" => {
            if !source_path.is_empty() {
                s.execute("document.save", &json!({"path": source_path}))?;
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
            let out_ext = if ext.is_empty() { "vectorcraft" } else { ext };
            let out = output_path(folder, stem, out_ext).ok_or_else(|| bad("action.batch", "unsafe destination file name"))?;
            let out = out.to_string_lossy().into_owned();
            // When `close` is false (data sets), write a copy so the template keeps its path.
            write_result(s, &out, out_ext, !close)?;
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
/// read and write.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_stems(
    names: &[String],
    doc_stem: &str,
    naming: &str,
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    saved: &serde_json::Map<String, Value>,
) -> Result<Vec<String>> {
    use super::screens::{file_part, safe_file_name};

    if !matches!(naming, "fileNumber" | "fileDataSetName" | "dataSetName") {
        return Err(bad("action.batch", "`datasetFileNaming` must be `fileNumber`, `fileDataSetName` or `dataSetName`"));
    }
    let doc_stem = safe_file_name(doc_stem);
    let doc_stem = if doc_stem.is_empty() || matches!(doc_stem.as_str(), "." | "..") { "Untitled" } else { &doc_stem };
    let bases = names.iter().enumerate().map(|(i, name)| {
        let safe = file_part(name);
        let safe_data_set = safe_file_name(&safe);
        let ordinal = format!("{doc_stem}{:03}", i + 1);
        match naming {
            "fileNumber" => ordinal,
            "dataSetName" if !safe_data_set.is_empty() => safe_data_set,
            "dataSetName" => ordinal,
            // Without trailing periods and spaces, which Windows drops from a folder name, so the
            // Export for Screens folders of `Set.` and `Set` are numbered apart.
            _ => safe_file_name(&format!("{doc_stem}_{safe}")),
        }
    });
    let outputs = dataset_output_extensions(run, doc, saved, "vectorcraft");
    let mut taken = std::collections::HashSet::new();
    let mut reserved = std::collections::HashSet::new();
    let mut stems = Vec::with_capacity(bases.len());
    for base in bases {
        let mut candidate = base.clone();
        let mut suffix = 2;
        while taken.contains(&candidate.to_lowercase())
            || dataset_output_paths(run.dest_folder, &candidate, &outputs, doc)
                .iter()
                .any(|path| reserved.contains(&path.to_string_lossy().to_lowercase()))
            || dataset_output_exists(run.dest_folder, &candidate, &outputs, doc)
        {
            if suffix > 10_000 {
                return Err(bad("action.batch", "no free data set file name in destination folder"));
            }
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        taken.insert(candidate.to_lowercase());
        reserved
            .extend(dataset_output_paths(run.dest_folder, &candidate, &outputs, doc).into_iter().map(|path| path.to_string_lossy().to_lowercase()));
        stems.push(candidate);
    }
    Ok(stems)
}

#[cfg(not(target_arch = "wasm32"))]
struct DatasetOutput {
    ext: String,
    artboards: bool,
    joiner: &'static str,
    /// An Export for Screens or Export Assets step writes into the folder `{stem}` instead.
    folder: bool,
    /// The extension of the image map a JPEG export writes beside each image (`imageMap`).
    map: Option<&'static str>,
}

/// Lists step output extensions and reserves artboard file names for saves with any artboard or
/// exports with multiple artboards. Per-artboard names count for vectorcraft, template, AI and AIT
/// saves unless the step gives `separateArtboards: false`, EPS saves of two or more artboards unless
/// it gives `useArtboards: false`, and SVG, SVGZ, EPS, raster, DXF, EMF, WMF and AI exports unless
/// the step gives `useArtboards: false`. A legacy AI save counts them for two or more artboards
/// whatever `separateArtboards` says ([`writes_legacy_ai`]). A JPEG export whose `imageMap` is
/// `client` or `server` also reserves the `.html` or `.map` file beside each image, when the
/// document has an object with a URL and an Image Map shape ([`super::imagemap::has_areas`]). An
/// Export for Screens or Export Assets step reserves the folder `{stem}` ([`rewrite_paths`]). A step
/// without a format and the Folder destination write `default_ext` (`vectorcraft` when it is
/// empty). The Folder destination saves without options, so the save takes the options the document
/// remembers (`saved`): its artboard files count when the document remembers `separateArtboards` on
/// (for EPS `useArtboards`, or artboards named without `useArtboards: false`; for AI also the
/// legacy version), or when the last save step in that format that gives options (or
/// `useRememberedOptions: false`) turns it on.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_output_extensions(
    run: &Run<'_>,
    doc: &vectorcraft_doc::Document,
    saved: &serde_json::Map<String, Value>,
    default_ext: &str,
) -> Vec<DatasetOutput> {
    let default_ext = if default_ext.is_empty() { "vectorcraft" } else { default_ext };
    let mut outputs = Vec::new();
    if run.destination == "folder" {
        let format_id = super::format(default_ext).map(|f| f.id).unwrap_or("vectorcraft");
        let (key, least) = match format_id {
            "vectorcraft" | "template" | "ai" | "ait" => ("separateArtboards", 1),
            "eps" => ("useArtboards", 2),
            _ => ("", usize::MAX),
        };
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
            matches!(step.get("command").and_then(Value::as_str), Some("document.save" | "file.saveAs"))
                && format.is_none_or(|format| format == format_id)
        };
        let remembered = run
            .steps
            .iter()
            .rev()
            .find(|step| in_format(step) && gives_options(step))
            .map_or_else(|| selects(&|k: &str| saved.get(k).cloned()), |step| selects(&|k: &str| step_value(step, k).cloned()));
        let artboards = doc.artboards.len() >= least && remembered;
        let joiner = if format_id == "eps" { "_" } else { "-" };
        outputs.push(DatasetOutput { ext: default_ext.into(), artboards, joiner, folder: false, map: None });
    }
    for step in run.steps {
        let id = step.get("command").and_then(Value::as_str).unwrap_or("");
        if run.override_export && matches!(id, "document.exportForScreens" | "assets.export") {
            outputs.push(DatasetOutput { ext: String::new(), artboards: false, joiner: "-", folder: true, map: None });
            continue;
        }
        let writes = (run.override_save && matches!(id, "document.save" | "file.saveAs"))
            || (run.override_export && matches!(id, "document.export" | "document.exportSelection"));
        if writes {
            let format = step.get("params").and_then(|p| p.get("format")).and_then(Value::as_str).filter(|f| !f.is_empty());
            let ext = match format {
                Some(format) if super::format(format).is_some() => format_extension(format),
                Some(_) => continue,
                None => default_ext.to_string(),
            };
            if safe_extension(&ext) {
                let format_id = super::format(format.unwrap_or(default_ext)).map(|f| f.id).unwrap_or("vectorcraft");
                let is_save = matches!(id, "document.save" | "file.saveAs");
                let given = |key: &str| step_value(step, key).and_then(Value::as_bool);
                let artboards = if is_save && writes_legacy_ai(id, format_id, step_value(step, "aiVersion")) {
                    doc.artboards.len() > 1
                } else if is_save {
                    // An EPS save with Use Artboards writes `<name>_<artboard>.eps` for two or more
                    // artboards; a step that turns the option off writes no artboard files.
                    match format_id {
                        "vectorcraft" | "template" | "ai" | "ait" => !doc.artboards.is_empty() && given("separateArtboards") != Some(false),
                        "eps" => doc.artboards.len() > 1 && given("useArtboards") != Some(false),
                        _ => false,
                    }
                } else {
                    doc.artboards.len() > 1
                        && id == "document.export"
                        && given("useArtboards") != Some(false)
                        && matches!(
                            format_id,
                            "svg"
                                | "svgz"
                                | "eps"
                                | "png"
                                | "jpg"
                                | "webp"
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
                };
                // A JPEG export with an image map also writes `{image stem}.html` or `.map` when the
                // document has an object the map makes an area of. Export Selection writes no map.
                let map = (id == "document.export" && format_id == "jpg" && super::imagemap::has_areas(doc))
                    .then(|| step_value(step, "imageMap"))
                    .flatten()
                    .and_then(Value::as_str)
                    .and_then(super::imagemap::MapKind::from_id)
                    .filter(|kind| *kind != super::imagemap::MapKind::None)
                    .map(super::imagemap::MapKind::ext);
                outputs.push(DatasetOutput { ext, artboards, joiner: if format_id == "eps" { "_" } else { "-" }, folder: false, map });
            }
        }
    }
    outputs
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

/// The files and folders of [`dataset_output_paths`] that already exist, in a destination folder
/// the batch may write, each one a path the batch may write: a write would replace them, so the
/// write access is what this checks, without reading them. A link counts whether or not it leads
/// anywhere.
#[cfg(not(target_arch = "wasm32"))]
fn dataset_existing_outputs(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<std::path::PathBuf> {
    let Some(folder) = folder else { return Vec::new() };
    if super::may_write(folder).is_err() {
        return Vec::new();
    }
    dataset_output_paths(Some(folder), stem, outputs, doc)
        .into_iter()
        .filter(|path| {
            // A link is an entry of the folder checked above, whatever it leads to; the file access
            // checks a write to it as it is written.
            let link = path.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink());
            link || super::may_write(&path.to_string_lossy()).is_ok() && path.exists()
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn dataset_output_paths(folder: Option<&str>, stem: &str, outputs: &[DatasetOutput], doc: &vectorcraft_doc::Document) -> Vec<std::path::PathBuf> {
    let Some(folder) = folder else { return Vec::new() };
    let boards: Vec<_> = (0..doc.artboards.len()).collect();
    let mut parts = super::artboard_file_names(doc, &boards);
    for board in boards {
        parts.extend(super::artboard_file_names(doc, &[board]));
    }
    let mut paths = Vec::new();
    for output in outputs {
        if output.folder {
            paths.extend(output_folder(folder, stem));
            continue;
        }
        if !safe_extension(&output.ext) || super::format(&output.ext).is_none() {
            continue;
        }
        let start = paths.len();
        paths.extend(output_path(folder, stem, &output.ext));
        if output.artboards {
            for part in &parts {
                paths.extend(output_path(folder, &format!("{stem}{}{part}", output.joiner), &output.ext));
            }
        }
        if let Some(map) = output.map {
            let maps: Vec<_> = paths[start..].iter().map(|image| image.with_extension(map)).collect();
            paths.extend(maps);
        }
    }
    paths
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

/// Point Save / Export steps at `dest_folder/{stem}.{ext}` when overrides are on: `ext` is the
/// extension of the step's `format` ([`format_extension`]), else `default_ext`. Export for Screens
/// and Export Assets steps get `dest_folder/{stem}` as their `folder`, one folder for each source
/// file or data set, and name the files in it themselves.
#[cfg(not(target_arch = "wasm32"))]
fn rewrite_paths(
    steps: &[Value],
    override_save: bool,
    override_export: bool,
    dest_folder: Option<&str>,
    stem: &str,
    default_ext: &str,
) -> Vec<Value> {
    let Some(folder) = dest_folder else {
        return steps.to_vec();
    };
    steps
        .iter()
        .map(|c| {
            let id = c.get("command").and_then(Value::as_str).unwrap_or("");
            let mut c = c.clone();
            let rewrite = (override_save && matches!(id, "document.save" | "file.saveAs"))
                || (override_export && matches!(id, "document.export" | "document.exportForScreens" | "document.exportSelection" | "assets.export"));
            if !rewrite {
                return c;
            }
            let params = c.get("params").cloned().unwrap_or(json!({}));
            let mut params = params.as_object().cloned().unwrap_or_default();
            if matches!(id, "document.exportForScreens" | "assets.export") {
                let Some(dir) = output_folder(folder, stem) else { return c };
                params.insert("folder".into(), json!(dir.to_string_lossy()));
            } else {
                let ext = match params.get("format").and_then(Value::as_str).filter(|f| !f.is_empty()) {
                    Some(f) => format_extension(f),
                    None => default_ext.to_string(),
                };
                if params.get("format").and_then(Value::as_str).filter(|f| !f.is_empty()).is_some_and(|f| super::format(f).is_none()) {
                    return c;
                }
                let Some(file) = output_path(folder, stem, &ext) else { return c };
                params.insert("path".into(), json!(file.to_string_lossy()));
            }
            if let Some(o) = c.as_object_mut() {
                o.insert("params".into(), Value::Object(params));
            }
            c
        })
        .collect()
}

/// The extension of the file a step writes in `format` (an id or extension, as [`super::format`]
/// reads it: any case, a leading dot allowed): the extension as written, in lower case and without
/// the dot, when it is one of the format's (`SVG` → `svg`, `.JPEG` → `jpeg`), else the format's
/// first (`png8` → `png`, `template` → `vctemplate`). An unknown format (`xyz`) keeps its spelling,
/// and the step fails with its command's error.
#[cfg(not(target_arch = "wasm32"))]
fn format_extension(format: &str) -> String {
    let written = format.trim_start_matches('.').to_ascii_lowercase();
    match super::format(format) {
        Some(f) if f.extensions.contains(&written.as_str()) => written,
        Some(f) => f.extensions.first().map_or(written, |e| (*e).to_string()),
        None => format.to_string(),
    }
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
        assert_eq!(file_names(&dest), ["a\\b.svg"], "{r}");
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
        let result = s.execute("action.batch", &json!({"source": "datasets", "commands": commands}));
        CAPTURE_LIMIT.set(saved_limit);
        let err = result.unwrap_err().to_string();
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
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("action step 2 (`file.saveAs`) failed: the save would replace Alpha.pdf"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha.pdf"]);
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
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha-Notes.vectorcraft"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-Notes.vectorcraft", "Alpha.vectorcraft"]);
        let mut opened = Session::new();
        opened.execute("document.open", &json!({"path": dest.join("Alpha-Notes.vectorcraft").to_string_lossy()})).unwrap();
        assert_eq!(opened.doc().unwrap().doc.artboards.len(), 1);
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
            };
            assert_eq!(
                dataset_stems(&["Alpha".into()], "source", "dataSetName", &run, &vectorcraft_doc::Document::new(100.0, 80.0), &Default::default())
                    .unwrap_or_else(|e| panic!("{format}: {e}")),
                ["Alpha"],
                "{format}"
            );
            assert_eq!(rewrite_paths(&steps, false, true, Some(&folder), "Alpha", "vectorcraft"), steps, "{format}");
        }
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
            &[DatasetOutput { ext: "svg".into(), artboards: false, joiner: "-", folder: false, map: None }],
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
