//! File → Save as PDF: the Save PDF dialog, a hosted `HostedPdfExport` that the window's dialog host
//! owns. The app keeps one open record ([`SavePdfOpen`]) for it; [`pump`] runs once per frame and
//! carries out what the dialog asked for: preset changes, Custom…, Save Summary… and OK.
//!
//! The settings are the `document.exportPdf` options, so agents fill the dialog through the
//! host's JSON fields (`ui.dialog.set`). OK runs `document.exportPdf` through [`io::export_pdf`];
//! the Summary is `document.pdfSettings` for the artboards OK writes, whose export in memory runs as a
//! background job (in line on the web) while the Summary says the document is being checked, and its
//! Save Summary… writes it to a text file once that check ends (`ui.pdfSummary.save`). Opened from
//! Export As with Use Artboards off, the dialog has no Artboards group, and OK writes one page of the
//! visible art's bounds through [`io::export`]; opened from Export Selection, OK's page is the
//! selection's crop, and the Summary checks a page of all the visible art.
//!
//! The same dialog edits a preset (from Edit → PDF Presets): a name and description instead of the
//! preset and artboards, and OK saves the preset.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
pub(crate) use vectorcraft_ui_dialogs::save_pdf::SavePdfJob;

use craft::ui::contract::{Politeness, announce};
use craft::ui::dialog::{DialogHost, DialogId, StackDialog};
use craft::ui::patterns::form_dialogs::{
    HostedPdfExport, ParamResult, PdfArtboards, PdfExportAnswer, PdfExportMode, PdfExportWords, PdfPresetEvent, PresetDraft,
};
use craft::ui::patterns::presets::PresetError;
use craft::ui::runtime::env::{Label, UnitKind};
use serde_json::{Map, Value, json};
use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_doc::{Document, Unit};
use vectorcraft_engine::cmd::FlattenOptions;
use vectorcraft_engine::cmd::fileio::{SaveMode, pdf};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_pdf::{APP, ActiveProfiles, PdfSettings, check_tagged};

use super::host::{HeldOptions, open_held_with};
use crate::background::JobReply;
use crate::menus::opt_text;
use crate::{VectorcraftApp, file_asks, io};

/// The `pending` reply of a save that waits for the Save PDF dialog.
pub(crate) const PENDING: &str = "savePdf";
/// Why a Summary cannot be written without the dialog.
const NOT_OPEN: &str = "the Save PDF dialog is not open";
const WRONG_DOCUMENT: &str = "Return to the original drawing to save the PDF or its summary";

/// The open Save PDF dialog (Save PDF or the preset editor) and what the app remembers of it.
pub(crate) struct SavePdfOpen {
    /// The dialog on the window's host.
    pub(crate) id: DialogId,
    /// The save job; `None` in the preset editor.
    pub(crate) job: Option<SavePdfJob>,
    /// The saved preset the editor edits (empty: a new one).
    editing: String,
    /// The document check, with the key and file-access scope it was computed under.
    checked: Option<(egui::Id, ScopeHandle, Result<Vec<String>, String>)>,
    /// The document check still running on a worker.
    checking: Option<Checking>,
    /// The key and scope of a check that stopped before returning a result.
    stopped: Option<(egui::Id, ScopeHandle)>,
    /// A Save Summary… press waiting for the check of its settings and document.
    save_summary_for: Option<PendingSummary>,
    shown_warnings: Vec<String>,
    /// The start of a check was announced and its outcome was not, also while another section shows.
    start_announced: bool,
    /// The next outcome the Summary shows is a new one, to announce once: a check started or was refused, or another
    /// drawing was active, since the last announced outcome.
    outcome_due: bool,
    options: Value,
    /// Grows when the options or the active drawing change, so a value that comes back is still a change.
    option_generation: u64,
    /// What [`active_drawing`] gave when last looked at.
    drawing: (Option<u64>, u64),
    /// The flattener preset the dialog showed at the last pump: choosing another drops the Custom… options.
    flattener_preset: Option<String>,
}

/// Open the dialog with `params` (`document.exportPdf` options and `path?`) applied over their
/// preset. `useArtboards: false` makes the page the bounds of the visible art.
pub fn open(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    open_with(app, params, false)
}

/// [`open`], for Export Selection when `selection` (the page is the selection's crop).
pub(crate) fn open_with(app: &mut VectorcraftApp, params: &Value, selection: bool) -> Result<Value, String> {
    let document = app.session.active().ok_or("no document")?.uid;
    let art_bounds = match params.get("useArtboards") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => !b,
        Some(v) => return Err(format!("useArtboards must be true or false, not {v}")),
    };
    // The PDF settings keep no flattener options: those asked for go over the flattener preset.
    let flattener = match params.get("flattener") {
        None | Some(Value::Null) => None,
        Some(f @ Value::Object(o)) => {
            let known = serde_json::to_value(FlattenOptions::default()).unwrap_or_default();
            if let Some(k) = o.keys().find(|k| known.get(k.as_str()).is_none()) {
                return Err(format!("flattener.{k} is not a flattener option"));
            }
            Some(FlattenOptions::for_export(None, Some(f), &[]).map_err(|e| format!("flattener: {e}"))?)
        }
        Some(v) => return Err(format!("flattener must be an object of flattener options, not {v}")),
    };
    // Nor do they keep `tagged`, which the job carries to the export.
    let tagged = match params.get("tagged") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(v) => return Err(format!("tagged must be true or false, not {v}")),
    };
    let s = |k: &str| params.get(k).and_then(Value::as_str);
    let mut settings = pdf::resolve("ui.savePdfDialog", params, &app.session.prefs.pdf_presets).map_err(|e| e.to_string())?;
    if tagged {
        check_tagged(&settings).map_err(|e| e.to_string())?;
    }
    // The flattener preset shows as the list names it: the export finds a name in any case.
    if !settings.flattener_preset.trim().is_empty() {
        let name = flattener_name(&settings.flattener_preset);
        if let Some(listed) = app.session.flattener_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(&name)) {
            settings.flattener_preset = listed.name;
        }
    }
    let artboards = match (art_bounds, s("range")) {
        (true, _) => PdfArtboards::ArtBounds,
        (false, Some(range)) => PdfArtboards::Range(range.to_string()),
        (false, None) => PdfArtboards::All,
    };
    let dialog = base_dialog(app, settings).preset(listed_preset(app, s("preset"))).artboards(artboards);
    let job = SavePdfJob {
        document,
        path: s("path").map(str::to_string),
        save_mode: None,
        suggested_from: None,
        flattener,
        tagged,
        selection,
        export_as_scope: app.export_as_scope,
    };
    open_dialog(app, dialog, Some(job), String::new())
}

/// A save as PDF (`mode`) asks with the Save PDF dialog; its OK finishes the save ([`io::save_pdf`]).
pub(crate) fn open_for_save(app: &mut VectorcraftApp, params: &Value, mode: SaveMode, suggested_from: Option<String>) -> Result<Value, String> {
    open_with(app, params, false)?;
    if let Some(job) = app.save_pdf.as_mut().and_then(|o| o.job.as_mut()) {
        job.save_mode = Some(mode.command().to_string());
        job.suggested_from = suggested_from;
    }
    Ok(json!({ "pending": PENDING }))
}

