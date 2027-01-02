use std::sync::{Arc, Mutex, PoisonError};
pub(crate) use vectorcraft_ui_dialogs::io::export::{PictureExport, file_url};

use craft::platform::watch::content_digest;
use sha2::Digest as _;
use vectorcraft_engine::cmd::MeshExport;
use vectorcraft_engine::cmd::documentfonts::DocumentFonts;
use vectorcraft_engine::cmd::fileio::ScreenExport;
use vectorcraft_engine::cmd::links::LinkPaths;
use vectorcraft_engine::cmd::rasterfx::checking_type_edges;
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes};

use super::own_file::{
    OwnTarget, before_export, before_files, before_write_at_once, export_may_replace, for_export, wait_for_own_write, wait_for_save_to,
};
use super::save::{
    FreeNames, Losing, ReplaceAsk, ReplaceRules, WriteContext, ask_before_losing_with, check_source_overwrite, checks_replaced, claim_names,
    digesting_fill, export_path, is_web, loss_allowed, made_file_path, note_picked, notes_of, remember_active_artboard, replacement_window,
    report_saved, report_write_error, run_with_names, saved_status, show_with_notes, target_path, target_path_keeping, view_file, with_path,
    write_asking_for_source, write_named_for, write_reporting, writer_error,
};
use super::{EngineError, Progress, Value, VectorcraftApp, Writer, background, cancel, fileio, json, progress};
use crate::background::{SharedStreamFn, Waits};
use crate::file_asks::{self, Owner};
use crate::panels::actions::{WriteSnapshot, WrittenStep};

/// The status once an export was cancelled.
pub const EXPORT_CANCELLED: &str = "Export cancelled";

/// The param that makes an [`export`] write the selection alone, cropped to it, as
/// `document.exportSelection` writes it (`file.exportAs {path, exportSelection: true}`): set by
/// the options dialogs that Export Selection opens.
pub(crate) const EXPORT_SELECTION: &str = "exportSelection";

/// `params` without [`EXPORT_SELECTION`], and whether it asked for the selection. A selection
/// export writes one page, the selection's crop, so the artboard choices are left out too.
pub(crate) fn take_selection(params: &Value) -> Result<(bool, Value), String> {
    let mut p = params.clone();
    let Some(o) = p.as_object_mut() else { return Ok((false, p)) };
    match o.remove(EXPORT_SELECTION) {
        None | Some(Value::Null | Value::Bool(false)) => return Ok((false, p)),
        Some(Value::Bool(true)) => {}
        Some(v) => return Err(format!("{EXPORT_SELECTION} must be true or false, not {v}")),
    }
    let strip = |o: &mut serde_json::Map<String, Value>| {
        for k in fileio::ARTBOARD_PARAMS.iter().chain(&["useArtboards", "selectedOnly"]) {
            o.remove(*k);
        }
    };
    strip(o);
    if let Some(svg) = o.get_mut("svg").and_then(Value::as_object_mut) {
        strip(svg);
    }
    Ok((true, p))
}

/// File → Cancel Export (the progress dialog's Cancel): every export running in the background
/// stops and writes nothing more, and a package that waits for its document's save is not made → `{cancelled: n}`.
pub fn cancel_exports(app: &mut VectorcraftApp) -> Value {
    let n = app.background.cancel_exports() + super::save::drop_follows(app);
    if n > 0 {
        app.status(EXPORT_CANCELLED);
        app.background.export_cancel_line = Some(app.ui.status_sets);
    }
    json!({ "cancelled": n })
}

/// The progress dialog's Continue in Background: the exports go on, shown in the status bar only
/// → `{hidden: n}`.
pub fn hide_exports(app: &mut VectorcraftApp) -> Value {
    json!({ "hidden": app.background.hide_exports() })
}

/// Export the active document in `format` (default: the path's extension, else PNG) with the
/// `document.export` options in `params` (artboard, range, useArtboards, selectedOnly, ppi, SVG
/// options…): every file it writes (one per artboard, linked images) goes next to `path`. The
/// document keeps its path. → `{path, warnings, files?}` (`files`: every file when there are
/// several). When automation asked for the export, `warnings` also name each option the written
/// format doesn't read, as `document.export`'s do. With [`EXPORT_SELECTION`] the file holds the
/// selection alone, cropped to it, as `document.exportSelection` writes it. With Appearance of
/// Black › Printing / Exporting set to rich black, RGB files draw a CMYK black as RGB black, as in
/// `document.export`.
pub fn export(app: &mut VectorcraftApp, format: Option<&str>, path: Option<String>, params: &Value) -> Result<Value, String> {
    export_with_crop(app, format, path, params, fileio::selection_doc)
}

/// Refuses an `acknowledgeLoss` in the params of the app's export `cmd` that is not true or false or,
/// for one that `lists` files, a list: the OK of the question about what replacing a file loses gives
/// it. In a saved step that plays, any value passes ([`fileio::check_acknowledge_loss`]).
pub(crate) fn check_loss_answer(app: &VectorcraftApp, params: &Value, cmd: &str, lists: bool) -> Result<(), String> {
    if app.session.replaying() {
        return Ok(());
    }
    fileio::check_acknowledge_loss(params, cmd, lists).map_err(|e| e.to_string())
}

/// Prepare and write an export using `crop` to measure and isolate the selection.
fn export_with_crop(
    app: &mut VectorcraftApp,
    format: Option<&str>,
    path: Option<String>,
    params: &Value,
    crop: impl FnOnce(&vectorcraft_engine::DocState, &str, &str) -> Result<(vectorcraft_doc::Document, craft_geom::Rect), EngineError>,
) -> Result<Value, String> {
    let retry = app.saves.export_retry.take();
    // Options given as anything but an object are none: the path and format still reach the
    // encoder (an exporter plug-in is told the file it writes).
    let params = &if params.is_object() { params.clone() } else { json!({}) };
    let (selection, params) = take_selection(params)?;
    check_loss_answer(app, &params, "file.exportAs", true)?;
    // An exporter plug-in, or a live effect's, that the launch is still loading is installed
    // before the format is looked up and the document drawn.
    app.session.finish_plugin_loads();
    app.session.finish_fonts().map_err(|e| e.to_string())?;
    let f = fileio::writable_format(format, path.as_deref())?;
    if selection && f.id == "eps" {
        fileio::eps::check_scoped_export(&params, "document.exportSelection").map_err(|e| e.to_string())?;
    }
    // A Shape Builder merge still being computed for a click is exported with the document.
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
    // A `.ai` file names the view's active artboard.
    remember_active_artboard(app);
    let trim_inner_lobes = trims_inner_lobes();
    let type_edges = app.session.prefs.warn_type_over_artboard_edge;
    // A tool that waits for its next click keeps the open document from being laid out in the fonts now.
    let (expanded, doc, crop_lobe_fallback, own_title, uid, links, document_fonts) = app.session.with_layout_now(|session| {
        let st = session.active().ok_or("no document")?;
        if f.id == "eps" {
            fileio::eps::check_editable_scope(&st.doc, &params).map_err(|e| e.to_string())?;
        }
        let checked = fileio::expand_export_presets(session, "file.exportAs", f, &params).map_err(|e| e.to_string())?;
        fileio::check_linked_scripts("file.exportAs", f.id, st, &checked).map_err(|e| e.to_string())?;
        let (doc, crop_lobe_fallback) = if selection {
            let (crop, fallback) = with_lobe_fallback(|| with_trim_inner_lobes(trim_inner_lobes, || crop(st, "document.exportSelection", f.id)));
            let doc = crop.map_err(|e| e.to_string())?.0;
            (std::sync::Arc::new(fileio::for_format("document.exportSelection", f, &params, &doc).unwrap_or(doc)), fallback)
        } else {
            let doc = match fileio::export_doc(st, f, &params, "file.exportAs").map_err(|e| e.to_string())? {
                std::borrow::Cow::Borrowed(_) => st.doc.clone(),
                std::borrow::Cow::Owned(d) => std::sync::Arc::new(d),
            };
            (doc, false)
        };
        fileio::check_linked_images("file.exportAs", f.id, st, &doc, &checked).map_err(|e| e.to_string())?;
        // A PDF shows its title in the viewer's title bar only when it is the document's own, not the
        // file name it was titled after, as `document.export` writes it.
        let own_title = fileio::has_own_title(&doc);
        let doc = fileio::titled_for_export(&doc, st.path.as_deref(), f.id).map_or(doc, std::sync::Arc::new);
        let expanded = match checked {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(options) => Some(options),
        };
        Ok::<_, String>((expanded, doc, crop_lobe_fallback, own_title, st.uid, LinkPaths::of(st), st.document_fonts()))
    })?;
    let made_at = retry.unwrap_or_else(|| WriteSnapshot::capture(app));
    let export = Export {
        f,
        selection,
        params,
        expanded,
        doc,
        links,
        trim_inner_lobes,
        type_edges,
        crop_lobe_fallback,
        own_title,
        uid,
        made_at,
        document_fonts,
    };
    export_path(app, path, f, None, move |app, path| write_export(app, export, path))
}

/// Runs the export command again with the snapshot from before the confirmation.
fn retry_export(app: &mut VectorcraftApp, command: &str, params: Value, made_at: WriteSnapshot) -> Result<Value, String> {
    let previous = app.saves.export_retry.replace(made_at);
    let result = app.run(command, params);
    app.saves.export_retry = previous;
    // An export that asked something else first has not used the files its OK allowed to replace.
    app.saves.replace_files_ok.clear();
    result
}

/// Asks before overwriting a file that opened with losses and keeps the export's snapshot through OK.
fn ask_export_before_losing(app: &mut VectorcraftApp, path: &str, command: &'static str, params: &Value, made_at: WriteSnapshot) -> Option<Value> {
    let scope = app.export_as_scope;
    ask_before_losing_with(app, path, params, |app, message, detail, params| {
        let params = with_path(&params, path);
        let then = Box::new(move |app: &mut VectorcraftApp| {
            crate::dialogs::export_as::scoped(app, scope, |app| retry_export(app, command, params, made_at))
        });
        crate::dialogs::confirm::ask_in_document_then(app, message, detail, then);
    })
}

/// What an [`export`] has made ready before it knows the file.
struct Export {
    f: &'static super::Format,
    selection: bool,
    params: Value,
    expanded: Option<Value>,
    doc: Arc<vectorcraft_doc::Document>,
    /// Where the document's links are looked for from.
    links: LinkPaths,
    document_fonts: Option<Arc<vectorcraft_engine::cmd::documentfonts::DocumentFonts>>,
    /// The stroke trimming setting when the export's document was captured.
    trim_inner_lobes: bool,
    /// File Handling › Warn When Type Runs Over an Artboard's Edge when the export's document was
    /// captured.
    type_edges: bool,
    /// Whether measuring the selection crop used an outline that kept its inner lobes.
    crop_lobe_fallback: bool,
    own_title: bool,
    uid: u64,
    /// The recording and journal when the artwork was prepared.
    made_at: WriteSnapshot,
}

/// Whether an export of `doc` with `params` can write a file for each of several artboards instead of the
/// one at its path. The options are flat or nested in `svg`.
fn names_artboard_files(doc: &vectorcraft_doc::Document, params: &Value) -> bool {
    let several = |p: &Value| p["useArtboards"] == true || p["range"].is_string() || p["artboards"].as_array().is_some_and(|boards| boards.len() > 1);
    doc.artboards.len() > 1 && (several(params) || several(&params["svg"]))
}

/// The own file of document `uid` for an export to `path`. An error when `path` is that file and must not be
/// replaced, unless the export writes `several` files: those are named once they are encoded, and
/// checked then. Also whether the export can write that file.
fn own_file_of(app: &mut VectorcraftApp, uid: u64, path: &str, several: bool) -> Result<(OwnTarget, bool), String> {
    // A Background Export is written behind the saves before it.
    if app.session.prefs.background_export && app.ui.recording.is_none() && background::has_worker(app) {
        wait_for_save_to(app, uid, path, several);
        wait_for_own_write(app, uid);
    } else {
        before_write_at_once(app, uid, path, several);
    }
    let own_file = if several { OwnTarget::capture(app, uid) } else { OwnTarget::of(app, uid, path)? };
    Ok((own_file, export_may_replace(app, uid, path, several)))
}

