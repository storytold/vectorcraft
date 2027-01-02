use vectorcraft_engine::cmd::mojikumi_sets;
use vectorcraft_engine::cmd::plugin::InstallApproval;
use vectorcraft_plugins::permissions;
pub(crate) use vectorcraft_ui_dialogs::io::open::EXPORT_PRESETS;

use std::path::Path;
use std::sync::Arc;

use craft::host::{PickKind, PickRequest, Picked};
use craft::platform::open::same_file;
use vectorcraft_doc::source::SourceError;
use vectorcraft_engine::cmd::fileio::{FileBytes, FileInput, OpenFile, ReadFrom};

use super::save::{notes_of, show_with_notes, suggested};
use super::{Value, VectorcraftApp, dialogs, fileio, json};
use crate::dialogs::import_opens::Held;
use crate::file_asks::{self, Owner};
use crate::i18n::LangExt as _;

/// Template extensions New from Template's open dialog lists first.
const TEMPLATE_EXTS: &[&str] = &["vctemplate", "ait", "vectorcraft", "drawcraft"];

/// Open bytes of any readable format as a new document (templates open untitled); swatch and
/// graphic style library files open in the library panel, Libraries panel files are added to it,
/// flattener, PDF, print, perspective grid and export presets, composite fonts and Mojikumi sets are imported, a shortcut set another
/// app saved (`.kys`) opens Import Shortcut Set, and a script written for the reference app
/// (`.js`, `.mjs`, `.jsx`, `.jsxinc`, `.jsxbin`) shows its check (Check Script…). → `document.open`'s result for
/// a document opened now (its `warnings` say what didn't come in as it was), `{dialog}` for a
/// document waiting for its profile question ([`open_document`]), else null. A shared file is held
/// without a copy unless its buffer has much spare room at the end ([`FileBytes::to_shared`]).
pub fn open_bytes<'a>(app: &mut VectorcraftApp, name: &str, file: impl Into<FileBytes<'a>>, path: Option<String>) -> Result<Value, String> {
    open_bytes_with(app, name, file.into(), path, &Value::Null)
}

/// [`open_bytes`], a document opening with `document.open`'s params `p`.
fn open_bytes_with(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<String>, p: &Value) -> Result<Value, String> {
    let bytes = file.bytes();
    let opens = opens_as_content(name, bytes);
    // A plug-in is installed: a JavaScript plug-in's manifest by its path, which the script it
    // names is read beside. Without a path the manifest's bytes alone are refused, since they hold
    // no script (`vectorcraft_plugins::js::SOURCE_RULE`).
    if opens == Some(OpensAs::Plugin) {
        let js = vectorcraft_plugins::registry::is_js_package(std::path::Path::new(name));
        let module = match path.as_deref() {
            Some(path) if js => json!({ "path": path }),
            _ => json!({"dataBase64": vectorcraft_format::base64_encode(bytes), "name": path.as_deref().unwrap_or(name)}),
        };
        return install_module(app, module).map(|_| Value::Null);
    }
    if opens == Some(OpensAs::ShortcutSet) {
        return dialogs::shortcut_import::open(app, name, bytes).map(|_| Value::Null);
    }
    if opens == Some(OpensAs::Script) {
        let params = match path {
            Some(path) => json!({ "path": path }),
            None => vectorcraft_engine::cmd::scripts::check_bytes_params(name, bytes),
        };
        return dialogs::script_check::check(app, params).map(|_| Value::Null);
    }
    if let Some(OpensAs::Presets { import: "imageTrace.presets.import", .. }) = opens {
        return dialogs::tracing_presets::open_file(app, bytes).map(|_| Value::Null);
    }
    if let Some(OpensAs::Presets { import, what }) = opens {
        if import == mojikumi_sets::IMPORT && bytes.len() > mojikumi_sets::MAX_FILE_BYTES {
            return Err(tl!("the file is larger than 4 MB").into());
        }
        import_presets(app, import, what, serde_json::json!({"dataBase64": vectorcraft_format::base64_encode(bytes)}))?;
        return Ok(Value::Null);
    }
    if opens == Some(OpensAs::Material) {
        let params = match path.as_deref() {
            Some(path) if fileio::extension(name) != "zip" && (app.services.read.is_some() || app.services.open_reader.is_some()) => {
                json!({"path": path})
            }
            _ => {
                if bytes.len() > vectorcraft_engine::cmd::materials::MAX_IMPORT_BYTES {
                    return Err(tl!("Material data exceeds the size limit").into());
                }
                json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})
            }
        };
        return open_material(app, params, path.as_deref());
    }
    if opens == Some(OpensAs::Library) {
        return crate::panels::libraries::import(app, json!({"dataBase64": vectorcraft_format::base64_encode(bytes)})).map(|_| Value::Null);
    }
    let swatches = opens == Some(OpensAs::SwatchLibrary);
    if swatches || opens == Some(OpensAs::StyleLibrary) {
        let p = match path {
            Some(path) => serde_json::json!({ "path": path }),
            // The file's bytes as they are (`.ase` swatch libraries are binary).
            None => serde_json::json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)}),
        };
        let load = if swatches { crate::panels::swatches::load_library } else { crate::panels::graphic_styles::load_library };
        return load(app, p).map(|_| Value::Null);
    }
    // A PDF with several pages or a password asks first (the Import PDF dialog), and so do a DXF
    // drawing (DXF Import Options), a text file (Text Import Options, unless `p` gives `text`) and
    // a PSD file with several layers or with slices (PSD Import Options), unless `p` says how its
    // layers come in.
    if dialogs::import_opens::offer(app, name, file, path.as_deref(), p)? {
        return Ok(Value::Null);
    }
    open_document(app, name, file, path, p)
}

/// The kinds of file File → Open installs, imports, checks, shows in the library panel or the
/// Libraries panel, or reviews in Import Shortcut Set ([`opens_as`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OpensAs {
    /// A WebAssembly plug-in: installed.
    Plugin,
    /// A shortcut set another app saved (`.kys`): reviewed in Import Shortcut Set.
    ShortcutSet,
    /// A script written for the reference app: checked without running it (Check Script…).
    Script,
    /// Flattener, PDF, print, perspective grid or export presets, composite fonts or Mojikumi sets:
    /// imported with command `import`, and `what` names them in the status bar.
    Presets { import: &'static str, what: &'static str },
    /// A Libraries panel file: added to the Libraries panel as a new library.
    Library,
    /// A swatch library: opened in the library panel.
    SwatchLibrary,
    /// A graphic style library: opened in the library panel.
    StyleLibrary,
    /// A 3D material imported into the active document.
    Material,
}

/// Run presets command `import` with `p` (the file) and say in the status bar which presets
/// (`what`) it added, then its `warnings` → its result.
pub(crate) fn import_presets(app: &mut VectorcraftApp, import: &str, what: &str, p: Value) -> Result<Value, String> {
    let r = app.run(import, p)?;
    let texts = |key: &str| r[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
    let names = texts("imported").join(", ");
    let imported = if names.is_empty() { format!("No new {what}") } else { format!("Imported {what}: {names}") };
    app.status([vec![imported.as_str()], texts("warnings")].concat().join("; "));
    Ok(r)
}

/// The kind of file named `name` (by its extension) that File → Open installs, imports, checks,
/// shows in the library panel or the Libraries panel, or reviews in Import Shortcut Set
/// ([`open_bytes`]), else `None`. A drop opens these files the same way, wherever they are dropped
/// ([`VectorcraftApp::drop_target`]).
pub fn opens_as(name: &str) -> Option<OpensAs> {
    let ext = fileio::extension(name);
    let presets = [
        (vectorcraft_engine::cmd::flatten::PRESET_EXTS, "flattener.presets.import", "flattener presets"),
        (vectorcraft_engine::cmd::pdfcmds::PRESET_EXTS, "pdf.preset.import", "PDF presets"),
        (vectorcraft_engine::cmd::printpresets::PRESET_EXTS, "print.presets.import", "print presets"),
        (vectorcraft_engine::cmd::perspgrid::PRESET_EXTS, "perspective.presets.import", "perspective grid presets"),
        (vectorcraft_engine::cmd::TRACE_PRESET_EXTS, "imageTrace.presets.import", "tracing presets"),
        (fileio::SCREEN_EXPORT_PRESET_EXTS, "document.exportPresets.import", EXPORT_PRESETS),
        (vectorcraft_engine::cmd::compositefonts::EXTS, "type.compositeFonts.import", "composite fonts"),
        (mojikumi_sets::EXTS, mojikumi_sets::IMPORT, "Mojikumi sets"),
    ];
    if vectorcraft_engine::cmd::plugin::EXTS.contains(&ext.as_str()) {
        Some(OpensAs::Plugin)
    } else if vectorcraft_engine::cmd::shortcutset::EXTS.contains(&ext.as_str()) {
        Some(OpensAs::ShortcutSet)
    } else if vectorcraft_engine::cmd::scripts::EXTS.contains(&ext.as_str()) {
        Some(OpensAs::Script)
    } else if let Some(&(_, import, what)) = presets.iter().find(|(exts, ..)| exts.contains(&ext.as_str())) {
        Some(OpensAs::Presets { import, what })
    } else if vectorcraft_engine::cmd::library::LIBRARY_EXTS.contains(&ext.as_str()) {
        Some(OpensAs::Library)
    } else if vectorcraft_engine::cmd::swatchlib::LIBRARY_EXTS.contains(&ext.as_str()) {
        Some(OpensAs::SwatchLibrary)
    } else if matches!(ext.as_str(), "mtlx" | "gltf" | "glb" | "zip") {
        Some(OpensAs::Material)
    } else if ext == vectorcraft_doc::style_libs::STYLES_EXT {
        Some(OpensAs::StyleLibrary)
    } else {
        None
    }
}

/// Content wins for ZIP-based documents, including a PhotoCraft drawing with a generic ZIP name.
fn opens_as_content(name: &str, bytes: &[u8]) -> Option<OpensAs> {
    let opens = opens_as(name);
    if opens == Some(OpensAs::Material) && fileio::extension(name) == "zip" && fileio::detect(name, bytes).is_some() { None } else { opens }
}

fn open_material(app: &mut VectorcraftApp, params: Value, path: Option<&str>) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err(tl!("Open a drawing before importing a material.").into());
    }
    let result = app.run("material.import", params)?;
    let reveal_error = result["name"].as_str().and_then(|name| crate::panels::three_d::opened_material(app, name).err());
    let reveal_message = reveal_error.map(|error| format!("{}. {}", tl!("Material imported"), error));
    if let Some(path) = path {
        note_recent(app, path);
    }
    let mut warnings: Vec<&str> = result["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if let Some(error) = &reveal_message {
        warnings.push(error);
    }
    if !warnings.is_empty() {
        app.status(warnings.join("; "));
    }
    Ok(result)
}

/// Open a document through the engine loader with the `document.open` options in `p` →
/// `document.open`'s result, or `{dialog}` when Edit › Color Settings asks about its profile first
/// ([`dialogs::profile_mismatch::open_or_ask_then`]): the document then opens, and goes on the recent
/// files, once the question is answered. SVG sizing, PDF font and Text As preferences supply
/// missing options; explicit command options keep their precedence. A file given shared
/// ([`fileio::share_file`]) is read without a copy of it, and an image document keeps its buffer.
pub fn open_document<'a>(
    app: &mut VectorcraftApp,
    name: &str,
    file: impl Into<FileBytes<'a>>,
    path: Option<String>,
    p: &Value,
) -> Result<Value, String> {
    open_document_then(app, name, file.into(), path, p, None)
}

/// [`open_document`] with a completion that runs only after the document opens successfully.
pub(crate) fn open_document_then(
    app: &mut VectorcraftApp,
    name: &str,
    file: FileBytes<'_>,
    path: Option<String>,
    p: &Value,
    then: Option<crate::opening::Then>,
) -> Result<Value, String> {
    open_document_read(app, path, p, then, |from, p, update_links, low_res_proxy_eps| {
        fileio::read_stamped_for_open(name, file, from, p, update_links, low_res_proxy_eps, true)
    })
}

/// [`open_document`] of `file`, opened at `path` and left on disk for a reader that takes parts of it.
pub(crate) fn open_document_on_disk(app: &mut VectorcraftApp, path: &str, file: &OpenFile, p: &Value) -> Result<Value, String> {
    open_document_on_disk_then(app, path, file, p, None)
}