/// Open the preset editor on the saved preset `name`, or on a new preset starting from `preset`
/// (default: the app default).
pub fn open_preset(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let preset = opt_text(params, "preset")?;
    let mut draft = PresetDraft::default();
    let (base, editing) = match opt_text(params, "name")? {
        Some(name) => {
            let p = app.session.prefs.pdf_presets.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()));
            let p = p.ok_or_else(|| format!("no saved PDF preset named `{name}` (built-in presets are read-only: start a new one from them)"))?;
            (draft.name, draft.description) = (p.name.clone(), p.description.clone());
            (p.name.clone(), p.name.clone())
        }
        None => {
            draft.name = app.session.new_pdf_preset_name();
            (listed_preset(app, preset), String::new())
        }
    };
    let settings = pdf::resolve("ui.savePdfDialog", &json!({ "preset": base }), &app.session.prefs.pdf_presets).map_err(|e| e.to_string())?;
    let taken = taken_names(app, &editing);
    let dialog = base_dialog(app, settings).preset(base).mode(PdfExportMode::PresetEditor).draft(draft).check_name(move |n| name_error(&taken, n));
    open_dialog(app, dialog, None, editing)
}

/// The name that the dialog's preset list has for the preset `name` (default: the app default), which the export finds in
/// any case. The dialog looks for its chosen preset by the exact name. A name that no preset has stays as it is, for
/// [`pdf::resolve`] to refuse.
fn listed_preset(app: &VectorcraftApp, name: Option<&str>) -> String {
    let name = name.unwrap_or("default");
    pdf::listed_name(name, &pdf::presets(&app.session)).unwrap_or(name).to_owned()
}

/// Why `ui.dialogReset` cannot reset the dialog `id` when it is Save PDF or the preset editor: no preset is chosen, or the
/// chosen one was deleted or renamed while the dialog was open. `None` when the preset is listed, and for another dialog.
pub(crate) fn reset_refusal(app: &VectorcraftApp, id: DialogId) -> Option<String> {
    app.save_pdf.as_ref().filter(|open| open.id == id)?;
    let fields = app.dialogs()?.with(|host| dialog_fields(host, id))?;
    let Some(chosen) = fields["preset"].as_str() else { return Some("no PDF preset is chosen".into()) };
    let listed = pdf::presets(&app.session).iter().any(|name| name == chosen);
    (!listed).then(|| format!("no saved PDF preset named `{chosen}`"))
}

/// The names a preset other than `editing` (empty: a new one) has: a built-in preset's or another saved one's.
fn taken_names(app: &VectorcraftApp, editing: &str) -> Vec<String> {
    vectorcraft_pdf::builtin_presets(APP)
        .into_iter()
        .map(|p| p.name)
        .chain(app.session.prefs.pdf_presets.iter().map(|p| p.name.clone()))
        .filter(|n| editing.is_empty() || !n.eq_ignore_ascii_case(editing.trim()))
        .collect()
}

/// Why the preset name `n` can't be used: empty, or one of `taken` (case and spaces ignored).
fn name_error(taken: &[String], n: &str) -> Option<PresetError> {
    let n = n.trim();
    if n.is_empty() {
        Some(PresetError::EmptyName)
    } else if taken.iter().any(|t| t.eq_ignore_ascii_case(n)) {
        Some(PresetError::NameTaken)
    } else {
        None
    }
}

/// The dialog for `settings` with what the document and the app tell it.
fn base_dialog(app: &VectorcraftApp, settings: PdfSettings) -> HostedPdfExport {
    let session = &app.session;
    let prefs = &session.prefs;
    let doc = session.active().map(|s| &s.doc);
    // `vectorcraft_pdf` leaves the framework's `ColorMode` out: the app names its own colour modes so.
    let color_mode = match doc.map(|d| d.color_mode) {
        Some(vectorcraft_doc::ColorMode::Cmyk) => craft::pdf::settings::ColorMode::Cmyk,
        _ => craft::pdf::settings::ColorMode::Rgb,
    };
    HostedPdfExport::new(APP, settings)
        .saved_presets(prefs.pdf_presets.clone())
        .flattener_presets(prefs.flattener_presets.iter().map(|p| p.name.clone()).collect())
        .profiles(vectorcraft_color::cms::profiles().into_iter().map(|p| p.name).collect())
        .catalog(Arc::new(ActiveProfiles::default()))
        .color_mode(color_mode)
        .length_unit(unit_kind(session.general_unit()))
        .document_bleed(doc.map_or([0.0; 4], |d| d.setup.bleed))
        .artboard_count(doc.map_or(0, |d| d.artboards.len()))
}

/// The dialog's unit kind for a document unit.
fn unit_kind(unit: Unit) -> UnitKind {
    match unit {
        Unit::Picas => UnitKind::Picas,
        Unit::Inches => UnitKind::Inches,
        Unit::Millimeters => UnitKind::Millimetres,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Pixels => UnitKind::Pixels,
        Unit::Meters => UnitKind::Metres,
        Unit::Yards => UnitKind::Yards,
        Unit::Feet => UnitKind::Feet,
        _ => UnitKind::Points,
    }
}

/// Open `dialog` on the window's host, replacing an earlier Save PDF, and record it.
fn open_dialog(app: &mut VectorcraftApp, dialog: HostedPdfExport, job: Option<SavePdfJob>, editing: String) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or("no window to show the dialog in")?;
    // The flattener preset it opens with is the one a later choice is compared with, before any frame too.
    let flattener_preset = Some(dialog.settings().flattener_preset.clone());
    let id = dialogs.with(|host| host.open(dialog));
    io::save::drop_asked(app, io::save::SaveQuestion::Options(id));
    app.save_pdf = Some(SavePdfOpen {
        id,
        job,
        editing,
        checked: None,
        checking: None,
        stopped: None,
        save_summary_for: None,
        shown_warnings: Vec::new(),
        start_announced: false,
        outcome_due: false,
        options: Value::Null,
        option_generation: 0,
        drawing: active_drawing(app),
        flattener_preset,
    });
    Ok(Value::Null)
}

/// The settings as `document.exportPdf` params. Serialization omits the passwords, which the dialog
/// holds and the export needs.
fn settings_json(s: &PdfSettings) -> Map<String, Value> {
    // A plain settings struct always serializes; an empty object only stands in for the impossible.
    let Ok(Value::Object(mut m)) = pdf::settings_value(s) else { return Map::new() };
    if let Some(Value::Object(security)) = m.get_mut("security") {
        for (key, password) in [("openPassword", &s.security.open_password), ("permissionsPassword", &s.security.permissions_password)] {
            if !password.is_empty() {
                security.insert(key.into(), json!(password));
            }
        }
    }
    m
}

/// The name of the flattener preset `name` stands for: a built-in one named by id (`high`) as its name.
fn flattener_name(name: &str) -> String {
    let name = name.trim();
    FlattenOptions::preset_label(&name.to_ascii_lowercase()).unwrap_or(name).to_string()
}

/// Carry out what the open Save PDF dialog asked for this frame.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut open) = app.save_pdf.take() else { return };
    let closed = drive(app, ctx, &mut open);
    if !closed && app.save_pdf.is_none() {
        app.save_pdf = Some(open);
    }
}

