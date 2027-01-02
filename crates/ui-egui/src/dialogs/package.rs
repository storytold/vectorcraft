//! File → Package…: where the package folder goes, its name, and what it collects (the linked
//! files, in a folder of their own or not, relinked or not; the fonts; the report). A document
//! never saved is saved first (Save As); unsaved changes are saved before packaging, as File → Save
//! does: when that save asks a question first (about a file that another app changed, files to replace
//! beside the document, what replacing the document's file loses, or the format's options), the package
//! follows the answer. When that save fails or is canceled no package is written. The web downloads the
//! package as a zip.
//!
//! Fields: `folder` (the location), `name` (the package folder), `copyLinks`, `linksFolder`,
//! `relink`, `copyFonts`, `report`. OK runs `file.package` with them, then offers to show the
//! package folder (`file.showPackage`). On the desktop with Background Export on, the package is
//! collected and written on the background thread ([`crate::background`]) after the dialog closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use craft::host::PickRequest;
use craft::ui::contract::Bind;
use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::requests::PathKind;
use serde_json::{Value, json};
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::package::{Package, check_name};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_ui_dialogs::HostApp as _;

use super::confirm::{ask, ask_in_document};
use crate::background::{self, Waits, Writer};
use crate::{VectorcraftApp, file_asks, io};

/// The key of the Package dialog on the host.
const KEY: &str = "package";
/// What the host remembers the folder of a Location pick under.
const PURPOSE: &str = "package";
/// The options: (field, label).
const OPTIONS: [(&str, &str); 5] = [
    ("copyLinks", tl_later!("Copy Links")),
    ("linksFolder", tl_later!("Collect Links in a Separate Folder")),
    ("relink", tl_later!("Relink Linked Files to the Document")),
    ("copyFonts", tl_later!("Copy Fonts Used in the Document")),
    ("report", tl_later!("Create Report")),
];

/// Is there no file system to write a folder to (the web downloads a zip)?
fn downloads(app: &VectorcraftApp) -> bool {
    app.services.download.is_some()
}

/// Open the dialog for the active document; one never saved is offered Save As first.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document")?;
    let Some(path) = st.path.clone() else {
        ask_in_document(
            app,
            tl!("Save the document first?"),
            tl!("Package collects a saved document with its linked files and fonts."),
            "file.saveAs",
            json!({}),
        );
        return Ok(Value::Null);
    };
    let document = (st.uid, st.reverts);
    let p = std::path::Path::new(&path);
    let stem = p.file_stem().map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned());
    let folder = p.parent().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let mut fields = DialogFields::new();
    fields.set("folder", folder);
    fields.set("name", format!("{stem} Folder"));
    for (k, _) in OPTIONS {
        fields.set(k, true);
    }
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let params = params(downloads(app));
    let dialog = HostedParamDialog::new(&ctx, KEY, fields, move |fields| {
        ParamDialog::new(KEY, tl!("Package"), params.clone())
            .values(Bind::bound(fields))
            .ok_label(Label::from(tl!("Package")))
            .footer_note(Label::from(tl!("Fonts whose licence doesn't allow embedding are not copied.")))
    });
    crate::dialogs::host::open_held(app, dialog, |app, answer| confirm(app, &answer.fields).map(|_| ())).ok_or("no window")?;
    app.package_document = Some(document);
    Ok(Value::Null)
}

/// The rows of the dialog: Location (the web downloads a zip, so it has none), Folder Name and the options.
fn params(web: bool) -> Vec<Param> {
    let mut rows = Vec::new();
    if !web {
        rows.push(Param::new("folder", tl!("Location"), ParamKind::text("")).browse(PathKind::Folder));
    }
    rows.push(Param::new("name", tl!("Folder Name"), ParamKind::text("")));
    rows.push(Param::section(tl!("Options")));
    for (key, label) in OPTIONS {
        let row = Param::new(key, tl!(label), ParamKind::bool(true));
        // The link options apply only when the links are copied.
        rows.push(if matches!(key, "linksFolder" | "relink") { row.enabled_when("copyLinks", true) } else { row });
    }
    rows
}