/// [`open_document_on_disk`] with a completion that runs only after the document opens successfully.
pub(crate) fn open_document_on_disk_then(
    app: &mut VectorcraftApp,
    path: &str,
    file: &OpenFile,
    p: &Value,
    then: Option<crate::opening::Then>,
) -> Result<Value, String> {
    open_document_read(app, Some(path.to_string()), p, then, |from, p, update_links, low_res_proxy_eps| {
        fileio::read_open_file_for_open(path, file, from, p, update_links, low_res_proxy_eps, true)
    })
}

/// [`open_document_then`] of the document that `read` gives, called with where the file was read from
/// ([`crate::opening::read_from`]), the params `p` completed by the preferences, whether modified links
/// are read again and whether EPS files show their previews.
fn open_document_read(
    app: &mut VectorcraftApp,
    path: Option<String>,
    p: &Value,
    then: Option<crate::opening::Then>,
    read: impl FnOnce(ReadFrom, &Value, bool, bool) -> vectorcraft_engine::Result<fileio::ReadFile>,
) -> Result<Value, String> {
    let p = app.session.prefs.with_open_import_choices(p);
    let p = &dialogs::import_pdf::with_preferred_text_as(app, p);
    let update_links = app.session.prefs.update_links == "automatically";
    let low_res_proxy_eps = app.session.prefs.low_res_proxy_eps;
    let from = crate::opening::read_from(app, path.clone());
    let file = read(from, p, update_links, low_res_proxy_eps).map_err(|e| e.to_string())?;
    dialogs::profile_mismatch::open_or_ask_then(app, file, path, dialogs::profile_mismatch::OpenRead::Immediate, then)
}

/// Does a caller of [`open_bytes`] that opens a path named `name` put it on the recent files
/// itself? Only for a file that opens as no document ([`opens_as`]), except materials which record
/// their own successful imports. A document opened from a path
/// is put there as it opens ([`open_document`]): at once, once its profile question is answered,
/// or once its import options are confirmed, and not when they are canceled.
pub(crate) fn caller_notes_recent(name: &str) -> bool {
    opens_as(name).is_some_and(|opens| opens != OpensAs::Material)
}

/// A document just opened (`r`: `document.open`'s result): the views follow, the status bar says
/// what didn't come in as it was, and missing links are asked about. The status bar names the
/// first of the notes that say reading the file left something out (the ones that make Save ask
/// before writing over it), else the first note, and keeps the notes in that order for its hover.
/// A line about the document's linked files comes before the notes ([`show_opened`]).
pub(crate) fn opened(app: &mut VectorcraftApp, r: &Value) {
    report_opened(app, r);
    // Last: a closed document read again moves from the tab `r` names to its old place.
    if let Some(index) = r["index"].as_u64().and_then(|i| usize::try_from(i).ok()) {
        crate::closed_docs::opened(app, index);
    }
}

/// [`opened`] without the closed documents: one made from a template's file is not the template read again.
pub(crate) fn report_opened(app: &mut VectorcraftApp, r: &Value) {
    follow_opened(app, r);
    let notes = open_notes(app, r);
    crate::dialogs::missing_links::after_open(app, r, notes);
}

/// The views follow the document just opened (`r`), and Save compares its file with the version read.
fn follow_opened(app: &mut VectorcraftApp, r: &Value) {
    app.sync_views();
    let index = r["index"].as_u64().and_then(|i| usize::try_from(i).ok());
    if let Some(st) = index.and_then(|i| app.session.documents().get(i))
        && let Some(path) = &st.path
    {
        // Another document may have taken this name while the open waited for an answer.
        if crate::io::is_web(app)
            && let Some(name) = host_file_name(path)
            && host_name_taken(app, &name, Some(st.uid))
        {
            if let Some(st) = app.session.document_mut(st.uid) {
                st.path = None;
            }
        } else {
            // A change another app makes to this file is reported when Save writes.
            app.saves.known_now(st.uid, Path::new(path));
        }
    }
}

/// Whether the file `path` (`canonical`: its resolved form) is being read to open. A file that waits
/// for its profile question or its import options, asked or queued, is being read too. One read as a
/// template is not, and neither is one that opens as a document of its own
/// ([`crate::closed_docs::opening_apart`]): it opens as another document.
fn being_read(app: &VectorcraftApp, path: &str, canonical: Option<&Path>) -> bool {
    read_goes_on(app, path, canonical, false)
}

/// [`being_read`], or with `apart` whether the file is being read to open as a document of its own.
pub(crate) fn read_goes_on(app: &VectorcraftApp, path: &str, canonical: Option<&Path>, apart: bool) -> bool {
    let same = |open: &str| same_file(Path::new(open), Path::new(path), canonical);
    app.opening.pending.iter().any(|p| !p.template && p.apart == apart && same(&p.path))
        || !apart && app.opening.converting.iter().any(|c| c.opens() && c.path.as_deref().is_some_and(same))
        || dialogs::profile_mismatch::waits_for(app, apart, same)
        || dialogs::import_opens::waits_for(app, apart, same)
}

/// Opens the document at `path`, or shows it when it is open, for a program that answers no
/// question → `document.open`'s result. Where File › Open asks, it opens with `document.open`'s
/// defaults, the saved import choices and Color Settings' policy. Missing fonts and linked files
/// are not asked about: the status bar shows the open's notes. A file that opens as no document
/// ([`opens_as`]) is an error.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_unasked(app: &mut VectorcraftApp, path: &str) -> Result<Value, String> {
    vectorcraft_engine::file_access::check_read(path)?;
    app.session.finish_plugin_loads();
    // Checked again after the wait, as in [`open_file_with`].
    vectorcraft_engine::file_access::check_read(path)?;
    wait_for_save_of(app, path)?;
    let canonical = std::fs::canonicalize(path).ok();
    if let Some(r) = try_activate_open_document(app, path, canonical.as_deref(), &Value::Null)? {
        crate::opening::drop_waiting(app, path, canonical.as_deref());
        return Ok(r);
    }
    // A second read would open a second copy.
    if being_read(app, path, canonical.as_deref()) {
        return Err("the file is already opening".into());
    }
    const NO_DOCUMENT: &str = "the file is not a document";
    // Only a zip's contents tell whether it is a material.
    if opens_as(path).is_some() && fileio::extension(path) != "zip" {
        return Err(NO_DOCUMENT.into());
    }
    let stamp = vectorcraft_engine::SourceFile::stamp_of(path);
    let input: FileInput = match open_in_parts(app, path, &Value::Null, false)? {
        Some(file) => file.into(),
        None => {
            check_import_size(path, false)?;
            let bytes = read_for_open(app, path, fileio::freehand_input_limit())?;
            if opens_as_content(path, &bytes).is_some() {
                return Err(NO_DOCUMENT.into());
            }
            bytes.into()
        }
    };
    let p = app.session.prefs.with_open_import_choices(&Value::Null);
    let p = dialogs::import_pdf::with_preferred_text_as(app, p);
    let update_links = app.session.prefs.update_links == "automatically";
    let low_res_proxy_eps = app.session.prefs.low_res_proxy_eps;
    let from = ReadFrom { path: Some(path.to_string()), stamp };
    let file = fileio::read_input_for_open(path, input, from, &p, update_links, low_res_proxy_eps, false).map_err(|e| e.to_string())?;
    let r = fileio::open_read(&mut app.session, file).map_err(|e| e.to_string())?;
    follow_opened(app, &r);
    note_recent(app, path);
    let notes = open_notes(app, &r);
    show_opened(app, None, notes);
    Ok(r)
}

/// Show what an open says in the status bar: `notice`, a line about the document's linked files,
/// then the open's `notes` ([`opened_with_notes`]), kept for the message's hover. Without either
/// the status bar keeps its message.
pub(crate) fn show_opened(app: &mut VectorcraftApp, notice: Option<String>, notes: Vec<String>) {
    let status = match (notice, notes.first()) {
        (Some(notice), Some(first)) => opened_after_notice(&notice, notes.len(), first),
        (None, Some(first)) => opened_with_notes(notes.len(), first),
        (Some(notice), None) => notice,
        (None, None) => return,
    };
    show_with_notes(app, status, notes);
}

/// The notes of the open `r`, those of what reading the file left out (its document's
/// `import_losses`) first, each group in the order the import gave them.
pub(crate) fn open_notes(app: &VectorcraftApp, r: &Value) -> Vec<String> {
    let notes = notes_of(r);
    let index = r["index"].as_u64().and_then(|i| usize::try_from(i).ok());
    let losses = index.and_then(|i| app.session.documents().get(i)).map(|st| st.import_losses.as_slice()).unwrap_or_default();
    let (mut first, rest): (Vec<String>, Vec<String>) = notes.into_iter().partition(|n| losses.contains(n));
    first.extend(rest);
    first
}

/// The status bar's line for a document opened with `n` notes, the first of them `first`.
pub(crate) fn opened_with_notes(n: usize, first: &str) -> String {
    crate::i18n::msg_n(n as u64, "Opened with {n} note: {first}", "Opened with {n} notes: {first}", &[("first", first)])
}

/// [`opened_with_notes`] after `notice`, a line about the document's linked files.
pub(crate) fn opened_after_notice(notice: &str, n: usize, first: &str) -> String {
    crate::i18n::msg_n(
        n as u64,
        "{notice}. Opened with {n} note: {first}",
        "{notice}. Opened with {n} notes: {first}",
        &[("notice", notice), ("first", first)],
    )
}

/// An open picker for `purpose` that starts in `folder` and offers `filters`.
fn open_request<'a>(purpose: &str, folder: Option<String>, filters: impl IntoIterator<Item = (&'a str, &'a [&'a str])>) -> PickRequest {
    let request = filters.into_iter().fold(PickRequest::open(purpose), |request, (name, exts)| request.filter(name, exts));
    match folder {
        Some(folder) => request.directory(folder),
        None => request,
    }
}

/// Asks for a file to open with `request`; `then` gets its path. The web answers with the file's
/// bytes, which open as File › Open opens them (the extension decides). A cancelled picker runs
/// nothing, and a picker that failed (the browser could not read the file) reports why. While it is
/// open the reply is `{pending: "fileDialog"}`. While another file dialog is still open, which can
/// be a window the system placed out of sight, the reply is an error saying so (#6160): a second
/// picker would only wait behind the first.
fn ask_open(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    ask_open_many(app, request, owner, move |app, mut paths| then(app, paths.swap_remove(0)))
}

/// [`ask_open`] for a picker that may answer several files: `then` gets every picked path, at
/// least one, in the order the picker gave them.
fn ask_open_many(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Vec<String>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    ask_open_many_or_contents(app, request, owner, then, |app, mut files| {
        if files.len() == 1 {
            let (name, bytes) = files.swap_remove(0);
            open_bytes_reporting(app, &name, &fileio::share_file(bytes));
        } else {
            crate::opening::queue(app, files.into_iter().map(|(name, bytes)| (name, Some(bytes))));
        }
        Ok(Value::Null)
    })
}

/// [`ask_open`], where `contents` gets the names and bytes of the files the web's picker answers.
fn ask_open_or_contents(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
    contents: impl FnOnce(&mut VectorcraftApp, Vec<(String, Vec<u8>)>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    ask_open_many_or_contents(app, request, owner, move |app, mut paths| then(app, paths.swap_remove(0)), contents)
}

/// [`ask_open_many`] with a custom handler for the web picker's file contents.
fn ask_open_many_or_contents(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Vec<String>) -> Result<Value, String> + 'static,
    contents: impl FnOnce(&mut VectorcraftApp, Vec<(String, Vec<u8>)>) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    if app.file_dialog_open() {
        return Err(file_asks::busy().into());
    }
    Ok(file_asks::ask(app, request, owner, move |app, picked| match picked {
        Picked::Contents(files) => contents(app, files),
        Picked::Failed(error) => Err(error),
        picked => {
            let paths: Vec<String> = picked.paths().iter().map(|p| p.to_string_lossy().into_owned()).collect();
            if paths.is_empty() { Err("cancelled".into()) } else { then(app, paths) }
        }
    }))
}