/// What the dialog filed since the last frame.
struct Filed {
    settings: Value,
    fields: Value,
    custom: bool,
    showing_summary: bool,
    save_summary: bool,
    ok: Option<PdfExportAnswer>,
}

/// One frame of [`pump`] for `open`. True once the dialog has closed.
fn drive(app: &mut VectorcraftApp, ctx: &egui::Context, open: &mut SavePdfOpen) -> bool {
    let Some(dialogs) = app.dialogs() else { return false };
    let id = open.id;
    // A refused change puts the chosen preset back before the fields are read, so it does not cancel a waiting Save Summary….
    preset_events(app, open);
    let filed = dialogs.with(|host| {
        host.get_mut_by_id::<HostedPdfExport>(id).map(|d| {
            let mut fields = d.json_fields().unwrap_or_default();
            let section = fields.as_object_mut().and_then(|fields| fields.remove("section"));
            Filed {
                settings: Value::Object(settings_json(d.settings())),
                fields,
                custom: d.take_custom_flattener(),
                showing_summary: section.as_ref().and_then(Value::as_str) == Some("summary"),
                save_summary: d.take_save_summary().is_some(),
                ok: d.take_ok(),
            }
        })
    });
    let Some(filed) = filed else {
        // Its answer is carried out already; the host keeps the result until it is taken.
        dialogs.with(|host| {
            host.take_by_id::<HostedPdfExport>(id);
        });
        io::save::drop_asked(app, io::save::SaveQuestion::Options(id));
        return true;
    };
    if filed.custom
        && let Some(job) = &open.job
    {
        let saved = super::flatten::preset_rows(app).1;
        let child = dialogs.with(|host| host.get_by_id::<HostedPdfExport>(id).map(|parent| super::flatten::custom_dialog(ctx, parent, job, &saved)));
        if let Some(child) = child {
            open_held_with(app, child, custom_ok, HeldOptions { parent: Some(id), ..HeldOptions::default() });
        }
    }
    let source = summary_source(app, open);
    // Only Summary shows the document report, which generates a PDF in memory on a worker. Editing
    // options uses the widget's own settings and range checks; Export reports its actual write result.
    let settings = open.observe_dialog_options(filed.settings, filed.fields);
    if filed.ok.is_some() {
        // The dialog stays open when OK is refused: its next check waits for this one to end.
        if let Some(checking) = &mut open.checking {
            checking.retire();
        }
        open.save_summary_for = None;
    } else if filed.save_summary {
        // The check and write may run on later frames, so keep the scope and origin of the press.
        open.save_summary_for = Some(PendingSummary {
            option_generation: open.option_generation,
            presets_revision: app.session.export_presets_revision(),
            document: app.session.active().map(|st| (st.uid, st.doc.clone())),
            scope: ScopeHandle::capture(),
            automated: app.automation_asked(),
        });
    } else if open.save_summary_for.as_ref().is_some_and(|pending| !pending.matches(app, open.option_generation)) {
        open.save_summary_for = None;
        let message = "Save Summary was canceled because the document or an option changed. Press Save Summary… again to save it.";
        app.status(message);
        announce(ctx, crate::i18n::msg(message), Politeness::Polite);
        ctx.request_repaint();
    }
    let scope = open.save_summary_for.as_ref().map_or_else(ScopeHandle::capture, |pending| pending.scope.clone());
    let (warnings, done) = if open.save_summary_for.is_some() || (filed.showing_summary && filed.ok.is_none()) {
        match &source {
            Ok(()) => match check(app, open, &settings, &scope, false, filed.save_summary) {
                Some(checked) => (worded(checked), Some(checked.map(|_| ()).map_err(str::to_owned))),
                None => (worded(Ok(&[CHECKING.to_string()])), None),
            },
            Err(e) => (worded(Err(e)), Some(Err(e.clone()))),
        }
    } else {
        // A stale check is canceled even when the Summary is hidden.
        if let Some(stale) = &open.checking
            && (stale.key != summary_key(app, open.option_generation, &settings) || !stale.scope.same_reads(&scope))
        {
            stale.cancel.cancel();
        }
        (Vec::new(), None)
    };
    // A Save Summary… whose check has ended: a failed check refuses the write, as `ui.pdfSummary.save` does.
    // While another section shows, the outcome is announced on the return to Summary.
    let outcome = done.as_ref().filter(|_| filed.showing_summary).map(Result::is_ok);
    let save_summary = done.and_then(|done| open.save_summary_for.take().map(|pending| (pending, done)));
    let words = save_summary.is_some().then(|| app.host.words().set::<PdfExportWords>());
    // Whether `show_warnings` announces the outcome this frame.
    let announced = outcome.is_some() && open.outcome_due;
    let summary = dialogs.with(|host| {
        let d = host.get_mut_by_id::<HostedPdfExport>(id)?;
        show_presets(app, open, d);
        show_warnings(open, d, warnings, outcome, Some(ctx));
        words.as_ref().map(|words| d.summary_text(words))
    });
    if let Some((PendingSummary { scope, automated, .. }, done)) = save_summary {
        // A failed check refuses the press: say why, unless the Summary announces that error this frame.
        let unannounced = done.is_err() && !announced;
        // The button is taken as a request; format its text with this frame's settings and warnings.
        let saved = done.and_then(|()| {
            let text = summary.ok_or(NOT_OPEN)?;
            scope.run(|| file_asks::as_automated(app, automated, |app| write_summary(app, Some(id), None, &text)))
        });
        if let Err(e) = saved
            && e != "cancelled"
        {
            let message = crate::i18n::message(crate::i18n::current(), &e);
            if unannounced {
                announce(ctx, &message, Politeness::Polite);
            }
            app.status(message);
        }
    }
    if let Some(answer) = filed.ok {
        let reply = match &open.job {
            Some(job) => {
                let question = io::save::SaveQuestion::Options(id);
                io::save::run_answered(app, question, true, |app| check_source(app, open).and_then(|()| write(app, job, &answer)))
            }
            None => save_preset(app, &open.editing, &answer),
        };
        // A write that asks first (the save panel, or whether to replace the file the document was opened from) closes
        // the dialog as a written one does; the question stays open, as in production.
        let answer = reply.map(|_| ()).map_err(|e| Label::from(crate::i18n::message(crate::i18n::current(), &e)));
        dialogs.with(|host| {
            if let Some(d) = host.get_mut_by_id::<HostedPdfExport>(id) {
                d.answer_ok(answer);
            }
        });
    }
    false
}

/// The active drawing, if any, with the session's count of switches, which changes when another drawing was active in
/// between, even within one command.
fn active_drawing(app: &VectorcraftApp) -> (Option<u64>, u64) {
    (app.session.active().map(|st| st.uid), app.session.activations())
}

fn check_source(app: &VectorcraftApp, open: &SavePdfOpen) -> Result<(), String> {
    if let Some(job) = &open.job
        && app.session.active().map(|doc| doc.uid) != Some(job.document)
    {
        return Err(WRONG_DOCUMENT.into());
    }
    Ok(())
}