/// The rest of an [`export`] once its file is known: the questions about replacing files, then
/// the write.
fn write_export(app: &mut VectorcraftApp, export: Export, path: String) -> Result<Value, String> {
    let Export {
        f,
        selection,
        params,
        expanded,
        doc,
        links,
        trim_inner_lobes,
        type_edges,
        crop_lobe_fallback,
        own_title,
        uid,
        made_at,
        document_fonts,
    } = export;
    let (mut own_file, over_own) = own_file_of(app, uid, &path, names_artboard_files(&doc, expanded.as_ref().unwrap_or(&params)))?;
    let params = &params;
    let mut again = params.clone();
    if let Some(o) = again.as_object_mut() {
        o.insert("format".into(), json!(f.id));
        if selection {
            o.insert(EXPORT_SELECTION.into(), json!(true));
        }
    }
    let (source, several) = match app.session.document_mut(uid) {
        Some(st) => (fileio::lossy_source(st, &again), !st.also_imported_from.is_empty()),
        None => (None, false),
    };
    // Ask about the files of one import together after encoding identifies the files the export writes.
    let ask_for_path = is_web(app) || !several;
    if ask_for_path
        && !loss_allowed(app, &path)
        && let Some(r) = ask_export_before_losing(app, &path, "file.exportAs", &again, made_at)
    {
        return Ok(r);
    }
    let names = claim_names(app, Some(&path));
    // An SVG given a .svgz name is written compressed.
    let f = match fileio::format_for_name(&path) {
        Some(z) if f.id == "svg" && z.id == "svgz" => z,
        _ => f,
    };
    // An export that automation asked for, also through a save panel it opened, names the options
    // the file doesn't read, as `document.export` does. A person's export gets no such notes.
    let cmd = if selection { "document.exportSelection" } else { "document.export" };
    let unused = if app.automation_asked() { fileio::unused_option_notes(cmd, f, params) } else { Vec::new() };
    let noted = unused.clone();
    let svg_defaults = app.export_as_scope.and_then(|_| params.get("svg")).and_then(Value::as_object).cloned().map(|mut options| {
        options.remove("range");
        Value::Object(options)
    });
    let params = expanded.as_ref().unwrap_or(params);
    // Background Export: encoded and written from this snapshot while editing goes on. The
    // encoder is told the file it writes (an exporter plug-in gets its name and extension).
    let label = format!("Exporting {}", fileio::file_name(&path));
    let started = format!("{label}…");
    // A PDF's View PDF after saving: the first file written opens in the system viewer, unless
    // automation asked for the export, also through a save panel it opened (checked now: a
    // background export ends after the request).
    let view = params.get("viewAfterSaving").and_then(Value::as_bool).unwrap_or(false) && !app.automation_asked();
    let mut params = fileio::with_black_output(&app.session, cmd, params).map_err(|e| e.to_string())?;
    let rich_black = params["richBlack"].clone();
    let target = path.clone();
    if selection {
        params = fileio::selection_page_params(cmd, f, &params).map_err(|e| e.to_string())?;
    }
    if let Some(o) = params.as_object_mut() {
        o.insert("path".into(), json!(path));
        if f.id == "pdf" {
            o.insert("_displayDocTitle".into(), json!(own_title));
        }
    }
    // The progress dialog's counts and Cancel: a cancelled export stops drawing and never starts
    // writing.
    let progress = Progress::new();
    let (reporting, asked) = (progress.clone(), progress.clone());
    let (exists, allowed) = checks_replaced(app);
    let losing = Losing::new(app, source, &again);
    let asks = losing.clone();
    let allowed_before = allowed.clone();
    // An export stopped at a file that came to lead to that source keeps its files here: the OK of
    // the question about it writes the ones that are left.
    let staged = Arc::new(Mutex::new(None::<OutputBatch>));
    let stage = staged.clone();
    let doc_at = app.session.document_mut(uid).map(|st| (st.uid, st.reverts));
    let asking = ReplaceAsk::with(app, doc_at, &path, exists.clone(), allowed.clone(), losing.clone());
    let rerun = with_path(&again, &path);
    // The question whether the export may replace files is asked under the request's scope.
    let asked_access = (vectorcraft_engine::file_access::ScopeHandle::capture(), app.automation_asked());
    let native_links = links.clone();
    let encode = move |doc: &vectorcraft_doc::Document, params: &Value| {
        checking_type_edges(type_edges, || with_trim_inner_lobes(trim_inner_lobes, || fileio::encode_all_with_base(doc, f.id, params, links.base())))
    };
    let stream = app.services.stream_shared.clone().filter(|_| fileio::writes_native(f) && !is_web(app));
    // A native export writes one file: nothing to encode before its step is known to fit.
    let encoded = if selection && made_at.is_recording(app) && !is_web(app) && stream.is_none() {
        own_file = own_file.reaching_beside([path.as_str()]);
        Some(progress::scope(&reporting, || encode(&doc, &params)).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let sidecars = encoded.as_ref().is_some_and(|enc| enc.files.len() > 1 || !enc.linked.is_empty() || !enc.maps.is_empty());
    let export_as_scope = app.export_as_scope;
    let work = move |write: Writer| {
        let _document_fonts = document_fonts;
        // The writes before this one have ended. A native file is the only one of its export.
        let own_file = own_file.reaching(&path);
        let own_file = if stream.is_some() { own_file } else { own_file.reaching_beside([path.as_str()]) };
        progress::scope(&reporting, || {
            cancel::check().map_err(|e| e.to_string())?;
            // The encoder's notes with the ones from before it ran.
            let with_notes = |mut warnings: Vec<String>| {
                for note in crop_lobe_fallback.then(|| STROKE_OUTLINE_LOBES.to_string()).into_iter().chain(noted) {
                    if !warnings.contains(&note) {
                        warnings.push(note);
                    }
                }
                warnings
            };
            let taken = |p: &str| fileio::expects_new(p) && exists.as_ref().is_some_and(|exists| exists(p));
            // A native file goes into the file as it is encoded. A file that has to be asked about
            // keeps what it holds.
            if let Some(stream) = stream {
                asks.check_drawing(&path, Some(f.id))?;
                if asks.asks(exists.as_ref(), &path, &allowed, &path) {
                    return Ok(json!({ "replaces": [&path] }));
                }
                let late = std::cell::Cell::new(false);
                // Checked as the writing starts and again once the document is encoded: the path may
                // have come to lead to the file the document was read from, or another program may
                // have created it.
                let check = || {
                    asks.check_drawing(&path, Some(f.id)).map_err(EngineError::Other)?;
                    if asks.loses(&path) || taken(&path) {
                        late.set(true);
                        return Err(EngineError::Cancelled);
                    }
                    own_file.check(&path)
                };
                let (enc, written) = crate::dialogs::export_as::record_write(export_as_scope, || {
                    let mut hash = None;
                    // The writer only creates a name that was free, so it finds one created since the last check.
                    let (streamed, late_there) = fileio::asking_if_taken(|| {
                        checking_type_edges(type_edges, || {
                            with_trim_inner_lobes(trim_inner_lobes, || {
                                fileio::write_native_with(
                                    &path,
                                    &mut |p, fill| own_file.replacing(p, || stream(p, &mut digesting_fill(fill, &mut hash))).map_err(writer_error),
                                    &doc,
                                    f,
                                    &params,
                                    native_links.base(),
                                    &check,
                                )
                            })
                        })
                    });
                    if late_there && streamed.is_err() {
                        late.set(true);
                    }
                    if !late.get() {
                        own_file.written_after(&path, streamed.is_ok(), || hash.map(|hash| hash.finalize().into()));
                        return streamed.map(|(enc, _)| enc).map_err(|e| e.to_string());
                    }
                    // Staged for the question's OK, which writes the document as this export has it.
                    let mut batch = OutputBatch::streaming(stream);
                    batch.own_files = vec![own_file.clone()];
                    let enc = checking_type_edges(type_edges, || {
                        with_trim_inner_lobes(trim_inner_lobes, || {
                            batch.push_with(&path, |w| {
                                fileio::encode_native_into(w, &doc, f, &params, native_links.base()).map(|(enc, _)| enc).map_err(|e| e.to_string())
                            })
                        })
                    })?;
                    batch.formats[0] = Some(f.id);
                    *stage.lock().unwrap_or_else(PoisonError::into_inner) = Some(batch);
                    Ok(enc)
                })?;
                let mut out = json!({ "path": path, "warnings": with_notes(enc.notes()), "exportAsWrite": written });
                if late.get() {
                    out["replaces"] = json!([path]);
                }
                return Ok(out);
            }
            let enc = match encoded {
                Some(enc) => enc,
                None => encode(&doc, &params).map_err(|e| e.to_string())?,
            };
            cancel::check().map_err(|e| e.to_string())?;
            let named = enc.named(&doc, &path);
            // The document portal keeps only the answered file: refused before the replace question.
            fileio::portal_grants_only(&path, named.iter().map(|(p, _)| p.as_str())).map_err(|e| e.to_string())?;
            let output_format = |at| (at < enc.files.len()).then_some(f.id);
            named.iter().enumerate().try_for_each(|(at, (p, _))| asks.check_drawing(p, output_format(at)))?;
            refuse_read_only_among(named.iter().map(|(p, _)| p))?;
            let replaced: Vec<&String> = named.iter().map(|(p, _)| p).filter(|p| asks.asks(exists.as_ref(), &path, &allowed, p)).collect();
            // The names are known only now. One that leads to the document's file is compared as that file until
            // it is written.
            let own_files: Vec<OwnTarget> = named.iter().map(|(p, _)| own_file.for_file(p)).collect();
            // Before the first file is written, so that a refusal leaves no part of the export. The answer about
            // a file that is asked about decides on it.
            for ((p, _), own_file) in named.iter().zip(&own_files).filter(|((p, _), _)| !replaced.contains(&p)) {
                own_file.check(p).map_err(|e| e.to_string())?;
            }
            if !replaced.is_empty() {
                return Ok(json!({ "replaces": replaced }));
            }
            // The other files of the export are created only while no file is there.
            let _free = FreeNames::note(exists.as_ref(), &path, &allowed, named.iter().map(|(p, _)| p.as_str()));
            let mut late = None;
            let ((), written) = crate::dialogs::export_as::record_write(export_as_scope, || {
                for (at, ((p, bytes), own_file)) in named.iter().zip(&own_files).enumerate() {
                    cancel::check().map_err(|e| e.to_string())?;
                    // Checked again right before it is written: it may have come to lead to the file
                    // the document was read from while the ones before it were written, or another
                    // program may have created it.
                    asks.check_drawing(p, output_format(at))?;
                    if asks.loses(p) || taken(p) {
                        late = Some((at, p));
                        break;
                    }
                    own_file.check(p).map_err(|e| e.to_string())?;
                    // The writer only creates a name that was free, so it finds one created since that check.
                    let (done, late_there) = own_file.replacing(p, || fileio::asking_if_taken(|| write(p, bytes)));
                    if late_there && done.is_err() {
                        late = Some((at, p));
                        break;
                    }
                    own_file.written_after(p, done.is_ok(), || Some(content_digest(bytes)));
                    done?;
                }
                Ok::<(), String>(())
            })?;
            // The export's own files, without the linked images.
            let files: Vec<&String> = named.iter().take(enc.files.len()).map(|(p, _)| p).collect();
            let mut out = json!({ "path": files.first().copied().unwrap_or(&path), "warnings": with_notes(enc.notes()), "exportAsWrite": written });
            if files.len() > 1 {
                out["files"] = json!(files);
            }
            if let Some((at, p)) = late {
                // The answer is about the file at `p` alone.
                let mut batch = OutputBatch { written: at, own_files, ..OutputBatch::default() };
                for (at, (p, bytes)) in named.iter().enumerate() {
                    batch.push_in_format(p, bytes, output_format(at))?;
                }
                *stage.lock().unwrap_or_else(PoisonError::into_inner) = Some(batch);
                out["replaces"] = json!([p]);
            }
            Ok(out)
        })
    };
    let held = names.clone();
    let work = move |write: Writer| held.run(|| work(write));
    // While an action records, the files are written before the command returns, so its step comes
    // before the edits that follow it, from the document it wrote.
    let enabled = app.session.prefs.background_export && app.ui.recording.is_none();
    let failed = target.clone();
    forget_stopped_notes(app);
    // The status bar's count before the export's own "Exporting…" line.
    let sets = app.ui.status_sets;
    // The step an action records once the files are written: the engine command with the options
    // the export ran with, the format it wrote (an SVG given a .svgz name is compressed) and its
    // file. A download on the web writes no file that a played step could write again.
    let recorded = if is_web(app) || sidecars {
        None
    } else {
        let mut step = with_path(expanded.as_ref().unwrap_or(&again), &target);
        if let Some(o) = step.as_object_mut() {
            o.remove(EXPORT_SELECTION);
            o.insert("format".into(), json!(f.id));
            o.insert("richBlack".into(), rich_black);
        }
        match WrittenStep::new(app, cmd, step, made_at) {
            Ok(step) => Some(step),
            Err(e) => {
                app.status(e.clone());
                return Err(e);
            }
        }
    };
    let mut r = background::run_with_progress(app, enabled, label, None, Some(progress), work, move |app, r| {
        let replaces = r.as_ref().map(ReplaceAsk::replaces).unwrap_or_default();
        // An export whose files were all written before the Cancel arrived is reported as written.
        if (r.is_err() || !replaces.is_empty()) && asked.cancelled() {
            show_cancelled(app, sets, &started, vec![]);
            return Ok(json!({ "cancelled": true }));
        }
        let r = r.inspect_err(|e| report_write_error(app, true, &failed, e))?;
        let staged = staged.lock().unwrap_or_else(PoisonError::into_inner).take();
        // It does not go on until the question is answered.
        if !replaces.is_empty() && app.ui.status == started {
            app.status("");
        }
        if !replaces.is_empty()
            && let Err(e) = replacement_window(app)
        {
            note_picked(app, &names);
            return Err(e);
        }
        // Nothing written: asked first.
        if staged.is_none() && !replaces.is_empty() {
            let (scope, automated) = asked_access;
            scope.run(|| {
                crate::file_asks::as_automated(app, automated, |app| {
                    let then = Box::new(move |app: &mut VectorcraftApp| {
                        run_with_names(app, names, |app| {
                            crate::dialogs::export_as::scoped(app, export_as_scope, |app| retry_export(app, "file.exportAs", rerun, made_at))
                        })
                    });
                    let (note, then) = losing.asking(&replaces, then);
                    crate::dialogs::confirm::ask_replace_files_noting(app, uid, &replaces, &allowed_before, &note, then);
                });
            });
            return Ok(json!({"pending": crate::dialogs::confirm::REPLACE_FILES}));
        }
        // Once every file is written.
        let finish = move |app: &mut VectorcraftApp, mut r: Value| {
            let written = r.as_object_mut().and_then(|out| out.remove("exportAsWrite")).and_then(|value| value.as_u64());
            if let Some(written) = written {
                crate::dialogs::export_as::remember(app, export_as_scope, f.id, written);
                if let Some(options) = svg_defaults
                    && export_as_scope.is_some_and(|scope| scope.svg_generation == app.ui.svg_options_generation)
                    && written > app.ui.svg_options_written
                {
                    app.ui.svg_options = options;
                    app.ui.svg_options_written = written;
                }
            }
            let what = match r["files"].as_array() {
                Some(files) => format!("{} files", files.len()),
                None => r["path"].as_str().unwrap_or_default().to_string(),
            };
            let warnings = notes_of(&r);
            let status = match warnings.first() {
                Some(first) => exported_with_notes(&what, warnings.len(), first),
                None => format!("Exported {what}"),
            };
            if view && let Some(path) = r["path"].as_str() {
                view_file(app, path);
            }
            show_with_notes(app, status, warnings);
            // After the status: a recording whose steps no longer fit names its limit there.
            if let Some(step) = recorded {
                step.journal(app);
            } else if sidecars && made_at.is_recording(app) {
                app.status(SIDECARS_NOT_RECORDED);
            }
            Ok(r)
        };
        let Some(mut batch) = staged else { return finish(app, r) };
        let then = move |app: &mut VectorcraftApp, written: Option<u64>| {
            let mut r = r;
            if let Some(out) = r.as_object_mut() {
                out.remove("replaces");
                out.insert("exportAsWrite".into(), json!(written));
            }
            finish(app, r)
        };
        let note = committed_note(batch.written());
        let agreed = replaces.clone();
        let resume = move |app: &mut VectorcraftApp| {
            batch.approve(&agreed);
            let asking = ReplaceAsk::new(app, "");
            batch.write_numbered(app, asking, export_as_scope, then).inspect_err(|e| report_write_error(app, true, &failed, e))
        };
        asking.ask_noting(app, &replaces, note, Box::new(resume))
    })?;
    if over_own && r["background"] == true {
        app.background.note_over_own(uid);
    }
    if r.get("path").is_none() {
        r["path"] = json!(target);
    }
    // A Background Export returns before the file is written: its reply names the unused options
    // at once, as a background save's does.
    if r["background"] == true && !unused.is_empty() {
        r["warnings"] = json!(unused);
    }
    Ok(r)
}

/// The status bar's line for an export of `what` with `n` notes, the first of them `first`.
pub(crate) fn exported_with_notes(what: &str, n: usize, first: &str) -> String {
    let (one, other) = ("Exported {what} with {n} note: {first}", "Exported {what} with {n} notes: {first}");
    crate::i18n::msg_n(n as u64, one, other, &[("what", what), ("first", first)])
}

/// Run an engine command that returns `{dataBase64}` and write the bytes to a picked path
/// (Export Selection, Save for Office Documents, Text Export Options and the Tracing Presets
/// dialog's Export…), reported with the command's warnings ([`report_saved`]); `then` gets where they went.
// PLAN: callers outside io (print.rs, dialogs/office_export.rs, text_export.rs, the presets dialogs, menus/run.rs,
// composite_fonts.rs) get the path from this synchronously; their owners move the code after it into `then`.
pub fn save_command_output(
    app: &mut VectorcraftApp,
    id: &str,
    ext: &str,
    params: Value,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    run_to_file(app, id, ext, params, move |app, path, v| {
        report_saved(app, &path, &v);
        then(app, path)
    })
}

/// Run an engine command that returns `{data}` or `{dataBase64}` and write the bytes to a file
/// picked with file name `name` suggested next to the document (the web downloads them as `name`),
/// reported with the command's warnings ([`report_saved`]); `then` gets where they went.
pub(crate) fn save_command_output_named(
    app: &mut VectorcraftApp,
    id: &str,
    name: &str,
    params: Value,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    save_command_output_named_for(app, WriteContext { owner: Owner::MadeFile, over: None }, id, name, params, then)
}

/// [`save_command_output_named`] with an explicit picker lifetime and error parent.
pub(crate) fn save_command_output_named_for(
    app: &mut VectorcraftApp,
    context: WriteContext,
    id: &str,
    name: &str,
    params: Value,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let mut v = app.session.execute(id, &params).map_err(|e| e.to_string())?;
    let bytes = take_output(&mut v)?;
    write_named_for(app, context, None, name, bytes, move |app, path| {
        report_saved(app, &path, &v);
        then(app, path)
    })
}

/// The bytes a command returned, taken out of its result `v`, which keeps the rest: binary output
/// comes as base64, text (swatch libraries) as is.
pub(crate) fn take_output(v: &mut Value) -> Result<Vec<u8>, String> {
    let o = v.as_object_mut().ok_or("no data")?;
    let bytes = match (o.remove("dataBase64"), o.remove("data")) {
        (Some(Value::String(b64)), _) => vectorcraft_format::base64_decode(&b64),
        (_, Some(Value::String(text))) => Some(text.into_bytes()),
        _ => None,
    };
    bytes.ok_or_else(|| "no data".into())
}

/// The status when an Export Selection that writes more than its one file (an image map, linked
/// images) is written but not recorded: a played `document.exportSelection` writes one file.
pub(crate) const SIDECARS_NOT_RECORDED: &str =
    "The files were written but are not a step of the action: a played Export Selection writes only one file";

/// The step of command `id`, run from journal entry `at` on for bytes whose file is not known yet:
/// its journal entry is taken back, to be journaled with that file once written
/// ([`written_step`]), and not at all when the save panel is canceled or the write fails, nor for a
/// download on the web. `format` is the format reported by commands that resolve one.
pub(crate) fn take_back_step(app: &mut VectorcraftApp, at: usize, id: &str, format: Option<&str>) -> Option<(String, Value, WriteSnapshot)> {
    let params = app.session.take_back_journaled(at, id)?;
    taken_step(app, id, params, format)
}

/// [`take_back_step`] for command `id` whose journal entry with `params` is taken back already.
fn taken_step(app: &VectorcraftApp, id: &str, mut params: Value, format: Option<&str>) -> Option<(String, Value, WriteSnapshot)> {
    if let Some(format) = format
        && params.get("format").and_then(Value::as_str).is_none_or(str::is_empty)
    {
        if !params.is_object() {
            params = json!({});
        }
        params["format"] = json!(format);
    }
    (!is_web(app)).then(|| (id.to_string(), params, WriteSnapshot::capture(app)))
}

/// The step that [`take_back_step`] took back, given the `path` its bytes are written to; Err, and
/// the file is not to be written, when it does not fit in the action that records.
pub(crate) fn written_step(
    app: &mut VectorcraftApp,
    taken: Option<&(String, Value, WriteSnapshot)>,
    path: &str,
) -> Result<Option<WrittenStep>, String> {
    match taken {
        Some((id, step, made_at)) => Ok(Some(WrittenStep::new(app, id, with_path(step, path), *made_at)?)),
        None => Ok(None),
    }
}

/// The file an Export Selection writes, picked in a save panel (the web: the suggested name): a
/// typed extension of any format is kept, and names the format.
pub(crate) fn selection_path(
    app: &mut VectorcraftApp,
    then: impl FnOnce(&mut VectorcraftApp, String) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    guarded_selection_path(app, None, "png", move |app, path, _| then(app, path))
}

/// Returns to the drawing and checks that its selection still matches the export request.
type SelectionCheck = Box<dyn Fn(&mut VectorcraftApp) -> Result<(), String>>;

/// An unanswered destination belongs to the drawing and selected objects it was opened for.
fn guarded_selection_path(
    app: &mut VectorcraftApp,
    path: Option<String>,
    ext: &str,
    then: impl FnOnce(&mut VectorcraftApp, String, SelectionCheck) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let source = |app: &VectorcraftApp| {
        let state = app.session.active()?;
        let mut objects = state.selection.objects.clone();
        objects.sort_unstable();
        Some((state.uid, state.reverts, objects))
    };
    let opening = source(app).ok_or("no document")?;
    let check: SelectionCheck = Box::new(move |app| {
        file_asks::return_to(app, (opening.0, opening.1)).map_err(|why| tl!(&why).to_owned())?;
        if source(app).as_ref() != Some(&opening) {
            return Err(tl!("The selection changed. Run Export Selection again.").into());
        }
        Ok(())
    });
    target_path_keeping(
        app,
        path,
        ext,
        |_| true,
        move |app, path| {
            check(app)?;
            then(app, path, check)
        },
    )
}

/// Run an engine command that returns `{dataBase64}` without its `path` and write the bytes to
/// that path (else a picked or suggested name) → (path, the command's result without the data).
/// The command runs before a path is asked for, so bad params never open a save dialog, except
/// for Export Selection without a `format`, which takes it from the picked path. Export Selection
/// with a `format` picks a file with that format's extension in place of `ext`. `then` gets the
/// path and the command's result; while a save panel is open the reply is `{pending: "fileDialog"}`.
pub(crate) fn run_to_file(
    app: &mut VectorcraftApp,
    id: &str,
    ext: &str,
    mut params: Value,
    then: impl FnOnce(&mut VectorcraftApp, String, Value) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    // Before a save panel opens for the file.
    check_loss_answer(app, &params, id, false)?;
    let path = params.as_object_mut().and_then(|o| o.remove("path")).and_then(|p| p.as_str().map(str::to_string));
    let selection = id == "document.exportSelection";
    let given = params.get("format").and_then(Value::as_str).and_then(fileio::format).filter(|_| selection);
    let ext = given.map_or(ext, |f| f.extensions.first().copied().unwrap_or_default());
    if selection && params.as_object().is_some_and(|o| o.get("format").is_none()) {
        let (id, own_ext) = (id.to_string(), ext.to_string());
        let picks_path = path.is_none();
        return guarded_selection_path(app, path, ext, move |app, picked, check| {
            let e = Some(fileio::extension(&picked)).filter(|e| !e.is_empty()).unwrap_or_else(|| own_ext.clone());
            params["format"] = serde_json::json!(e);
            let path = OutputPath { path: Some(picked), check: picks_path.then_some(check) };
            write_output(app, &id, &own_ext, params, path, None, then)
        });
    }
    write_output(app, id, ext, params, OutputPath::plain(path), None, then)
}

/// An optional output path and an optional selection check before writing.
pub(crate) struct OutputPath {
    path: Option<String>,
    check: Option<SelectionCheck>,
}

impl OutputPath {
    pub(crate) fn plain(path: Option<String>) -> Self {
        Self { path, check: None }
    }
}

/// What [`write_output`] writes once it knows the file.
enum Output {
    Bytes(Vec<u8>),
    /// A native file encoded into a temporary file, with the command's reply when it was encoded for a
    /// question about replacing a file.
    #[cfg(not(target_arch = "wasm32"))]
    Native(std::fs::File, SharedStreamFn, Option<Value>),
    /// A selection encoded into its native file as that is written.
    #[cfg(not(target_arch = "wasm32"))]
    Selection(Box<fileio::NativeSelection>, SharedStreamFn),
}

/// Encodes `selection`, meant for `path`, into a temporary file → that file and the command's reply.
#[cfg(not(target_arch = "wasm32"))]
fn stage_selection(app: &VectorcraftApp, selection: &fileio::NativeSelection, path: &str) -> Result<(std::fs::File, Value), String> {
    let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
    let type_edges = app.session.prefs.warn_type_over_artboard_edge;
    let reply = vectorcraft_engine::guard::catch_panic(|| {
        checking_type_edges(type_edges, || {
            selection.write_with(path, &mut |_, fill| fill(&mut file).map_err(|e| EngineError::Other(e.to_string())), &|| Ok(()))
        })
    })?
    .map_err(|e| e.to_string())?;
    Ok((file, reply))
}

impl Output {
    /// Writes the file at `path` with the overwrite check in [`check_source_overwrite`] → the command's
    /// reply when the file is encoded only now. A failed write is reported through [`report_write_error`].
    /// When a question about the file at `path` follows ([`fileio::asks_about_taken`]), a selection is
    /// encoded into a temporary file, so the answer writes it as it is now. When that file can't be
    /// made, the answer encodes the selection. `own` is compared as the write starts and once the file is
    /// encoded.
    fn write(
        &mut self,
        app: &mut VectorcraftApp,
        path: &str,
        source: Option<&fileio::LossySource>,
        own: &OwnTarget,
    ) -> Result<Option<Value>, String> {
        let own = own.reaching(path);
        let may_replace = || {
            check_source_overwrite(source, path)?;
            own.check(path).map_err(|e| e.to_string())
        };
        may_replace()?;
        match self {
            Self::Bytes(bytes) => {
                let written = own.replacing(path, || write_reporting(app, path, bytes));
                own.written_after(path, written.is_ok(), || Some(content_digest(bytes)));
                written.map(|()| None)
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Selection(selection, stream) => {
                // The first failure of the writer or of the check. The encoder's own errors are about
                // the options or the artwork, so no dialog says that the file can't be saved.
                let failed = std::cell::RefCell::new(None::<String>);
                let note = |e: &str| {
                    failed.borrow_mut().get_or_insert_with(|| e.to_owned());
                };
                let check = || may_replace().inspect_err(|e| note(e)).map_err(EngineError::Other);
                let type_edges = app.session.prefs.warn_type_over_artboard_edge;
                let mut hash = None;
                let written = vectorcraft_engine::guard::catch_panic(|| {
                    checking_type_edges(type_edges, || {
                        selection.write_with(
                            path,
                            &mut |p, fill| {
                                own.replacing(p, || stream(p, &mut digesting_fill(fill, &mut hash))).inspect_err(|e| note(e)).map_err(writer_error)
                            },
                            &check,
                        )
                    })
                })
                .map_err(|msg| EngineError::Internal { cmd: "document.exportSelection".into(), msg }.to_string())
                .and_then(|written| written.map_err(|e| e.to_string()));
                own.written_after(path, written.is_ok(), || hash.map(|hash| hash.finalize().into()));
                if let Err(e) = &written {
                    if failed.borrow().as_ref() == Some(e) {
                        report_write_error(app, false, path, e);
                    }
                    if fileio::asks_about_taken()
                        && let Ok((file, reply)) = stage_selection(app, selection, path)
                    {
                        *self = Self::Native(file, stream.clone(), Some(reply));
                    }
                } else {
                    fileio::settle_new(path);
                }
                written.map(Some)
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Native(file, stream, reply) => {
                use std::io::Seek;

                // The path may come to lead to the source as the writer starts or while it writes.
                let mut refusal = None;
                let mut check = || {
                    if refusal.is_none() {
                        refusal = may_replace().err();
                    }
                    refusal.as_ref().map_or(Ok(()), |e| Err(std::io::Error::other(e.clone())))
                };
                let mut fill = |w: &mut dyn std::io::Write| {
                    check()?;
                    let mut reader = &*file;
                    reader.rewind()?;
                    std::io::copy(&mut reader, w)?;
                    w.flush()?;
                    check()
                };
                let mut hash = None;
                let written = own.replacing(path, || stream(path, &mut digesting_fill(&mut fill, &mut hash)));
                own.written_after(path, written.is_ok(), || hash.map(|hash| hash.finalize().into()));
                refusal
                    .map_or_else(|| written.map_err(|e| writer_error(e).to_string()), Err)
                    .inspect_err(|e| report_write_error(app, false, path, e))?;
                fileio::settle_new(path);
                Ok(reply.clone())
            }
        }
    }
}

/// The id of the format of the bytes in the `reply` of `id`, which the name of their file may not give.
/// A cutter language that no format reads is `cut`.
pub(crate) fn written_format(id: &str, reply: &Value) -> Option<&'static str> {
    let named = |key: &str| reply.get(key).and_then(Value::as_str);
    match (id, named("format")) {
        ("document.exportForOffice", _) => Some("png"),
        ("cut.export", _) => Some(named("language").and_then(fileio::format).map_or("cut", |f| f.id)),
        (_, Some("postscript")) => Some("ps"),
        (_, format) => format.and_then(fileio::format).map(|f| f.id),
    }
}

/// Runs `id` with `params` and writes its bytes to `path`, else to a picked or suggested file.
/// With [`crate::Services::stream_shared`], desktop Export Selection encodes native output straight
/// into the file at `path`, or into a temporary file before asking for a path.
/// [`check_source_overwrite`] checks for lossy overwrites.
pub(crate) fn write_output(
    app: &mut VectorcraftApp,
    id: &str,
    ext: &str,
    params: Value,
    path: OutputPath,
    preview: Option<&vectorcraft_engine::cmd::print::PreviewArtwork>,
    then: impl FnOnce(&mut VectorcraftApp, String, Value) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    let OutputPath { path, check } = path;
    let params = if matches!(id, "document.export" | "document.exportSelection" | "document.exportForOffice") {
        fileio::with_black_output(&app.session, id, &params).map_err(|e| e.to_string())?
    } else {
        params
    };
    let uid = app.session.active().map(|st| st.uid);
    let reached = before_export(app, uid, path.as_deref());
    // Of the document the bytes are made from: the replace question can answer after that one has closed.
    let source = app.session.active().and_then(|st| fileio::lossy_source(st, &params));
    let at = app.session.journal.len();
    // The step of a selection that is encoded once its file is open: the engine took it back.
    #[cfg_attr(target_arch = "wasm32", expect(unused_mut, reason = "the web encodes before it writes"))]
    let mut taken = None;
    let (mut v, native): (Value, Option<Output>) = match (preview, app.services.stream_shared.clone()) {
        (Some(preview), _) => (app.session.execute_print_preview(&params, preview).map_err(|e| e.to_string())?, None),
        #[cfg(not(target_arch = "wasm32"))]
        (None, Some(stream)) if id == "document.exportSelection" && !is_web(app) && path.is_some() => {
            let (v, selection) = app.session.prepare_native_selection(&params).map_err(|e| e.to_string())?;
            let output = selection.map(|mut selection| {
                taken = selection.step.take();
                Output::Selection(Box::new(selection), stream)
            });
            (v, output)
        }
        #[cfg(not(target_arch = "wasm32"))]
        (None, Some(stream)) if id == "document.exportSelection" && !is_web(app) => {
            let (v, file) = app.session.export_native_selection(&params, tempfile::tempfile).map_err(|e| e.to_string())?;
            (v, file.map(|file| Output::Native(file, stream, None)))
        }
        (None, _) => (app.session.execute(id, &params).map_err(|e| e.to_string())?, None),
    };
    // `file.print` past its `maxPages` composes nothing: its `{pages, format}` is the answer and no
    // file is written.
    if native.is_none() && params.get("maxPages").is_some() && v.get("dataBase64").is_none() {
        return Ok(v);
    }
    // The command was journaled without the file its bytes go to.
    let format = v.get("format").and_then(Value::as_str);
    let source = source.map(|source| source.writing(written_format(id, &v)));
    let mut recorded = match taken {
        Some(params) => taken_step(app, id, params, format),
        None => take_back_step(app, at, id, format),
    };
    if matches!(id, "document.export" | "document.exportSelection")
        && let Some(f) = format.and_then(fileio::format)
        && let Some((_, params, _)) = recorded.as_mut()
    {
        *params = fileio::expand_export_presets(&app.session, id, f, params).map_err(|e| e.to_string())?.into_owned();
    }
    let export_as_scope = app.export_as_scope;
    let written_format = format.unwrap_or(ext).to_string();
    let mut output = match native {
        Some(native) => native,
        None => Output::Bytes(take_output(&mut v)?),
    };
    // A download on the web replaces no file at a given path.
    let guards = path.is_none() || !is_web(app);
    let source = source.filter(|_| guards);
    // A file that is the one the document was read from, when reading it left things out, is
    // refused: writing over it would lose them for good.
    let write = move |app: &mut VectorcraftApp, path: String| {
        forget_stopped_notes(app);
        let guarded = source.clone();
        let write = move |app: &mut VectorcraftApp, path: &str| {
            if let Some(check) = &check {
                check(app)?;
            }
            let step = written_step(app, recorded.as_ref(), path)?;
            let own = for_export(app, uid, path, reached.as_ref())?;
            let (reply, written) = crate::dialogs::export_as::record_write(export_as_scope, || output.write(app, path, guarded.as_ref(), &own))?;
            Ok((step, reply, written))
        };
        write_asking_for_source(app, path, source, write, move |app, path, (step, reply, written)| {
            if let Some(written) = written {
                crate::dialogs::export_as::remember(app, export_as_scope, &written_format, written);
            }
            let r = then(app, path, reply.unwrap_or(v));
            // After the status `then` sets: a recording whose steps no longer fit names its limit there.
            if let Some(step) = step {
                step.journal(app);
            }
            r
        })
    };
    match path {
        Some(p) => write(app, p),
        None => made_file_path(app, ext, write),
    }
}

/// File → Save as PDF: `document.exportPdf` with `params` (the Save PDF dialog's options), written
/// to `path` (else a picked or suggested name) → `{path, bytes, warnings}`. With
/// `viewAfterSaving`, the written file opens in the system viewer (not on the web, which
/// downloads it). Writing over the file the document was opened from, when opening it left things
/// out, asks first, for a given path and for one the save panel picked, and runs
/// `file.export.pdf` again on OK.
pub fn export_pdf(app: &mut VectorcraftApp, mut params: Value) -> Result<Value, String> {
    let retry = app.saves.export_retry.take();
    check_loss_answer(app, &params, "file.export.pdf", true)?;
    let before = retry.unwrap_or_else(|| WriteSnapshot::capture(app));
    if let Some(path) = params.get("path").and_then(Value::as_str)
        && let Some(r) = ask_export_before_losing(app, path, "file.export.pdf", &params, before)
    {
        return Ok(r);
    }
    let view = params.get("viewAfterSaving").and_then(Value::as_bool).unwrap_or(false);
    let given = params.as_object_mut().and_then(|o| o.remove("path")).and_then(|p| p.as_str().map(str::to_string));
    let asked_in = app.session.active().map(|st| (st.uid, st.reverts));
    let reached = before_export(app, asked_in.map(|(uid, _)| uid), given.as_deref());
    let source = app.session.active().and_then(|st| fileio::lossy_source(st, &params)).map(|source| source.writing(Some("pdf")));
    let at = app.session.journal.len();
    // The command gets no path, so it needs no answer about the file, and takes no list of files.
    let mut options = params.clone();
    if let Some(o) = options.as_object_mut() {
        o.remove("acknowledgeLoss");
    }
    let mut v = app.session.execute("document.exportPdf", &options).map_err(|e| e.to_string())?;
    // This command always writes PDF. The picked file's extension does not select a format.
    let mut recorded = take_back_step(app, at, "document.exportPdf", None);
    if let Some((id, params, _)) = recorded.as_mut() {
        *params = fileio::pdf::expand_preset(&app.session, id, params).map_err(|e| e.to_string())?.into_owned();
    }
    if let (Some(made_at), Some((_, _, snapshot))) = (retry, recorded.as_mut()) {
        *snapshot = made_at;
    }
    let made_at = recorded.as_ref().map_or_else(|| WriteSnapshot::capture(app), |(_, _, snapshot)| *snapshot);
    let bytes = take_output(&mut v)?;
    let export_as_scope = app.export_as_scope;
    let finish = move |app: &mut VectorcraftApp, path: String| {
        forget_stopped_notes(app);
        let write = move |app: &mut VectorcraftApp, path: &str| {
            if let Some(drawing) = asked_in {
                file_asks::return_to(app, drawing).map_err(|why| tl!(&why).to_owned())?;
            }
            let step = written_step(app, recorded.as_ref(), path)?;
            let own = for_export(app, asked_in.map(|(uid, _)| uid), path, reached.as_ref())?;
            let (_, written) = crate::dialogs::export_as::record_write(export_as_scope, || {
                let written = own.replacing(path, || write_reporting(app, path, &bytes));
                own.written_after(path, written.is_ok(), || Some(content_digest(&bytes)));
                written
            })?;
            Ok((step, written))
        };
        write_asking_for_source(app, path, source, write, move |app, path, (step, written)| {
            if let Some(written) = written {
                crate::dialogs::export_as::remember(app, export_as_scope, "pdf", written);
            }
            if view {
                view_file(app, &path);
            }
            report_saved(app, &path, &v);
            if let Some(step) = step {
                step.journal(app);
            }
            v["path"] = Value::String(path);
            Ok(v)
        })
    };
    match given {
        Some(p) => finish(app, p),
        None => target_path(app, None, "pdf", move |app, picked| {
            if let Some(r) = crate::dialogs::export_as::scoped(app, export_as_scope, |app| {
                ask_export_before_losing(app, &picked, "file.export.pdf", &params, made_at)
            }) {
                return Ok(r);
            }
            finish(app, picked)
        }),
    }
}

/// File → Show in Folder: the document's file in the system file manager. Refused when automation asked for it.
pub fn reveal(app: &mut VectorcraftApp) -> Result<Value, String> {
    let path = app.session.active().and_then(|d| d.path.clone()).ok_or("the document has never been saved")?;
    reveal_path(app, "file.reveal", &path)?;
    Ok(json!({ "path": path }))
}

/// Whether there is a file manager to show a file in ([`reveal_path`]).
pub(crate) fn can_reveal(app: &VectorcraftApp) -> bool {
    app.services.reveal.is_some()
}

/// Show the file at `path` in the system file manager (desktop) for `id`, a UI command or the name of
/// a button. Refused when automation asked for it.
pub(crate) fn reveal_path(app: &mut VectorcraftApp, id: &str, path: &str) -> Result<(), String> {
    app.refuse_automation(id)?;
    show_in_file_manager(app, path)
}

/// [`reveal_path`] for a caller that already knows that a person asked for it.
fn show_in_file_manager(app: &mut VectorcraftApp, path: &str) -> Result<(), String> {
    app.services.reveal.as_mut().ok_or("no file manager here")?(path)
}

/// Open `path` (a file or a folder) in the system's default app for it (desktop) for `id`, a UI
/// command or the name of a button. Refused when automation asked for it.
pub(crate) fn open_in_app(app: &mut VectorcraftApp, id: &str, path: &str) -> Result<(), String> {
    app.refuse_automation(id)?;
    open_in_app_for_person(app, path)
}

/// [`open_in_app`] for a caller that already knows a person asked for it.
pub(super) fn open_in_app_for_person(app: &mut VectorcraftApp, path: &str) -> Result<(), String> {
    app.services.open_file.as_mut().ok_or("no app to open files here")?(path)
}

/// Edit Original (`id`): open `path` in the system's default app for it, or with Preferences › File
/// Handling › Use System Defaults for Edit Original off, in a native-picked raster editor (#5804),
/// then PhotoCraft where installed (#5236). Other files, or no installed editor, use the system's app.
/// Refused when automation asked for it.
pub(crate) fn open_original(app: &mut VectorcraftApp, id: &str, path: &str) -> Result<(), String> {
    app.refuse_automation(id)?;
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let raster = vectorcraft_engine::cmd::fileio::readable_format(&ext).is_some_and(|f| f.raster);
    if !app.session.prefs.edit_original_system_defaults && raster && crate::original_editor::try_open(app, path)? {
        return Ok(());
    }
    if !app.session.prefs.edit_original_system_defaults
        && raster
        && let Some(open) = app.services.open_in_photocraft.as_mut()
        && open(path)?
    {
        return Ok(());
    }
    open_in_app(app, id, path)
}

/// Whether the export that `params` asks for now shows its first file in the file manager once it is
/// written: with `openLocation`, unless automation asked for it, as [`view_file`] opens no viewer then.
/// An export that ends later may end during a control request, so this is read when it is asked for.
/// A value other than true, false or null is an error.
fn opens_location(app: &VectorcraftApp, params: &Value) -> Result<bool, String> {
    match &params["openLocation"] {
        Value::Bool(open) => Ok(*open && !app.automation_asked()),
        Value::Null => Ok(false),
        _ => Err("`openLocation` is true or false".into()),
    }
}

/// File → Export for Screens with `document.exportForScreens` params: the files go into `folder`;
/// without one the web downloads them (the ZIP, or each file) and the other frontends get them
/// back as base64. With `openLocation`, the file manager shows the first file written, unless
/// automation asked for the export. When an export into a folder or a download has warnings, the status bar shows them as [`report_saved`]
/// shows a save's notes: "Saved <folder, ZIP or first download> with n notes: …", and hovering the
/// message lists up to 30 of them, fewer when the window is small, with how many were left out.
pub fn export_for_screens(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    export_files(app, "document.exportForScreens", params)
}

/// The command that writes 3D assets as mesh files.
const EXPORT_3D: &str = "assets.export3D";

/// Whether an export into a folder is written on the background thread: with Background Export on,
/// on the desktop, while no action records.
pub(crate) fn exports_in_background(app: &VectorcraftApp) -> bool {
    app.session.prefs.background_export && app.ui.recording.is_none() && app.services.write_shared.is_some() && !is_web(app)
}

/// [`export_for_screens`] through command `id` (`document.exportForScreens` or `assets.export`; or
/// `assets.export3D`, whose reply takes the same form).
/// On the desktop with Background Export on and no action recording, an export into a folder (the `folder` param, else the
/// one its `exportPreset` keeps) is checked and prepared from the document as it is now,
/// and the files are encoded and written on the background thread ([`background`]): this returns
/// `{background: true, status}` at once, with the progress dialog's Cancel, and the status bar
/// reports the files once they are written and journals the completed export when its snapshot
/// still matches. The files of an export that runs at once, prepared the same way, are queued behind
/// earlier jobs still in progress, except for a control client, which waits ([`background::queues`]).
/// Before any file is written, it asks whether to replace those that are there, as a save asks
/// ([`ReplaceAsk`]): the reply is `{pending: "replaceFiles"}`, or comes once the export gets its turn.
/// 3D assets are made before that question, since their files' names come from the meshes, and are
/// written together: a Cancel seen by the last check, just before the first file is put in place,
/// leaves none of their files, and a later one stops nothing.
pub(crate) fn export_files(app: &mut VectorcraftApp, id: &str, params: Value) -> Result<Value, String> {
    export_files_remembering(app, id, params, None)
}

/// Export for Screens' export of 3D assets alone into a folder (`params` of `assets.export3D`, with `openLocation`). Once
/// the files are written, after the exports and saves started before it, the document remembers the folder and Open Location.
pub(crate) fn export_screen_meshes(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    let folder = params["folder"].as_str().unwrap_or_default();
    let settings = fileio::ScreenExportSettings::with_folder(&mut app.session, folder, params["openLocation"] == true);
    export_files_remembering(app, EXPORT_3D, params, settings)
}

/// [`export_files`], after which the document remembers `settings` once files prepared for a folder are written, unless
/// the export has settings of its own.
fn export_files_remembering(
    app: &mut VectorcraftApp,
    id: &str,
    mut params: Value,
    settings: Option<fileio::ScreenExportSettings>,
) -> Result<Value, String> {
    forget_stopped_notes(app);
    let asking = ReplaceAsk::for_params(app, "", &params);
    let (again, p) = (id.to_string(), params.clone());
    let open_location = opens_location(app, &params)?;
    let meshes = id == EXPORT_3D;
    // `assets.export3D` takes no `openLocation`.
    if meshes && let Some(o) = params.as_object_mut() {
        o.remove("openLocation");
    }
    let own_file = if meshes { before_mesh_files(app, &params) } else { OwnTarget::default() };
    // The folder written into, and its name when the reply leaves it out.
    let (folder, hidden) = if meshes {
        (params.get("folder").and_then(Value::as_str).unwrap_or_default().to_string(), None)
    } else {
        app.session.screen_export_folder(id, &params).unwrap_or_default()
    };
    // Without a folder the files come back in the reply, which the caller waits for.
    let in_background = exports_in_background(app) && !folder.is_empty();
    if !in_background && (folder.is_empty() || meshes && is_web(app)) {
        let r = if folder.is_empty() && is_web(app) {
            if meshes { app.run_for_download(id, params)? } else { pictures_for_download(app, id, params)? }
        } else {
            run_asking(app, &asking, id, params)?
        };
        let mut replaces = ReplaceAsk::replaces(&r);
        if hidden.is_some() {
            replaces = replaces.into_iter().map(|p| format!("{folder}/{p}")).collect();
        }
        if !replaces.is_empty() {
            return asking.ask(app, &replaces, Box::new(move |app| export_files(app, &again, p)));
        }
        return report_exported(app, r, &folder, hidden.as_deref(), open_location);
    }
    let at = app.session.journal.len();
    let mut export = if meshes {
        app.session.prepare_mesh_export(&params).map(Prepared::Meshes)
    } else {
        asking.checking(app, |app| app.session.prepare_screen_export(id, &params)).map(|export| Prepared::Screens(Box::new(export)))
    }
    .map_err(|e| e.to_string())
    .inspect_err(|e| app.status(e.clone()))?;
    // Take the provisional entry back before other commands can run. Cancellation or a worker
    // collision leaves no export in the journal and cannot remove an unrelated command.
    let recorded = take_back_step(app, at, id, None);
    let step = recorded.map(|(id, params, snapshot)| WrittenStep::new(app, &id, params, snapshot)).transpose()?;
    let settings = export.take_settings().or(settings);
    let label = export_label(&folder);
    let work = ScreenWork { export: Some(export), files: StagedFiles::default(), reply: None, written: 0, whole: meshes, own_file };
    let work = Arc::new(Mutex::new(work));
    let to = ExportTo { folder, hidden, open_location, enabled: in_background };
    if in_background {
        return write_prepared(app, work, to, asking, step, settings);
    }
    let doc = app.session.active().map(|st| st.doc.clone());
    write_in_turn(app, label, move |app| {
        let step = step.map(|step| step.after_waiting(app, doc.as_ref()));
        write_prepared(app, work, to, asking, step, settings)
    })
}

/// Runs the export `id` (`document.exportForScreens` or `assets.export`) for a browser download.
/// When `zip` is omitted or false, a single drawing with its images downloads as one ZIP.
fn pictures_for_download(app: &mut VectorcraftApp, id: &str, params: Value) -> Result<Value, String> {
    let one_file = matches!(params.get("zip"), None | Some(Value::Bool(false))) && names_one_file(app, id, &params);
    let r = app.run_for_download(id, params)?;
    if one_file { zip_with_images(r) } else { Ok(r) }
}

/// Do the rows of the export `id` (`document.exportForScreens` or `assets.export`) with `params` make one file,
/// not counting the images a drawing links to?
fn names_one_file(app: &VectorcraftApp, id: &str, params: &Value) -> bool {
    let names = if id == "assets.export" {
        vectorcraft_engine::cmd::asset_export_file_names(&app.session, params)
    } else {
        fileio::screen_file_names(&app.session, params)
    };
    names.is_ok_and(|names| names.len() == 1)
}

/// The reply `r` of an export that returned a drawing and the images it links to, as the reply of one ZIP named
/// after the drawing: files a browser downloads one by one can get other names. A reply with one file stays as it is.
fn zip_with_images(r: Value) -> Result<Value, String> {
    let returned = r["files"].as_array().map(Vec::as_slice).unwrap_or_default();
    let [first, _, ..] = returned else { return Ok(r) };
    let mut files: Vec<(&str, Vec<u8>)> = Vec::with_capacity(returned.len());
    for file in returned {
        let bytes = file["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode);
        files.push((file["name"].as_str().unwrap_or_default(), bytes.ok_or("the export returned unreadable data")?));
    }
    let zip = fileio::zip::deflate(&files, fileio::zip::FIXED_TIME, cancel::is_cancelled);
    cancel::check().map_err(|e| e.to_string())?;
    let zip = zip?;
    let drawing = fileio::file_name(first["name"].as_str().unwrap_or_default());
    let stem = drawing.rsplit_once('.').map_or(drawing.as_str(), |(stem, _)| stem);
    let names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
    let data = vectorcraft_format::base64_encode(&zip);
    Ok(json!({ "name": format!("{stem}.zip"), "dataBase64": data, "bytes": zip.len(), "files": names, "warnings": r["warnings"] }))
}

/// What the status bar shows for an export into `folder`.
fn export_label(folder: &str) -> String {
    format!("Exporting {}", fileio::file_name(folder))
}

/// Runs `write`, the writing of an export made at once and prepared from the document as it is now, after
/// the exports and saves started before it.
fn write_in_turn(
    app: &mut VectorcraftApp,
    label: String,
    write: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    if background::queues(app, Waits::All) {
        return background::queue(app, Waits::All, background::Kind::Export, label, write);
    }
    write(app)
}

/// An export taken from the session, whose files are not made yet.
enum Prepared {
    Screens(Box<ScreenExport>),
    Meshes(MeshExport),
}

impl Prepared {
    /// The settings to remember once the files are written; an export of 3D assets has none.
    fn take_settings(&mut self) -> Option<fileio::ScreenExportSettings> {
        match self {
            Self::Screens(export) => export.take_settings(),
            Self::Meshes(_) => None,
        }
    }

    /// The files there that `check` asks about, as far as they are known before the files are made:
    /// the names of a 3D asset's files come from its meshes.
    fn replaced(&self, check: Option<&fileio::ReplaceCheck>) -> Vec<String> {
        match self {
            Self::Screens(export) => export.replaced(check),
            Self::Meshes(_) => vec![],
        }
    }

    /// Keep the document fonts alive until the caller releases its staging lock.
    fn document_fonts(&self) -> Option<Arc<DocumentFonts>> {
        match self {
            Self::Screens(export) => export.document_fonts(),
            Self::Meshes(export) => export.document_fonts(),
        }
    }

    /// Makes the files and keeps them in `files` → the export's reply.
    fn stage(self, files: &mut StagedFiles) -> Result<Value, String> {
        let keep = &mut |path: &str, bytes: &[u8]| files.push(path, bytes).map_err(EngineError::Other);
        match self {
            Self::Screens(mut export) => {
                export.keep_for_caller();
                export.write(keep)
            }
            Self::Meshes(export) => export.write(keep),
        }
        .map_err(|e| e.to_string())
    }
}

/// Refuses the files at `paths`, which are written together, when one of them is read-only
/// ([`fileio::refuse_read_only`]): before the first of them is written, and before the question that asks to
/// replace those that are there.
fn refuse_read_only_among<'a>(paths: impl IntoIterator<Item = &'a String>) -> Result<(), String> {
    paths.into_iter().try_for_each(|path| fileio::refuse_read_only(path)).map_err(|e| e.to_string())
}

/// Makes the folder that staged mesh files go into.
fn create_export_folder(folder: &str) -> Result<(), String> {
    vectorcraft_engine::file_access::check_write(folder)?;
    std::fs::create_dir_all(folder).map_err(|e| export_write_error(folder, e.to_string()))
}

/// The active document's own file, before an export of 3D assets with `params` is prepared, which writes into
/// its `folder`.
fn before_mesh_files(app: &mut VectorcraftApp, params: &Value) -> OwnTarget {
    let folder = params["folder"].as_str().filter(|folder| !folder.is_empty());
    folder.map(|folder| before_files(app, &[format!("{folder}/")])).unwrap_or_default()
}

/// Refuses the files at `paths` when one of them is a version of the document's file `own_file` that another
/// program wrote and nobody agreed to replace.
fn check_own_files<'a>(own_file: &OwnTarget, paths: impl IntoIterator<Item = &'a String>) -> Result<(), String> {
    paths.into_iter().try_for_each(|path| own_file.check(path)).map_err(|e| e.to_string())
}

/// Puts `bytes` at `path`: as a new file through `create` where `rules` want one, else with `write` over the file
/// there → false when `rules` ask about that file first, or when `create` finds one. A file that is replaced, or that
/// `create` finds, is compared with the document's file `own_file`, and a version of another program is refused.
fn put_file(
    rules: &ReplaceRules,
    own_file: &OwnTarget,
    create: Option<&crate::services::WriteNewFn>,
    path: &str,
    bytes: &[u8],
    write: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if rules.creates(path) {
        // Hosts without exclusive creation cannot safely commit an unapproved file.
        let create = create.ok_or("the export writer cannot create files without replacing them")?;
        let created = create(path, bytes).map_err(|e| export_write_error(path, e))?;
        if created {
            own_file.written_after(path, true, || Some(content_digest(bytes)));
        } else {
            own_file.check(path).map_err(|e| e.to_string())?;
        }
        return Ok(created);
    }
    if rules.asks(path) {
        return Ok(false);
    }
    own_file.check(path).map_err(|e| e.to_string())?;
    let written = own_file.replacing(path, write);
    own_file.written_after(path, written.is_ok(), || Some(content_digest(bytes)));
    written.map(|()| true)
}

/// Runs `commit`, the write of one staged file, unless the export has been canceled. The file
/// writers stop at a cancel themselves until the file is put in place. For a file written `together`
/// with others, once the first of them is there (`begun`), a cancel does not stop it.
fn commit_file<R>(together: bool, begun: bool, commit: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    if together && begun {
        return cancel::scope(&cancel::CancelToken::new(), None, commit);
    }
    cancel::check().map_err(|e| e.to_string())?;
    commit()
}

/// Where a prepared export goes.
struct ExportTo {
    folder: String,
    /// The folder's name when the reply leaves it out.
    hidden: Option<String>,
    open_location: bool,
    enabled: bool,
}

/// Desktop batches keep encoded bytes in one private temporary file. Only the output currently
/// being committed is read back into memory, or copied in parts ([`Self::stream_over`]); dropping the
/// batch closes and removes the spool.
/// Browser downloads retain their bytes in memory.
#[derive(Default)]
struct StagedFiles {
    #[cfg(not(target_arch = "wasm32"))]
    spool: Option<std::fs::File>,
    #[cfg(target_arch = "wasm32")]
    downloads: Vec<Vec<u8>>,
    entries: Vec<(String, u64, usize)>,
}

impl StagedFiles {
    fn push(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        self.push_with(path, |w| w.write_all(bytes).map_err(|e| export_write_error(path, e.to_string())))
    }

    /// Stages for `path` what `encode` writes → what `encode` gives. Nothing is staged when it fails.
    fn push_with<T>(&mut self, path: &str, encode: impl FnOnce(&mut dyn std::io::Write) -> Result<T, String>) -> Result<T, String> {
        #[cfg(target_arch = "wasm32")]
        {
            let mut bytes = Vec::new();
            let made = encode(&mut bytes)?;
            self.entries.push((path.to_string(), 0, bytes.len()));
            self.downloads.push(bytes);
            Ok(made)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::{Seek, SeekFrom};
            if self.spool.is_none() {
                self.spool = Some(tempfile::tempfile().map_err(|e| e.to_string())?);
            }
            let file = self.spool.as_mut().ok_or("no export staging file")?;
            let offset = file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
            let made = encode(file)?;
            let end = file.stream_position().map_err(|e| export_write_error(path, e.to_string()))?;
            let len = usize::try_from(end.saturating_sub(offset)).map_err(|e| export_write_error(path, e.to_string()))?;
            self.entries.push((path.to_string(), offset, len));
            Ok(made)
        }
    }

    /// Copies the staged file number `index` into `w` a part at a time.
    fn copy_to(&self, index: usize, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        #[cfg(target_arch = "wasm32")]
        {
            w.write_all(&self.downloads[index])
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::{Read, Seek, SeekFrom};
            let (_, offset, len) = &self.entries[index];
            let mut file = self.spool.as_ref().ok_or_else(|| std::io::Error::other("no export staging file"))?;
            file.seek(SeekFrom::Start(*offset))?;
            let len = *len as u64;
            // A staged file that ends early must not be put in place cut short.
            if std::io::copy(&mut file.take(len), w)? == len { Ok(()) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) }
        }
    }

    /// Copies the staged file number `index` over the one at its path through `stream` → false, with
    /// the file there kept, when `rules` ask about it as the writing starts or once it is copied. `own_file` is
    /// compared then too, and right before the file is replaced.
    fn stream_over(
        &self,
        index: usize,
        stream: &SharedStreamFn,
        rules: &ReplaceRules,
        format: Option<&str>,
        own_file: &OwnTarget,
    ) -> Result<bool, String> {
        let path = &self.entries[index].0;
        if rules.asks(path) {
            return Ok(false);
        }
        own_file.check(path).map_err(|e| e.to_string())?;
        let asks = std::cell::Cell::new(false);
        let check = || {
            rules.check_drawing(path, format).map_err(std::io::Error::other)?;
            if !asks.get() {
                asks.set(rules.asks(path));
            }
            if asks.get() { Err(std::io::Error::other("the file has to be asked about first")) } else { Ok(()) }
        };
        let mut fill = |w: &mut dyn std::io::Write| {
            check()?;
            self.copy_to(index, w)?;
            w.flush()?;
            check()
        };
        let mut hash = None;
        let written = own_file.replacing(path, || {
            let mut checked = own_file.checking_fill(path, &mut fill);
            if own_file.is_at(path) { stream(path, &mut digesting_fill(&mut checked, &mut hash)) } else { stream(path, &mut checked) }
        });
        if asks.get() {
            return Ok(false);
        }
        own_file.written_after(path, written.is_ok(), || hash.map(|hash| hash.finalize().into()));
        written.map_err(|e| export_write_error(path, e))?;
        fileio::settle_new(path);
        Ok(true)
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>, String> {
        #[cfg(target_arch = "wasm32")]
        {
            Ok(self.downloads[index].clone())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::{Read, Seek, SeekFrom};
            let (path, offset, len) = &self.entries[index];
            let file = self.spool.as_mut().ok_or("no export staging file")?;
            file.seek(SeekFrom::Start(*offset)).map_err(|e| e.to_string())?;
            let mut bytes = vec![0; *len];
            file.read_exact(&mut bytes).map_err(|e| export_write_error(path, e.to_string()))?;
            Ok(bytes)
        }
    }
}

/// Encoded output retained through a late collision so approval writes the original snapshot.
struct ScreenWork {
    export: Option<Prepared>,
    files: StagedFiles,
    reply: Option<Value>,
    written: usize,
    /// The files belong together (a mesh and its materials and pictures): Cancel stops before the
    /// first one is written, never between them.
    whole: bool,
    /// The document's own file before 3D assets are made ([`before_mesh_files`]). Pictures are not compared.
    own_file: OwnTarget,
}

/// Encode and write the prepared export, using the background thread when enabled.
/// Existing destinations are checked before writing; a late collision resumes only unwritten files.
fn write_prepared(
    app: &mut VectorcraftApp,
    export: Arc<Mutex<ScreenWork>>,
    to: ExportTo,
    asking: ReplaceAsk,
    step: Option<WrittenStep>,
    settings: Option<fileio::ScreenExportSettings>,
) -> Result<Value, String> {
    let enabled = to.enabled;
    let label = format!("Exporting {}", fileio::file_name(&to.folder));
    let started = format!("{label}…");
    // The progress dialog counts the files, and its Cancel stops the export before the next one.
    let progress = Progress::of_files();
    let (reporting, asked) = (progress.clone(), progress.clone());
    let (prepared, rules) = (export.clone(), asking.rules());
    let (new_file, engine_writer) = export_writers(app, true);
    let replaces =
        export.lock().unwrap_or_else(PoisonError::into_inner).export.as_ref().map(|export| export.replaced(asking.check())).unwrap_or_default();
    if !replaces.is_empty() {
        return asking.ask(
            app,
            &replaces,
            Box::new(move |app| {
                let asking = ReplaceAsk::new(app, "");
                write_prepared(app, export, to, asking, step, settings)
            }),
        );
    }
    let folder = to.folder.clone();
    let hidden_error = to.hidden.as_ref().map(|_| to.folder.clone());
    let work = move |write: Writer| {
        progress::scope(&reporting, || {
            // Drop the font holder after releasing the staging lock.
            let _document_fonts;
            let mut prepared = prepared.lock().unwrap_or_else(PoisonError::into_inner);
            let replaced = prepared.export.as_ref().map(|export| export.replaced(rules.check())).unwrap_or_default();
            if !replaced.is_empty() {
                return Ok(json!({ "replaces": replaced }));
            }
            if let Some(export) = prepared.export.take() {
                _document_fonts = export.document_fonts();
                prepared.reply = Some(export.stage(&mut prepared.files)?);
            }
            // Encoding can create parents or outlive a change to directory aliases.
            let paths: Vec<String> = prepared.files.entries.iter().map(|(path, _, _)| path.clone()).collect();
            validate_destinations(&paths, tl!("Export outputs would write the same file: {path}. Choose a different destination."))?;
            refuse_read_only_among(&paths[prepared.written..])?;
            check_own_files(&prepared.own_file, &paths[prepared.written..])?;
            // Check all encoded outputs before committing the first one.
            let replaced = fileio::replaced(rules.check(), prepared.files.entries[prepared.written..].iter().map(|(p, _, _)| p.as_str()));
            if !replaced.is_empty() {
                return Ok(json!({ "replaces": replaced }));
            }
            if prepared.whole && prepared.written == 0 {
                cancel::check().map_err(|e| e.to_string())?;
                create_export_folder(&folder)?;
            }
            prepared.files.entries[prepared.written..].iter().try_for_each(|(path, _, _)| rules.check_drawing(path, None))?;
            while prepared.written < prepared.files.entries.len() {
                let index = prepared.written;
                let bytes = prepared.files.read(index)?;
                let path = &prepared.files.entries[index].0;
                vectorcraft_engine::file_access::check_write(path)?;
                rules.check_drawing(path, None)?;
                let replace = || {
                    if engine_writer {
                        fileio::write_file_with(path, &mut |file| std::io::Write::write_all(file, &bytes)).map_err(|error| error.to_string())
                    } else {
                        write(path, &bytes).map_err(|e| export_write_error(path, e))
                    }
                };
                let own_file = prepared.own_file.for_file(path);
                let commit = || put_file(&rules, &own_file, new_file.as_ref(), path, &bytes, replace);
                if !commit_file(prepared.whole, index > 0, commit)? {
                    return Ok(json!({ "replaces": [path] }));
                }
                prepared.written += 1;
            }
            prepared.reply.take().ok_or_else(|| "nothing to export".to_string())
        })
        .map_err(|e| match hidden_error {
            Some(folder) => fileio::name_export_error(vectorcraft_engine::EngineError::Other(e), &folder).to_string(),
            None => e,
        })
    };
    // The status bar's count before the export's own "Exporting…" line.
    let sets = app.ui.status_sets;
    background::run_with_progress(app, enabled, label, None, Some(progress), work, move |app, r| {
        let replaces = r.as_ref().map(ReplaceAsk::replaces).unwrap_or_default();
        // Files written before the Cancel arrived stay in the folder. An export whose files belong
        // together goes on once it has written one, so it still asks and reports what failed.
        let goes_on = {
            let work = export.lock().unwrap_or_else(PoisonError::into_inner);
            work.whole && work.written > 0
        };
        if (r.is_err() || !replaces.is_empty()) && asked.cancelled() && !goes_on {
            show_cancelled(app, sets, &started, vec![]);
            return Ok(json!({ "cancelled": true }));
        }
        if !replaces.is_empty() {
            // It does not go on until the question is answered.
            if app.ui.status == started {
                app.status("");
            }
            let written = export.lock().unwrap_or_else(PoisonError::into_inner).written;
            let agreed = replaces.clone();
            let again = move |app: &mut VectorcraftApp| {
                export.lock().unwrap_or_else(PoisonError::into_inner).own_file.approve_all(&agreed);
                let asking = ReplaceAsk::new(app, "");
                write_prepared(app, export, to, asking, step, settings)
            };
            return asking.ask_noting(app, &replaces, committed_note(written), Box::new(again));
        }
        let r = r.inspect_err(|e| report_write_error(app, true, &to.folder, e))?;
        if let Some(settings) = settings {
            settings.remember(&mut app.session);
        }
        let r = report_exported(app, r, &to.folder, to.hidden.as_deref(), to.open_location)?;
        if let Some(step) = step {
            step.journal(app);
        }
        Ok(r)
    })
}

/// Runs the engine's export command `id`; its reply names the files it would replace when
/// `asking` asks about any ([`ReplaceAsk::replaces`]). It wrote nothing then, and its journal
/// entry is taken back: the export is journaled when it runs again.
pub(crate) fn run_asking(app: &mut VectorcraftApp, asking: &ReplaceAsk, id: &str, params: Value) -> Result<Value, String> {
    let at = app.session.journal.len();
    let r = asking.checking(app, |app| app.run(id, params))?;
    if !ReplaceAsk::replaces(&r).is_empty() {
        app.session.take_back_journaled(at, id);
    }
    Ok(r)
}

/// Report the files `r` (the reply of `document.exportForScreens`) in the status bar: the count
/// written into `folder` (named `hidden` when the reply leaves it out), else the ZIP or the files
/// downloaded (the web); with `open_location`, the file manager shows the first file written, or
/// the folder for a ZIP whose path the reply leaves out.
fn report_exported(app: &mut VectorcraftApp, r: Value, folder: &str, hidden: Option<&str>, open_location: bool) -> Result<Value, String> {
    let count = r["files"].as_array().map_or(0, Vec::len);
    let warned = r["warnings"].as_array().is_some_and(|w| !w.is_empty());
    // Files that came back as bytes: (name, base64).
    let returned: Vec<(&str, &str)> = match r["dataBase64"].as_str() {
        Some(zip) => vec![(r["name"].as_str().unwrap_or("Export.zip"), zip)],
        None => {
            r["files"].as_array().into_iter().flatten().filter_map(|f| Some((f.get("name")?.as_str()?, f.get("dataBase64")?.as_str()?))).collect()
        }
    };
    if returned.is_empty() {
        let shown = hidden.unwrap_or(folder);
        let first = match r["path"].as_str().or_else(|| r["files"][0].as_str()) {
            // The reply names the files relative to a folder it leaves out, and a ZIP's files inside it.
            Some(_) if hidden.is_some() && r.get("bytes").is_some() => Some(folder.to_string()),
            Some(name) if hidden.is_some() => Some(format!("{folder}/{name}")),
            first => first.map(str::to_string),
        };
        let mut status = crate::i18n::msg_n(count as u64, "Exported {n} file to {folder}", "Exported {n} files to {folder}", &[("folder", shown)]);
        if warned {
            status = saved_status(r["path"].as_str().unwrap_or(shown), &r);
        }
        let notes = notes_of(&r);
        if open_location
            && let Some(first) = first
            && let Err(e) = show_in_file_manager(app, &first)
        {
            let error = if hidden.is_some() { e.replace(folder, shown) } else { e };
            show_with_notes(app, format!("{status} ({error})"), notes);
            app.ui.status_reveal_error = Some((status, error));
        } else {
            show_with_notes(app, status, notes);
        }
    } else if let Some(download) = app.services.download.as_mut() {
        // A browser download has no folders: a file from a sub-folder (`2x/Logo@2x.png`) is named alone.
        let returned: Vec<(&str, &str)> = returned.iter().map(|(name, data)| (name.rsplit('/').next().unwrap_or(name), *data)).collect();
        for (name, data) in &returned {
            let bytes = vectorcraft_format::base64_decode(data).ok_or("the export returned unreadable data")?;
            download(name, &bytes)?;
        }
        let what = match returned.as_slice() {
            [(name, _)] => (*name).to_string(),
            files => format!("{} files", files.len()),
        };
        match returned.first().filter(|_| warned) {
            Some((name, _)) => report_saved(app, name, &r),
            None => app.status(format!("Downloaded {what}")),
        }
    }
    Ok(r)
}

/// Puts `notes` before the warnings of the reply `r`.
fn prepend_notes(r: &mut Value, mut notes: Vec<String>) {
    if !notes.is_empty() {
        notes.extend(notes_of(r));
        r["warnings"] = json!(notes);
    }
}

/// Shows `status`, that the rest of an export failed or was cancelled, in the status bar. The
/// warnings `notes` of the meshes written before that are listed after it in the bar's hover.
pub(crate) fn stop_after_meshes(app: &mut VectorcraftApp, status: String, mut notes: Vec<String>) {
    if notes.is_empty() {
        return app.status(status);
    }
    notes.insert(0, status.clone());
    show_with_notes(app, status, notes);
}

/// Shows that an export was cancelled, as [`stop_after_meshes`] does with `notes`, while the bar has
/// the Cancel's own line, the line of another export it reached, or this export's `started` line, set
/// after the count was `sets`. A line set since by something else stays, with its notes.
fn show_cancelled(app: &mut VectorcraftApp, sets: u64, started: &str, notes: Vec<String>) {
    if app.background.export_cancel_line == Some(app.ui.status_sets) || background::status_unchanged(app, sets, started) {
        stop_after_meshes(app, EXPORT_CANCELLED.into(), notes);
    }
}

/// Drops the hover notes that [`stop_after_meshes`] kept for an earlier export: the status bar would
/// show them again with a later message of the same text.
fn forget_stopped_notes(app: &mut VectorcraftApp) {
    if app.ui.script_print_failure_notes.is_empty() {
        app.ui.status_notes.take_if(|(status, notes)| notes.first() == Some(status));
    }
}

/// A prepared joint export; its meshes are made and its pictures encoded on the export lane, in
/// that order, before either half writes.
pub(crate) struct JointAssets {
    files: StagedFiles,
    /// The mesh export, until its files are made.
    mesh_export: Option<MeshExport>,
    /// The picture export, until its files are encoded.
    export: Option<ScreenExport>,
    /// What the document remembers once the files are written; only `document.exportForScreens` has any.
    settings: Option<fileio::ScreenExportSettings>,
    meshes: Value,
    command: &'static str,
    pictures: Value,
    /// Whether the file manager shows the first file once they are written ([`opens_location`]).
    open_location: bool,
    /// How many of the files are the mesh export's, once they are made. They come first.
    mesh_files: usize,
    /// The warnings of the mesh export, reported before those of the pictures, and also when the
    /// export stops after writing the mesh files.
    mesh_notes: Vec<String>,
    reply: Value,
    folder: String,
    written: usize,
    snapshot: WriteSnapshot,
    /// The document as it was when the export was asked for.
    doc: Arc<vectorcraft_doc::Document>,
    /// The assets removed while it waited for its turn in the queue, which are written too.
    removed: Vec<u64>,
    /// The document's own file before the meshes are made ([`before_mesh_files`]). The pictures are not compared.
    own_file: OwnTarget,
}

impl JointAssets {
    /// The mesh export's warnings once all its files, which are written first, are there: a warning
    /// does not name its asset, so before that it may be about one that is not written.
    fn written_mesh_notes(&self) -> Vec<String> {
        if self.written >= self.mesh_files { self.mesh_notes.clone() } else { vec![] }
    }

    /// Whether some files of the meshes are written and the rest are not. They are written
    /// together: a cancel does not stop the export here.
    fn between_meshes(&self) -> bool {
        self.written > 0 && self.written < self.mesh_files
    }

    /// An error once the export is canceled, unless it is [`Self::between_meshes`].
    fn check_cancel(&self) -> Result<(), String> {
        if self.between_meshes() { Ok(()) } else { cancel::check().map_err(|e| e.to_string()) }
    }

    /// Refuse two outputs at one path, and a read-only file at a path still to write: the files made so far, and
    /// the pictures still to encode. Refuse a mesh file still to write at a version of the document's file that
    /// another program wrote ([`check_own_files`]).
    fn validate_destinations(&self) -> Result<(), String> {
        let all = Some(Arc::new(|_: &str| true) as fileio::ReplaceCheck);
        let mut paths: Vec<String> = self.files.entries.iter().map(|(p, _, _)| p.clone()).collect();
        if let Some(export) = &self.export {
            paths.extend(export.replaced(all.as_ref()));
        }
        validate_destinations(&paths, tl!("Asset exports would write the same file: {path}. Rename an asset or use subfolders."))?;
        refuse_read_only_among(&paths[self.written..])?;
        check_own_files(&self.own_file, paths.iter().take(self.mesh_files).skip(self.written))
    }

    /// Make, encode and write the files, on the background thread when exports run there. Before the
    /// pictures are encoded, it asks about the files that were there when the export started, or
    /// when a question about them was answered, and about the mesh files. After that it asks about
    /// any file that has appeared since. The mesh files are written together: a cancel leaves none
    /// of them, or all. An export that runs at once is queued behind earlier jobs still in progress,
    /// also after a question; a control client waits ([`background::queues`]).
    pub(crate) fn write(mut self, app: &mut VectorcraftApp, asking: ReplaceAsk) -> Result<(), String> {
        let enabled = exports_in_background(app);
        // Before picture encoding, removed assets still invalidate the joint request, but not one
        // made in the background, where edits go on. An encoded batch owns its remaining output
        // even if an asset is later removed.
        if self.export.is_some() && !enabled {
            app.session.active().ok_or("no document")?;
            if let Some(id) = self.missing(app).into_iter().find(|id| !self.removed.contains(id)) {
                return Err(crate::i18n::fmt(tl!("no such asset {id}"), &[("id", &id.to_string())]));
            }
        }
        // The files of the exports and saves started before are there by then.
        if !enabled && !app.background.idle() {
            if background::queues(app, Waits::All) {
                let label = export_label(&self.folder);
                let start = move |app: &mut VectorcraftApp| self.after_waiting(app).write(app, asking).map(|()| Value::Null);
                return background::queue(app, Waits::All, background::Kind::Export, label, start).map(drop);
            }
            // A save that this waited for journals its step first.
            self.snapshot = self.snapshot.after_waiting(app, Some(&self.doc));
        }
        let steps = WrittenStep::together(app, [(EXPORT_3D, self.meshes.clone()), (self.command, self.pictures.clone())], self.snapshot)?;
        let progress = Progress::of_files();
        let reporting = progress.clone();
        let asked = progress.clone();
        let rules = asking.rules();
        // The pictures' names are known before they are encoded.
        let asks_first = rules.allows_any() || self.export.as_ref().is_some_and(|export| !export.replaced(rules.check()).is_empty());
        let new_file = app.services.write_new.clone();
        let label = format!("Exporting {}", fileio::file_name(&self.folder));
        // The status bar's count before the export's own "Exporting…" line.
        let (failing, sets) = (label.clone(), app.ui.status_sets);
        let state = Arc::new(Mutex::new(Some(self)));
        let prepared = state.clone();
        background::run_with_progress(
            app,
            enabled,
            label,
            None,
            Some(progress),
            move |_write| {
                progress::scope(&reporting, || {
                    // Drop the font holders after releasing the staging lock.
                    let _mesh_fonts;
                    let _document_fonts;
                    let mut state = prepared.lock().unwrap_or_else(PoisonError::into_inner);
                    let batch = state.as_mut().ok_or("nothing to export")?;
                    batch.check_cancel()?;
                    if let Some(export) = batch.mesh_export.take() {
                        _mesh_fonts = export.document_fonts();
                        batch.mesh_notes = notes_of(&Prepared::Meshes(export).stage(&mut batch.files)?);
                        batch.mesh_files = batch.files.entries.len();
                    }
                    if let Some(export) = &batch.export {
                        batch.validate_destinations()?;
                        // The initial question comes before encoding, and so does the one after it.
                        // Keep the unencoded request subject to asset validation until it can proceed.
                        let mut replaced = fileio::replaced(rules.check(), batch.files.entries.iter().map(|(path, _, _)| path.as_str()));
                        if asks_first || !replaced.is_empty() {
                            replaced.extend(export.replaced(rules.check()));
                        }
                        if !replaced.is_empty() {
                            return Ok(json!({ "replaces": replaced }));
                        }
                    }
                    // Encoding makes the folder.
                    batch.check_cancel()?;
                    if let Some(export) = batch.export.take() {
                        _document_fonts = export.document_fonts();
                        batch.reply = Prepared::Screens(Box::new(export)).stage(&mut batch.files)?;
                        prepend_notes(&mut batch.reply, batch.mesh_notes.clone());
                    }
                    // Encoding and a pending question can outlive directory identities.
                    batch.validate_destinations()?;
                    let replaced = fileio::replaced(rules.check(), batch.files.entries[batch.written..].iter().map(|(p, _, _)| p.as_str()));
                    if !replaced.is_empty() {
                        return Ok(json!({"replaces": replaced}));
                    }
                    batch.files.entries[batch.written..].iter().try_for_each(|(path, _, _)| rules.check_drawing(path, None))?;
                    while batch.written < batch.files.entries.len() {
                        let bytes = batch.files.read(batch.written)?;
                        let path = &batch.files.entries[batch.written].0;
                        vectorcraft_engine::file_access::check_write(path)?;
                        rules.check_drawing(path, None)?;
                        let mesh = batch.written < batch.mesh_files;
                        let own_file = if mesh { batch.own_file.for_file(path) } else { OwnTarget::default() };
                        let replace = || fileio::write_file_with(path, &mut |f| std::io::Write::write_all(f, &bytes)).map_err(|e| e.to_string());
                        let commit = || put_file(&rules, &own_file, new_file.as_ref(), path, &bytes, replace);
                        if !commit_file(mesh, batch.written > 0, commit)? {
                            return Ok(json!({"replaces": [path]}));
                        }
                        batch.written += 1;
                    }
                    Ok(batch.reply.clone())
                })
            },
            move |app, result| {
                let mut batch = state.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or("nothing to export")?;
                let replaces = result.as_ref().map(ReplaceAsk::replaces).unwrap_or_default();
                if (result.is_err() || !replaces.is_empty()) && asked.cancelled() && !batch.between_meshes() {
                    show_cancelled(app, sets, &format!("{failing}…"), batch.written_mesh_notes());
                    return Ok(json!({"cancelled": true}));
                }
                // A line set since by something else stays.
                let shown = background::status_unchanged(app, sets, &format!("{failing}…"));
                let at_once = app.ui.status_sets == sets;
                let notes = batch.written_mesh_notes();
                let failed = move |app: &mut VectorcraftApp, e: &str, notes: Vec<String>| {
                    // The text that the background worker, or the caller of an export made at once, reports.
                    if shown && !notes.is_empty() {
                        stop_after_meshes(app, if at_once { e.to_string() } else { format!("{failing} failed: {e}") }, notes);
                    }
                };
                let mut reply = match result {
                    Ok(reply) => reply,
                    Err(e) => {
                        // The status bar may show something else by now.
                        report_write_error(app, true, &batch.folder, &e);
                        failed(app, &e, notes);
                        return Err(e);
                    }
                };
                if !replaces.is_empty() {
                    let folder = batch.folder.clone();
                    if let Err(e) = batch.ask(app, asking, replaces) {
                        failed(app, &e, notes);
                        return Err(e);
                    }
                    // Cancel leaves the mesh files there, so their warnings are shown with the question.
                    if shown && !notes.is_empty() {
                        report_saved(app, &folder, &json!({ "warnings": notes }));
                    } else if shown && !at_once {
                        // It does not go on until the question is answered.
                        app.status("");
                    }
                    return Ok(Value::Null);
                }
                if let Some(settings) = batch.settings.take() {
                    settings.remember(&mut app.session);
                }
                // The report counts the mesh files too.
                let meshes: Vec<Value> = batch.files.entries.iter().take(batch.mesh_files).map(|(path, _, _)| json!(path)).collect();
                match reply["files"].as_array_mut() {
                    Some(files) => files.extend(meshes),
                    None => reply["files"] = json!(meshes),
                }
                let reply = report_exported(app, reply, &batch.folder, None, batch.open_location)?;
                // Recording warnings must remain visible after reporting the successful write.
                WrittenStep::journal_together(app, steps);
                Ok(reply)
            },
        )?;
        Ok(())
    }

    /// The assets the request names that the document in front no longer has.
    fn missing(&self, app: &VectorcraftApp) -> Vec<u64> {
        let gone = |id: &u64| app.session.active().is_none_or(|state| state.doc.asset(*id).is_none());
        let named = [&self.meshes, &self.pictures].into_iter().flat_map(|request| request["assets"].as_array().into_iter().flatten());
        named.filter_map(Value::as_u64).filter(gone).collect()
    }

    /// Its turn in the queue came ([`background::queue`]): what was removed while it waited is still
    /// written, and it is journaled after the saves it waited for, unless the document was edited.
    fn after_waiting(mut self, app: &VectorcraftApp) -> Self {
        self.removed = self.missing(app);
        self.snapshot = self.snapshot.after_waiting(app, Some(&self.doc));
        self
    }

    fn ask(mut self, app: &mut VectorcraftApp, asking: ReplaceAsk, files: Vec<String>) -> Result<(), String> {
        let note = committed_note(self.written);
        let agreed = files.clone();
        asking.ask_noting(
            app,
            &files,
            note,
            Box::new(move |app| {
                self.own_file.approve_all(&agreed);
                let asking = ReplaceAsk::new(app, "");
                self.write(app, asking).map(|()| Value::Null)
            }),
        )?;
        Ok(())
    }
}

/// Downloads 3D assets (`meshes`, the params of `assets.export3D`) and pictures on the web: both are made before
/// either downloads, so a failed half leaves nothing downloaded, and one report covers the files and warnings of both.
/// When the pictures' download fails after that of the mesh files, the mesh files' warnings are listed after the failure.
pub(crate) fn download_joint_assets(app: &mut VectorcraftApp, meshes: Value, (command, pictures): PictureExport) -> Result<(), String> {
    forget_stopped_notes(app);
    let meshes = app.run_for_download(EXPORT_3D, meshes)?;
    let mut pictures = pictures_for_download(app, command, pictures)?;
    // The name of a reply's ZIP, or of its first file.
    let first = |r: &Value| r["name"].as_str().or_else(|| r["files"][0]["name"].as_str()).unwrap_or("Export.zip").to_string();
    // A prefix can give the pictures' ZIP the name of the mesh files' ZIP.
    let zip = |r: &Value| r["dataBase64"].is_string();
    if zip(&meshes) && zip(&pictures) && first(&meshes).eq_ignore_ascii_case(&first(&pictures)) {
        pictures["name"] = json!(format!("Pictures-{}", first(&pictures)));
    }
    let downloads = |r: &Value| if zip(r) { 1 } else { r["files"].as_array().map_or(0, Vec::len) };
    let (name, count, mut notes) = (first(&meshes), downloads(&meshes) + downloads(&pictures), notes_of(&meshes));
    report_exported(app, meshes, "", None, false)?;
    let pictures = match report_exported(app, pictures, "", None, false) {
        Ok(pictures) => pictures,
        Err(e) => {
            stop_after_meshes(app, e.clone(), notes);
            return Err(e);
        }
    };
    notes.extend(notes_of(&pictures));
    if notes.is_empty() {
        app.status(format!("Downloaded {count} files"));
    } else {
        report_saved(app, &name, &json!({ "warnings": notes }));
    }
    Ok(())
}

/// Take both halves of a joint export from the document as it is now; the export lane makes the
/// meshes and encodes the pictures.
pub(crate) fn stage_joint_assets(app: &mut VectorcraftApp, mut meshes: Value, (command, pictures): PictureExport) -> Result<JointAssets, String> {
    forget_stopped_notes(app);
    opens_location(app, &meshes)?;
    if let Some(o) = meshes.as_object_mut() {
        o.remove("openLocation");
    }
    let folder = meshes["folder"].as_str().ok_or("no export folder")?.to_string();
    let open_location = opens_location(app, &pictures)?;
    let own_file = before_mesh_files(app, &meshes);
    let at = app.session.journal.len();
    let mesh_export = app.session.prepare_mesh_export(&meshes);
    app.session.take_back_journaled(at, EXPORT_3D);
    let mesh_export = mesh_export.map_err(|e| e.to_string())?;
    let mut params = pictures.clone();
    // Export for Screens remembers Open Location with its other settings.
    if command != "document.exportForScreens"
        && let Some(o) = params.as_object_mut()
    {
        o.remove("openLocation");
    }
    let at = app.session.journal.len();
    let export = app.session.prepare_screen_export(command, &params);
    app.session.take_back_journaled(at, command);
    let mut export = export.map_err(|e| e.to_string())?;
    let settings = export.take_settings();
    let doc = app.session.active().ok_or("no document")?.doc.clone();
    Ok(JointAssets {
        mesh_files: 0,
        files: StagedFiles::default(),
        mesh_export: Some(mesh_export),
        export: Some(export),
        settings,
        meshes,
        command,
        open_location,
        pictures,
        mesh_notes: vec![],
        reply: Value::Null,
        folder,
        written: 0,
        snapshot: WriteSnapshot::capture(app),
        doc,
        removed: Vec::new(),
        own_file,
    })
}

/// Prepared bytes and a cursor shared by synchronous exports and background package work.
#[derive(Default)]
pub(crate) struct OutputBatch {
    files: StagedFiles,
    /// The written format of each staged file. None uses the file's name.
    formats: Vec<Option<&'static str>>,
    reply: Value,
    written: usize,
    engine_fallback: bool,
    /// The document's own file before the files were encoded ([`Self::before_encoding`]).
    own_file: OwnTarget,
    /// The document's own file as each of `files` is compared with it, in their order. Empty for a batch that
    /// compares nothing.
    own_files: Vec<OwnTarget>,
    /// The host's streaming writer, for files that are replaced without being read back whole.
    stream: Option<SharedStreamFn>,
}

impl OutputBatch {
    /// Engine-backed commands keep working before a host supplies file-service callbacks.
    pub(crate) fn engine_files() -> Self {
        Self { engine_fallback: true, ..Self::default() }
    }

    /// [`Self::engine_files`] for an export of the active document that is encoded next and writes into the
    /// folders of `paths`: automation's does not replace a version of the document's file that another program
    /// wrote. [`Self::check_own_file`] takes the files once their names are known.
    pub(crate) fn before_encoding(app: &mut VectorcraftApp, paths: &[String]) -> Self {
        Self { own_file: before_files(app, paths), ..Self::engine_files() }
    }

    /// A batch whose files replace the ones at their paths through `stream`.
    pub(crate) fn streaming(stream: SharedStreamFn) -> Self {
        Self { stream: Some(stream), ..Self::default() }
    }

    /// Stages for `path` what `encode` writes ([`StagedFiles::push_with`]).
    pub(crate) fn push_with<T>(&mut self, path: &str, encode: impl FnOnce(&mut dyn std::io::Write) -> Result<T, String>) -> Result<T, String> {
        let result = self.files.push_with(path, encode)?;
        self.formats.push(None);
        Ok(result)
    }

    /// Stages bytes for `path`, whose file name gives the format.
    pub(crate) fn push(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        self.push_in_format(path, bytes, None)
    }

    /// Stages bytes for `path` with a known output format when supplied.
    pub(crate) fn push_in_format(&mut self, path: &str, bytes: &[u8], format: Option<&'static str>) -> Result<(), String> {
        self.files.push(path, bytes)?;
        self.formats.push(format);
        Ok(())
    }

    pub(crate) fn reply(&mut self, reply: Value) {
        self.reply = reply;
    }

    /// Refuses the export when one of its files at `paths` is a version of the document's file that another
    /// program wrote. The files are pushed in the order of `paths`, and each is compared again as it is written.
    pub(crate) fn check_own_file<'a>(&mut self, paths: impl Iterator<Item = &'a str>) -> Result<(), String> {
        for path in paths {
            let own_file = self.own_file.for_file(path);
            own_file.check(path).map_err(|e| e.to_string())?;
            self.own_files.push(own_file);
        }
        Ok(())
    }

    /// Notes that a person just agreed to replace the files at `agreed` ([`OwnTarget::approve`]).
    fn approve(&mut self, agreed: &[String]) {
        let agreed: std::collections::HashSet<&String> = agreed.iter().collect();
        for ((path, _, _), own_file) in self.files.entries.iter().zip(&mut self.own_files) {
            if agreed.contains(path) {
                own_file.approve(path);
            }
        }
    }

    pub(crate) fn commit(&mut self, rules: &ReplaceRules, create: Option<&crate::services::WriteNewFn>, write: Writer) -> Result<Value, String> {
        let paths: Vec<String> = self.files.entries.iter().map(|(p, _, _)| p.clone()).collect();
        validate_destinations(&paths, tl!("Export outputs would write the same file: {path}. Choose a different destination."))?;
        paths[self.written..].iter().zip(&self.formats[self.written..]).try_for_each(|(path, &format)| rules.check_drawing(path, format))?;
        refuse_read_only_among(&paths[self.written..])?;
        let replaces = fileio::replaced(rules.check(), paths[self.written..].iter().map(String::as_str));
        if !replaces.is_empty() {
            return Ok(json!({"replaces": replaces}));
        }
        // Before the first of these files is written, so that a refusal leaves all of them as they are.
        for (path, own_file) in paths.iter().zip(&self.own_files).skip(self.written) {
            own_file.check(path).map_err(|e| e.to_string())?;
        }
        while self.written < paths.len() {
            cancel::check().map_err(|e| e.to_string())?;
            let path = &paths[self.written];
            vectorcraft_engine::file_access::check_write(path)?;
            let own_file = self.own_files.get(self.written).cloned().unwrap_or_default();
            let format = self.formats[self.written];
            rules.check_drawing(path, format)?;
            if let Some(stream) = self.stream.as_ref().filter(|_| !rules.creates(path)) {
                if !self.files.stream_over(self.written, stream, rules, format, &own_file)? {
                    return Ok(json!({"replaces": [path]}));
                }
                self.written += 1;
                continue;
            }
            let bytes = self.files.read(self.written)?;
            let written = if rules.creates(path) {
                let create = create.ok_or("the export writer cannot create files without replacing them")?;
                match create(path, &bytes) {
                    Ok(false) => {
                        own_file.check(path).map_err(|e| e.to_string())?;
                        return Ok(json!({"replaces": [path]}));
                    }
                    written => written.map(|_| ()),
                }
            } else if rules.asks(path) {
                return Ok(json!({"replaces": [path]}));
            } else {
                own_file.check(path).map_err(|e| e.to_string())?;
                own_file.replacing(path, || write(path, &bytes))
            };
            own_file.written_after(path, written.is_ok(), || Some(content_digest(&bytes)));
            written.map_err(|e| export_write_error(path, e))?;
            self.written += 1;
        }
        Ok(self.reply.clone())
    }

    /// Resume these exact bytes, leaving every completed output alone.
    pub(crate) fn write(self, app: &mut VectorcraftApp, asking: ReplaceAsk, then: crate::dialogs::confirm::Then) -> Result<Value, String> {
        self.write_numbered(app, asking, None, move |app, _| then(app))
    }

    /// [`OutputBatch::write`], where `then` gets the number of the write that ends the batch when it belongs to
    /// Export As (`scope`).
    fn write_numbered(
        mut self,
        app: &mut VectorcraftApp,
        asking: ReplaceAsk,
        scope: Option<crate::dialogs::export_as::Scope>,
        then: impl FnOnce(&mut VectorcraftApp, Option<u64>) -> Result<Value, String> + Send + 'static,
    ) -> Result<Value, String> {
        let (create, engine_writer) = export_writers(app, self.engine_fallback);
        let (result, written) = crate::dialogs::export_as::record_write(scope, || {
            self.commit(&asking.rules(), create.as_ref(), &mut |path, bytes| {
                if engine_writer {
                    fileio::write_file_with(path, &mut |file| std::io::Write::write_all(file, bytes)).map_err(|error| error.to_string())
                } else {
                    super::write_to(&mut app.services, path, bytes)
                }
            })
        })?;
        let replaces = ReplaceAsk::replaces(&result);
        if replaces.is_empty() {
            return then(app, written);
        }
        let agreed = replaces.clone();
        asking.ask_noting(
            app,
            &replaces,
            committed_note(self.written),
            Box::new(move |app| {
                self.approve(&agreed);
                let asking = ReplaceAsk::new(app, "");
                self.write_numbered(app, asking, scope, then)
            }),
        )
    }

    pub(crate) fn written(&self) -> usize {
        self.written
    }
}

/// A custom host must supply exclusive creation. Engine-backed commands can also run before
/// host callbacks are installed, using the engine's confined filesystem writer.
fn export_writers(app: &VectorcraftApp, engine_fallback: bool) -> (Option<crate::services::WriteNewFn>, bool) {
    let fallback = engine_fallback
        && cfg!(not(target_arch = "wasm32"))
        && app.services.write.is_none()
        && app.services.write_shared.is_none()
        && app.services.download.is_none();
    let create = app.services.write_new.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let create = create.or_else(|| {
        fallback.then(|| {
            Arc::new(|path: &str, bytes: &[u8]| {
                use std::io::Write;
                match fileio::write_new_file_with(path, |file| file.write_all(bytes)) {
                    Ok(()) => Ok(true),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                    Err(error) => Err(error.to_string()),
                }
            }) as crate::services::WriteNewFn
        })
    });
    (create, fallback)
}

fn validate_destinations(paths: &[String], message: &str) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if !seen.insert(fileio::export_destination_key(path)) {
            return Err(crate::i18n::fmt(message, &[("path", path)]));
        }
    }
    Ok(())
}