/// Object › Plug-ins › Install Plug-in…: installs the module `p` gives (`path`, or `dataBase64`
/// with `name`), else a picked `.wasm` (the web's file picker hands the file to [`open_bytes`],
/// which installs it) → [`install_module`]'s result. With the Look Inside ZIP Archives preference
/// on, the desktop picker also offers `.zip` files ([`install_or_ask_entry`]).
pub fn install_plugin(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let given = |k: &str| p.get(k).and_then(Value::as_str).is_some_and(|v| !v.is_empty());
    if given("path") || given("dataBase64") {
        return install_or_ask_entry(app, p.clone());
    }
    if ["entry", "archiveHash"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) {
        return Err("`entry` and `archiveHash` name a plug-in in the .zip archive `path` gives, and need one".into());
    }
    let request = open_request("plugin", None, [("Plug-ins", plugin_exts(app).as_slice())]);
    ask_open(app, request, Owner::Free, |app, path| install_or_ask_entry(app, json!({ "path": path })))
}

/// The extensions Install Plug-in…'s picker offers: the plug-in files, and on the desktop `.zip`
/// while the Look Inside ZIP Archives preference is on.
pub(crate) fn plugin_exts(app: &VectorcraftApp) -> Vec<&'static str> {
    let mut exts = vectorcraft_engine::cmd::plugin::EXTS.to_vec();
    if cfg!(not(target_arch = "wasm32")) && app.session.prefs.plugin_zip_archives {
        exts.push(vectorcraft_engine::cmd::plugin::ARCHIVE_EXT);
    }
    exts
}

/// [`install_module`], except that a `.zip` `path` without `entry` or `dataBase64`, while the Look Inside .zip
/// Archives preference is on, that holds several plug-ins opens Install Plug-in from Archive on the desktop
/// to ask which one → `{pending: "pluginArchive"}`. An archive with one plug-in installs it directly.
/// When listed, the install uses the archive's SHA-256 even if it holds no plug-ins. An archive with
/// none, or the preference off, gives `plugin.install`'s error.
fn install_or_ask_entry(app: &mut VectorcraftApp, module: Value) -> Result<Value, String> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = module.get("path").and_then(Value::as_str)
        && module.get("entry").is_none_or(Value::is_null)
        && module.get("dataBase64").and_then(Value::as_str).is_none()
        && app.session.prefs.plugin_zip_archives
        && vectorcraft_engine::cmd::plugin::is_archive(path)
    {
        let (entries, hash) = vectorcraft_engine::cmd::plugin::archive_plugins(path)?;
        return install_listed_archive(app, module, entries, hash);
    }
    install_module(app, module)
}

/// Installs from the archive with the listed SHA-256, asking which plug-in to install when there are several.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install_listed_archive(app: &mut VectorcraftApp, mut module: Value, entries: Vec<String>, hash: String) -> Result<Value, String> {
    if module.get("archiveHash").is_some_and(|given| !given.is_null() && given.as_str() != Some(hash.as_str())) {
        return Err("the archive does not have the SHA-256 `archiveHash` gives: nothing was installed".into());
    }
    module["archiveHash"] = json!(hash);
    if entries.len() > 1 {
        let automated = app.automation_asked();
        return dialogs::plugin_archive::open(app, module, entries, automated);
    }
    install_module(app, module)
}

/// What permission `name` lets a plug-in do, in plain words in the UI language, with the ids of
/// the `commands` it may call for `commands`, and for `doc.read` of a plug-in whose manifest asks
/// for document information (`context`), that information too; a name the app doesn't know is
/// shown as it is.
fn permission_words(name: &str, commands: &[String], context: bool) -> String {
    let words = match permissions::Permission::parse(name) {
        Some(permissions::Permission::Commands) => {
            return crate::i18n::fmt(tl!("Run these commands on the document: {ids}"), &[("ids", &commands.join(", "))]);
        }
        Some(permissions::Permission::DocRead) if context => {
            tl!("Read the objects it is given, and the document's settings, artboards, layers and swatches")
        }
        Some(permissions::Permission::DocRead) => tl!("Read the objects it is given"),
        Some(permissions::Permission::DocWrite) => tl!("Change, add and delete objects in the document"),
        Some(permissions::Permission::State) => tl!("Keep data of its own with the document"),
        Some(permissions::Permission::EffectRender) => tl!("Change how the objects its effect is applied to are drawn"),
        Some(permissions::Permission::ExportWrite) => tl!("Write the document as a file in its own format"),
        Some(permissions::Permission::ImportRead) => tl!("Read files you open in its format and make documents from them"),
        Some(permissions::Permission::Progress) => tl!("Show its progress, see Cancel and write log lines"),
        Some(permissions::Permission::Settings) => tl!("Keep settings of its own"),
        Some(permissions::Permission::Cache) => tl!("Keep a cache of its own, which you can clear"),
        Some(permissions::Permission::Events) => tl!("Run on its own when the selection, a document or a layer changes"),
        Some(permissions::Permission::UiPanel) => tl!("Show a panel of its own in Window › Plug-ins"),
        Some(permissions::Permission::UiTool) => tl!("Add a tool to the toolbar and see where you point while you use it"),
        Some(permissions::Permission::UiHover) => tl!("Follow the pointer over the canvas while its tool is chosen, also with no button held"),
        Some(permissions::Permission::FilesRead) => tl!("Read the files you choose for it in its dialog, for that run only"),
        None => return permissions::display_text(name, permissions::MAX_SHOWN_FIELD),
    };
    words.to_string()
}

/// Installs the plug-in module that `module` names (`plugin.install`'s `path`, or `dataBase64`
/// with `name`) → `plugin.install`'s result. A plug-in that lists permissions no person has granted
/// it yet asks first, showing its name, id, version, file hash and what each permission lets it
/// do, so does a filter or an exporter that asks for a heavy budget, showing its id and file hash,
/// and so does a module that would take the place of another one with its id and get its settings
/// and cache (`replace`). When the name shown is a translation, the id lines also give the
/// manifest's own name. OK installs it if the module still has the hash the prompt showed, Cancel
/// installs nothing → `{pending}` while it asks. The `grant` and `allowHeavy` of a request are ignored: only the dialog's OK approves.
/// Every question opens the approval dialog ([`dialogs::plugin::ask_install`]). When automation
/// asked ([`VectorcraftApp::automation_asked`]), the question has no OK that installs, its
/// `replace: true` doesn't skip asking about replacing, and the answer while it asks adds
/// `approval: "personMustStartInstall"`: the person starts Install Plug-in… to install it.
/// Every text from the manifest is shown with its hidden characters escaped and its length capped
/// ([`permissions::display_text`]). On the web a worker checks the module first
/// ([`crate::plugin_runs::check_install`]) → `{pending: true}` while it does; the install then goes
/// on, and the page runs none of the module's code.
pub fn install_module(app: &mut VectorcraftApp, module: Value) -> Result<Value, String> {
    let automated = app.automation_asked();
    install_module_as(app, module, automated)
}

/// [`install_module`], as automation's install when `automated`.
pub(crate) fn install_module_as(app: &mut VectorcraftApp, module: Value, automated: bool) -> Result<Value, String> {
    if let Some(r) = crate::plugin_runs::check_install(app, &module, automated) {
        return r;
    }
    let origin = if automated { dialogs::plugin::InstallOrigin::Automation } else { dialogs::plugin::InstallOrigin::Person };
    let given = |k: &str| module.get(k).map(|v| (k.to_string(), v.clone()));
    let source = Value::Object(["path", "entry", "archiveHash", "dataBase64", "name"].into_iter().filter_map(given).collect());
    let mut install =
        Value::Object(["path", "entry", "archiveHash", "dataBase64", "name", "replace", "hash"].into_iter().filter_map(given).collect());
    let info = app.run("plugin.inspect", source)?;
    let (needs_grant, heavy) = (info["needsApproval"] == true, info["budget"] == "heavy");
    // `replace: false` asks for no replacing, so only a module without `replace` asks, or one whose
    // `replace: true` automation gave.
    let replace = module.get("replace").filter(|v| !v.is_null());
    let asks_replace = info["needsReplace"] == true && replace.is_none_or(|r| automated && *r == true);
    if !needs_grant && !heavy && !asks_replace {
        let r = app.run("plugin.install", install)?;
        report_installed(app, &r);
        return Ok(r);
    }
    // Pinned to the bytes the prompt shows.
    if install.get("hash").is_none() {
        install["hash"] = info["hash"].clone();
    }
    let shown = |k: &str, max: usize| permissions::display_text(info[k].as_str().unwrap_or_default(), max);
    // The question names the plug-in in the UI language when its manifest translates the name, and
    // then also gives the manifest's own name; both are fixed while the question is asked.
    let own_name = shown("name", permissions::MAX_SHOWN_NAME);
    let translations: vectorcraft_plugins::translations::Translations = serde_json::from_value(info["translations"].clone()).unwrap_or_default();
    let name = translations
        .name_in(crate::i18n::current().code())
        .map(|n| permissions::display_text(n.trim(), permissions::MAX_SHOWN_NAME))
        .unwrap_or_else(|| own_name.clone());
    let id_lines = |id_line: String| {
        let mut lines = vec![id_line];
        if name != own_name {
            lines.push(crate::i18n::fmt(tl!("Manifest name: {name}"), &[("name", &own_name)]));
        }
        lines
    };
    let id_line = crate::i18n::fmt(tl!("ID: {id}"), &[("id", &shown("id", permissions::MAX_SHOWN_FIELD))]);
    let mut identity = id_lines(id_line.clone());
    identity.push(crate::i18n::fmt(tl!("File SHA-256: {hash}"), &[("hash", &shown("hash", 64))]));
    let identity = identity.join("\n");
    let takes_place = tl!("This file is not the plug-in installed before with this ID. It gets the settings and cache kept for that ID.");
    if asks_replace {
        install["replace"] = json!(true);
    }
    // Taking another module's place alone asks in the approval dialog too, whose params no request
    // can rewrite.
    let asked = info["permissions"].as_array().cloned().unwrap_or_default();
    let mut paragraphs = vec![];
    if needs_grant {
        let mut lines = id_lines(id_line);
        let version = shown("version", permissions::MAX_SHOWN_FIELD);
        if !version.is_empty() {
            lines.push(crate::i18n::fmt(tl!("Version: {version}"), &[("version", &version)]));
        }
        lines.push(crate::i18n::fmt(tl!("File SHA-256: {hash}"), &[("hash", &shown("hash", 64))]));
        lines.push(String::new());
        let commands: Vec<String> = info["commandAllowlist"]
            .as_array()
            .map(|ids| ids.iter().filter_map(Value::as_str).map(|id| permissions::display_text(id, permissions::MAX_SHOWN_FIELD)).collect())
            .unwrap_or_default();
        let context = info["context"].as_array().is_some_and(|c| !c.is_empty());
        lines.extend(asked.iter().filter_map(Value::as_str).map(|p| format!("• {}", permission_words(p, &commands, context))));
        let scopes =
            std::iter::once(&info["inputScope"]).chain(info["commands"].as_array().into_iter().flatten().map(|command| &command["inputScope"]));
        let (mut layer, mut document) = (false, false);
        for scope in scopes.filter_map(Value::as_str) {
            layer |= scope == "activeLayer";
            document |= scope == "document";
        }
        if document {
            lines.push(tl!("• A filter or command can read eligible artwork throughout the active document.").to_owned());
        } else if layer {
            lines.push(tl!("• A filter or command can read eligible artwork on the active layer.").to_owned());
        }
        paragraphs.push(lines.join("\n"));
        install["grant"] = Value::Array(asked.clone());
    }
    if heavy {
        // A heavy plug-in that asks nothing else shows its id and file hash first.
        if !needs_grant && !asks_replace {
            paragraphs.push(identity.clone());
        }
        let exporter = info["kind"] == "exporter";
        let kind = if exporter { vectorcraft_plugins::Kind::Exporter } else { vectorcraft_plugins::Kind::Filter };
        let (minutes, times) = vectorcraft_plugins::heavy_terms(kind);
        let terms = if exporter {
            tl!(
                "Each export may take up to {minutes} minutes and do up to {times} times the work other exports may. With Background Export on (on the desktop) you can cancel it while it exports, otherwise the window waits until it finishes."
            )
        } else {
            tl!(
                "Each run may take up to {minutes} minutes and do {times} times the work other plug-ins may. It runs in the background, and you can cancel it."
            )
        };
        paragraphs.push(crate::i18n::fmt(terms, &[("minutes", &minutes.to_string()), ("times", &times.to_string())]));
        install["allowHeavy"] = json!(true);
    }
    if asks_replace {
        paragraphs.push(if needs_grant { takes_place.to_string() } else { format!("{identity}\n\n{takes_place}") });
    }
    let message = if needs_grant {
        crate::i18n::fmt(tl!("Install “{name}”, which asks for these permissions?"), &[("name", &name)])
    } else if heavy {
        crate::i18n::fmt(tl!("Install “{name}”, which asks for a heavy budget?"), &[("name", &name)])
    } else {
        crate::i18n::fmt(tl!("Install “{name}” in place of the plug-in with the same ID?"), &[("name", &name)])
    };
    let approval = InstallApproval {
        id: info["id"].as_str().unwrap_or_default().to_string(),
        hash: info["hash"].as_str().unwrap_or_default().to_string(),
        permissions: asked.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        heavy,
    };
    let pending = dialogs::plugin::PendingInstall { message, detail: paragraphs.join("\n\n"), params: install, approval, origin, question: None };
    Ok(dialogs::plugin::ask_install(app, pending))
}