/// Record the active drawing, then say whether the Summary can be checked for it.
fn summary_source(app: &VectorcraftApp, open: &mut SavePdfOpen) -> Result<(), String> {
    open.observe_drawing(app);
    check_source(app, open)
}

impl SavePdfOpen {
    fn observe_options(&mut self, mut fields: Value, settings: &Value) {
        // The dialog's JSON leaves out the passwords and the job's Custom… options.
        for key in ["security", "flattener"] {
            if let Some(value) = settings.get(key) {
                fields[key] = value.clone();
            }
        }
        if self.options != fields {
            self.options = fields;
            self.option_generation = self.option_generation.wrapping_add(1);
        }
    }

    /// Another drawing was active since the last look: the running check is canceled, and the next one waits for it.
    fn observe_drawing(&mut self, app: &VectorcraftApp) {
        let drawing = active_drawing(app);
        if self.drawing != drawing {
            self.drawing = drawing;
            self.option_generation = self.option_generation.wrapping_add(1);
            self.outcome_due = true;
            if let Some(checking) = &mut self.checking {
                checking.retire();
            }
        }
    }

    fn observe_dialog_options(&mut self, settings: Value, fields: Value) -> Value {
        follow_flattener_preset(self, &settings);
        let settings = with_custom(self, settings);
        let settings = with_pages(settings, &fields);
        self.observe_options(fields, &settings);
        settings
    }
}

/// Record the options and the active drawing as they are now, before the next edit or automation request can
/// restore them. A changed option or another drawing makes the check and a pending Save Summary… stale.
pub(crate) fn observe(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some(mut open) = app.save_pdf.take() else { return };
    if let Some((settings, fields)) = dialogs.with(|host| host.get_by_id::<HostedPdfExport>(open.id).map(summary_dialog_fields)) {
        open.observe_dialog_options(settings, fields);
    }
    open.observe_drawing(app);
    app.save_pdf = Some(open);
}

fn summary_dialog_fields(dialog: &HostedPdfExport) -> (Value, Value) {
    let mut fields = dialog.json_fields().unwrap_or_default();
    if let Some(fields) = fields.as_object_mut() {
        fields.remove("section");
    }
    (Value::Object(settings_json(dialog.settings())), fields)
}

/// OK of Custom…: the open save flattens with its options ([`super::flatten::apply_custom`]); when the saved preset
/// they started from is gone, Save PDF's flattener preset shows no name.
fn custom_ok(app: &mut VectorcraftApp, answer: &ParamResult) -> Result<(), String> {
    let mut open = app.save_pdf.take().ok_or(NOT_OPEN)?;
    let saved = app.session.prefs.flattener_presets.clone();
    let id = open.id;
    let dialogs = app.dialogs().ok_or(NOT_OPEN)?;
    let applied = match open.job.as_mut() {
        Some(job) => dialogs
            .with(|host| host.get_by_id::<HostedPdfExport>(id).map(|parent| super::flatten::apply_custom(job, parent, &answer.fields, &saved)))
            .unwrap_or_else(|| Err(NOT_OPEN.to_string())),
        None => Err(NOT_OPEN.to_string()),
    };
    app.save_pdf = Some(open);
    if applied? {
        let ctx = app.ui_ctx.clone().ok_or(NOT_OPEN)?;
        dialogs.with(|host| host.set_json_field(&ctx, id, "flattenerPreset", json!("")))?;
        // The blanked name is no preset choice: the options just set stay.
        if let Some(open) = app.save_pdf.as_mut() {
            open.flattener_preset = Some(String::new());
        }
        observe(app);
    }
    Ok(())
}

/// `ui.dialog.set` of a Custom… option, `flattener.<option>`, on Save PDF: its settings keep only the flattener
/// preset's name, so the option goes to the job, over the options it flattens with now. `None` for another request.
// The shortcut takes one `field` with only `dialog`, `field` and `value` keys, and a `null` `fields`, which the
// framework reads as omitted; other requests go to the framework.
pub(crate) fn dialog_set(app: &mut VectorcraftApp, params: &Value) -> Option<Result<Value, String>> {
    let field = params.get("field")?.as_str()?;
    let key = field.strip_prefix("flattener.")?;
    let known = params.as_object()?.iter().all(|(k, v)| matches!(k.as_str(), "dialog" | "field" | "value") || (k == "fields" && v.is_null()));
    if !known {
        return None;
    }
    let dialogs = app.dialogs()?;
    let saved = app.session.prefs.flattener_presets.clone();
    let open = app.save_pdf.as_mut()?;
    let id = open.id;
    let (named, name, settings) = dialogs.with(|host| {
        let d = host.get_by_id::<HostedPdfExport>(id);
        (
            craft::automation::dialogs::dialog_id(host, params) == Ok(id),
            d.map(super::flatten::preset_name),
            d.map(|d| Value::Object(settings_json(d.settings()))),
        )
    });
    let (true, Some(name), Some(settings)) = (named, name, settings) else { return None };
    // A flattener preset chosen since the last frame drops the old Custom… options before this one goes over it.
    follow_flattener_preset(open, &settings);
    let job = open.job.as_mut()?;
    let custom = job.flattener.as_ref().and_then(|f| serde_json::to_value(f).ok());
    let set = FlattenOptions::for_export(Some(&name), custom.as_ref(), &saved).and_then(|now| {
        let mut options = serde_json::to_value(now).map_err(|e| e.to_string())?;
        *options.get_mut(key).ok_or_else(|| format!("unknown field `{field}`"))? = params.get("value").cloned().unwrap_or(Value::Null);
        FlattenOptions::for_export(None, Some(&options), &[]).map_err(|e| format!("{field}: {e}"))
    });
    Some(set.map(|options| {
        job.flattener = Some(options);
        let shown = dialogs.with(|host| craft::automation::dialogs::inspect(host));
        shown
            .as_array()
            .and_then(|list| list.iter().find(|d| d["id"].as_str() == Some(id.value().to_string().as_str())))
            .cloned()
            .unwrap_or(Value::Null)
    }))
}