/// Answers the Location row's Browse: a folder pick through the file asks, whose answer goes back into the dialog.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KEY);
    let Some(request) = dialogs.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).map(HostedParamDialog::pick_path)) else {
        app.package_document = None;
        return;
    };
    if let Some(request) = request {
        file_asks::browse(app, id, request, PickRequest::folder(PURPOSE), file_asks::answer_path);
    }
}

fn require_package_document(app: &VectorcraftApp, (document, reverts): (u64, u64)) -> Result<(), String> {
    let Some(active) = app.session.active().filter(|st| st.uid == document) else {
        return Err(tl!("Package can only save and collect the document where it was opened.").to_owned());
    };
    if active.reverts != reverts {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
    }
    Ok(())
}

/// What OK does: save a dirty document, then write the package (on the worker with Background Export on) or
/// download it. While earlier jobs run, the save and the package are queued behind the ones they have to follow.
/// `Err` refuses the OK and keeps the dialog open; the reply says whether the package is in the background.
pub(crate) fn confirm(app: &mut VectorcraftApp, fields: &DialogFields) -> Result<Value, String> {
    let document = app.package_document.ok_or("no Package dialog open")?;
    require_package_document(app, document)?;
    let text = |key: &str| fields.text(key).unwrap_or_default();
    let mut params = json!({ "folder": text("folder"), "name": text("name") });
    for (key, _) in OPTIONS {
        params[key] = json!(fields.bool(key).unwrap_or(true));
    }
    let web = downloads(app);
    if web {
        if let Some(o) = params.as_object_mut() {
            o.remove("folder");
        }
    } else if text("folder").trim().is_empty() {
        return Err("choose a location for the package".into());
    }
    // A refused name leaves the document unsaved and its SVG Source draft unapplied.
    check_name(&params).map_err(|e| e.to_string()).inspect_err(|e| app.status(e.clone()))?;
    let job = PackageJob { document, params, label: format!("Packaging {}", text("name")), later: Rc::new(Cell::new(false)) };
    let dirty = app.session.active().is_some_and(|st| st.is_dirty());
    // An open save panel refuses the package before the SVG Source draft is applied. A queued package would start before
    // the write of a file picked meanwhile, and its own save would find that one in progress.
    if dirty && io::save::picks(app, document.0) {
        return Err(file_asks::busy().into());
    }
    // A modified document's save follows the jobs that read it. The package holds the document as it is now.
    if dirty && background::queues(app, Waits::Document) {
        let task = prepare_ahead(app, &job)?;
        job.later.set(true);
        #[cfg(not(target_arch = "wasm32"))]
        let key = format!("package {:?} {}", app.session.active().map(|st| st.revision), job.params);
        let start = move |app: &mut VectorcraftApp| save_and_package(app, job, Some(task));
        let label = format!("Packaging {}", text("name"));
        // With a key, it waits for a save of the document that still compares its file or asks. The same package of
        // the same version of the document is queued once.
        #[cfg(not(target_arch = "wasm32"))]
        return background::queue_once(app, Waits::Document, background::Kind::Export, label, key, start);
        #[cfg(target_arch = "wasm32")]
        return background::queue(app, Waits::Document, background::Kind::Export, label, start);
    }
    save_and_package(app, job, None)
}

/// A package OK asked for.
struct PackageJob {
    /// The document's uid and revert count when the dialog opened.
    document: (u64, u64),
    /// `file.package`'s params.
    params: Value,
    /// What the status bar shows while it runs.
    label: String,
    /// The reply comes after the dialog closed.
    later: Rc<Cell<bool>>,
}