/// Says in the status bar that `plugin.install`'s result `r` was installed.
pub(crate) fn report_installed(app: &mut VectorcraftApp, r: &Value) {
    app.status(format!("Installed plug-in {}", permissions::display_text(r["name"].as_str().unwrap_or_default(), permissions::MAX_SHOWN_NAME)));
}

/// Where File → Open… starts: the folder of the most recently opened file, else the active
/// document's (#4122).
fn open_dialog_folder(app: &VectorcraftApp) -> Option<String> {
    app.ui.recent_files.iter().find_map(|p| fileio::dialog_folder(p)).or_else(|| suggested(app, "").1)
}

/// File → Open…: `{pending: "fileDialog"}` while its picker is open. The picker takes several
/// files at once (#11373). Documents open in separate tabs in the order picked; other supported
/// files keep their usual behavior. A file that can't
/// be opened is reported and the others still open.
pub fn open_dialog(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The picker lists the extensions of the importer plug-ins the launch is still loading too.
    app.session.finish_plugin_loads();
    let request = PickRequest {
        kind: PickKind::OpenMany,
        ..open_request("document", open_dialog_folder(app), fileio::open_filters_with([("3D materials", &["zip", "mtlx", "gltf", "glb"][..])]))
    };
    ask_open_many(app, request, Owner::Free, open_each_reporting)
}

/// Type › Add Font Files: choose font bytes using the browser's normal file picker. The browser
/// keeps them for the next visit ([`crate::kept_fonts`]).
pub(crate) fn add_session_fonts(app: &mut VectorcraftApp) -> Result<Value, String> {
    if !crate::io::is_web(app) {
        return Err("Session font files are available in the web app.".into());
    }
    if app.file_dialog_open() {
        return Err(file_asks::busy().into());
    }
    let limit = crate::session_fonts::picker_read_limit(app.services.kept_fonts.is_some());
    if limit == 0 {
        return Err("The session font byte limit has been reached.".into());
    }
    let request = PickRequest { kind: PickKind::OpenMany, ..open_request("font", None, [("Font files", &["ttf", "otf", "ttc", "otc"][..])]) };
    Ok(file_asks::ask_reading_at_most(app, request, limit, Owner::Free, |app, picked| {
        let files = match picked {
            Picked::Contents(files) => files,
            Picked::Cancelled => return Err("cancelled".into()),
            Picked::Failed(error) => return Err(error),
            _ => return Err("The browser picker must supply font bytes.".into()),
        };
        Ok(crate::kept_fonts::add_picked(app, files))
    }))
}

/// [`open_reporting`] for the one file of `paths` → its result; several are queued to open in
/// turn ([`crate::opening::queue`]) → null, each failure reported for its own file.
fn open_each_reporting(app: &mut VectorcraftApp, paths: Vec<String>) -> Result<Value, String> {
    if let [path] = paths.as_slice() {
        return open_reporting(app, path);
    }
    crate::opening::queue(app, paths.into_iter().map(|path| (path, None)));
    Ok(Value::Null)
}

/// File › Open With: opens the file `p` names (`path`), else one picked among the files with the
/// extensions the importer plug-in `importer` lists, with that importer, also when a built-in
/// format reads the extension (`document.open {importer, params}`), and adds it to Open Recent; a
/// failure is reported as File › Open reports it. An importer with parameters, given no `params`,
/// asks for them first in dialog `pluginImport`, at their defaults. The web's file picker answers
/// the file's name and bytes, which open with the importer too ([`import_bytes`]). A file the user
/// picked is read off the UI thread where that is available
/// ([`crate::opening`]), and the result is then `{background: true, status}`; with `path` the file
/// opens before the reply, as automation needs.
pub fn open_with(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    open_with_on(app, p, picks_a_file(p) && crate::opening::available())
}

/// Do File › Open With's parameters leave the file to the picker?
fn picks_a_file(p: &Value) -> bool {
    p.get("path").and_then(Value::as_str).is_none_or(str::is_empty)
}

/// [`open_with`]; with `background`, the importer runs off the UI thread
/// ([`crate::opening::start_with`]), its progress window offering Cancel.
pub(crate) fn open_with_on(app: &mut VectorcraftApp, p: &Value, background: bool) -> Result<Value, String> {
    let importer = p.get("importer").and_then(Value::as_str).ok_or("missing `importer` (see document.formats)")?;
    let plugin = vectorcraft_plugins::import::named(importer).map_err(|e| e.to_string())?;
    if let Some(path) = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return import_from(app, p, path, background);
    }
    // The importer's format: its name and extensions, made once for each installation.
    let format = fileio::format(&vectorcraft_plugins::export::format_id(plugin.id())).filter(|f| f.read);
    let request = open_request("importer", open_dialog_folder(app), format.map(|f| (f.label, f.extensions)));
    let p = p.clone();
    let named = p.clone();
    ask_open_or_contents(
        app,
        request,
        Owner::Free,
        move |app, path| import_from(app, &p, &path, background),
        move |app, files| {
            // The importer's picker takes one file.
            let (name, bytes) = files.into_iter().next().ok_or("cancelled")?;
            import_bytes(app, &named, &name, bytes.into())
        },
    )
}

/// [`open_with_on`] for the file named `name` that the web's picker answered with its `bytes`: an
/// importer with parameters, given no `params`, asks for them first in dialog `pluginImport`, and
/// its Open comes back here. → `document.open`'s result, or null while the dialog asks; a failure
/// is reported as File › Open reports it.
pub(crate) fn import_bytes(app: &mut VectorcraftApp, p: &Value, name: &str, bytes: std::sync::Arc<[u8]>) -> Result<Value, String> {
    let opened = (|| {
        let importer = p.get("importer").and_then(Value::as_str).ok_or("missing `importer` (see document.formats)")?;
        let plugin = vectorcraft_plugins::import::named(importer).map_err(|e| e.to_string())?;
        if bytes.len() > vectorcraft_plugins::import::MAX_INPUT_BYTES {
            return Err(format!("can't open `{name}`: {}", vectorcraft_plugins::import::too_large()));
        }
        let importer = vectorcraft_plugins::export::format_id(plugin.id());
        let given = p.get("params").filter(|v| !v.is_null());
        if given.is_none() && !plugin.manifest().params.is_empty() {
            dialogs::plugin::open_import_bytes(app, &plugin, json!({ "name": name, "importer": importer }), bytes);
            return Ok(Value::Null);
        }
        let mut o = json!({ "importer": importer });
        if let Some(params) = given {
            o["params"] = params.clone();
        }
        open_document(app, name, &bytes[..], None, &o)
    })();
    if let Err(e) = &opened {
        report_open_error(app, name, e);
    }
    opened
}

/// [`open_with_on`] for the file at `path`. It opens as a document of its own ([`crate::closed_docs::opening_apart`]).
fn import_from(app: &mut VectorcraftApp, p: &Value, path: &str, background: bool) -> Result<Value, String> {
    crate::closed_docs::opening_apart(app, true, |app| import_apart(app, p, path, background))
}

/// [`import_from`], run as a request for a document of its own.
fn import_apart(app: &mut VectorcraftApp, p: &Value, path: &str, background: bool) -> Result<Value, String> {
    let importer = p.get("importer").and_then(Value::as_str).ok_or("missing `importer` (see document.formats)")?;
    let plugin = vectorcraft_plugins::import::named(importer).map_err(|e| e.to_string())?;
    let importer = vectorcraft_plugins::export::format_id(plugin.id());
    let given = p.get("params").filter(|v| !v.is_null());
    let mut o = json!({ "importer": importer });
    let opened = vectorcraft_engine::file_access::check_read(path).and_then(|()| {
        // The importer may read a file that stays on disk, of any size.
        let file = if plugin.manifest().reads_parts { open_in_parts(app, path, &o, false)? } else { None };
        if file.is_none() {
            check_import_size(path, true)?;
        }
        if given.is_none() && !plugin.manifest().params.is_empty() {
            dialogs::plugin::open_import(app, &plugin, json!({ "path": path, "importer": importer, "picked": picks_a_file(p) }));
            return Ok(Value::Null);
        }
        if let Some(params) = given {
            o["params"] = params.clone();
        }
        let input: FileInput = match file {
            Some(file) => file.into(),
            None => read(app, path)?.into(),
        };
        if background {
            return Ok(crate::opening::start_with(app, path, input, o));
        }
        // The open notes it on the recent files, after any question it asks first.
        open_document_read(app, Some(path.to_string()), &o, None, |from, p, update_links, low_res_proxy_eps| {
            fileio::read_input_for_open(path, input, from, p, update_links, low_res_proxy_eps, true)
        })
    });
    if let Err(e) = &opened {
        report_open_error(app, &fileio::file_name(path), e);
    }
    opened
}

/// A file at `path` that only an importer plug-in reads (with `explicit`, the one named for it),
/// larger than the importer's input limit: an error before the file is read. A file whose start
/// shows a built-in format passes when no importer was named, since a built-in reader opens it.
#[cfg(not(target_arch = "wasm32"))]
fn check_import_size(path: &str, explicit: bool) -> Result<(), String> {
    use std::io::Read as _;
    use vectorcraft_plugins::import;
    let ext = fileio::extension(path);
    if !explicit
        && (fileio::readable_format(&ext).is_some() || fileio::TEXT_DOCUMENT_EXTS.contains(&ext.as_str()) || import::for_extension(&ext).is_empty())
    {
        return Ok(());
    }
    if std::fs::metadata(path).map_or(true, |m| m.len() <= import::MAX_INPUT_BYTES as u64) {
        return Ok(());
    }
    if !explicit {
        let mut head = Vec::new();
        if let Ok(f) = std::fs::File::open(path) {
            let _ = f.take(64 << 10).read_to_end(&mut head);
        }
        if fileio::detects_readable(path, &head) {
            return Ok(());
        }
    }
    Err(format!("can't open `{}`: {}", fileio::file_name(path), import::too_large()))
}

#[cfg(target_arch = "wasm32")]
fn check_import_size(_: &str, _: bool) -> Result<(), String> {
    Ok(())
}

/// A file the user asked to open (File › Open, Open Recent, the Home screen, a drop, the Finder)
/// couldn't be: say so in a dialog as well as the status bar, which is easily missed (#861).
pub fn report_open_error(app: &mut VectorcraftApp, name: &str, e: &str) {
    app.status(format!("Couldn't open {name}: {e}"));
    let message = crate::i18n::fmt(tl!("Can't open “{name}”."), &[("name", name)]);
    dialogs::confirm::tell(app, &message, &crate::i18n::message(crate::i18n::current(), e));
}

/// [`open_bytes`] for a file the user asked to open, a failure reported ([`report_open_error`]),
/// also one that a worker's check of a plug-in module finds after it returned
/// ([`crate::plugin_runs::report_checks_as_opened`]).
pub fn open_bytes_reporting<'a>(app: &mut VectorcraftApp, name: &str, file: impl Into<FileBytes<'a>>) {
    open_bytes_reporting_at(app, name, file.into(), None);
}