/// `ui.dialog.set` of a settings object (`bleed`, `marks`, `compression.color`…) on Save PDF or the preset editor,
/// the dialog `id`: the object sets only the options it holds, and the ones it leaves out keep the dialog's values. A
/// value that isn't an object is refused there. The fields are set in order, all or none, as the framework sets a
/// `fields` list. `None` for a request that sets no settings object on that dialog.
pub(crate) fn set_settings_objects(host: &mut DialogHost, ctx: &egui::Context, id: DialogId, params: &Value) -> Option<Result<(), String>> {
    let named = craft::automation::dialogs::dialog_id(host, params) == Ok(id);
    let known = params.as_object()?.keys().all(|k| matches!(k.as_str(), "dialog" | "field" | "value" | "fields"));
    if !named || !known {
        return None;
    }
    let item = |f: &Value| Some((f.get("field")?.as_str()?.to_owned(), f.get("value").cloned().unwrap_or(Value::Null)));
    let items: Vec<(String, Value)> = match params.get("fields") {
        Some(_) if params.get("field").is_some() || params.get("value").is_some() => return None,
        Some(list) => {
            list.as_array().filter(|l| l.len() <= craft::automation::dialogs::MAX_DIALOG_FIELDS)?.iter().map(item).collect::<Option<_>>()?
        }
        None => vec![item(params)?],
    };
    let settings = |host: &DialogHost| host.get_by_id::<HostedPdfExport>(id).and_then(|d| serde_json::to_value(d.settings()).ok());
    let now = settings(host)?;
    if !items.iter().any(|(field, _)| option_at(&now, field).is_some_and(Value::is_object)) {
        return None;
    }
    let before = dialog_fields(host, id);
    let passwords = host.get_by_id::<HostedPdfExport>(id).map(|d| {
        let security = &d.settings().security;
        [("security.openPassword", security.open_password.clone()), ("security.permissionsPassword", security.permissions_password.clone())]
    });
    let mut changed = false;
    for (field, value) in &items {
        let set = match settings(host).as_ref().and_then(|s| option_at(s, field)).filter(|v| v.is_object()) {
            Some(_) if !value.is_object() => Err(format!("`{field}` must be an object of options, not {value}")),
            Some(old) => {
                let mut merged = old.clone();
                merge_options(&mut merged, value);
                host.set_json_field(ctx, id, field, merged)
            }
            None => host.set_json_field(ctx, id, field, value.clone()),
        };
        if let Err(e) = set {
            // A refused field leaves the dialog as it was, so only the fields set before it go back.
            if changed {
                restore_fields(host, ctx, id, before, passwords);
            }
            return Some(Err(e));
        }
        changed = true;
    }
    Some(Ok(()))
}

/// The JSON fields of the open dialog `id`.
fn dialog_fields(host: &DialogHost, id: DialogId) -> Option<Value> {
    host.open_dialogs().into_iter().find(|d| d.id == id).and_then(|d| d.fields)
}

/// The option at the dotted `path` (`compression.color`) of the settings `settings`.
fn option_at<'a>(settings: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(settings, |at, key| at.get(key))
}

/// Set the options `over` holds on `base`, object by object; any other value replaces `base`.
fn merge_options(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(slot) => merge_options(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// Set the dialog `id`'s fields that differ from `before` back to it. The preset goes first, since choosing it
/// replaces every setting and clears the passwords. The `passwords` the dialog had, which its fields leave out, are set
/// back last when they differ.
fn restore_fields(host: &mut DialogHost, ctx: &egui::Context, id: DialogId, before: Option<Value>, passwords: Option<[(&str, String); 2]>) {
    let Some(Value::Object(before)) = before else { return };
    let preset = before.get("preset").filter(|old| dialog_fields(host, id).as_ref().and_then(|now| now.get("preset")) != Some(*old));
    if let Some(old) = preset {
        let _ = host.set_json_field(ctx, id, "preset", old.clone());
    }
    // The standard goes next, since it enables and sets other fields. A field that another one still disables is set
    // again in a later pass, once that one is back; one that stays disabled keeps its value, as the framework's own
    // rollback leaves it.
    let rest = || before.get_key_value("standard").into_iter().chain(before.iter().filter(|(k, _)| !matches!(k.as_str(), "preset" | "standard")));
    for _ in 0..3 {
        let now = dialog_fields(host, id).unwrap_or(Value::Null);
        let differ: Vec<_> = rest().filter(|(name, old)| now.get(name.as_str()) != Some(*old)).collect();
        if differ.is_empty() {
            break;
        }
        for (name, old) in differ {
            let _ = host.set_json_field(ctx, id, name, old.clone());
        }
    }
    let now = host
        .get_by_id::<HostedPdfExport>(id)
        .map(|d| [d.settings().security.open_password.clone(), d.settings().security.permissions_password.clone()]);
    for ((name, password), now) in passwords.into_iter().flatten().zip(now.into_iter().flatten()) {
        if password != now {
            let _ = host.set_json_field(ctx, id, name, Value::String(password));
        }
    }
}

/// Drop the job's Custom… flattener options when the dialog's `settings` name another flattener preset than
/// they did at the last call, and remember the one they name. When nothing was remembered yet (`None`), the call only remembers it.
fn follow_flattener_preset(open: &mut SavePdfOpen, settings: &Value) {
    let preset = settings.get("flattenerPreset").and_then(Value::as_str).map(str::to_owned);
    if open.flattener_preset.is_some()
        && open.flattener_preset != preset
        && let Some(job) = open.job.as_mut()
    {
        job.flattener = None;
    }
    open.flattener_preset = preset;
}

/// Set on the dialog `d` the app's saved PDF presets and saved flattener preset names, and whether the
/// job of `open` has Custom… flattener options, as they are now.
fn show_presets(app: &VectorcraftApp, open: &SavePdfOpen, d: &mut HostedPdfExport) {
    let prefs = &app.session.prefs;
    d.set_saved_presets(prefs.pdf_presets.clone());
    d.set_flattener_presets(prefs.flattener_presets.iter().map(|p| p.name.clone()).collect());
    d.set_custom_flattener(open.job.as_ref().is_some_and(|j| j.flattener.is_some()));
}

/// The artboards the dialog's `fields` (`artboards` and `range`) choose, as its OK names them.
fn fields_artboards(fields: &Value) -> PdfArtboards {
    let range = fields.get("range").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    match fields.get("artboards").and_then(Value::as_str) {
        Some("artBounds") => PdfArtboards::ArtBounds,
        Some("range") if !range.is_empty() => PdfArtboards::Range(range.to_owned()),
        _ => PdfArtboards::All,
    }
}

/// Add the page options of `artboards` to the export params `p`: `range`, or `useArtboards: false` for a page of the
/// art's bounds. Save PDF's OK and the Summary's document check both call it.
fn insert_pages(p: &mut Map<String, Value>, artboards: &PdfArtboards) {
    match artboards {
        PdfArtboards::Range(range) if !range.trim().is_empty() => {
            p.insert("range".into(), json!(range.trim()));
        }
        PdfArtboards::ArtBounds => {
            p.insert("useArtboards".into(), json!(false));
        }
        _ => {}
    }
}

/// The check's `settings` with the pages the dialog's `fields` choose, so the Summary checks the pages OK writes.
fn with_pages(mut settings: Value, fields: &Value) -> Value {
    if let Some(p) = settings.as_object_mut() {
        insert_pages(p, &fields_artboards(fields));
    }
    settings
}

/// The dialog's `settings` with the job's Custom… flattener options and `tagged`, as the export gets them.
fn with_custom(open: &SavePdfOpen, mut settings: Value) -> Value {
    let Some(job) = &open.job else { return settings };
    if let Some(options) = job.flattener.as_ref().and_then(|f| serde_json::to_value(f).ok()) {
        settings["flattener"] = options;
    }
    if job.tagged {
        settings["tagged"] = json!(true);
    }
    settings
}

/// Carry out the changes that the dialog of `open` made to the saved presets since the last frame. After a refused one the
/// status says why, and the dialog has the preset again that was chosen before. When the change was to delete a preset
/// that is already gone, no preset stays chosen.
fn preset_events(app: &mut VectorcraftApp, open: &SavePdfOpen) {
    let Some(dialogs) = app.dialogs() else { return };
    let events = dialogs.with(|host| host.get_mut_by_id::<HostedPdfExport>(open.id).map(HostedPdfExport::take_preset_events));
    for event in events.into_iter().flatten() {
        let deleted = if let PdfPresetEvent::Deleted(name) = &event { Some(name.clone()) } else { None };
        let Err(e) = preset_event(app, event) else { continue };
        app.status(e);
        if deleted.is_some_and(|name| !pdf::presets(&app.session).contains(&name)) {
            continue;
        }
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut_by_id::<HostedPdfExport>(open.id) {
                choose_previous(open, dialog);
            }
        });
    }
}