/// Save the document when it is dirty, then write the package, with the artwork of the one prepared at
/// OK (`task`) when it waited since.
fn save_and_package(app: &mut VectorcraftApp, job: PackageJob, task: Option<Arc<Mutex<PackageWork>>>) -> Result<Value, String> {
    let document = job.document;
    require_package_document(app, document)?;
    let asking = io::ReplaceAsk::new(app, "");
    // The package holds the document as saved: when the save fails, no package is written. When the
    // save compares the file, or asks a question first, the package follows the save that goes on.
    let mut saving = None;
    if app.session.active().is_some_and(|st| st.is_dirty()) {
        // The save would give up an open save panel of the document, and the file picked there, or ask again what an
        // earlier package's save still asks. The panel may have opened while the package waited in the queue.
        if io::save::picks(app, document.0) || io::save::asked(app, document.0) {
            return Err(file_asks::busy().into());
        }
        let r = io::save::save_before_close(app)?;
        if r.get("pending").is_some() {
            package_after_save(app, job, task, &r)?;
            return Ok(r);
        }
        // Background Save: the save is written on the worker, and its result decides the package.
        if r["background"] == true {
            saving = app.background.jobs.last().map(background::Job::id);
        }
    }
    // Background Export (Preferences › File Handling): the linked files and fonts are collected
    // and the package is written from the document as it was at OK, while editing goes on. The jobs
    // started before it (an earlier package to the same folder) are written first: the worker
    // runs its jobs in order. A package made at once is prepared at OK too and written once they
    // are done; a control client waits for its document's save before the package is prepared.
    if let Some(id) = saving.filter(|_| !app.session.prefs.background_export && background::answers_client(app)) {
        let outcome: Rc<RefCell<Option<Result<Value, String>>>> = Rc::default();
        let applied = outcome.clone();
        background::after(app, id, move |_, r| *applied.borrow_mut() = Some(r.clone()));
        background::wait_all(app);
        if let Some(r) = outcome.take().filter(|r| !saved(r)) {
            let r = r?;
            if r.get("pending").is_some() {
                package_after_save(app, job, task, &r)?;
            }
            return Ok(r);
        }
        saving = None;
    }
    package_now(app, job, task, saving, asking)
}

/// Writes a package once its document is saved. The flag says that the save asked a question first, so the document
/// may have another file than when the package was prepared.
type Start = Box<dyn FnOnce(&mut VectorcraftApp, bool) -> Result<Value, String>>;

/// Package the document once its save, which replied `reply` and compares its file, picks one or asks a question now,
/// has written it. The package holds the artwork of `task`, or of the document as it is now: it can be edited
/// meanwhile. A save that fails or is canceled leaves no package.
fn package_after_save(app: &mut VectorcraftApp, job: PackageJob, task: Option<Arc<Mutex<PackageWork>>>, reply: &Value) -> Result<(), String> {
    // While another package follows that save, this one is refused before the SVG Source draft is applied.
    io::save::may_follow(app, job.document.0, reply)?;
    let task = match task {
        Some(task) => task,
        None => prepare_ahead(app, &job)?,
    };
    job.later.set(true);
    let (document, label) = (job.document.0, job.label.clone());
    let start = move |app: &mut VectorcraftApp, _: bool| {
        let asking = io::ReplaceAsk::new(app, "");
        package_now(app, job, Some(task), None, asking)
    };
    package_once_saved(app, document, reply, label, Box::new(start))
}

/// Runs `start`, a package of `document`, once the document's save, which replied `reply` and goes on after an answer,
/// has written it.
fn package_once_saved(app: &mut VectorcraftApp, document: u64, reply: &Value, label: String, start: Start) -> Result<(), String> {
    io::save::follow(app, document, reply, move |app, r| {
        if !saved(&r) {
            return;
        }
        let in_background = r.is_ok_and(|r| r["background"] == true);
        let saving = app.background.jobs.last().map(background::Job::id).filter(|_| in_background);
        // Queued work is not recorded: the package of a save written at once comes at once while an action records.
        if saving.is_none() && app.ui.recording.is_some() {
            package_in_front(app, document, |app| start(app, true));
        } else {
            queue_after(app, document, saving, label, Box::new(move |app: &mut VectorcraftApp, _: bool| start(app, true)));
        }
    })
}