/// [`open_bytes_reporting`] for a file the hosting page handed over (web: `vectorcraft:open`,
/// `window.vectorcraft.openFile`). With File Handling › `hostSaveInPlace` on, a document opens
/// with the file's name as the page receives it (`host_file_name`) as its file, read in the format
/// that name gives, so Save writes it back under that name in its format where a document opened
/// from a file of that format saves back; off, or for a file that is not a document (a plug-in, a
/// library, presets), it opens as any other bytes do. While another open document already saves
/// under that name, or when the cleaned name is longer than [`HOST_FILE_NAME_LIMIT`] characters
/// (the page would cut its extension), the new one opens untitled, so its first Save asks.
pub fn open_page_file_reporting<'a>(app: &mut VectorcraftApp, name: &str, bytes: impl Into<FileBytes<'a>>) {
    let bytes = bytes.into();
    let cleaned = cleaned_host_file_name(name);
    let file = cleaned
        .as_ref()
        .filter(|file| {
            app.session.prefs.host_save_in_place
                && file.chars().count() <= HOST_FILE_NAME_LIMIT
                && opens_as_content(file, bytes.bytes()).is_none()
                && !host_name_taken(app, file, None)
        })
        .cloned();
    // A file that saves back opens under that name, so the format read is the one written.
    let read_as = file.clone().unwrap_or_else(|| name.to_string());
    open_bytes_reporting_at(app, &read_as, bytes, file);
}

/// The most characters of a file name the hosting page receives (craft-web-host's `MAX_NAME_CHARS`).
pub(super) const HOST_FILE_NAME_LIMIT: usize = 255;

/// A file name as the hosting page receives it with `vectorcraft:save`: [`cleaned_host_file_name`]
/// cut to at most [`HOST_FILE_NAME_LIMIT`] characters.
pub(crate) fn host_file_name(raw: &str) -> Option<String> {
    cleaned_host_file_name(raw).map(|name| name.chars().take(HOST_FILE_NAME_LIMIT).collect())
}

/// A file name cleaned as the hosting page cleans it, before its length limit: the writer's
/// `fileio::file_name`, then craft-web-host's `cleaned_name` (the last `/` or `\` component,
/// control characters dropped, surrounding space trimmed). `None` when nothing is left, or only
/// `.` or `..`.
pub(super) fn cleaned_host_file_name(raw: &str) -> Option<String> {
    let name = fileio::file_name(raw);
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    (!matches!(trimmed, "" | "." | "..")).then(|| trimmed.to_owned())
}

/// Whether an open document other than the one with `uid` has a file the hosting page receives
/// under `name` ([`host_file_name`]).
pub(crate) fn host_name_taken(app: &VectorcraftApp, name: &str, uid: Option<u64>) -> bool {
    other_host_names(app, uid).any(|other| other == name)
}

/// Host filenames belonging to other open documents, including files written beside them.
pub(super) fn other_host_names(app: &VectorcraftApp, uid: Option<u64>) -> impl Iterator<Item = String> + '_ {
    app.session.documents().iter().filter(move |st| Some(st.uid) != uid).flat_map(move |st| {
        let beside = app.saves.written_beside.get(&st.uid).filter(|_| app.services.host_bridge);
        st.path.iter().chain(beside.into_iter().flatten()).filter_map(|path| host_file_name(path))
    })
}

/// [`open_bytes_reporting`] with the document's file `path`.
fn open_bytes_reporting_at(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<String>) {
    let from = crate::plugin_runs::checks_started(app);
    match open_bytes(app, name, file, path) {
        Ok(_) => crate::plugin_runs::report_checks_as_opened(app, from, name),
        Err(e) => report_open_error(app, name, &e),
    }
}

/// [`open_path`] for a file the user asked for, a failure reported ([`report_open_error`]). On
/// the desktop a document is decoded off the UI thread ([`crate::opening`]): the result is then
/// `{background: true, status}`, and the document opens in its tab (or the failure is reported)
/// once it is ready.
pub fn open_reporting(app: &mut VectorcraftApp, path: &str) -> Result<Value, String> {
    let r = open_file(app, path, crate::opening::available());
    if let Err(e) = &r {
        report_open_error(app, &fileio::file_name(path), e);
    }
    r
}

/// A file already open in a tab is not opened again: its tab comes to the front, unsaved edits
/// and all (#3455), without the questions asked after an open (missing links and fonts), and
/// `path` goes to the top of the recent files as an open puts it there.
/// `p` is `document.open`'s params the file is asked for with. → [`vectorcraft_engine::Session::activated_reply`],
/// or None when no tab is open from the file.
fn try_activate_open_document(app: &mut VectorcraftApp, path: &str, canonical: Option<&Path>, p: &Value) -> Result<Option<Value>, String> {
    let Some(index) = document_index_for_path(app, path, canonical, p) else {
        return Ok(None);
    };
    activate_document(app, index, path)
}

/// Wait for a desktop save to `path`, then bring the tab that owns the file to the front if there is one.
pub(crate) fn activate_saved_meanwhile(app: &mut VectorcraftApp, path: &str) -> Result<Option<Value>, String> {
    if cfg!(target_arch = "wasm32") || super::is_web(app) || app.services.host_bridge {
        return Ok(None);
    }
    wait_for_save_of(app, path)?;
    vectorcraft_engine::file_access::check_read(path)?;
    let canonical = std::fs::canonicalize(path).ok();
    let is_file = |open: &str| same_file(Path::new(open), Path::new(path), canonical.as_deref());
    let Some(index) = app.session.index_of_file(is_file, false) else { return Ok(None) };
    activate_document(app, index, path)
}

/// Bring the document `index`, asked for as the file `path`, to the front ([`try_activate_open_document`]).
fn activate_document(app: &mut VectorcraftApp, index: usize, path: &str) -> Result<Option<Value>, String> {
    let Some(r) = app.session.activated_reply(index) else {
        return Ok(None);
    };
    app.run("document.activate", json!({ "index": index }))?;
    app.sync_views();
    // Home, shown over the document that was already active, gives way to it too.
    app.ui.home = None;
    note_recent(app, path);
    Ok(Some(r))
}

/// The tab of the document opened from the file `path` (`canonical`: its resolved form, made once
/// by the caller), or converted from it, when `p` gives no import options
/// ([`fileio::gives_import_options`]); of several, the active one if it is among them.
pub(crate) fn document_index_for_path(app: &VectorcraftApp, path: &str, canonical: Option<&Path>, p: &Value) -> Option<usize> {
    app.session.index_of_file(|open| same_file(Path::new(open), Path::new(path), canonical), !fileio::gives_import_options(p))
}

/// Waits for the running save that gives a document the file `path`, if there is one, before an open looks for the
/// document that has the file: the save can still fail. Other jobs may still run afterwards. An error when `path` may not
/// be read, also after the wait, in which a link can change. The web and a host page have only names, which it leaves alone.
pub(crate) fn wait_for_save_of(app: &mut VectorcraftApp, path: &str) -> Result<(), String> {
    if cfg!(target_arch = "wasm32") || super::is_web(app) || app.services.host_bridge || app.background.own_files().next().is_none() {
        return Ok(());
    }
    vectorcraft_engine::file_access::check_read(path)?;
    let canonical = std::fs::canonicalize(path).ok();
    let is_file = |file: &str| same_file(Path::new(file), Path::new(path), canonical.as_deref());
    if !app.background.own_files().any(|(_, file)| is_file(file)) {
        return Ok(());
    }
    crate::background::wait_until(app, |app| !app.background.own_files().any(|(_, file)| is_file(file)));
    vectorcraft_engine::file_access::check_read(path)
}

fn read(app: &VectorcraftApp, path: &str) -> Result<Vec<u8>, String> {
    app.services.read.as_ref().ok_or("no file reader")?(path)
}

/// Use the engine's content-first decision before reading past the FreeHand limit.
/// The desktop keeps the same file open so a replacement cannot bypass the probe.
pub(crate) fn read_for_open(app: &VectorcraftApp, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    read_document(app, path, limit, Some(vectorcraft_plugins::import::Mode::Import))
}

/// Brings the tab open from the file at `path`, asked for with `document.open`'s params `p`, to the front
/// as File › Open does; false when no tab is ([`document_index_for_path`]). A path that may not be read is
/// an error, whether or not a tab is open from it.
pub(crate) fn show_open(app: &mut VectorcraftApp, path: &str, p: &Value) -> Result<bool, String> {
    vectorcraft_engine::file_access::check_read(path)?;
    wait_for_save_of(app, path)?;
    let canonical = std::fs::canonicalize(path).ok();
    if document_index_for_path(app, path, canonical.as_deref(), p).is_none() {
        return Ok(false);
    }
    open_file_with(app, path, false, p).map(|_| true)
}

/// The bytes of the file at `path`, for the OK of import options that asked about another file and
/// open this one with `document.open`'s params `p` instead. `None` when a tab is open from the file:
/// it comes to the front, as File › Open brings it. A file still being opened is an error, except the
/// one the import options asked about, under another spelling of its path.
pub(crate) fn read_other(app: &mut VectorcraftApp, path: &str, p: &Value) -> Result<Option<Arc<Vec<u8>>>, String> {
    // A plug-in still loading may be the importer that reads the file.
    app.session.finish_plugin_loads();
    vectorcraft_engine::file_access::check_read(path)?;
    if show_open(app, path, p)? {
        return Ok(None);
    }
    let canonical = std::fs::canonicalize(path).ok();
    // A second read would open a second copy.
    let asked = dialogs::import_opens::asks_about(app, |open| same_file(Path::new(open), Path::new(path), canonical.as_deref()));
    if !asked && being_read(app, path, canonical.as_deref()) {
        return Err("the file is already opening".into());
    }
    check_import_size(path, false)?;
    crate::opening::note_read(app, path);
    Ok(Some(fileio::share_file(read_for_open(app, path, fileio::freehand_input_limit())?)))
}

fn read_document(app: &VectorcraftApp, path: &str, limit: usize, mode: Option<vectorcraft_plugins::import::Mode>) -> Result<Vec<u8>, String> {
    if let Some(open) = &app.services.open_reader {
        return fileio::read_document_stream_for(path, open(path)?.reader, limit, mode).map_err(|e| e.to_string());
    }
    let Some(head) = &app.services.read_head else {
        return read(app, path);
    };
    if let Some(max) = fileio::importer_probe(path, limit, mode) {
        let probe = head(path, max + 1)?;
        // The probe holds the whole file.
        if probe.len() <= max {
            return Ok(probe);
        }
        if fileio::past_importer_limit(path, &probe, mode) {
            return Err(vectorcraft_plugins::import::too_large().to_string());
        }
    }
    // Without a limit nothing has to be known before the whole file is read.
    let Some(past) = limit.checked_add(1) else { return read(app, path) };
    let bytes = head(path, past)?;
    if bytes.len() <= limit {
        return Ok(bytes);
    }
    let cap = fileio::document_prefix_limit(path, &bytes, mode).map_err(|e| e.to_string())?;
    drop(bytes);
    if let Some(max) = cap.or_else(|| fileio::importer_reach(path, limit, mode)) {
        let bytes = head(path, max + 1)?;
        // A head-only service may have reopened a replaced file.
        if bytes.len() > limit {
            fileio::document_prefix_limit(path, &bytes, mode).map_err(|e| e.to_string())?;
        }
        if bytes.len() <= max {
            return Ok(bytes);
        }
        if cap.is_some() || fileio::past_importer_limit(path, &bytes, mode) {
            return Err(vectorcraft_plugins::import::too_large().to_string());
        }
    }
    read(app, path)
}

/// The template at `path`, left on disk when its reader takes it in parts ([`probe`]).
fn template_in_parts(app: &VectorcraftApp, path: &str) -> Result<Option<OpenFile>, String> {
    probe(app, path, |file| document_in_parts(path, file, &Value::Null))
}

/// Whether a built-in reader takes the document `file`, opened at `path`, in parts with `document.open`'s
/// params `p`. Only a zip's contents tell whether it is a material.
fn document_in_parts(path: &str, file: &OpenFile, p: &Value) -> Result<bool, String> {
    if opens_as(path).is_some() && fileio::extension(path) != "zip" {
        return Ok(false);
    }
    fileio::file_opens_in_parts(path, file, p).map_err(|e| e.to_string())
}

/// The file at `path` to open with `document.open`'s params `p`, left on disk when a built-in reader
/// or an importer plug-in takes it in parts ([`probe`]). If `ask_options` is true, a text file that needs
/// import options and a DXF or DWG drawing, each up to [`fileio::MAX_HELD_DRAWING`], are read whole so the
/// dialog can keep their bytes.
fn open_in_parts(app: &VectorcraftApp, path: &str, p: &Value, ask_options: bool) -> Result<Option<OpenFile>, String> {
    // An importer that was named reads the file whatever else it could open as.
    let named = p.get("importer").is_some_and(|importer| !importer.is_null());
    probe(app, path, |file| {
        let head = file.head();
        if ask_options && dialogs::text_import::asks(app, path, head, p) {
            return Ok(dialogs::text_import::stays_on_disk(file) && document_in_parts(path, file, p)?);
        }
        let imports = (named || opens_as_content(path, head).is_none()) && fileio::imports_in_parts(path, head, file.len(), p);
        let held = || ask_options && dialogs::dxf_import::is_drawing(path, head) && !dialogs::dxf_import::stays_on_disk(path, file);
        Ok(imports || (!held() && document_in_parts(path, file, p)?))
    })
}