/// Carry out a change the dialog made to the saved presets.
fn preset_event(app: &mut VectorcraftApp, event: PdfPresetEvent) -> Result<(), String> {
    let (command, params) = match event {
        PdfPresetEvent::Saved(preset) => {
            let mut p = settings_json(&preset.settings);
            p.insert("name".into(), json!(preset.name));
            p.insert("description".into(), json!(preset.description));
            ("pdf.preset.save", Value::Object(p))
        }
        PdfPresetEvent::Renamed { from, to, .. } => {
            // Without a preset of that name, the command would save a new one on the app default's settings.
            if !app.session.prefs.pdf_presets.iter().any(|preset| preset.name == from) {
                return Err(format!("no saved PDF preset named `{from}`"));
            }
            ("pdf.preset.save", json!({ "name": from, "newName": to }))
        }
        PdfPresetEvent::Deleted(name) => ("pdf.preset.delete", json!({ "name": name })),
        _ => return Ok(()),
    };
    app.run(command, params).map(|_| ())
}

/// Choose the preset again that the `dialog` had at the last look, also one that is deleted by now. The dialog chooses the
/// new name, or none after a Delete, before [`preset_event`] runs. The options and the passwords stay.
fn choose_previous(open: &SavePdfOpen, dialog: &mut HostedPdfExport) {
    let Some(previous) = open.options["preset"].as_str() else { return };
    // `HostedPdfExport::preset` sets only the name, and takes the dialog by value.
    let own = std::mem::replace(dialog, HostedPdfExport::new(APP, PdfSettings::default()));
    *dialog = own.preset(previous);
}

/// The preset editor's OK: `pdf.preset.save`, then back to Edit → PDF Presets on it.
fn save_preset(app: &mut VectorcraftApp, editing: &str, answer: &PdfExportAnswer) -> Result<Value, String> {
    let draft = answer.draft.as_ref().ok_or("the preset editor gave no name")?;
    // The editor's OK is off on such a name; an OK by automation is refused here.
    match name_error(&taken_names(app, editing), &draft.name) {
        Some(PresetError::NameTaken) => return Err("A preset with this name already exists.".into()),
        Some(_) => return Err("This name can't be used.".into()),
        None => {}
    }
    let mut p = settings_json(&answer.result.options);
    p.insert("description".into(), json!(draft.description));
    if editing.is_empty() {
        p.insert("name".into(), json!(draft.name));
    } else {
        p.insert("name".into(), json!(editing));
        p.insert("newName".into(), json!(draft.name));
    }
    let r = app.run("pdf.preset.save", Value::Object(p))?;
    super::pdf_presets::open(app, r["name"].as_str())?;
    Ok(r)
}

/// Write the file (a PDF copy, or the PDF a Save As / Save a Copy asked for); the dialog stays open
/// when that fails (bad range, cancelled save…).
fn write(app: &mut VectorcraftApp, job: &SavePdfJob, answer: &PdfExportAnswer) -> Result<Value, String> {
    let mut p = settings_json(&answer.result.options);
    insert_pages(&mut p, &answer.result.artboards);
    if let Some(path) = &job.path {
        p.insert("path".into(), json!(path));
    }
    if let Some(flattener) = &job.flattener {
        p.insert("flattener".into(), serde_json::to_value(flattener).map_err(|e| e.to_string())?);
    }
    if job.tagged {
        p.insert("tagged".into(), json!(true));
    }
    let art_bounds = answer.result.artboards == PdfArtboards::ArtBounds;
    let p = Value::Object(p);
    let scope = job.export_as_scope.map(|_| super::export_as::Scope::new(app, !art_bounds));
    super::export_as::scoped(app, scope, |app| match job.save_mode.as_deref().and_then(SaveMode::of) {
        Some(mode) => io::save_pdf_with(app, mode, p, job.suggested_from.as_deref()),
        None if art_bounds => export_art(app, p, job.selection),
        None => io::export_pdf(app, p),
    })
}

/// A page of the art's bounds (Export As with Use Artboards off), or of the selection's crop
/// (Export Selection): written as Export As writes other formats ([`io::export`]), with the
/// dialog's options and a saved preset written out.
fn export_art(app: &mut VectorcraftApp, mut p: Value, selection: bool) -> Result<Value, String> {
    let path = p.as_object_mut().and_then(|o| o.remove("path")).and_then(|v| v.as_str().map(str::to_string));
    let p = pdf::expand_preset(&app.session, "file.exportAs", &p).map_err(|e| e.to_string())?.into_owned();
    io::export(app, Some("pdf"), path, &super::export_as::exported(selection, p))
}

/// What the Summary's warnings say while the document check runs.
const CHECKING: &str = "Checking the document…";
/// Why a document check gave no result.
const CHECK_STOPPED: &str = "the document check stopped before it finished";

/// The command whose check [`check`] runs, and whose name its errors carry.
const SUMMARY_COMMAND: &str = "document.pdfSettings";

/// A document check running on a worker for the fields, document and presets of `key`. Dropping it cancels
/// the check, and its result is not read; the next check waits for a worker already in the encoder.
struct Checking {
    key: egui::Id,
    scope: ScopeHandle,
    result: mpsc::Receiver<Result<Vec<String>, String>>,
    cancel: CancelToken,
    /// Canceled by OK or by another drawing: every later check, the command's too, waits for this one to end.
    retired: bool,
    /// Set by the worker as it starts, or by a drop before that: a worker that finds it set runs no encoder.
    claimed: Arc<AtomicBool>,
    /// Where a drop leaves the result of a worker already in the encoder.
    settling: SettlingChecks,
}

/// The results of Summary checks dropped while their worker was in the encoder, kept across Save PDF dialogs: no
/// check starts until they end, so two checks never encode at once.
#[derive(Clone, Default)]
pub(crate) struct SettlingChecks(Arc<Mutex<Vec<CheckResult>>>);

/// Where the result of a Summary check arrives: its warnings, or the error that stopped it.
type CheckResult = mpsc::Receiver<Result<Vec<String>, String>>;