/// Runs `start` with `document` in front, then brings back the document that was, unless the package asks something.
fn package_in_front(app: &mut VectorcraftApp, document: u64, start: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>) {
    let front = app.session.active().map(|st| st.uid);
    background::bring_to_front(app, document);
    let r = start(app);
    if !matches!(&r, Ok(r) if r.get("pending").is_some())
        && let Some(front) = front
    {
        background::bring_to_front(app, front);
    }
    if let Err(e) = r {
        app.status(e);
    }
}

/// Queue `start`, a package of `document`, behind the save job `saving`, when there is one: it does not start when
/// that save fails or is canceled, and follows the save that goes on when that save asks a question instead of writing.
/// It waits in the queue, where Cancel Export reaches it.
fn queue_after(app: &mut VectorcraftApp, document: u64, saving: Option<u64>, label: String, start: Start) {
    let written = Rc::new(Cell::new(saving.is_none()));
    let waiting = Rc::new(RefCell::new(Some(start)));
    if let Some(id) = saving {
        // Cancel Export drops the queued package, which alone keeps `start`.
        let (result, waiting, scope, label) = (written.clone(), Rc::downgrade(&waiting), ScopeHandle::capture(), label.clone());
        background::after(app, id, move |app, r| {
            result.set(saved(r));
            // The save asks about files beside the document that came to be there, or its location refuses the file and
            // File › Save goes on with the save panel.
            if let Ok(reply) = r
                && reply.get("pending").is_some()
                && let Some(start) = waiting.upgrade().and_then(|w| w.take())
                && let Err(e) = scope.run(|| package_once_saved(app, document, reply, label, start))
            {
                app.status(e);
            }
        });
    }
    let start = move |app: &mut VectorcraftApp| match waiting.take().filter(|_| written.get()) {
        Some(start) => start(app, false),
        None => Ok(Value::Null),
    };
    let waits = if app.session.prefs.background_export { Waits::Document } else { Waits::All };
    background::queue_for(app, document, waits, background::Kind::Export, label, start);
    // A package asked for later, which waited for the same save, comes after this one.
    #[cfg(not(target_arch = "wasm32"))]
    app.background.goes_first();
}

/// Write the package of the document as it is now, with the artwork of the one prepared earlier (`task`) when there
/// is one, after the save job `saving`.
fn package_now(
    app: &mut VectorcraftApp,
    job: PackageJob,
    task: Option<Arc<Mutex<PackageWork>>>,
    saving: Option<u64>,
    asking: io::ReplaceAsk,
) -> Result<Value, String> {
    // A Save As it waited for gave the document another file, which the package is named and checked by.
    let task = if let Some(task) = task {
        require_package_document(app, job.document)?;
        let mut work = task.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(package) = work.package.take() {
            work.package = Some(package.refresh(&mut app.session, &job.params).map_err(|e| e.to_string()).inspect_err(|e| app.status(e.clone()))?);
        }
        drop(work);
        task
    } else {
        prepare(app, &job)?
    };
    write_after(app, job, task, saving, asking)
}

/// [`prepare`] before the save that writes the document: the SVG Source draft that the save applies is in the package too.
fn prepare_ahead(app: &mut VectorcraftApp, job: &PackageJob) -> Result<Arc<Mutex<PackageWork>>, String> {
    require_package_document(app, job.document)?;
    crate::panels::svg_source::prepare_for_save(app, |_| Ok(())).map_err(|e| e.to_string())?;
    prepare(app, job)
}