/// The file at `path` on disk when `takes` says that a reader takes it in parts. Changes and cancellation stop the open.
/// Other probe failures fall back to the whole-file read, which reports its own errors.
fn probe(app: &VectorcraftApp, path: &str, takes: impl FnOnce(&OpenFile) -> Result<bool, String>) -> Result<Option<OpenFile>, String> {
    let Some(open) = &app.services.open_source else { return Ok(None) };
    let file = match open(path) {
        Ok(file) => file,
        Err(e @ (SourceError::Changed | SourceError::Cancelled)) => return Err(e.to_string()),
        Err(_) => return Ok(None),
    };
    Ok(if takes(&file)? { Some(file) } else { None })
}

/// Open the file at `path` (see [`open_bytes`]) → `document.open`'s result, or null.
pub fn open_path(app: &mut VectorcraftApp, path: &str) -> Result<Value, String> {
    open_file(app, path, false)
}

/// [`open_path`], with `params` for the importer plug-in that opens the file, if one does.
pub fn open_path_with(app: &mut VectorcraftApp, path: &str, params: &Value) -> Result<Value, String> {
    open_file_with(app, path, false, &json!({ "params": params }))
}

/// [`open_path`]; with `background`, a document (not a file that installs, imports or asks
/// first) is decoded off the UI thread ([`crate::opening::start`]).
pub(crate) fn open_file(app: &mut VectorcraftApp, path: &str, background: bool) -> Result<Value, String> {
    open_file_with(app, path, background, &Value::Null)
}

/// Whether the file at `path` is being read to open ([`being_read`]).
pub(crate) fn being_opened(app: &VectorcraftApp, path: &str) -> bool {
    being_read(app, path, std::fs::canonicalize(path).ok().as_deref())
}

/// [`open_file`], a document opening with `document.open`'s params `p`.
fn open_file_with(app: &mut VectorcraftApp, path: &str, background: bool, p: &Value) -> Result<Value, String> {
    // Automation confined to some folders reaches no file outside them, open in a tab or not.
    vectorcraft_engine::file_access::check_read(path)?;
    // A plug-in still loading may be the importer that reads the file, or what installs it.
    app.session.finish_plugin_loads();
    // The path is checked again after the wait, so a link replaced while the plug-ins loaded
    // doesn't lead the read outside the folders.
    vectorcraft_engine::file_access::check_read(path)?;
    wait_for_save_of(app, path)?;
    // File › Open, Open Recent, the Home screen, a drop and the Finder all focus a document that
    // is already open, or still being read, instead of opening a second copy. While a dialog or
    // a drag acts on the active document, its tab comes to the front once that ends
    // ([`crate::opening::poll`]), as a file that finishes opening then does. A file asked for
    // again replaces its older requests, under the spelling and roots it was asked for last.
    // When switching is allowed, the earlier requests come forward first, then this one.
    // An automation request that only the update notice would hold back activates its file and
    // leaves requests for other files waiting. A replay or a request while a script runs with
    // switching allowed goes straight to activation.
    let mut canonical = std::fs::canonicalize(path).ok();
    let switches = crate::opening::may_switch(app);
    let beside_notice = !switches && app.automation_is_acting() && crate::opening::may_switch_for_automation(app);
    if !app.opening.replaying_activation
        && ((!app.opening.activate.is_empty() && !app.session.script_running()) || !switches)
        && document_index_for_path(app, path, canonical.as_deref(), p).is_some()
    {
        crate::opening::drop_waiting(app, path, canonical.as_deref());
        if !beside_notice && !crate::opening::drain_activations(app) {
            let scope = vectorcraft_engine::file_access::ScopeHandle::capture();
            app.opening.activate.push((path.to_string(), scope));
            return Ok(Value::Null);
        }
        // A link can change targets while replay waits on file I/O.
        vectorcraft_engine::file_access::check_read(path)?;
        wait_for_save_of(app, path)?;
        canonical = std::fs::canonicalize(path).ok();
    }
    if let Some(r) = try_activate_open_document(app, path, canonical.as_deref(), p)? {
        return Ok(r);
    }
    // A request with import options can open another document than the one being read.
    if fileio::gives_import_options(p) {
        return crate::closed_docs::opening_apart(app, true, |app| read_to_open(app, path, background, p));
    }
    if !being_read(app, path, canonical.as_deref()) {
        return read_to_open(app, path, background, p);
    }
    // A file that was replaced since it was read is read again.
    let Some(outdated) = crate::opening::take_outdated(app, path, canonical.as_deref()) else { return Ok(Value::Null) };
    let r = read_to_open(app, path, background, p);
    outdated.end(app, path, &r);
    r
}

/// Reads and opens the file at `path`, which no tab shows, for [`open_file_with`].
fn read_to_open(app: &mut VectorcraftApp, path: &str, background: bool, p: &Value) -> Result<Value, String> {
    // A shortcut set is read by Import Shortcut Set, up to its reader's cap.
    if dialogs::shortcut_import::is_kys(path) {
        dialogs::shortcut_import::command(app, &json!({ "path": path }))?;
        note_recent(app, path);
        return Ok(Value::Null);
    }
    // A script is read by `script.check`, up to its limit.
    if opens_as(path) == Some(OpensAs::Script) {
        dialogs::script_check::check(app, json!({ "path": path }))?;
        note_recent(app, path);
        return Ok(Value::Null);
    }
    // A tracing presets file is read up to its size limit, as Import… reads it.
    if let Some(OpensAs::Presets { import: "imageTrace.presets.import", .. }) = opens_as(path) {
        dialogs::tracing_presets::open_path(app, path)?;
        note_recent(app, path);
        return Ok(Value::Null);
    }
    // An `.mjk` file is read by its import command, up to its size limit.
    if let Some(OpensAs::Presets { import: mojikumi_sets::IMPORT, what }) = opens_as(path) {
        import_presets(app, mojikumi_sets::IMPORT, what, json!({ "path": path }))?;
        note_recent(app, path);
        return Ok(Value::Null);
    }
    // A JavaScript plug-in's manifest is read by `plugin.install {path}`, with the script it names.
    if opens_as(path) == Some(OpensAs::Plugin) && vectorcraft_plugins::registry::is_js_package(std::path::Path::new(path)) {
        install_module(app, json!({ "path": path }))?;
        note_recent(app, path);
        return Ok(Value::Null);
    }
    // Material files may name textures beside them. The material importer reads them within its own limits.
    if opens_as(path) == Some(OpensAs::Material) && fileio::extension(path) != "zip" {
        return open_material(app, json!({"path": path}), Some(path));
    }
    crate::opening::note_read(app, path);
    if let Some(file) = open_in_parts(app, path, p, true)? {
        // A large drawing is read off the UI thread too, before its import options open.
        if background && p.get("importer").is_none_or(Value::is_null) && dialogs::dxf_import::is_drawing(path, file.head()) {
            let from = (Some(path.to_string()), Default::default());
            dialogs::dxf_import::convert_in_background(app, path, &Held::OnDisk(Arc::new(file)), from, None);
            return Ok(Value::Null);
        }
        // A large drawing or text file, and a PSD file with several layers or with slices, ask for their
        // import options first.
        let Some(file) = dialogs::import_opens::offer_on_disk(app, path, file, p) else { return Ok(Value::Null) };
        if background {
            let params = dialogs::import_pdf::with_preferred_text_as(app, Value::Null);
            return Ok(crate::opening::start_with(app, path, file, params));
        }
        let r = open_document_on_disk(app, path, &file, p)?;
        if caller_notes_recent(path) {
            note_recent(app, path);
        }
        return Ok(r);
    }
    // A file only an importer plug-in reads is not read past the importer's input limit.
    check_import_size(path, false)?;
    let bytes = read_for_open(app, path, fileio::freehand_input_limit()).map_err(|e| fileio::naming_copies_left(path, e))?;
    // The background read gives back the buffer's spare room on its job.
    let bytes = if background { Arc::new(bytes) } else { fileio::share_file(bytes) };
    if background && opens_as_content(path, &bytes).is_none() {
        // A DWG drawing is converted off the UI thread too, before its import options open.
        if crate::dialogs::dxf_import::convert_in_background(
            app,
            path,
            &Held::Bytes(Arc::clone(&bytes)),
            (Some(path.to_string()), Default::default()),
            None,
        ) {
            return Ok(Value::Null);
        }
        // A PDF with several pages or a password, a DXF drawing, a text file, or a PSD file with
        // several layers or with slices asks first, as at once. It goes on the recent files once
        // its options are confirmed and it opens.
        if dialogs::import_opens::offer(app, path, &bytes, Some(path), p)? {
            return Ok(Value::Null);
        }
        let params = crate::dialogs::import_pdf::with_preferred_text_as(app, Value::Null);
        return Ok(crate::opening::start_with(app, path, bytes, params));
    }
    let r = open_bytes_with(app, path, (&bytes).into(), Some(path.to_string()), p)?;
    if caller_notes_recent(path) {
        note_recent(app, path);
    }
    Ok(r)
}

#[test]
fn desktop_open_uses_content_to_decide_whether_to_continue_reading() {
    use std::io::{Cursor, Read};
    struct UnreadableTail;
    impl Read for UnreadableTail {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read past the probe"))
        }
    }
    let pdf = b"%PDF-1.7\nmore than the test limit";
    let services = crate::Services {
        read: Some(Box::new(|_| panic!("the file must not be reopened"))),
        open_reader: Some(Box::new(move |path| {
            // The first byte past the limit proves overflow. Any further read fails.
            let prefix = Cursor::new(b"AGD6.....");
            let reader: Box<dyn Read> = match path {
                "renamed.fh11" => Box::new(Cursor::new(pdf)),
                "exact.bin" => Box::new(prefix),
                _ => Box::new(prefix.chain(UnreadableTail)),
            };
            Ok(crate::OpenedFile { reader, real: None })
        })),
        ..Default::default()
    };
    let app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    assert_eq!(read_for_open(&app, "renamed.fh11", 8).unwrap(), pdf);
    assert_eq!(read_for_open(&app, "drawing.bin", 8).unwrap_err(), "the FreeHand file is larger than can be read");
    assert_eq!(read_for_open(&app, "exact.bin", 9).unwrap(), b"AGD6.....");
}

/// A confined read takes the file that was opened, whatever its path led to when it was checked: a file
/// outside the read root is refused, and so is one whose real path isn't known.
#[cfg(any(unix, windows))]
#[test]
fn a_confined_open_checks_the_file_that_was_opened() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("open-checks-opened");
    for folder in ["in", "outside"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("a.pdf"), folder).unwrap();
    }
    let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap();
    let asked = dir.join("in").join("a.pdf").to_string_lossy().into_owned();
    for (opens, named, refusal) in
        [("in", true, None), ("outside", true, Some("outside the read root")), ("in", false, Some("did not give the real path"))]
    {
        let file = dir.join(opens).join("a.pdf").to_string_lossy().into_owned();
        let services = crate::Services {
            open_reader: Some(Box::new(move |_| {
                let mut opened = crate::OpenedFile::new(std::fs::File::open(&file).map_err(|e| e.to_string())?, &file);
                opened.real = opened.real.filter(|_| named);
                Ok(opened)
            })),
            ..Default::default()
        };
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services).with_automation_roots(roots.clone());
        let app = crate::testing::windowed(app);
        let read = || read_for_open(&app, &asked, 64);
        let confined = confine(roots.as_ref(), read);
        match refusal {
            None => assert_eq!(confined.unwrap(), opens.as_bytes()),
            Some(reason) => assert!(confined.as_ref().is_err_and(|e| e.contains(reason)), "{opens}, named: {named}: {confined:?}"),
        }
        assert_eq!(read().unwrap(), opens.as_bytes(), "a person's read is not checked");
    }
}