impl SettlingChecks {
    /// Whether every dropped check has ended. With `wait`, waits for them to end first.
    fn settled(&self, wait: bool) -> bool {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if wait {
            for result in running.drain(..) {
                let _ = result.recv();
            }
        }
        running.retain(|result| matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
        running.is_empty()
    }
}

impl Checking {
    fn retire(&mut self) {
        self.retired = true;
        self.cancel.cancel();
    }
}

/// A Save Summary… press waiting for the check of its settings and document.
struct PendingSummary {
    option_generation: u64,
    /// The saved PDF and flattener presets' revision at the press: a change counts even when a later one undoes it.
    presets_revision: u64,
    document: Option<(u64, Arc<Document>)>,
    /// The file-access scope for a new check and the write.
    scope: ScopeHandle,
    /// Automation pressed the button ([`VectorcraftApp::automation_asked`]): the write runs as its.
    automated: bool,
}

impl PendingSummary {
    /// Whether the fields, presets and document content still match the press, allowing font relayout.
    fn matches(&self, app: &VectorcraftApp, option_generation: u64) -> bool {
        self.option_generation == option_generation
            && self.presets_revision == app.session.export_presets_revision()
            && match (&self.document, app.session.active()) {
                (Some((uid, doc)), Some(st)) => *uid == st.uid && st.same_content(doc),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        // A worker that has not started runs no encoder; the result of one still running is kept until it ends. It is
        // kept before the cancel, so the worker cannot end in between.
        if self.claimed.swap(true, Ordering::AcqRel) && matches!(self.result.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            let (_, ended) = mpsc::channel();
            let result = std::mem::replace(&mut self.result, ended);
            self.settling.0.lock().unwrap_or_else(PoisonError::into_inner).push(result);
        }
        self.cancel.cancel();
    }
}

/// The document's warnings for `settings` (`document.pdfSettings` with an export in memory), kept
/// until a field, the document, the saved PDF or flattener presets, the color settings in use, the loaded color
/// profiles, the installed plug-ins or the available fonts change, or the caller needs a scope with different read
/// access. The export runs on a worker: `None` while it runs, unless `wait`, which waits for the current check. A stale
/// check is canceled and its result dropped. The frame waits for it to end before starting another. A caller with `wait`
/// can replace a stale worker that has not started at once; it waits for one already in the encoder, and for one that
/// OK or another drawing canceled. A check dropped by a closed dialog is waited for the same way. `None` also when fonts or
/// a color profile arrived or the color settings or plug-ins changed before the check ended, with a result or without
/// one: the next call checks again.
fn check<'a>(
    app: &VectorcraftApp,
    open: &'a mut SavePdfOpen,
    settings: &Value,
    scope: &ScopeHandle,
    wait: bool,
    pressed: bool,
) -> Option<Result<&'a [String], &'a str>> {
    let key = summary_key(app, open.option_generation, settings);
    // After a worker stops, keep showing the error for this key and scope. Only a new press, the
    // command, or a change of key or scope retries, so repeated failures cannot drive a repaint loop.
    if !pressed && !wait && open.stopped.as_ref().is_some_and(|(k, s)| *k == key && s.same_reads(scope)) {
        return Some(Err(CHECK_STOPPED));
    }
    open.stopped = None;
    if open.checked.as_ref().is_some_and(|(k, s, _)| *k != key || !s.same_reads(scope)) {
        open.checked = None;
    }
    if open.checked.is_none() {
        // A canceled check is stale even when the fields are back to its own: it may end without a result.
        if let Some(stale) = open.checking.as_ref().filter(|c| c.key != key || !c.scope.same_reads(scope) || c.cancel.is_cancelled()) {
            if !wait {
                stale.cancel.cancel();
                if matches!(stale.result.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return None;
                }
            } else if stale.retired {
                let _ = stale.result.recv();
            }
            // Dropping it cancels the worker; one already in the encoder is waited for below.
            open.checking = None;
        }
        // A check this dialog or a closed one dropped while it was encoding ends before another starts.
        if open.checking.is_none() && !app.pdf_checks_settling.settled(wait) {
            return None;
        }
        if open.checking.is_none() {
            open.outcome_due = true;
            match scope.clone().run(|| start_check(app, key, settings)) {
                Ok(checking) => open.checking = Some(checking),
                Err(e) => open.checked = Some((key, scope.clone(), Err(e))),
            }
        }
        if let Some(c) = &open.checking {
            let received = match (wait, c.result.try_recv()) {
                (_, Ok(r)) => Ok(r),
                (true, Err(mpsc::TryRecvError::Empty)) => c.result.recv(),
                (false, Err(mpsc::TryRecvError::Empty)) => return None,
                (_, Err(mpsc::TryRecvError::Disconnected)) => Err(mpsc::RecvError),
            };
            let (key, scope) = (c.key, c.scope.clone());
            open.checking = None;
            match received {
                Ok(result) => open.checked = Some((key, scope, result)),
                Err(_) => open.stopped = Some((key, scope)),
            }
        }
        if summary_key(app, open.option_generation, settings) != key {
            open.checked = None;
            open.stopped = None;
            if let Some(ctx) = &app.ui_ctx {
                ctx.request_repaint();
            }
            return None;
        }
        if open.stopped.is_some() {
            return Some(Err(CHECK_STOPPED));
        }
    }
    open.checked.as_ref().map(|(_, _, r)| r.as_ref().map(Vec::as_slice).map_err(String::as_str))
}

/// Start the check of the document for `settings`, the fields of `key`, on a worker. Validate the options
/// and snapshot the document here. The worker checks for cancellation before encoding and reports errors
/// found while writing the PDF, such as an artboard range outside the document.
fn start_check(app: &VectorcraftApp, key: egui::Id, settings: &Value) -> Result<Checking, String> {
    let check = pdf::document_check(&app.session, SUMMARY_COMMAND, settings).map_err(|e| e.to_string())?;
    let (tx, result) = mpsc::channel();
    let stop = CancelToken::new();
    let token = stop.clone();
    let reply = JobReply::new(tx, app.ui_ctx.clone());
    // The automation roots in force here are in force there, as for a background export.
    let scope = ScopeHandle::capture();
    let worker_scope = scope.clone();
    let claimed = Arc::new(AtomicBool::new(false));
    let claim = claimed.clone();
    let job = move || {
        // Dropped before it started: the reply closes without a result.
        if claim.swap(true, Ordering::AcqRel) {
            return;
        }
        let warnings = worker_scope
            .run(|| {
                vectorcraft_engine::guard::catch_panic(|| {
                    cancel::scope(&token, None, || {
                        cancel::check().map_err(|e| e.to_string())?;
                        check.warnings().map_err(|e| e.to_string())
                    })
                })
            })
            .unwrap_or_else(|msg| Err(format!("internal error: {msg} (please report this bug)")));
        reply.send(warnings);
    };
    app.jobs().spawn("pdf-summary", Box::new(job));
    Ok(Checking { key, scope, result, cancel: stop, retired: false, claimed, settling: app.pdf_checks_settling.clone() })
}

/// The stamp of what [`check`] reads: the option generation and settings, the active document and its revision, the
/// revision of the saved PDF presets (which `preset` can name) and flattener presets (which
/// `flattenerPreset` can name), the color settings in use, the loaded color profiles (which
/// `output.destination` and `output.outputIntent` can name) and the installed plug-ins (whose effects make
/// the art that is written; [`crate::panels::picture_key`]) and the available fonts (which decide what is embedded or
/// outlined).
fn summary_key(app: &VectorcraftApp, option_generation: u64, settings: &Value) -> egui::Id {
    let document = app.session.active().map(|s| (s.uid, s.revision));
    let presets = app.session.export_presets_revision();
    let shared = (crate::panels::picture_key(), vectorcraft_text::FontDb::global().generation());
    egui::Id::unique((option_generation, settings.to_string(), document, presets, shared))
}

/// The pump runs after the dialog paints. Repaint when the next frame will show different warnings.
/// Announce when the check starts, then once announce its `outcome`: its successful completion, or the error shown
/// in the Summary, also when no frame showed the check running, as on the web. `None` while the check runs or the
/// Summary is hidden.
fn show_warnings(open: &mut SavePdfOpen, dialog: &mut HostedPdfExport, warnings: Vec<String>, outcome: Option<bool>, ctx: Option<&egui::Context>) {
    let changed = warnings != open.shown_warnings;
    if changed {
        dialog.set_host_warnings(warnings.clone());
        open.shown_warnings = warnings;
    }
    let Some(ctx) = ctx else { return };
    if changed && open.shown_warnings == worded(Ok(&[CHECKING.to_string()])) {
        if !std::mem::replace(&mut open.start_announced, true) {
            announce(ctx, tl!("Checking the document for the Summary."), Politeness::Polite);
        }
    } else if let Some(succeeded) = outcome
        && std::mem::take(&mut open.outcome_due)
    {
        open.start_announced = false;
        let error = open.shown_warnings.first().filter(|_| !succeeded);
        let ended = error.map_or(tl!("The document check finished. The Summary lists its warnings."), String::as_str);
        announce(ctx, ended, Politeness::Polite);
    }
    if changed {
        ctx.request_repaint();
    }
}

/// The host warnings of a document check: its warnings, or the error that refused it, in the
/// interface language.
fn worded(checked: Result<&[String], &str>) -> Vec<String> {
    let lang = crate::i18n::current();
    match checked {
        Ok(warnings) => warnings.iter().map(|w| crate::i18n::message(lang, w)).collect(),
        Err(e) => vec![crate::i18n::message(lang, e)],
    }
}

/// The UI command that writes the Summary to a text file.
pub(crate) const SAVE_SUMMARY: &str = "ui.pdfSummary.save";

/// Is a dialog with the Summary open (Save PDF, or the preset editor)?
pub(crate) fn summary_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<HostedPdfExport>()))
}