/// Prepare the package from the document as it is now, to be collected and written by [`write_package`].
fn prepare(app: &mut VectorcraftApp, job: &PackageJob) -> Result<Arc<Mutex<PackageWork>>, String> {
    // A completed background job may have changed the active document or its loaded contents while Package waited.
    require_package_document(app, job.document)?;
    let at = app.session.journal.len();
    let package = app.session.prepare_package(&job.params).map_err(|e| e.to_string()).inspect_err(|e| app.status(e.clone()))?;
    let step = io::export::take_back_step(app, at, "file.package", None)
        .map(|(id, params, snapshot)| crate::panels::actions::WrittenStep::new(app, &id, params, snapshot))
        .transpose()?;
    Ok(Arc::new(Mutex::new(PackageWork { package: Some(package), batch: io::export::OutputBatch::default(), step, destinations: None })))
}

/// Write the package `task` after the save `saving` when there is one: on the worker with Background
/// Export on, else at once, after the jobs started before it.
fn write_after(
    app: &mut VectorcraftApp,
    job: PackageJob,
    task: Arc<Mutex<PackageWork>>,
    saving: Option<u64>,
    asking: io::ReplaceAsk,
) -> Result<Value, String> {
    let enabled = app.session.prefs.background_export;
    // The package starts once the save is written, and not at all when the save fails or is canceled.
    if saving.is_some() {
        job.later.set(true);
        let (document, label) = (job.document.0, job.label.clone());
        let start = move |app: &mut VectorcraftApp, asked: bool| {
            if asked {
                let asking = io::ReplaceAsk::new(app, "");
                return package_now(app, job, Some(task), None, asking);
            }
            write_package(app, task, job.label, enabled, job.later, asking)
        };
        queue_after(app, document, saving, label, Box::new(start));
        return Ok(json!({ "background": true }));
    }
    let PackageJob { label, later, .. } = job;
    let (in_background, queued_label) = (later.clone(), label.clone());
    let start = move |app: &mut VectorcraftApp| write_package(app, task, label, enabled, in_background, asking);
    if !enabled && !downloads(app) && background::queues(app, Waits::All) {
        later.set(true);
        return background::queue(app, Waits::All, background::Kind::Export, queued_label, start);
    }
    let r = start(app)?;
    if r["background"] == true {
        later.set(true);
    }
    Ok(r)
}

/// Collection and completed writes retained until the package succeeds or is canceled.
struct PackageWork {
    package: Option<Package>,
    batch: io::export::OutputBatch,
    step: Option<crate::panels::actions::WrittenStep>,
    destinations: Option<vectorcraft_engine::cmd::package::PackageDestinations>,
}

/// Collect once, then resume only the package entries that have not been written.
fn write_package(
    app: &mut VectorcraftApp,
    task: Arc<Mutex<PackageWork>>,
    label: String,
    enabled: bool,
    later: Rc<Cell<bool>>,
    asking: io::ReplaceAsk,
) -> Result<Value, String> {
    let web = downloads(app);
    let prepared = task.clone();
    let (rules, create) = (asking.rules(), app.services.write_new.clone());
    let work = move |write: Writer| {
        // Drop the font holder after releasing the staging lock.
        let _document_fonts;
        let mut work = prepared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(package) = work.package.take() {
            _document_fonts = package.document_fonts();
            let (reply, destinations) = package
                .asking(None)
                .write_with_destinations(&mut |path, bytes| work.batch.push(path, bytes).map_err(EngineError::Other))
                .map_err(|e| e.to_string())?;
            work.batch.reply(reply);
            work.destinations = destinations;
        }
        if let Some(destinations) = &work.destinations {
            destinations.check_remaining(work.batch.written()).map_err(|error| error.to_string())?;
        }
        // A file the question allowed is checked again right before it is written over.
        let check = work.destinations.as_ref().map(vectorcraft_engine::cmd::package::PackageDestinations::checking);
        work.batch.commit(&rules, create.as_ref(), &mut |path, bytes| {
            if let Some(check) = &check {
                check(std::path::Path::new(path)).map_err(|error| error.to_string())?;
            }
            write(path, bytes)
        })
    };
    background::run(app, enabled, label.clone(), None, work, move |app, r| {
        let replaces = r.as_ref().map(io::ReplaceAsk::replaces).unwrap_or_default();
        if replaces.is_empty() {
            let reply = packaged(app, r, web, later.get())?;
            if let Some(step) = task.lock().unwrap_or_else(PoisonError::into_inner).step.take() {
                step.journal(app);
            }
            return Ok(reply);
        }
        if app.ui.status == format!("{label}…") {
            app.status("");
        }
        let written = task.lock().unwrap_or_else(PoisonError::into_inner).batch.written();
        let note = if written == 0 { "" } else { tl!("Some files have already been exported. Cancel skips only the remaining files.") };
        let later = later.get();
        asking.ask_noting(
            app,
            &replaces,
            note,
            Box::new(move |app| {
                let asking = io::ReplaceAsk::new(app, "");
                write_package(app, task, label, enabled, Rc::new(Cell::new(later)), asking)
            }),
        )
    })
}