/// Looking for the tab of a file outside the read root is refused, as reading the file is.
#[cfg(any(unix, windows))]
#[test]
fn a_confined_look_for_an_open_tab_checks_the_path() {
    use vectorcraft_engine::file_access::{AutomationRoots, check_read, confine};
    let dir = vectorcraft_testkit::TempDir::new("open-tab-checks");
    for folder in ["in", "outside"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("a.pdf"), folder).unwrap();
    }
    let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let inside = dir.join("in").join("a.pdf").to_string_lossy().into_owned();
    let outside = dir.join("outside").join("a.pdf").to_string_lossy().into_owned();
    let refusal = confine(roots.as_ref(), || check_read(&outside)).unwrap_err();
    assert_eq!(confine(roots.as_ref(), || show_open(&mut app, &outside, &Value::Null)), Err(refusal));
    assert_eq!(confine(roots.as_ref(), || show_open(&mut app, &inside, &Value::Null)), Ok(false));
    assert_eq!(show_open(&mut app, &outside, &Value::Null), Ok(false), "a person's look is not checked");
}

#[test]
fn a_changed_open_probe_stops_the_open() {
    let services = crate::Services {
        open_source: Some(Box::new(|_| Err(SourceError::Changed))),
        read: Some(Box::new(|_| panic!("a changed file must not be read whole"))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    assert_eq!(open_path(&mut app, "art.vectorcraft").unwrap_err(), SourceError::Changed.to_string());
    assert!(app.ui.recent_files.is_empty());
}

/// A native file opens off the UI thread, starts a document and opens for a program without being read
/// whole, and so does an SVG. A file that is read whole goes to the host's other reads.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_native_file_is_left_on_disk_for_its_reader() {
    let folder = vectorcraft_testkit::TempDir::new("open-in-parts");
    let native = folder.join("art.vectorcraft").to_string_lossy().into_owned();
    let mut doc = vectorcraft_doc::Document::new(120.0, 80.0);
    doc.title = "Art".into();
    std::fs::write(&native, vectorcraft_format::save(&doc, false)).unwrap();
    let svg = folder.join("art.svg").to_string_lossy().into_owned();
    let art = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="70"/>"#;
    std::fs::write(&svg, art).unwrap();
    // The first bytes don't tell the format of this one.
    let untold = folder.join("untold.svg").to_string_lossy().into_owned();
    std::fs::write(&untold, format!("<!--{}-->{art}", "x".repeat(8 << 10))).unwrap();
    let whole = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let reads = std::rc::Rc::clone(&whole);
    let services = crate::Services {
        read: Some(Box::new(move |path| {
            reads.borrow_mut().push(path.to_string());
            std::fs::read(path).map_err(|e| e.to_string())
        })),
        open_source: Some(Box::new(|path| OpenFile::open(Path::new(path)))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    crate::opening::tests::with_threads(|| {
        assert_eq!(new_from_path(&mut app, &native, true).unwrap()["background"], true);
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(app.session.doc().unwrap().path, None);
        assert_eq!(open_file(&mut app, &native, true).unwrap()["background"], true);
        crate::opening::tests::open_ready(&mut app);
    });
    assert_eq!(app.session.documents().len(), 2);
    let opened = app.session.doc().unwrap();
    assert_eq!((opened.path.as_deref(), opened.doc.artboards[0].rect), (Some(native.as_str()), doc.artboards[0].rect));
    app.run("file.close", json!({})).unwrap();
    open_unasked(&mut app, &native).unwrap();
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(native.as_str()));
    app.run("file.close", json!({})).unwrap();
    // At once, as a command with a path does it.
    open_path(&mut app, &native).unwrap();
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(native.as_str()));
    assert_eq!(app.ui.recent_files.first(), Some(&native));
    new_from_path(&mut app, &native, false).unwrap();
    assert_eq!(app.session.doc().unwrap().path, None);
    open_unasked(&mut app, &svg).unwrap();
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(svg.as_str()));
    assert_eq!(*whole.borrow(), [""; 0]);

    open_unasked(&mut app, &untold).unwrap();
    assert_eq!(whole.take(), [untold]);

    let rtf = folder.join("letter.rtf").to_string_lossy().into_owned();
    std::fs::write(&rtf, br"{\rtf1 words}").unwrap();
    open_path(&mut app, &rtf).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.title, "letter.rtf");
    assert_eq!(whole.take(), [""; 0]);
    let text = folder.join("notes.txt").to_string_lossy().into_owned();
    std::fs::write(&text, b"one two").unwrap();
    let open = app.session.documents().len();
    open_unasked(&mut app, &text).unwrap();
    assert_eq!(app.session.documents().len(), open + 1);
    assert!(whole.borrow().is_empty());
    app.run("file.close", json!({})).unwrap();

    // The dialog that asks for its options keeps the whole file.
    open_path(&mut app, &text).unwrap();
    assert_eq!(whole.take(), [text]);
    assert!(app.any_dialog_open());
    assert_eq!(app.session.documents().len(), open);
}

/// A zipped drawing named `.zip` is left on disk; a material, which has that extension too, is not.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_zip_file_on_disk_is_a_drawing_or_a_material_by_its_members() {
    let folder = vectorcraft_testkit::TempDir::new("zip-in-parts");
    let services = crate::Services { open_source: Some(Box::new(|path| OpenFile::open(Path::new(path)))), ..Default::default() };
    let app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    for (member, on_disk) in [("content/riffData.cdr", true), ("material.mtlx", false)] {
        // The directory comes after the first bytes that a file on disk gives.
        let mut zip = craft_zip::Writer::new();
        zip.add("preview.png", &vec![7; 200 << 10], craft_zip::Compression::Stored).unwrap();
        zip.add(member, b"member", craft_zip::Compression::Stored).unwrap();
        let path = folder.join("art.zip");
        std::fs::write(&path, zip.finish().unwrap()).unwrap();
        let found = open_in_parts(&app, &path.to_string_lossy(), &Value::Null, false).unwrap();
        assert_eq!(found.is_some(), on_disk, "{member}");
    }
}

#[test]
fn a_file_without_a_limit_is_read_once() {
    let services = crate::Services {
        read: Some(Box::new(|_| Ok(b"AGD6.....".to_vec()))),
        read_head: Some(Box::new(|_, max| panic!("a read of {max} bytes"))),
        ..Default::default()
    };
    let app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    let limit = vectorcraft_doc::source::with_free(Some(8 << 30), None, fileio::freehand_input_limit);
    assert_eq!(read_for_open(&app, "large.fh11", limit).unwrap(), b"AGD6.....");
}