/// `ui.pdfSummary.save {path}`: write the open Save PDF dialog's (or preset editor's) Summary as
/// text to `path` (the web downloads it under the path's file name). The check of the document is
/// the one the dialog shows when it used the same read access as the command. The command waits for
/// its check to finish and refuses the write if it fails. The Summary uses the dialog's flattener
/// preset and the saved presets as they are now, as the next frame would show them, even when they
/// changed since the last frame. The dialog stays open and the document is not changed → `{path, bytes}`.
/// A missing, empty or non-string `path` is an error that writes nothing.
pub(crate) fn save_summary(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let key = "path";
    let path = match p.get(key) {
        None | Some(Value::Null) => return Err("missing `path`".into()),
        Some(Value::String(s)) if s.trim().is_empty() => return Err("path is empty".into()),
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(format!("`{key}` must be a string")),
    };
    let mut open = app.save_pdf.take().ok_or(NOT_OPEN)?;
    let text = summary_of(app, &mut open);
    if app.save_pdf.is_none() {
        app.save_pdf = Some(open);
    }
    write_summary(app, None, path, &text?)
}

/// How many checks [`check_now`] runs when the fonts, the color profiles or the color settings keep changing during them.
const MAX_CHECKS: usize = 4;

/// Lays out the document's type in the fonts there are now, as the next frame would, the fonts the watch of the
/// installed ones found included.
fn lay_out_in_fonts_now(app: &mut VectorcraftApp) {
    app.follow_fonts();
    app.session.poll_fonts();
}

/// The warnings of the document for `settings`, waiting for the check. A font scan or a color profile that arrives
/// during the wait, or a change of the color settings or the plug-ins, makes the result stale, so the document is laid
/// out and checked again. So does one that arrived after the document was laid out and before its check started: the
/// document is laid out again before its result counts.
fn check_now(app: &mut VectorcraftApp, open: &mut SavePdfOpen, settings: &Value) -> Result<Vec<String>, String> {
    let scope = ScopeHandle::capture();
    lay_out_in_fonts_now(app);
    let mut key = summary_key(app, open.option_generation, settings);
    for _ in 0..MAX_CHECKS {
        let checked = check(app, open, settings, &scope, true, false).map(|r| r.map(<[String]>::to_vec).map_err(str::to_owned));
        lay_out_in_fonts_now(app);
        let checked_key = std::mem::replace(&mut key, summary_key(app, open.option_generation, settings));
        if let Some(checked) = checked
            && checked_key == key
        {
            return checked;
        }
    }
    // The Summary keeps showing this error for the same read access until a press, the command or a later change checks
    // again.
    open.checked = None;
    open.stopped = Some((key, scope));
    Err(CHECK_STOPPED.into())
}

/// The Summary text of the open dialog `open`, after the document check; the dialog shows the check's
/// result, its error included.
fn summary_of(app: &mut VectorcraftApp, open: &mut SavePdfOpen) -> Result<String, String> {
    summary_source(app, open)?;
    let Some(dialogs) = app.dialogs() else { return Err(NOT_OPEN.into()) };
    let id = open.id;
    let not_open = || NOT_OPEN.to_string();
    let (settings, fields) = dialogs.with(|host| host.get_by_id::<HostedPdfExport>(id).map(summary_dialog_fields)).ok_or_else(not_open)?;
    let settings = open.observe_dialog_options(settings, fields);
    let checked = check_now(app, open, &settings);
    let warnings = worded(checked.as_deref().map_err(String::as_str));
    let words = app.host.words().set::<PdfExportWords>();
    dialogs
        .with(|host| {
            host.get_mut_by_id::<HostedPdfExport>(id).map(|d| {
                show_presets(app, open, d);
                // While another section shows, the outcome is announced on the return to Summary.
                let showing_summary = d.json_fields().is_some_and(|fields| fields["section"] == "summary");
                let outcome = showing_summary.then_some(checked.is_ok());
                show_warnings(open, d, warnings, outcome, app.ui_ctx.as_ref());
                checked.map(|_| d.summary_text(&words))
            })
        })
        .ok_or_else(not_open)?
}

/// Write the Summary's `text` (UTF-8) to `path`, else to a picked `<document> PDF Summary.txt`
/// next to the document → `{path, bytes}`; a failed write is told over the dialog `over`, the one it was asked from.
fn write_summary(app: &mut VectorcraftApp, over: Option<DialogId>, path: Option<String>, text: &str) -> Result<Value, String> {
    let stem = app.session.active().map_or_else(|| "Untitled".into(), |d| d.save_stem());
    let (name, bytes) = (format!("{stem} PDF Summary.txt"), text.len());
    let saved = move |app: &mut VectorcraftApp, path: String| {
        app.status(format!("Saved {path}"));
        Ok(json!({ "path": path, "bytes": bytes }))
    };
    match over {
        Some(parent) => io::write_named_over(app, parent, path, &name, text.as_bytes().to_vec(), saved),
        None => io::write_named(app, path, &name, text.as_bytes().to_vec(), saved),
    }
}

#[cfg(test)]
mod tests;