/// A commit-time collision can follow completed files, which Cancel cannot undo.
fn committed_note(written: usize) -> &'static str {
    if written == 0 { "" } else { tl!("Some files have already been exported. Cancel skips only the remaining files.") }
}

/// Adds the output path when missing and preserves changed-file refusals as reported.
fn export_write_error(path: &str, error: String) -> String {
    if error.starts_with(vectorcraft_engine::CHANGED_ON_DISK) || error.contains(path) { error } else { format!("{path}: {error}") }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod staging_tests {
    use super::StagedFiles;

    #[test]
    fn streaming_keeps_a_file_changed_while_staged_bytes_are_copied() {
        use super::*;
        use std::io::{self, Write};
        use std::path::Path;

        const OTHER: &[u8] = b"another program's version";

        struct ChangeDuringCopy<'a> {
            staged: &'a mut dyn Write,
            path: &'a Path,
        }

        impl Write for ChangeDuringCopy<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let written = self.staged.write(bytes)?;
                std::fs::write(self.path, OTHER)?;
                Ok(written)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.staged.flush()
            }
        }

        let dir = vectorcraft_testkit::TempDir::new("staged-changed-own-file");
        let path = dir.join("own.svg");
        std::fs::write(&path, b"original").unwrap();
        let path = path.to_str().unwrap();
        let own_file = OwnTarget::unasked_for_test(fileio::OwnFile::now(path).unwrap());
        let mut files = StagedFiles::default();
        files.push(path, b"exported bytes").unwrap();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        let rules = ReplaceAsk::new(&mut app, path).rules();
        let stream: SharedStreamFn = Arc::new(|path, fill| {
            let path = Path::new(path);
            let changing = &mut |staged: &mut dyn Write| fill(&mut ChangeDuringCopy { staged, path });
            fileio::write_file_with(path.to_str().unwrap(), changing).map_err(|e| e.to_string())
        });

        assert_eq!(files.stream_over(0, &stream, &rules, None, &own_file), Err(EngineError::ChangedOnDisk.to_string()));
        assert_eq!(std::fs::read(path).unwrap(), OTHER);
    }

    /// A picked file's replacement approval also applies when staged bytes are committed.
    #[test]
    fn staged_commit_replaces_the_approved_picked_file() {
        use super::*;
        use serde_json::json;

        let dir = vectorcraft_testkit::TempDir::new("picked-staged-export");
        let path = dir.join("page.html").to_string_lossy().into_owned();
        std::fs::write(&path, b"old page").unwrap();
        let services = crate::Services {
            exists: Some(Arc::new(|p| std::path::Path::new(p).exists())),
            write_shared: Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string()))),
            write_new: Some(Arc::new(|_, _| Err("the approved path must use replacement".into()))),
            ..crate::Services::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
        app.run("file.new", json!({})).unwrap();
        let asking = ReplaceAsk::new(&mut app, &path);
        let mut files = StagedFiles::default();
        files.push(&path, b"new page").unwrap();
        let work =
            ScreenWork { export: None, files, reply: Some(json!({"files": [path]})), written: 0, whole: false, own_file: OwnTarget::default() };
        write_prepared(
            &mut app,
            Arc::new(Mutex::new(work)),
            ExportTo { folder: dir.to_string_lossy().into_owned(), hidden: None, open_location: false, enabled: true },
            asking,
            None,
            None,
        )
        .unwrap();
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&path).unwrap(), b"new page");
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
    }

    /// When the export starts, a link to the document's file has the name of one of the mesh files. A file that another
    /// program puts in its place stays for automation, whether it is there once the meshes are made or comes while the
    /// file before it is written (`late`). A person's export replaces it.
    #[test]
    fn a_mesh_export_keeps_a_file_put_in_the_place_of_a_link_to_the_documents_file() {
        use super::*;

        const OTHER: &str = "another program's version";

        for (automated, late) in [(true, false), (true, true), (false, false)] {
            let dir = vectorcraft_testkit::TempDir::new("mesh-export-link");
            let folder = dir.to_string_lossy().into_owned();
            let [own, first, link] = ["own.svg", "Solid.mtl", "Solid.obj"].map(|name| dir.join(name).to_string_lossy().into_owned());
            let (before, place) = (first.clone(), link.clone());
            let write = move |path: &str, bytes: &[u8]| {
                std::fs::write(path, bytes).map_err(|e| e.to_string())?;
                if late && path == before { std::fs::write(&place, OTHER).map_err(|e| e.to_string()) } else { Ok(()) }
            };
            let services = crate::Services { write: Some(Box::new(write)), ..crate::Services::default() };
            let mut app = mesh_app(services, &own, &link);

            let exported = file_asks::as_automated(&mut app, automated, |app| {
                let own_file = before_mesh_files(app, &json!({"folder": folder}));
                std::fs::remove_file(&link).unwrap();
                // A copy has the bytes that the document knows.
                let put = if late { std::fs::copy(&own, &link).map(drop) } else { std::fs::write(&link, OTHER) };
                put.unwrap();
                write_test_mesh(app, &folder, &first, &link, own_file)
            });
            let refused = exported.as_ref().is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK));
            assert_eq!(refused, automated, "late: {late}, {exported:?}");
            let there = std::fs::read_to_string(&link).unwrap();
            assert_eq!(there, if automated { OTHER } else { "mesh" }, "late: {late}");
            assert_eq!(std::path::Path::new(&first).exists(), late || !automated, "automated: {automated}, late: {late}");
        }
    }

    /// An app whose document is saved at `own`, and a hard link to that file at `link`.
    fn mesh_app(services: crate::Services, own: &str, link: &str) -> super::VectorcraftApp {
        use super::*;

        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        app.run("document.save", json!({"path": own})).unwrap();
        std::fs::hard_link(own, link).unwrap();
        app
    }

    /// Writes the files of an export of 3D assets: the materials at `first`, then the mesh at `mesh`.
    fn write_test_mesh(
        app: &mut super::VectorcraftApp,
        folder: &str,
        first: &str,
        mesh: &str,
        own_file: super::OwnTarget,
    ) -> Result<serde_json::Value, String> {
        use super::*;

        let mut files = StagedFiles::default();
        files.push(first, b"materials").unwrap();
        files.push(mesh, b"mesh").unwrap();
        let work = ScreenWork { export: None, files, reply: Some(json!({"files": [first, mesh]})), written: 0, whole: true, own_file };
        let to = ExportTo { folder: folder.into(), hidden: None, open_location: false, enabled: false };
        let asking = ReplaceAsk::new(app, "");
        write_prepared(app, Arc::new(Mutex::new(work)), to, asking, None, None)
    }

    /// The answer Replace lets an automated mesh export replace the version that is there at the answer. One that comes
    /// while the file before it is written (`late`) stays.
    #[test]
    fn a_mesh_export_replaces_the_version_at_the_answer() {
        use super::*;
        use std::io::Write as _;
        use std::path::Path;

        const AT_ANSWER: &[u8] = b"another program's version at the answer";
        const LATER: &[u8] = b"a later version of the file";

        for late in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("mesh-export-approved-link");
            let folder = dir.to_string_lossy();
            let [own, first, link] = ["own.svg", "Solid.mtl", "Solid.obj"].map(|name| dir.join(name).to_string_lossy().into_owned());
            let place = link.clone();
            let services = crate::Services {
                exists: Some(Arc::new(|p| Path::new(p).exists())),
                write: Some(Box::new(|p, bytes| std::fs::write(p, bytes).map_err(|e| e.to_string()))),
                write_new: Some(Arc::new(move |p, bytes| {
                    let write = || -> std::io::Result<()> {
                        std::fs::OpenOptions::new().write(true).create_new(true).open(p)?.write_all(bytes)?;
                        if late {
                            std::fs::write(&place, LATER)?;
                        }
                        Ok(())
                    };
                    write().map(|()| true).map_err(|e| e.to_string())
                })),
                ..crate::Services::default()
            };
            let mut app = mesh_app(services, &own, &link);
            let original = std::fs::read(&own).unwrap();

            let asked = file_asks::as_automated(&mut app, true, |app| {
                let own_file = before_mesh_files(app, &json!({"folder": folder}));
                write_test_mesh(app, &folder, &first, &link, own_file)
            });
            assert_eq!(asked.unwrap()["pending"], crate::dialogs::confirm::REPLACE_FILES);
            assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![link.clone()]));
            assert_eq!(std::fs::read(&link).unwrap(), original);
            assert!(!Path::new(&first).exists());
            std::fs::remove_file(&link).unwrap();
            std::fs::write(&link, AT_ANSWER).unwrap();
            crate::testing::picks::answer_replace(&mut app, true);

            assert_eq!(std::fs::read(&first).unwrap(), b"materials");
            assert_eq!(std::fs::read(&link).unwrap(), if late { LATER } else { b"mesh" });
            assert_eq!(app.ui.status.contains(vectorcraft_engine::CHANGED_ON_DISK), late, "{}", app.ui.status);
            assert_eq!(std::fs::read(&own).unwrap(), original);
        }
    }

    /// An automated mesh export leaves the file that another program puts where a link to the document's file was.
    #[test]
    fn a_mesh_export_keeps_a_file_that_appears_where_a_link_was() {
        keeps_a_file_that_appears(write_test_mesh);
    }

    /// An automated export through an [`OutputBatch`](super::OutputBatch) leaves such a file too.
    #[test]
    fn an_output_batch_keeps_a_file_that_appears_where_a_link_was() {
        use super::*;

        keeps_a_file_that_appears(|app, _, first, link, own_file| {
            let mut batch = OutputBatch { own_file, ..OutputBatch::engine_files() };
            batch.push(first, b"materials").unwrap();
            batch.push(link, b"mesh").unwrap();
            batch.check_own_file([first, link].into_iter()).unwrap();
            let asking = ReplaceAsk::new(app, "");
            batch.write(app, asking, Box::new(|_| Ok(Value::Null)))
        });
    }

    /// Runs `put` for automation, which gets the folder, the paths of its two files and the document's file. The second
    /// path was a link to that file when the export started and is free when it writes. Another program puts its file
    /// there once the first file is written: the export tells that the file changed and asks nothing.
    fn keeps_a_file_that_appears(
        put: impl FnOnce(&mut super::VectorcraftApp, &str, &str, &str, super::OwnTarget) -> Result<serde_json::Value, String>,
    ) {
        use super::*;
        use std::io::{ErrorKind, Write};
        use std::path::Path;

        const OTHER: &[u8] = b"another program's version";
        let dir = vectorcraft_testkit::TempDir::new("export-exclusive-link");
        let folder = dir.to_string_lossy();
        let [own, first, link] = ["own.svg", "Solid.mtl", "Solid.obj"].map(|name| dir.join(name).to_string_lossy().into_owned());
        let (before, place) = (first.clone(), link.clone());
        let services = crate::Services {
            exists: Some(Arc::new(|p| Path::new(p).exists())),
            write: Some(Box::new(|p, bytes| std::fs::write(p, bytes).map_err(|e| e.to_string()))),
            write_new: Some(Arc::new(move |p, bytes| {
                let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(p) {
                    Ok(file) => file,
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(false),
                    Err(e) => return Err(e.to_string()),
                };
                file.write_all(bytes).map_err(|e| e.to_string())?;
                if p == before {
                    std::fs::write(&place, OTHER).map_err(|e| e.to_string())?;
                }
                Ok(true)
            })),
            ..crate::Services::default()
        };
        let mut app = mesh_app(services, &own, &link);
        let result = file_asks::as_automated(&mut app, true, |app| {
            let own_file = before_mesh_files(app, &json!({"folder": folder}));
            std::fs::remove_file(&link).unwrap();
            put(app, &folder, &first, &link, own_file)
        });
        assert!(result.is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)));
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
        assert_eq!(std::fs::read(&first).unwrap(), b"materials");
        assert_eq!(std::fs::read(&link).unwrap(), OTHER);
    }

    /// A selection whose name another program took is encoded before the question about that file, and
    /// the answer writes those bytes with the reply that describes them.
    #[test]
    fn a_selection_that_finds_its_name_taken_is_encoded_before_the_question() {
        use super::*;

        let dir = vectorcraft_testkit::TempDir::new("selection-name-taken");
        let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let (_, selection) = app.session.prepare_native_selection(&json!({"format": "vectorcraft"})).unwrap();
        let stream: SharedStreamFn = Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            fileio::write_file_with(p, fill).map_err(|e| e.to_string())
        });
        let mut output = Output::Selection(Box::new(selection.unwrap()), stream);
        fileio::expect_new(&path);
        std::fs::write(&path, b"another program's file").unwrap();

        let (written, taken) = fileio::asking_if_taken(|| output.write(&mut app, &path, None, &OwnTarget::default()));
        assert!(taken && written.is_err(), "{written:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"another program's file");
        let Output::Native(staged, _, Some(reply)) = &output else { panic!("the selection was not encoded before the question") };
        let (size, reply) = (staged.metadata().unwrap().len(), reply.clone());
        assert_eq!(reply["bytes"], json!(size));

        fileio::settle_new(&path);
        assert_eq!(output.write(&mut app, &path, None, &OwnTarget::default()).unwrap(), Some(reply));
        assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
        assert!(vectorcraft_format::load(&std::fs::read(&path).unwrap()).is_ok(), "the staged bytes are a whole document");
    }

    /// An automated native export over the document's file finds that another program created the file meanwhile,
    /// and asks. The OK is for the version there then: one that the program writes as the staged file is copied, or
    /// right before it is put in place, stays.
    #[test]
    fn a_streamed_retry_keeps_a_version_written_after_the_answer() {
        use super::*;
        use std::sync::atomic::{AtomicBool, Ordering};

        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Later {
            Never,
            AsItStarts,
            OnceCopied,
        }
        const CREATED: &[u8] = b"another program's new file";
        const LATER: &[u8] = b"a later version of the other program";

        for later in [Later::Never, Later::AsItStarts, Later::OnceCopied] {
            let dir = vectorcraft_testkit::TempDir::new("streamed-retry-version");
            let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
            let asked = AtomicBool::new(false);
            let stream: SharedStreamFn = Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                let retry = asked.swap(true, Ordering::Relaxed);
                if retry && later == Later::OnceCopied {
                    let written = fileio::write_file_with(p, &mut |w| fill(w).and_then(|()| std::fs::write(p, LATER)));
                    return written.map_err(|e| e.to_string());
                }
                if !retry || later == Later::AsItStarts {
                    std::fs::write(p, if retry { LATER } else { CREATED }).map_err(|e| e.to_string())?;
                }
                vectorcraft_format::write_atomic_with(std::path::Path::new(p), |staged| fill(staged)).map_err(|e| e.to_string())
            });
            let services = crate::Services {
                exists: Some(Arc::new(|p| std::path::Path::new(p).exists())),
                stream_shared: Some(stream),
                ..crate::Services::default()
            };
            let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
            app.session.prefs.background_export = false;
            app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            app.session.execute("document.save", &json!({"path": path})).unwrap();
            std::fs::remove_file(&path).unwrap();
            fileio::expect_new(&path);
            let export = json!({"format": "vectorcraft", "path": path});
            crate::file_asks::as_automated(&mut app, true, |app| app.run("file.exportAs", export)).unwrap();
            assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]), "{later:?}");
            assert_eq!(std::fs::read(&path).unwrap(), CREATED, "{later:?}: nothing replaces the file while it asks");
            crate::testing::picks::answer_replace(&mut app, true);
            let there = std::fs::read(&path).unwrap();
            assert_eq!(there == LATER, later != Later::Never, "{later:?}: {}", app.ui.status);
            assert_ne!(there, CREATED, "{later:?}");
            fileio::settle_new(&path);
        }
    }

    /// Retrying a batch reads bytes back from disk and keeps only one output in memory.
    #[test]
    fn staged_batches_keep_payloads_on_disk_for_retry() {
        let mut batch = StagedFiles::default();
        let mut bytes = vec![0_u8; 1024 * 1024];
        for index in 0..12 {
            bytes.fill(index);
            batch.push(&format!("picture-{index}.png"), &bytes).unwrap();
        }
        drop(bytes);
        let stored = batch.spool.as_ref().expect("staged bytes must be disk backed");
        assert!(stored.metadata().unwrap().len() > 8 * 1024 * 1024);
        for index in [11, 0, 5, 5] {
            let output = batch.read(index).unwrap();
            assert!(output.iter().all(|byte| *byte == index as u8));
            let mut copied = Vec::new();
            batch.copy_to(index, &mut copied).unwrap();
            assert!(copied == output, "the copy of {index} differs from what was read");
        }
        // A failed disk read must be reported, rather than silently retaining a heap copy.
        batch.spool.as_ref().unwrap().set_len(0).unwrap();
        assert!(batch.read(5).unwrap_err().contains("picture-5.png"));
        assert!(batch.copy_to(5, &mut Vec::new()).is_err(), "a staged file cut short was copied as whole");
    }

    /// What an encoder wrote before it failed is no staged file, and is not in the next one.
    #[test]
    fn an_encoder_that_fails_stages_nothing() {
        let mut batch = StagedFiles::default();
        let failed: Result<(), String> = batch.push_with("a.vectorcraft", |w| {
            w.write_all(b"half").unwrap();
            Err("refused".into())
        });
        assert_eq!(failed, Err("refused".into()));
        assert!(batch.entries.is_empty());
        let made = batch.push_with("b.vectorcraft", |w| w.write_all(b"whole").map(|()| 7).map_err(|e| e.to_string()));
        assert_eq!(made, Ok(7));
        assert_eq!(batch.read(0).unwrap(), b"whole");
    }

    /// A streaming writer that fails names the file, and the batch still holds it.
    #[test]
    fn a_streamed_commit_that_fails_can_be_tried_again() {
        use super::*;

        let full = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (disk, written) = (full.clone(), Arc::new(Mutex::new(Vec::new())));
        let out = written.clone();
        let mut batch = OutputBatch::streaming(Arc::new(move |_: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            let mut bytes = Vec::new();
            fill(&mut bytes).map_err(|e| e.to_string())?;
            if disk.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("disk full".into());
            }
            *out.lock().unwrap() = bytes;
            Ok(())
        }));
        batch.push("/out/Art.vectorcraft", b"art").unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        let rules = ReplaceAsk::new(&mut app, "").rules();
        let mut whole = |path: &str, _: &[u8]| Err(format!("{path} was held whole"));
        let failed = batch.commit(&rules, None, &mut whole).unwrap_err();
        assert_eq!(failed, "/out/Art.vectorcraft: disk full");
        assert_eq!(batch.written(), 0);
        full.store(false, std::sync::atomic::Ordering::Relaxed);
        batch.commit(&rules, None, &mut whole).unwrap();
        assert_eq!((batch.written(), written.lock().unwrap().as_slice()), (1, &b"art"[..]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_render::effects::stroke::note_lobe_fallback;

    /// A cancel seen right before a file is written stops it, but for the rest of the files that
    /// are written together once the first of them has begun.
    #[test]
    fn a_cancel_stops_a_write_unless_files_written_together_have_begun() {
        let token = cancel::CancelToken::new();
        token.cancel();
        for (together, begun) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut wrote = false;
            let r = cancel::scope(&token, None, || {
                commit_file(together, begun, || {
                    wrote = true;
                    Ok(cancel::is_cancelled())
                })
            });
            let goes_on = together && begun;
            assert_eq!(wrote, goes_on, "together: {together}, begun: {begun}");
            // The write that goes on does not see the cancel.
            assert_eq!(r.ok(), goes_on.then_some(false), "together: {together}, begun: {begun}");
        }
    }

    /// Selection export reports a fallback raised while cropping even when encoding has none.
    #[test]
    fn selection_crop_reports_kept_lobes_once() {
        let services = crate::Services { write: Some(Box::new(|_, _| Ok(()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
        app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
        app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
        let path = Some("/out/sel.vectorcraft".into());
        let params = json!({ "exportSelection": true });
        let reply = with_trim_inner_lobes(true, || {
            export_with_crop(&mut app, Some("vectorcraft"), path, &params, |st, cmd, format| {
                note_lobe_fallback();
                note_lobe_fallback();
                fileio::selection_doc(st, cmd, format)
            })
        })
        .unwrap();
        assert_eq!(reply["warnings"], json!([STROKE_OUTLINE_LOBES]));
    }

    #[test]
    fn svg_browser_selection_crop_reports_kept_lobes_once() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
        app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
        let st = app.session.active().unwrap();
        let (_, encoded) = with_trim_inner_lobes(true, || {
            crate::dialogs::svg_options::encode_page(st, &json!({}), true, |st, cmd, format| {
                note_lobe_fallback();
                note_lobe_fallback();
                fileio::selection_doc(st, cmd, format)
            })
        })
        .unwrap();
        assert_eq!(encoded.notes(), [STROKE_OUTLINE_LOBES]);
    }
}