/// Did a save whose applied result is `r` write the document (no error, no question asked before
/// writing, and not canceled by Cancel Save)?
fn saved(r: &Result<Value, String>) -> bool {
    r.as_ref().is_ok_and(|r| r.get("pending").is_none() && r.get("cancelled").and_then(Value::as_bool) != Some(true))
}

/// Report the package `r` (`file.package`'s reply): the status bar with its warnings, the web's download, and the
/// offer to show the package folder. `later`: it was written in the background, after the dialog
/// closed, and a dialog open now is another one, which stays (the status bar names the folder).
fn packaged(app: &mut VectorcraftApp, r: Result<Value, String>, web: bool, later: bool) -> Result<Value, String> {
    let r = r.inspect_err(|e| app.ui.status = e.clone())?;
    let n = r["files"].as_array().map_or(0, Vec::len);
    let missing = r["missingLinks"].as_array().map_or(0, Vec::len);
    // The fonts left out: their license doesn't allow it, or they aren't on this computer.
    let fonts = r["skippedFonts"].as_array().into_iter().flatten().filter_map(|f| f["font"].as_str()).collect::<Vec<_>>().join(", ");
    let n = n as u64;
    if web {
        let name = r["name"].as_str().unwrap_or("package.zip").to_string();
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap_or_default()).ok_or("the package came back damaged")?;
        // The web shows no dialog, so the status line names every font left out. The download runs the continuation at once.
        let status = package_status(n, None, &package_status_note(missing, &fonts));
        return io::write_named(app, None, &name, bytes, move |app, _path| {
            app.status_with_warnings(status, &r);
            Ok(r)
        });
    }
    let folder = r["folder"].as_str().unwrap_or_default().to_string();
    // A package written at once asks, over the dialog that is still closing. A dialog open now while one written
    // in the background ends (another one) stays, and no dialog names the fonts left out, so the status line
    // names every one of them. Otherwise the dialog names them all, and the status line may cut the list short. A panel
    // in an icon column's flyout is not a dialog, and the question asks over it.
    let asks = !later || !app.dialog_has_keys();
    let listed = if asks { status_fonts(&fonts) } else { fonts.clone() };
    app.status_with_warnings(package_status(n, Some(&folder), &package_status_note(missing, &listed)), &r);
    let shown_note = package_dialog_note(missing, &fonts);
    let detail = if shown_note.is_empty() {
        crate::i18n::fmt(
            &crate::i18n::tn(n, "{n} file in {folder}. Show the package folder?", "{n} files in {folder}. Show the package folder?"),
            &[("folder", &folder)],
        )
    } else {
        crate::i18n::fmt(
            &crate::i18n::tn(n, "{n} file in {folder} {note}. Show the package folder?", "{n} files in {folder} {note}. Show the package folder?"),
            &[("folder", &folder), ("note", &shown_note)],
        )
    };
    if asks {
        ask(app, tl!("Package created"), &detail, "file.showPackage", json!({ "folder": folder }));
    }
    Ok(r)
}