#[test]
fn oversized_freehand_keeps_the_unsaved_drawing() {
    let limit = fileio::freehand_input_limit();
    let services = crate::Services {
        read: Some(Box::new(|_| panic!("unexpected whole-file read"))),
        read_head: Some(Box::new(move |path, max| {
            assert_eq!(max, limit + 1);
            let mut bytes = vec![0; max];
            if path == "renamed.bin" {
                bytes[..4].copy_from_slice(b"AGD6");
            }
            Ok(bytes)
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    app.run("file.new", json!({"width": 40, "height": 40})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    for (name, background) in [("large.FH11", true), ("large.ft11", false), ("renamed.bin", true)] {
        assert_eq!(open_file(&mut app, name, background).unwrap_err(), "the FreeHand file is larger than can be read");
        assert!(app.opening.pending.is_empty());
        let current = app.session.doc().unwrap();
        assert!(current.is_dirty());
        assert_eq!(current.doc, before);
    }
    for background in [false, true] {
        let refused = new_from_path(&mut app, "renamed.bin", background).unwrap_err();
        assert_eq!(refused, "the FreeHand file is larger than can be read");
        assert!(app.opening.pending.is_empty());
        assert_eq!(app.session.doc().unwrap().doc, before);
    }
    // Picked in File › New from Template…, it is reported as a file that File › Open can't open.
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::asks(&mut app, "file.newFromTemplate");
    picker.answer(&["renamed.bin"]);
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!(
        dialogs::confirm::open_message(&app),
        Some(("Can't open “renamed.bin”.".into(), "the FreeHand file is larger than can be read".into()))
    );
    assert_eq!(app.session.doc().unwrap().doc, before);
}

#[test]
fn zipped_photocraft_content_opens_as_a_document() {
    let manifest = r#"{"format_version":1,"generator":"test 0.1.0","document":{"id":1,"name":"Test","size":{"width":2,"height":2},"resolution_dpi":72.0,"mode":"Rgb","depth":"U8","icc_profile":null,"layers":[],"channels":[],"guides":{},"selection":null,"metadata":{},"global_light":{}},"thumbnail":null,"composite":"composite/preview.png","full_composite":"composite/full.png"}"#;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let bytes = fileio::zip::store(&[
        ("manifest.json", manifest.as_bytes()),
        ("composite/preview.png", png.get_ref().as_slice()),
        ("composite/full.png", png.get_ref().as_slice()),
    ])
    .unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    assert_eq!(fileio::detect("art.zip", &bytes).unwrap().id, "pcraft");
    let opened = open_bytes(&mut app, "art.zip", &bytes, None).unwrap();
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(opened["format"], "pcraft");
    let services = crate::Services { read: Some(Box::new(move |_| Ok(bytes.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    let opened = open_path(&mut app, "art.zip").unwrap();
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(opened["format"], "pcraft");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn material_file_open_records_only_successful_recent_paths() {
    let directory = vectorcraft_testkit::TempDir::new("material-open-recent");
    let path = directory.join("surface.mtlx").to_string_lossy().into_owned();
    let mtlx = br#"<materialx version="1.39"><standard_surface name="paint" type="surfaceshader"><input name="base_color" type="color3" value="0.1,0.2,0.3"/></standard_surface><surfacematerial name="Paint" type="material"><input name="surfaceshader" type="surfaceshader" nodename="paint"/></surfacematerial></materialx>"#;
    std::fs::write(&path, mtlx).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({"width":100,"height":100})).unwrap();
    let imported = open_path(&mut app, &path).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.materials[0].name, imported["name"].as_str().unwrap());
    assert_eq!(app.ui.recent_files.first(), Some(&path));
    let failed = directory.join("missing.mtlx").to_string_lossy().into_owned();
    assert!(open_path(&mut app, &failed).is_err());
    assert_eq!(app.ui.recent_files.first(), Some(&path));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn material_file_open_in_presentation_reports_the_committed_import_as_success() {
    let directory = vectorcraft_testkit::TempDir::new("material-open-presentation");
    let path = directory.join("surface.mtlx").to_string_lossy().into_owned();
    let mtlx = br#"<materialx version="1.39"><standard_surface name="paint" type="surfaceshader"><input name="base_color" type="color3" value="0.1,0.2,0.3"/></standard_surface><surfacematerial name="Paint" type="material"><input name="surfaceshader" type="surfaceshader" nodename="paint"/></surfacematerial></materialx>"#;
    std::fs::write(&path, mtlx).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({"width":100,"height":100})).unwrap();
    app.ui.screen_mode = 3;
    let imported = open_path(&mut app, &path).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.materials[0].name, imported["name"].as_str().unwrap());
    assert_eq!(app.ui.screen_mode, 3);
    assert!(app.ui.status.contains("Material imported"));
}

/// File → New from Template…: a template (or any readable file) as a new untitled document. Without
/// a path the open dialog starts in the Templates folder. The browser supplies the picked file's
/// name and bytes for the same template loader. A file the user picked is decoded off the UI thread
/// where that is available ([`crate::opening::start_template`]); with `path` the document opens before
/// the reply, as automation needs.
pub fn new_from_template(app: &mut VectorcraftApp, path: Option<String>) -> Result<Value, String> {
    let Some(path) = path else {
        let filters = std::iter::once(("Templates", TEMPLATE_EXTS)).chain(fileio::builtin_open_filters());
        let request = open_request("template", fileio::templates_dialog_folder(&app.session.prefs), filters);
        return Ok(file_asks::ask(app, request, Owner::Free, |app, picked| match picked {
            Picked::Contents(files) => {
                let (name, bytes) = files.into_iter().next().ok_or("cancelled")?;
                if let Err(error) = open_template(app, &name, bytes, None) {
                    report_open_error(app, &name, &error);
                }
                Ok(Value::Null)
            }
            picked => {
                let path = picked.first_path().ok_or("cancelled")?.to_string_lossy().into_owned();
                Ok(new_from_path(app, &path, crate::opening::available()).unwrap_or_else(|error| {
                    report_open_error(app, &fileio::file_name(&path), &error);
                    Value::Null
                }))
            }
        }));
    };
    new_from_path(app, &path, false)
}

/// [`new_from_template`] for the file at `path`; with `background`, it is decoded off the UI thread.
fn new_from_path(app: &mut VectorcraftApp, path: &str, background: bool) -> Result<Value, String> {
    if let Some(file) = template_in_parts(app, path)? {
        if background {
            return Ok(crate::opening::start_template(app, path, file));
        }
        let prefs = fileio::TemplatePrefs::of(&app.session.prefs);
        let file = fileio::read_input_for_template(path, file.into(), Some(path), &prefs).map_err(|e| e.to_string())?;
        let r = fileio::open_read(&mut app.session, file).map_err(|e| e.to_string())?;
        report_opened(app, &r);
        return Ok(r);
    }
    let bytes = read_document(app, path, fileio::freehand_input_limit(), None)?;
    if background {
        return Ok(crate::opening::start_template(app, path, bytes));
    }
    open_template(app, path, bytes, Some(path))
}

/// Opens the file `name` holding `bytes` (at `path`, if it is one) as a new untitled document
/// ([`fileio::open_template`]), read without a copy of the whole file → `document.open`'s result.
fn open_template(app: &mut VectorcraftApp, name: &str, bytes: Vec<u8>, path: Option<&str>) -> Result<Value, String> {
    let prefs = fileio::TemplatePrefs::of(&app.session.prefs);
    let file = fileio::read_shared_for_template(name, &fileio::share_file(bytes), path, &prefs).map_err(|e| e.to_string())?;
    let r = fileio::open_read(&mut app.session, file).map_err(|e| e.to_string())?;
    report_opened(app, &r);
    Ok(r)
}

/// The most recent files remembered: Preferences → File Handling → Number of Recent Files to Display
/// shows 0 to this many of them.
pub const MAX_RECENT_FILES: usize = 30;

/// Put `path` at the top of File → Open Recent Files, removing every entry that spells the same path
/// another way: an equal path, the path `path` resolves to on disk, or an entry that resolved to that
/// path when it was noted ([`UiState::recent_keys`](crate::state::UiState::recent_keys)) and still
/// does. Hard links are separate paths and stay listed. Only `path` and those entries are resolved
/// here. Entries with no resolved path (saved before resolved paths were kept, or missing when
/// noted) whose file name matches the file name of `path` or of its resolved path, ignoring letter
/// case (on Windows by its file-name rules), are looked up on a background job; each one found or
/// found missing is not looked up again that session while its spelling stays readable, and one is
/// not looked up again while a lookup of it that may read the same files runs. When the lookup ends,
/// such an entry that resolves to the same path as an entry above it is removed, unless the entry was
/// noted again meanwhile; while it runs, the entries it may remove keep entries past
/// [`MAX_RECENT_FILES`] listed. Each is resolved only when it may be read, and a resolved path that
/// is not UTF-8 is not kept.
pub fn note_recent(app: &mut VectorcraftApp, path: &str) {
    #[cfg(test)]
    RECENT_NOTES.set(RECENT_NOTES.get() + 1);
    let readable = |p: &str| vectorcraft_engine::file_access::check_read(p).is_ok();
    let resolve = |p: &str| readable(p).then(|| std::fs::canonicalize(p).ok()).flatten();
    let path_readable = readable(path);
    let canonical = path_readable.then(|| std::fs::canonicalize(path).ok()).flatten();
    let resolved = canonical.as_deref().and_then(Path::to_str);
    let scope = vectorcraft_engine::file_access::ScopeHandle::capture();
    let ui = &mut app.ui;
    let (files, keys, looked_up, pending) = (&mut ui.recent_files, &mut ui.recent_keys, &mut ui.recent_looked_up, &mut ui.recent_pending);
    let still = |p: &str, c: &Path| resolve(p).is_some_and(|now| now == c);
    let resolves_here = |p: &String| {
        canonical
            .as_deref()
            .is_some_and(|c| Path::new(p) == c || (resolved.is_some_and(|r| keys.get(p).map(String::as_str) == Some(r)) && still(p, c)))
    };
    files.retain(|p| Path::new(p) != Path::new(path) && !resolves_here(p));
    files.insert(0, path.to_string());
    match resolved {
        Some(resolved) => keys.insert(path.to_string(), resolved.to_string()),
        None => keys.remove(path),
    };
    // A lookup still running was for the entry this one replaces, perhaps before Clear Recent Files.
    pending.remove(path);
    if path_readable {
        looked_up.insert(path.to_string());
    } else {
        // Its resolved path is gone as well, so a later open that may read it looks it up.
        looked_up.remove(path);
    }
    let unresolved: Vec<String> = match canonical.as_deref() {
        Some(c) => {
            let names: Vec<&std::ffi::OsStr> = [Path::new(path).file_name(), c.file_name()].into_iter().flatten().collect();
            let same_name = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
                vectorcraft_engine::cmd::findfiles::same_path(Path::new(a), Path::new(b))
                    || (!cfg!(windows) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
            };
            let named = |p: &String| Path::new(p).file_name().is_some_and(|f| names.iter().any(|n| same_name(n, f)));
            let covered = |p: &String| pending.get(p).is_some_and(|running| running.iter().any(|s| s.same_reads(&scope)));
            files.iter().skip(1).filter(|p| !keys.contains_key(*p) && !looked_up.contains(*p) && !covered(p) && named(p)).cloned().collect()
        }
        None => vec![],
    };
    look_up_recent(app, unresolved);
    trim_recent(&mut app.ui);
}

/// Looks up the Open Recent entries `unresolved` on a background job under the automation roots in
/// force now ([`note_recent`]).
fn look_up_recent(app: &mut VectorcraftApp, unresolved: Vec<String>) {
    if unresolved.is_empty() {
        return;
    }
    let scope = Arc::new(vectorcraft_engine::file_access::ScopeHandle::capture());
    for p in &unresolved {
        app.ui.recent_pending.entry(p.clone()).or_default().push(scope.clone());
    }
    let keyed = app.ui.recent_keys.clone();
    let lost = (unresolved.clone(), scope.clone());
    let lost: crate::background::Lost = Box::new(move |app| {
        for p in &lost.0 {
            release_recent(&mut app.ui, p, &lost.1);
        }
        trim_recent(&mut app.ui);
    });
    crate::background::look_up(app, "vectorcraft-recent", lost, move || {
        let resolve = |p: &str| {
            // In the form `note_recent` keeps in `recent_keys`, which these are compared with.
            vectorcraft_engine::file_access::check_read(p)
                .is_ok()
                .then(|| std::fs::canonicalize(p).ok().as_deref().and_then(Path::to_str).map(str::to_string))
        };
        let found: Vec<(String, Option<Option<String>>)> = unresolved
            .into_iter()
            .map(|p| {
                let r = resolve(&p);
                (p, r)
            })
            .collect();
        let shared = |k: &String| found.iter().any(|(_, r)| r.as_ref().and_then(Option::as_ref) == Some(k));
        let confirmed = keyed.iter().filter(|(q, k)| shared(k) && resolve(q).flatten().as_ref() == Some(*k)).map(|(q, _)| q.clone()).collect();
        let lookups = RecentLookups { found, keyed, confirmed, scope };
        Box::new(move |app: &mut VectorcraftApp| apply_recent_lookups(app, lookups))
    });
}

/// Drops the oldest Open Recent entries past [`MAX_RECENT_FILES`], keeping one more for each listed
/// entry a lookup may still remove, and the resolved paths and lookups of the entries dropped.
fn trim_recent(ui: &mut crate::state::UiState) {
    let waiting = ui.recent_files.iter().filter(|p| ui.recent_pending.contains_key(*p)).count();
    ui.recent_files.truncate(MAX_RECENT_FILES + waiting);
    let files = &ui.recent_files;
    ui.recent_keys.retain(|p, _| files.contains(p));
    ui.recent_looked_up.retain(|p| files.contains(p));
}

/// Ends the background lookup of the Open Recent entry `p` that was started with this very `scope` →
/// whether it was still for the entry: `false` once the entry was noted again after it started.
fn release_recent(ui: &mut crate::state::UiState, p: &str, scope: &Arc<vectorcraft_engine::file_access::ScopeHandle>) -> bool {
    let Some(running) = ui.recent_pending.get_mut(p) else { return false };
    let before = running.len();
    running.retain(|s| !Arc::ptr_eq(s, scope));
    let held = running.len() < before;
    if running.is_empty() {
        ui.recent_pending.remove(p);
    }
    held
}

/// What a background lookup of Open Recent entries found ([`note_recent`]).
struct RecentLookups {
    /// Each entry looked up, with `None` when it may not be read, else the path it resolves to
    /// (`None` when it is missing or not UTF-8).
    found: Vec<(String, Option<Option<String>>)>,
    /// The resolved paths of the listed entries when the lookup started.
    keyed: std::collections::HashMap<String, String>,
    /// The entries of `keyed` that share a path with a found entry and still resolve to it.
    confirmed: std::collections::HashSet<String>,
    /// The automation roots in force when the lookup started, as [`UiState::recent_pending`](crate::state::UiState::recent_pending)
    /// holds them.
    scope: Arc<vectorcraft_engine::file_access::ScopeHandle>,
}

/// Applies the lookups [`note_recent`] started, to the list as it is now: an entry still listed with
/// no resolved path is removed when an entry above it is that path, or resolved to it and the lookup
/// found that it still does; otherwise its resolved path is kept. An entry above it that resolved to
/// that path after the lookup started has a new lookup, under the same automation roots, check it
/// when no other lookup of it that may read the same files runs; an entry that may not be read is
/// left for a later [`note_recent`] that may read it. An entry noted again after the lookup started
/// is left as it is.
fn apply_recent_lookups(app: &mut VectorcraftApp, lookups: RecentLookups) {
    let RecentLookups { found, keyed, confirmed, scope } = lookups;
    let ui = &mut app.ui;
    let mut again = vec![];
    for (p, r) in found {
        if !release_recent(ui, &p, &scope) {
            continue;
        }
        let Some(at) = ui.recent_files.iter().position(|f| *f == p) else { continue };
        if ui.recent_keys.contains_key(&p) {
            continue;
        }
        let Some(r) = r else { continue };
        let Some(r) = r else {
            ui.recent_looked_up.insert(p);
            continue;
        };
        let above = &ui.recent_files[..at];
        let cached = |q: &&String| ui.recent_keys.get(*q) == Some(&r);
        if above.iter().any(|q| Path::new(q) == Path::new(&r)) || above.iter().filter(cached).any(|q| confirmed.contains(q)) {
            ui.recent_files.remove(at);
        } else if !above.iter().filter(cached).any(|q| keyed.get(q) != Some(&r)) {
            ui.recent_looked_up.insert(p.clone());
            ui.recent_keys.insert(p, r);
        } else if !ui.recent_pending.get(&p).is_some_and(|running| running.iter().any(|s| s.same_reads(&scope))) {
            again.push(p);
        }
    }
    (*scope).clone().run(|| look_up_recent(app, again));
    trim_recent(&mut app.ui);
}

#[cfg(test)]
thread_local! {
    /// How many times [`note_recent`] ran on this thread.
    pub(crate) static RECENT_NOTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The recent files File → Open Recent Files lists.
pub fn recent_files(app: &VectorcraftApp) -> &[String] {
    let r = &app.ui.recent_files;
    &r[..r.len().min(app.session.prefs.recent_files_count as usize)]
}

/// File → Revert: ask first ([`dialogs::confirm::ask_revert`]); Revert runs `file.revert` with `confirmed`, which goes
/// to the engine.
pub fn ask_revert(app: &mut VectorcraftApp) -> Result<Value, String> {
    let c = vectorcraft_engine::find_command("file.revert").ok_or("no revert command")?;
    (c.enabled)(&app.session)?;
    let name = app.session.active().map(|d| d.title()).unwrap_or_default();
    let message = crate::i18n::fmt(tl!("Revert to the saved version of “{name}”?"), &[("name", &name)]);
    dialogs::confirm::ask_revert(app, &message, tl!("Changes made since it was last saved will be lost."));
    Ok(json!({ "pending": dialogs::confirm::KIND }))
}

/// Place a file's bytes (no path, so embedded) centered in the view: `file.place`, read off the UI
/// thread on the desktop ([`crate::place::run_for_user`]).
pub fn place_bytes(app: &mut VectorcraftApp, name: &str, bytes: &[u8]) -> Result<(), String> {
    crate::place::run_for_user(app, &serde_json::json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })).map(|_| ())
}