/// The status bar's line for a package of `n` files written to `folder` (`None`: the web's
/// download), with `note` from [`package_status_note`] when it isn't empty. With a note and a
/// folder, the note comes before the folder and the folder ends the line. The line is English
/// (the status bar translates it when it draws it): each catalog has `@msgplural` rows for it, and
/// the folder takes the rest of the line after `) in `, so a folder name with spaces or parentheses
/// stays whole.
pub(super) fn package_status(n: u64, folder: Option<&str>, note: &str) -> String {
    let (one, other) = match (folder.is_some(), note.is_empty()) {
        (false, true) => ("Packaged {n} file", "Packaged {n} files"),
        (false, false) => ("Packaged {n} file {note}", "Packaged {n} files {note}"),
        (true, true) => ("Packaged {n} file in {folder}", "Packaged {n} files in {folder}"),
        (true, false) => ("Packaged {n} file {note} in {folder}", "Packaged {n} files {note} in {folder}"),
    };
    crate::i18n::msg_n(n, one, other, &[("folder", folder.unwrap_or_default()), ("note", note)])
}

/// Parenthetical notes in a package status (`(2 linked files not found)` …), in English,
/// joined with spaces and without a leading space (#3494). The catalogs' `@msg` and `@msgplural`
/// rows for each note, and for one or two notes in parentheses, translate them where the status
/// bar draws the line.
pub(super) fn package_status_note(missing: usize, fonts: &str) -> String {
    let missing = (missing > 0).then(|| crate::i18n::msg_n(missing as u64, "{n} linked file not found", "{n} linked files not found", &[]));
    join_notes(missing, (!fonts.is_empty()).then(|| format!("fonts not copied: {fonts}")))
}

/// The most bytes of font names a package status lists next to the dialog that names them all.
pub(super) const STATUS_FONTS: usize = 500;

/// `fonts` (names joined with `, `) as the desktop's status line lists them while the Package
/// created dialog names them all: whole, or the names that fit in [`STATUS_FONTS`] bytes followed
/// by `, …`, so the line stays short enough for the status bar to translate it.
pub(super) fn status_fonts(fonts: &str) -> String {
    if fonts.len() <= STATUS_FONTS {
        return fonts.to_string();
    }
    let mut kept = String::new();
    for name in fonts.split(", ") {
        if kept.len() + name.len() + 2 > STATUS_FONTS {
            break;
        }
        if !kept.is_empty() {
            kept.push_str(", ");
        }
        kept.push_str(name);
    }
    if kept.is_empty() { "…".to_string() } else { format!("{kept}, …") }
}

/// [`package_status_note`] in the interface language, for the dialog shown when the package is made.
pub(super) fn package_dialog_note(missing: usize, fonts: &str) -> String {
    let missing = (missing > 0).then(|| crate::i18n::tn(missing as u64, "{n} linked file not found", "{n} linked files not found"));
    join_notes(missing, (!fonts.is_empty()).then(|| crate::i18n::fmt(tl!("fonts not copied: {fonts}"), &[("fonts", fonts)])))
}

/// Each note in parentheses, joined with spaces.
fn join_notes(missing: Option<String>, fonts: Option<String>) -> String {
    [missing, fonts].into_iter().flatten().map(|note| format!("({note})")).collect::<Vec<_>>().join(" ")
}

/// `file.showPackage {folder}`: show a package folder in the file manager.
pub fn show_package(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    app.refuse_automation("file.showPackage")?;
    let folder = p.get("folder").and_then(Value::as_str).ok_or("missing `folder`")?.to_string();
    // A package is a folder: an executable, shortcut or app bundle would run, not be shown.
    if !std::path::Path::new(&folder).is_dir() || folder.to_ascii_lowercase().ends_with(".app") {
        return Err(format!("{folder} is not a package folder"));
    }
    io::open_in_app(app, "file.showPackage", &folder)?;
    Ok(json!({ "folder": folder }))
}
