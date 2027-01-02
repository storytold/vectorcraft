//! The generic parameter dialog (`ui.paramDialog`): edits a command's parameters and runs it on OK, with the
//! fixed ones (`__params`, not shown) added. One row per parameter the command takes, its kind from the value the
//! dialog opens with; the tables below say which are distances, choices and in what order.

use std::{ops::Range, sync::Arc};

use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{
    Dialog, DialogId, DialogOutput, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id,
};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::{Env, Label, LengthUnits, UnitKind};
use craft::ui::runtime::measure;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::words::CommonWords;
use craft::ui::sections::{DialogRole, FooterBar, FooterButton};
use craft::ui::style::TypeRole;
use craft::ui::text::NumberField;
use serde_json::{Map, Value};
use vectorcraft_doc::{NodeId, NodeKind, RepeatKind};
use vectorcraft_engine::file_access::ScopeHandle;

use super::centerline_preview::CenterlinePreview;
use super::form::{self, RecordedColors};
use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use super::preview::LivePreview;
use super::row_color::ColorForm;
use crate::VectorcraftApp;
use crate::i18n::Lang;

/// A document's place in its history: its uid, its revert count and its undo step (`History::step`).
pub(crate) type UndoStep = (u64, u64, (u64, u64));

/// The make Cancel undoes: its document's place in history after the make, the journal entries the make added and
/// the make's command id, for taking it and Cancel's Undo back out of the journal.
struct CancelUndo {
    step: UndoStep,
    /// The make left the document as it was and recorded no undo step: Cancel takes only its journal entry back.
    unchanged: bool,
    journal: Range<usize>,
    /// The journal's rewrite count after the make. `journal` names the make's entries only while the count is the same.
    rewrites: u64,
    /// The recording in progress when the repeat was made, if any.
    recording: Option<u64>,
    /// Stop Playing/Recording put the steps of `recording`, the make among them, in an Action.
    in_action: bool,
    command: String,
}

/// The open parameter dialog and what it keeps between frames.
#[derive(Default)]
pub(crate) struct CommandDialog {
    open: Option<Open>,
}

impl CommandDialog {
    pub(crate) fn owner(&self) -> Option<(DialogId, u64)> {
        let open = self.open.as_ref()?;
        open.doc.map(|(uid, _)| (open.id, uid))
    }

    /// The open dialog's heading, in English, as the menu item gave it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn label(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.label.as_str())
    }

    /// The open dialog's id.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn id(&self) -> Option<DialogId> {
        self.open.as_ref().map(|o| o.id)
    }
}

/// One open parameter dialog.
struct Open {
    id: DialogId,
    command: String,
    /// The heading, in English, as the menu item gave it.
    label: String,
    /// The values the dialog opened with: they give each row its kind and its first value.
    opening: Map<String, Value>,
    /// The colors in `opening`, which the preview and OK keep until their rows are edited.
    recorded: RecordedColors,
    /// Type on a Path Options: the spacing read from the selection when it falls outside the command's range.
    selected_spacing: Option<f64>,
    /// The fixed parameters (`__params`) sent with the dialog's own.
    fixed: Map<String, Value>,
    /// The file access of the caller that sent the fixed parameters, which can name a file: the command keeps to it
    /// whoever answers the dialog. `None` without fixed parameters.
    fixed_scope: Option<ScopeHandle>,
    /// Area Type Options: the Row Gutter as it opened on rows without a gutter of their own, while it is still that.
    linked: Option<f64>,
    previews: bool,
    preview: LivePreview,
    /// Centerline: the trace its preview waits for.
    centerline: CenterlinePreview,
    /// Set Role Swatch: the role the Swatch row was last filled for.
    filled_for: Option<String>,
    /// The uid of the document whose objects the dialog edits and its revert count when the dialog opened.
    doc: Option<(u64, u64)>,
    /// The document that must be the active one and is checked for File > Revert, with its revert count when the
    /// dialog opened: `doc`, or the active document for a dialog that previews.
    reverts_of: Option<(u64, u64)>,
    /// The document's history restore count when Repeat Options or a Repeater geometry save dialog opened.
    history_restores: Option<u64>,
    /// The document's rollback count when a Repeater geometry save dialog opened.
    rollbacks: Option<u64>,
    /// The selected repeats and their kinds when Repeat Options opened.
    repeat_targets: Option<RepeatTargets>,
    /// The edit Cancel also undoes ([`cancel_undoes`]) and its journal information.
    undoes: Option<CancelUndo>,
    /// Names this dialog's own open among reopenings of the same command, for its OK and Cancel.
    token: Arc<()>,
}

/// What the rows are built against: the document's colour model and its length units.
#[derive(Clone, Copy)]
pub(super) struct Setting {
    cmyk: bool,
    units: LengthUnits,
    /// Hairline Slivers' widths: the stroke unit (Preferences › Units › Stroke), or points when
    /// that unit's field rounds the narrowest width to 0.
    sliver_units: LengthUnits,
    /// The Type and Stroke units (Preferences › Units), for a recorded step's rows ([`step_units`]).
    type_units: LengthUnits,
    stroke_units: LengthUnits,
}

impl Setting {
    pub(super) fn of(app: &VectorcraftApp) -> Self {
        Self {
            cmyk: app.session.active().is_some_and(|s| s.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk),
            // PLAN: assumed `canvas::rulers::general_lengths(&VectorcraftApp) -> LengthUnits` (cv.B5)
            units: crate::canvas::rulers::general_lengths(app),
            sliver_units: crate::canvas::rulers::lengths(app, sliver_unit(app.session.stroke_unit())),
            type_units: crate::canvas::rulers::type_lengths(app),
            stroke_units: crate::canvas::rulers::stroke_lengths(app),
        }
    }

    /// The length units of `command`'s distance rows.
    fn units_for(self, command: &str) -> LengthUnits {
        match command {
            "object.path.cleanUp" | "select.object.hairlineSlivers" => self.sliver_units,
            _ => self.units,
        }
    }
}

/// The unit Hairline Slivers' widths show in for the stroke unit `stroke`: `stroke`, or points
/// when `stroke` rounds the narrowest width to 0.
fn sliver_unit(stroke: vectorcraft_doc::Unit) -> vectorcraft_doc::Unit {
    if stroke.number(*vectorcraft_engine::HAIRLINE_SLIVER_WIDTH_RANGE.start()) == "0" { vectorcraft_doc::Unit::Points } else { stroke }
}

/// Opens the parameter dialog of `command`, headed `label`, on `params` (a menu item's own values, `__params` for the
/// fixed ones, `__rowGutterLinked` for Area Type Options' linked Row Gutter and `__doc` for the uid of the document
/// whose objects the dialog edits). Repeat Options and Repeater geometry save dialogs record the document's history
/// restore count and default to the active document. Repeater geometry save dialogs also record the document's
/// rollback count. Repeat Options always edits the selected repeats (it refuses `__params`) and also records its
/// targets and repeat kinds for Preview and OK.
pub(crate) fn open(app: &mut VectorcraftApp, command: &str, label: &str, params: Map<String, Value>) -> Result<Value, String> {
    open_with_spacing(app, command, label, params, None)
}

/// Opens Type on a Path Options with the values queried from the selection.
pub(crate) fn open_path_options(app: &mut VectorcraftApp, label: &str, params: Map<String, Value>) -> Result<Value, String> {
    let spacing = params.get("spacing").and_then(Value::as_f64).filter(|v| !(-1000.0..=1000.0).contains(v));
    open_with_spacing(app, "type.pathOptions", label, params, spacing)
}

fn open_with_spacing(
    app: &mut VectorcraftApp,
    command: &str,
    label: &str,
    mut params: Map<String, Value>,
    selected_spacing: Option<f64>,
) -> Result<Value, String> {
    let doc = match params.remove("__doc") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or("`__doc` must be a document id")?),
    };
    let fixed = match params.remove("__params") {
        Some(_) if command == "object.repeat.options" => {
            return Err("Repeat Options edits the selected repeats and takes no `__params`".into());
        }
        Some(Value::Object(m)) => m,
        Some(_) => return Err("`__params` must be an object".into()),
        None => Map::new(),
    };
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let linked = params.remove("__rowGutterLinked").and_then(|v| v.as_f64());
    if command == "object.repeat.options"
        && let Some(uid) = doc
        && app.session.active().is_none_or(|st| st.uid != uid)
    {
        return Err(tl!("Activate the target document before opening this dialog.").into());
    }
    let repeat_targets = match command {
        "object.repeat.options" => Some(repeat_targets(app).ok_or_else(|| tl!("Select a repeat to open Repeat Options.").to_owned())?),
        _ => None,
    };
    // Keep the current dialog in place until the new request passes validation.
    cancel_open_preview(app);
    app.command_dialog.open = None;
    let guard_rollbacks = command == "object.repeater.geometry.save";
    let guard_history = repeat_targets.is_some() || guard_rollbacks;
    let doc = doc.or_else(|| app.session.active().filter(|_| guard_history).map(|st| st.uid));
    let doc = doc.map(|uid| {
        let reverts = app.session.documents().iter().find(|st| st.uid == uid).map_or(0, |st| st.reverts);
        (uid, reverts)
    });
    let guarded_doc = doc.filter(|_| guard_history).and_then(|(uid, _)| app.session.documents().iter().find(|st| st.uid == uid));
    let history_restores = guarded_doc.map(|st| st.history_restores);
    let rollbacks = guarded_doc.filter(|_| guard_rollbacks).map(|st| st.rollbacks);
    params.retain(|k, _| !k.starts_with("__"));
    if matches!(command, "object.repeat.grid" | "object.repeat.options") {
        for key in ["rows", "cols"] {
            if let Some(value) = params.get_mut(key)
                && let Some(count) = value.as_f64()
            {
                *value = form::typed_number(count.trunc().clamp(1.0, 500.0));
            }
        }
    }
    let previews = if repeat_targets.is_some() { first_selected_previews(app) } else { previews(command) };
    let reverts_of = doc.or_else(|| app.session.active().filter(|_| previews).map(|st| (st.uid, st.reverts)));
    let setting = Setting::of(app);
    let rows = command_params(command, &params, setting);
    let fields = form::fields_in(color_form(command), &rows, &params);
    let recorded = RecordedColors::of(color_form(command), &rows, &params);
    let token = Arc::new(());
    let canvas = preview_canvas(app);
    let ok_token = token.clone();
    let cancel_token = token.clone();
    let options = HeldOptions { cancel: Some(Box::new(move |app: &mut VectorcraftApp| cancel(app, &cancel_token))), ..Default::default() };
    let fixed_scope = (!fixed.is_empty()).then(ScopeHandle::capture_roots);
    let ok_scope = fixed_scope.clone();
    let id = if command == ROTATE_BOUNDING_BOX && params.len() == 1 && params.get("angle").is_some_and(Value::is_number) {
        let opening_angle = params.get("angle").and_then(Value::as_f64).unwrap_or(0.0);
        let dialog = RotateBoundingBoxDialog::new(command, heading_label(label), opening_angle);
        open_held_with(
            app,
            dialog,
            move |app, angle| {
                let mut fields = DialogFields::new();
                fields.set("angle", FieldValue::Number(*angle));
                within(ok_scope.clone(), || confirm(app, &ok_token, &fields).map(|_| ()))
            },
            options,
        )
        .ok_or("no window")?
    } else {
        let dialog = {
            let (key, heading, opening) = (command.to_string(), heading_label(label), params.clone());
            HostedParamDialog::command(&ctx, command, fields, move |fields| {
                ParamDialog::command(key.clone(), heading.clone(), command_params(&key, &opening, setting))
                    .previews_on(previews, canvas)
                    .values(Bind::bound(fields))
            })
            // The Preview box starts off, as production's dialogs did (#5360).
            .preview_off()
        };
        open_held_with(app, dialog, move |app, answer| within(ok_scope.clone(), || confirm(app, &ok_token, &answer.fields).map(|_| ())), options)
            .ok_or("no window")?
    };
    app.command_dialog.open = Some(Open {
        id,
        command: command.to_string(),
        label: label.to_string(),
        opening: params,
        recorded,
        selected_spacing,
        fixed,
        fixed_scope,
        linked,
        previews,
        preview: LivePreview::default(),
        centerline: CenterlinePreview::default(),
        filled_for: None,
        doc,
        reverts_of,
        history_restores,
        rollbacks,
        repeat_targets,
        undoes: None,
        token,
    });
    Ok(Value::Null)
}

/// Takes the open dialog's live preview off its document and leaves the dialog open. A make that opens Repeat Options
/// calls it first: an edit made on that preview would go away with it when the new dialog opens.
pub(crate) fn cancel_open_preview(app: &mut VectorcraftApp) {
    let Some(mut open) = app.command_dialog.open.take() else { return };
    open.centerline.stop(app);
    if on_document(app, &open) && !reverted(app, &open) {
        std::mem::take(&mut open.preview).cancel(app);
    }
    app.command_dialog.open = Some(open);
}

/// The active document's history position outside an undo group. Extending a group's existing
/// undo step also changes its serial, so a new serial alone would not identify a standalone edit.
pub(crate) fn standalone_undo_step(app: &VectorcraftApp) -> Option<UndoStep> {
    app.session.active().filter(|st| st.undo_group.is_none()).map(|st| (st.uid, st.reverts, st.history.step()))
}

/// Makes Cancel in the open dialog also undo the make that opened it, when the make recorded an undo step of its own
/// in the same document: `before` and `after` are [`standalone_undo_step`] around the make. Cancel undoes it only while
/// that document is active and the step is still its last one. A dialog that replaces this one keeps the make. A make
/// that left the document `unchanged` recorded no step: a step between `before` and `after` is typing that it ended,
/// which Cancel keeps.
pub(crate) fn cancel_undoes(
    app: &mut VectorcraftApp,
    before: Option<UndoStep>,
    after: Option<UndoStep>,
    unchanged: bool,
    journal: Range<usize>,
    id: &str,
) {
    if let (Some((uid, reverts, (previous, _))), Some(step @ (made_uid, made_reverts, (made, _)))) = (before, after)
        && (uid, reverts) == (made_uid, made_reverts)
        && (unchanged || (made != 0 && made != previous))
    {
        let (rewrites, recording) = (app.session.journal.rewrites(), crate::panels::actions::recording_id(app));
        let Some(open) = app.command_dialog.open.as_mut() else { return };
        open.undoes = Some(CancelUndo { step, unchanged, journal, rewrites, recording, in_action: false, command: id.to_owned() });
    }
}

/// Whether `make` is still the journal's last command, under the numbers noted after it.
fn make_is_last(app: &VectorcraftApp, make: &CancelUndo) -> bool {
    let journal = &app.session.journal;
    journal.rewrites() == make.rewrites
        && journal.len() == make.journal.end
        && !make.journal.is_empty()
        && journal.get(make.journal.end - 1).is_some_and(|(id, _)| id == &make.command)
}

/// Whether a recording in progress started after `make`. Taking the make out of the journal would number the
/// recording's steps down past its start.
fn recorded_after(app: &VectorcraftApp, make: &CancelUndo) -> bool {
    crate::panels::actions::recording_start(app).is_some_and(|start| start > make.journal.start)
}

/// Has the recording in progress count its steps again before the next one: taking entries back keeps the journal's
/// rewrite count.
fn recount_recording(app: &mut VectorcraftApp) {
    app.ui.recording_tail = None;
    app.ui.recording_checked = None;
}

/// Takes `make`, which changed nothing and recorded no undo step, back out of the journal, so that a recording does
/// not play a make the user canceled. The status bar tells when a recording keeps it: one already in an Action, or
/// one in progress that recorded another step since.
fn forget_unchanged_make(app: &mut VectorcraftApp, make: &CancelUndo) {
    if !make.in_action {
        if recorded_after(app, make) {
            return;
        }
        if make_is_last(app, make) && app.session.take_back_journaled(make.journal.start, &make.command).is_some() {
            recount_recording(app);
            return;
        }
        if crate::panels::actions::recording_start(app).is_none() {
            return;
        }
    }
    app.status("Cancel did not undo the repeat because an Action has recorded it.");
}

/// After Stop Playing/Recording put the steps of the last recording in an Action: Cancel in the open dialog no longer
/// undoes a make recorded among them ([`cancel_undoes`]).
pub(crate) fn recording_kept(app: &mut VectorcraftApp) {
    let last = app.ui.recording_id;
    if let Some(undoes) = app.command_dialog.open.as_mut().and_then(|open| open.undoes.as_mut())
        && undoes.recording == Some(last)
    {
        undoes.in_action = true;
    }
}

/// One pass of the open dialog, after the shell's: the rules that tie rows together, then the live preview. Never
/// runs a command inside the dialog host's lock.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.command_dialog.open.take() else {
        return;
    };
    within(open.fixed_scope.clone(), || step(app, &mut open));
    // Nothing the step runs opens a dialog; a holder set meanwhile is the newer one.
    if app.command_dialog.open.is_none() {
        app.command_dialog.open = Some(open);
    }
}

/// Runs `f` with the file access of `scope` as well as the caller's own; with none, as the caller.
fn within<T>(scope: Option<ScopeHandle>, f: impl FnOnce() -> T) -> T {
    match scope {
        Some(scope) => scope.within_current().run(f),
        None => f(),
    }
}

fn step(app: &mut VectorcraftApp, open: &mut Open) {
    if !on_document(app, open) {
        open.centerline.stop(app);
        return;
    }
    let Some(dialogs) = app.dialogs() else { return };
    let id = open.id;
    let seen = dialogs.with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| (d.fields().clone(), d.is_previewing())));
    let Some((fields, previewing)) = seen else {
        open.centerline.stop(app);
        return;
    };
    let mut json = row_values(app, open, &fields);
    let mut sets: Vec<(&str, FieldValue)> = Vec::new();
    // Area Type Options: a Row Gutter still as it opened follows the Gutter as it is changed.
    if let Some(linked) = open.linked
        && json.get("rowGutter").and_then(Value::as_f64) == Some(linked)
        && let Some(gutter) = json.get("gutter").and_then(Value::as_f64)
        && gutter != linked
    {
        json.insert("rowGutter".into(), Value::from(gutter));
        sets.push(("rowGutter", FieldValue::Number(gutter)));
        open.linked = Some(gutter);
    }
    if open.command == crate::addons::packaging::SET_ROLE_SWATCH
        && let Some(role) = json.get("role").and_then(Value::as_str).map(str::to_string)
        && let Some(swatch) = crate::addons::packaging::follow_role(app, &role, &mut open.filled_for)
    {
        json.insert("swatch".into(), Value::String(swatch.clone()));
        sets.push(("swatch", FieldValue::Text(swatch)));
    }
    if !sets.is_empty() {
        dialogs.with(|h| {
            if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(id) {
                for (key, value) in sets {
                    d.set_field(key, value);
                }
            }
        });
    }
    if open.previews && !reverted(app, open) && !history_restored(app, open) {
        if previewing && repeat_targets_changed(app, open) {
            let message = repeat_targets_refusal();
            if app.ui.status != message {
                app.status(message);
            }
            return;
        }
        let value = call(open, json);
        // Centerline runs only once its values are traced, off the UI thread.
        if open.command == crate::addons::pathtools::CENTERLINE {
            // An edit a tool computes on another thread lands before the interaction begins: the art it leaves is the
            // art to trace.
            if !open.preview.due(app, previewing, &open.command, &value) {
                if open.preview.refused(app, &open.command, &value) {
                    open.centerline.stop_on_refusal(app);
                } else {
                    open.centerline.stop(app);
                }
                return;
            }
            if app.session.tool_editing() {
                open.centerline.stop(app);
                return;
            }
            if !open.centerline.ready(app, &value) {
                return;
            }
        }
        // The preview reports a refusal in the status bar itself.
        let answer = open.centerline.with_found(app, |app| open.preview.run(app, previewing, &open.label, &open.command, &value));
        if let Some(answer) = answer {
            open.centerline.previewed(app, answer.is_err());
        }
        if open.history_restores.is_some() {
            // Repeat Options keeps edits made outside the dialog.
            open.preview.keep_outside_edits(app);
        }
    } else {
        open.centerline.stop(app);
    }
}

/// OK: runs the command on the dialog's values (keeping a preview as the one undo step) and closes the dialog; an
/// error keeps it open with the reason under its rows. A dialog opened on one document's objects (`__doc`, its uid),
/// and a dialog that previews, closes without applying its values once another document is the active one. Either
/// stays open and runs nothing once File > Revert replaced the content of the document it opened on.
/// Repeat Options and Repeater geometry save dialogs refuse to run after a history restore. Repeater geometry save
/// dialogs also refuse to run after a rollback. Repeat Options also refuses to run after a change to the selected
/// repeats or their kinds.
fn confirm(app: &mut VectorcraftApp, token: &Arc<()>, fields: &DialogFields) -> Result<Value, String> {
    let mut open = app.command_dialog.open.take_if(|o| Arc::ptr_eq(&o.token, token)).ok_or("the dialog is gone")?;
    if reverted(app, &open) {
        app.command_dialog.open = Some(open);
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
    }
    if !on_document(app, &open) {
        return Ok(Value::Null);
    }
    if history_restored(app, &open) {
        app.command_dialog.open = Some(open);
        return Err(tl!("Reopen this dialog after Undo, Redo or a canceled edit.").into());
    }
    if repeat_targets_changed(app, &open) {
        app.command_dialog.open = Some(open);
        return Err(repeat_targets_refusal().into());
    }
    let value = call(&open, row_values(app, &open, fields));
    let result = if open.previews {
        // Commit refuses OK during a gesture that suspended the preview, so nothing waits for a trace then.
        if open.command == crate::addons::pathtools::CENTERLINE && !app.session.dialog_preview_suspended() {
            open.centerline.finish(app, &value);
        }
        open.centerline.with_found(app, |app| open.preview.clone().commit(app, &open.command, value))
    } else {
        // A tool's click-to-size shape (Flare) goes on the active perspective plane while the grid shows.
        let at = |x: &str, y: &str| Some(craft_geom::Point::new(value.get(x)?.as_f64()?, value.get(y)?.as_f64()?));
        match at("cx", "cy").or_else(|| at("x", "y")).and_then(|pt| vectorcraft_engine::perspective_click(&app.session, &open.command, &value, pt)) {
            Some((c, p)) => app.run(&c, p),
            None => app.run(&open.command, value),
        }
    };
    if result.is_err() {
        app.command_dialog.open = Some(open);
    }
    result
}

/// Cancel: rolls back the preview of the dialog `token` names, and then the edit it was opened after
/// ([`cancel_undoes`]) while that document is active and the make is still its last edit. The status bar explains
/// when another document is active, the history changed after the make, another edit is in progress, or a
/// stopped recording put the make in an Action. When both the make and Undo will be taken out of the journal, Cancel
/// needs no free recording step. A make that changed nothing has no step to undo.
fn cancel(app: &mut VectorcraftApp, token: &Arc<()>) {
    let Some(mut open) = app.command_dialog.open.take_if(|o| Arc::ptr_eq(&o.token, token)) else { return };
    open.centerline.stop(app);
    if on_document(app, &open) && !reverted(app, &open) {
        open.preview.cancel(app);
    }
    let Some(make) = open.undoes else { return };
    if make.unchanged {
        forget_unchanged_make(app, &make);
        return;
    }
    let (uid, reverts, step) = make.step;
    // An edit a tool computes on another thread is applied before the history is checked: Undo would apply it
    // first and then take it back instead of the make.
    let requests = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, requests);
    let Some(st) = app.session.active().filter(|st| st.uid == uid) else {
        app.status("Cancel did not undo the repeat because another document is active.");
        return;
    };
    if st.reverts != reverts {
        return;
    }
    if st.history.step() != step {
        app.status("Cancel did not undo the repeat because the history changed after it was made.");
        return;
    }
    if st.undo_group.is_some() || st.interaction.is_some() {
        app.status("Cancel did not undo the repeat because another edit is in progress.");
        return;
    }
    if make.in_action {
        app.status("Cancel did not undo the repeat because an Action has recorded it.");
        return;
    }
    let undo_at = app.session.journal.len();
    let make_is_last = make_is_last(app, &make);
    let discard_recorded_steps = make_is_last && crate::panels::actions::recording_start(app).is_some_and(|start| start <= make.journal.start);
    // Neither step belongs in the recording in this case. Suspend its capacity checks during Undo
    // so a failed Undo can leave the original journal entry in place.
    let result = if discard_recorded_steps {
        let recording = app.ui.recording.take();
        let result = app.run("edit.undo", serde_json::json!({}));
        app.ui.recording = recording;
        result
    } else {
        app.run("edit.undo", serde_json::json!({}))
    };
    if let Err(e) = result {
        app.status(e);
        return;
    }
    // A recording that started after the make keeps both commands in the journal and records Cancel's Undo as it
    // records Edit > Undo.
    if recorded_after(app, &make) {
        return;
    }
    // Remove both commands and the redo entry. The history check above identifies the make. Undo gives it a fresh
    // serial, so look for a new redo tip.
    if make_is_last
        && app.session.journal.len() == undo_at + 1
        && app.session.take_back_journaled(undo_at, "edit.undo").is_some()
        && app.session.take_back_journaled(make.journal.start, &make.command).is_some()
    {
        recount_recording(app);
        if let Some(st) = app.session.active_mut().filter(|st| st.uid == uid)
            && st.history.redo.last().is_some_and(|entry| entry.serial() != step.1)
        {
            st.history.redo.pop();
        }
    }
}

/// Whether the document the dialog opened on (`__doc`, or the active one for a dialog that previews) is the active
/// one. True for a dialog of neither kind.
fn on_document(app: &VectorcraftApp, open: &Open) -> bool {
    open.reverts_of.is_none_or(|(uid, _)| app.session.active().is_some_and(|st| st.uid == uid))
}

/// Whether the active document is the one the dialog opened on (`__doc`, or the active one for a dialog that
/// previews), with its content replaced by File > Revert since: a preview shown before belonged to the content
/// thrown away.
fn reverted(app: &VectorcraftApp, open: &Open) -> bool {
    open.reverts_of.is_some_and(|(uid, reverts)| app.session.active().is_some_and(|st| st.uid == uid && st.reverts != reverts))
}

/// Has an Undo, Redo or canceled edit restored history since Repeat Options or a Repeater geometry save dialog
/// opened, or has a rollback (a canceled interaction or a failed batch, for example) put back an older document since
/// a geometry save dialog opened? The same IDs may name different objects after either change.
fn history_restored(app: &VectorcraftApp, open: &Open) -> bool {
    app.session.active().is_some_and(|st| {
        open.history_restores.is_some_and(|count| st.history_restores != count) || open.rollbacks.is_some_and(|count| st.rollbacks != count)
    })
}

fn repeat_targets_refusal() -> &'static str {
    tl!("The selected repeats changed. Reopen this dialog to continue.")
}

/// The repeats Repeat Options edits, each with its kind.
type RepeatTargets = Vec<(NodeId, std::mem::Discriminant<RepeatKind>)>;

/// The selected repeats and their kinds in ID order, so changing selection order keeps the same targets. `None` when no
/// repeat is selected or one of them is a Repeater, which Repeat Options cannot edit.
fn repeat_targets(app: &VectorcraftApp) -> Option<RepeatTargets> {
    let doc = &app.session.active()?.doc;
    let mut targets = Vec::new();
    for id in vectorcraft_engine::cmd::selected_repeats(&app.session) {
        match &doc.node(id)?.kind {
            NodeKind::Repeat(spec) if !matches!(spec.kind, RepeatKind::Repeater(_)) => targets.push((id, std::mem::discriminant(&spec.kind))),
            _ => return None,
        }
    }
    targets.sort_unstable_by_key(|(id, _)| id.0);
    (!targets.is_empty()).then_some(targets)
}

fn repeat_targets_changed(app: &VectorcraftApp, open: &Open) -> bool {
    open.repeat_targets.as_ref().is_some_and(|opening| repeat_targets(app).as_ref() != Some(opening))
}

/// The rows of `command`'s dialog: one per value it opens with that the command takes, in `order(command)` first and
/// the rest by name, Area Type Options' Text Flow last. The rows of `pairs(command)` share a line.
fn command_params(command: &str, opening: &Map<String, Value>, setting: Setting) -> Vec<Param> {
    form::paired(command_rows(command, opening, setting), pairs(command))
}

/// The rows of [`command_params`], one to a line.
fn command_rows(command: &str, opening: &Map<String, Value>, setting: Setting) -> Vec<Param> {
    let order = order(command);
    let rank = |k: &str| order.iter().position(|o| *o == k).unwrap_or(order.len());
    let flow = |k: &str| command == "text.areaOptions" && k == "flow";
    let mut keys: Vec<&String> = opening.keys().filter(|k| !k.starts_with("__") && takes(command, k)).collect();
    keys.sort_by_key(|k| (flow(k), rank(k)));
    keys.into_iter().filter_map(|key| row(command, key, opening.get(key)?, setting)).collect()
}

/// The rows of the dialog that playback shows for a recorded step of `command` with `params`: one for each switch,
/// number, color, listed choice and text in them, a distance in the unit [`step_units`] gives. A param that names an
/// object, a place in the document or the order ([`STEP_REFERENCES`]) and a word of the command's own have none, and
/// stay as recorded.
pub(super) fn step_rows(command: &str, params: &Map<String, Value>, setting: Setting) -> Vec<Param> {
    let mut rows = command_rows(command, params, setting);
    rows.retain(|row| match params.get(&row.key) {
        Some(Value::Bool(_) | Value::Number(_)) => !STEP_REFERENCES.contains(&row.key.as_str()) || is_step_value(command, &row.key),
        Some(Value::String(text)) => {
            (is_step_text(command, &row.key) && !is_step_value(command, &row.key))
                || (is_hex_rgb(text) && is_color_param(command, &row.key))
                || choices(command, &row.key).is_some()
                || is_text_flow(command, &row.key)
                || rasterize_color_models(command, &row.key, setting.cmyk).is_some()
        }
        // A color recorded as its components.
        Some(Value::Array(_) | Value::Object(_)) => matches!(row.kind, ParamKind::Color { .. }),
        _ => false,
    });
    let units_of = |key: &str| step_units(command, key, params, setting).filter(|_| params.get(key).is_some_and(Value::is_number));
    let in_units = |mut row: Param| {
        // Blend Options' `value` is a count of steps, except as a distance between them.
        let blend_steps = command == "object.blend.options" && row.key == "value" && units_of("value").is_none();
        let counts = blend_steps || STEP_COUNTS.contains(&row.key.as_str());
        if let Some(count) = params.get(&row.key).and_then(form::whole_number).filter(|_| counts) {
            row.kind = ParamKind::int(None, None, count);
            return row;
        }
        // A step records 45 for 45.0, and the person can type a fraction in its place.
        if let ParamKind::Number { decimals, .. } = &mut row.kind {
            *decimals = (*decimals).max(3);
        }
        match units_of(&row.key) {
            Some(units) => row.length(units),
            None => row,
        }
    };
    form::paired(rows.into_iter().map(in_units).collect(), pairs(command))
}

/// Whether `key` of `command` holds a color. A symbol, a swatch or a style can be named `#abcdef` too, and that text is
/// its name, as is the new name of a graph design or a width profile. The value of an object's tag is no color either.
fn is_color_param(command: &str, key: &str) -> bool {
    match command {
        "graph.design" | "stroke.widthProfile.rename" if key == "to" => return false,
        "object.tag.add" | "object.tag.set" if key == "value" => return false,
        _ => {}
    }
    key == "color"
        || key.ends_with("Color")
        || matches!(key, "fill" | "stroke" | "hex" | "background" | "matte" | "against" | "source" | "from" | "to" | "value")
}

/// Whether `key` of `command` holds text a person writes: one of [`STEP_TEXTS`], or the word that Check Spelling's
/// Change All puts in place of each word.
fn is_step_text(command: &str, key: &str) -> bool {
    STEP_TEXTS.contains(&key) || (command == "text.spelling.change" && key == "to")
}

/// The components of the display color `picked` for the param `key`, which holds the color `recorded` as its components.
/// A `color` keeps the recorded color model. An export's background or matte becomes RGB in the working space. `None` for
/// a color that was recorded as text.
pub(super) fn picked_components(key: &str, recorded: &Value, picked: [f32; 3]) -> Option<Value> {
    let recorded = Some(recorded).filter(|color| !color.is_string()).and_then(vectorcraft_engine::cmd::color_value)?;
    let color = if key == "color" { recorded.changed_to(picked) } else { vectorcraft_color::Color::from_display_rgb(picked) };
    Some(crate::panels::color_json(&color))
}

/// The units of distance `key` of a recorded step of `command` with `params`, for the distances that [`lengths`] does
/// not list: no menu item opens this dialog on them. Each is in the unit that the command's own dialog or panel shows
/// it in. The place and size of what a step draws, moves or spaces are in the General unit, a stroke's weight in the
/// Stroke unit, and a type size, leading and baseline shift in the Type unit.
fn step_units(command: &str, key: &str, params: &Map<String, Value>, setting: Setting) -> Option<LengthUnits> {
    let general: &[&str] = match command {
        "shape.rectangle" | "shape.ellipse" | "shape.rectangularGrid" | "shape.polarGrid" => &["x", "y", "width", "height", "radius"],
        "shape.polygon" | "shape.star" | "shape.spiral" => &["cx", "cy", "radius", "radius1", "radius2", "edgeLength"],
        "shape.line" | "shape.arc" => &["x1", "y1", "x2", "y2", "x", "y", "lengthX", "lengthY"],
        "shape.flare" => &["cx", "cy", "x2", "y2"],
        "shape.editFlare" => &["cx", "cy", "x2", "y2", "diameter", "pathLength"],
        "pattern.options" => &["width", "height", "hSpacing", "vSpacing"],
        "object.move" | "edit.duplicate" | "artboard.move" | "path.moveAnchors" | "path.moveHandles" => &["dx", "dy"],
        "object.slice.move" | "object.slice.duplicate" | "text.touchType" | "text.reshapeArea" => &["dx", "dy"],
        "edit.paste" | "edit.pasteWithoutFormatting" | "symbol.duplicateLinked" => &["dx", "dy"],
        "path.reshapeSegment" | "object.mesh.movePoint" | "object.mesh.movePoints" => &["dx", "dy"],
        "object.slice.create" | "object.slice.setRect" => &["x", "y", "width", "height"],
        "guide.add" | "guide.move" => &["pos", "dx", "dy"],
        "guide.grid" => &["columnWidth", "columnGutter", "rowHeight", "rowGutter", "marginTop", "marginLeft", "marginBottom", "marginRight"],
        "object.setBounds" | "artboard.new" | "artboard.setProps" | "addon.arrange.size" => &["x", "y", "width", "height"],
        // Absolute scales are the size each object becomes.
        "object.transformEach" if params.get("relative").and_then(Value::as_bool) == Some(false) => &["moveH", "moveV", "scaleH", "scaleV"],
        "object.transformEach" => &["moveH", "moveV"],
        "object.stepAndRepeat" => &["margin", "gap", "gapX", "gapY"],
        "addon.arrange.grid" | "addon.arrange.offset" => &["gap", "gapX", "gapY"],
        "object.path.splitIntoGrid" => &["gutter", "rowGutter", "columnGutter", "totalWidth", "totalHeight", "width", "height"],
        "object.slice.divide" => &["rowHeight", "columnWidth"],
        "object.createTrimMarks" => &["offset", "length", "bleed"],
        "object.objectsOnPath.options" => &["spacing", "start"],
        "object.setLength" => &["length"],
        "object.setLiveShape" => &["radius", "polygonRadius", "sideLength", "lineLength"],
        "object.distribute"
        | "object.distributeSpacing"
        | "object.pushTogether"
        | "artboard.distribute"
        | "artboard.distributeSpacing"
        | "artboard.rearrange" => &["spacing"],
        "object.path.offsetPath" | "object.textWrap.make" | "addon.arrange.artboardGuides" => &["offset"],
        "object.path.simplify" => &["tolerance"],
        "object.rasterize" | "document.rasterEffectsSettings" => &["addAround"],
        "text.setFormat" => &["leftIndent", "rightIndent", "firstLineIndent", "leftIndentPosition", "firstLinePosition", "spaceBefore", "spaceAfter"],
        "object.repeat.radial" => &["radius"],
        "object.repeat.grid" => &["hSpacing", "vSpacing"],
        "object.repeat.mirror" => &["offset"],
        // `value` is a count of steps with the other spacings.
        "object.blend.options" if params.get("spacing").and_then(Value::as_str) == Some("distance") => &["distance", "value"],
        "object.blend.make" | "object.blend.options" => &["distance"],
        "shapeBuilder.merge" | "shapeBuilder.copyRegion" => &["gap"],
        "path.eraseSegments" => &["width"],
        "path.smoothRegion" => &["radius"],
        "perspective.grid.set" => &["leftOffset", "rightOffset", "groundOffset"],
        "text.create" => &["x", "y", "width", "height"],
        "graph.create" | "symbol.place" | "symbol.placeFromDocument" | "object.mesh.slidePoint" | "threeD.mapArt" => &["x", "y"],
        // With Resize Using Percentages, the size is a percentage of the image's.
        "object.createObjectMosaic" if params.get("percentages").and_then(Value::as_bool) == Some(true) => &["spacingX", "spacingY"],
        "object.createObjectMosaic" => &["width", "height", "spacingX", "spacingY"],
        "object.repeater.make" | "object.repeater.options" => &["extentW", "extentH", "spaceX", "spaceY"],
        "file.new" => &["width", "height", "spacing", "bleed"],
        "document.setup" => &["bleed"],
        "dimension.create" | "dimension.update" => &["offset"],
        "perspective.plane.move" => &["offset", "by"],
        "perspective.transform" => &["depth"],
        "path.quickPenLength" => &["length"],
        "shape.circleThroughPoints" => &["diameter", "radius"],
        "type.dynamicText" => &["lineGap"],
        "addon.arrange.markBounds" => &["length"],
        "addon.cleanup.rejoin" => &["gap"],
        "addon.color.screenMarks" => &["size", "inset"],
        "addon.color.swatchLegend" => &["size", "gap", "x", "y"],
        "addon.contour.set" => &["offset"],
        "addon.pathtools.bridge" | "addon.pathtools.commonTangents" => &["gap", "reach"],
        "addon.pathtools.cornerSet" | "addon.pathtools.tangentCircle" | "addon.shapes.configure" => &["radius"],
        "addon.pathtools.divideDashes" => &["dash", "gap"],
        "addon.pathtools.extend" => &["length"],
        "addon.pathtools.setAnchor" => &["x", "y", "inLength", "outLength"],
        "addon.pathtools.shape.create" | "addon.pathtools.shape.set" => &["width", "height", "radius"],
        "addon.pen.reshape" => &["dx", "dy"],
        "addon.shapes.rectangle" | "addon.shapes.ellipse" | "addon.shapes.box3d" => &["x", "y", "width", "height", "radius"],
        "addon.shapes.polygon" | "addon.shapes.star" | "addon.shapes.spiral" => &["cx", "cy", "radius", "radius1", "radius2"],
        "addon.type.fontSheet" => &["gap", "margin"],
        _ => &[],
    };
    match key {
        _ if general.contains(&key) => Some(setting.units),
        "weight" if matches!(command, "stroke.set" | "appearance.setItem" | "object.createTrimMarks") => Some(setting.stroke_units),
        "weight" if matches!(command, "appearance.setNewArt" | "addon.color.screenMarks") => Some(setting.stroke_units),
        "dashOffset" if matches!(command, "stroke.set" | "appearance.setItem" | "appearance.setNewArt") => Some(setting.stroke_units),
        "strokeWidth" if matches!(command, "text.setStyle" | "text.setRangeStyle") => Some(setting.stroke_units),
        "left" | "right" | "outLeft" | "outRight" if command == "stroke.widthPoint.set" => Some(setting.stroke_units),
        "width" if command == "livePaint.strokeEdge" => Some(setting.stroke_units),
        "lineWidth" if command == "graph.setType" => Some(setting.stroke_units),
        "weightTolerance" if command == "magicWand.set" => Some(setting.stroke_units),
        "hyphenationZone" if command == "text.setFormat" => Some(setting.units),
        "size" | "leading" | "baselineShift" | "warichuGap" | "tcyUpDown" | "tcyLeftRight"
            if matches!(command, "text.create" | "text.createInPath" | "text.setStyle" | "text.setRangeStyle" | "text.setFormat") =>
        {
            Some(setting.type_units)
        }
        "textSize" if command == "addon.color.screenMarks" => Some(setting.type_units),
        _ => None,
    }
}

/// Whether `key` is a value of `command` though [`STEP_REFERENCES`] or [`STEP_TEXTS`] lists its name: the first, step
/// and last number of a sequence, a place along a path, the densities of a symbol set, Expand's Object switch, and the
/// word that says what a sequence replaces.
fn is_step_value(command: &str, key: &str) -> bool {
    match command {
        "object.expand" => key == "object",
        "symbol.setDensity" => matches!(key, "from" | "to"),
        "addon.type.numbers" => matches!(key, "start" | "step" | "end" | "replace"),
        "addon.type.textTweaker" => matches!(key, "from" | "to"),
        "type.pathOptions" => matches!(key, "start" | "end"),
        "stroke.widthProfile.setStart" | "object.objectsOnPath.options" => key == "start",
        _ => false,
    }
}

/// Whether `key` is Area Type Options' Text Flow, whose two choices are radio buttons.
fn is_text_flow(command: &str, key: &str) -> bool {
    command == "text.areaOptions" && key == "flow"
}

/// The params of a recorded step that say which object, item or place it acts on ([`step_rows`]).
const STEP_REFERENCES: &[&str] = &[
    "action",
    "activeArtboard",
    "after",
    "aligned",
    "anchor",
    "artboard",
    "asset",
    "at",
    "before",
    "beside",
    "boundary",
    "byte",
    "caret",
    "child",
    "contour",
    "cutId",
    "doc",
    "effect",
    "end",
    "from",
    "fromItem",
    "gid",
    "glyph",
    "graphic",
    "group",
    "guide",
    "id",
    "image",
    "imageId",
    "index",
    "item",
    "job",
    "layer",
    "line",
    "matchedArt",
    "member",
    "neighbor",
    "node",
    "object",
    "onLayer",
    "outIndex",
    "page",
    "palette",
    "parent",
    "path",
    "revision",
    "row",
    "segment",
    "set",
    "slice",
    "source",
    "sourceDocument",
    "start",
    "step",
    "stop",
    "subpath",
    "tag",
    "target",
    "templateId",
    "to",
    "toItem",
    "typePath",
    "typeSelection",
    "uid",
    "version",
];

/// The params that count things ([`step_rows`]): their fields take whole numbers only.
const STEP_COUNTS: &[&str] = &[
    "cols",
    "columns",
    "concentric",
    "copies",
    "count",
    "fixedSegments",
    "hyphenLimit",
    "instances",
    "points",
    "radial",
    "rays",
    "repeats",
    "rings",
    "rows",
    "seed",
    "segments",
    "sides",
    "steps",
    "tickMarks",
    "ticks",
    "warichuCharsAfter",
    "warichuCharsBefore",
    "warichuLines",
];

const ROTATE_BOUNDING_BOX: &str = "object.rotateBoundingBox";

/// The `Rotate Bounding Box…` dialog: uses a custom footer stack so the interactive-tip note sits below OK and Cancel.
struct RotateBoundingBoxDialog {
    command: String,
    heading: String,
    angle: f64,
    scope: Option<egui::Id>,
    held: HeldAnswer<f64>,
}

impl RotateBoundingBoxDialog {
    fn new(command: &str, heading: String, angle: f64) -> Self {
        Self { command: command.to_owned(), heading, angle, scope: None, held: HeldAnswer::new() }
    }
}

impl HoldsOk for RotateBoundingBoxDialog {
    type Answer = f64;

    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<Self::Answer> {
        self.held.take()
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

impl StackDialog for RotateBoundingBoxDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(ROTATE_BOUNDING_BOX)
    }

    fn key(&self) -> Option<&str> {
        Some(self.command.as_str())
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let common = Env::of(ui).words::<CommonWords>();
        let finish = self.held.is_accepted();
        let refusal = self.held.refusal().map(|(reason, _)| reason.clone());
        let waiting = self.held.is_waiting();
        let mut ok_picked = false;
        let ok_label = common.ok.clone();
        let cancel_label = common.cancel.clone();
        let mut angle = Some(self.angle);
        let mut scope = self.scope;
        let dialog = Dialog::new(self.heading.clone())
            .automation_key(self.command.as_str())
            .close_on_enter(false)
            .refusal(move || refusal.clone())
            .footer(|ui, footer| {
                let parses = craft::ui::runtime::focus::open_scope(ui.ctx()).is_none_or(|scope| craft::ui::contract::drafts_parse(ui.ctx(), scope));
                let mut picked = None;
                Stack::new().show(ui, |ui, _| {
                    let buttons = [
                        FooterButton::new(ok_label.clone(), DialogRole::Accept).key("ok").stays_open(true).enabled(!waiting && parses),
                        FooterButton::new(cancel_label.clone(), DialogRole::Cancel).key("cancel"),
                    ];
                    let out = FooterBar::buttons(buttons).enter_activates(true).show_footer(ui);
                    picked = out.picked;
                    Text::new(tl!(
                        "To rotate the bounding box interactively, start rotating with the Rotate tool and press B while holding the mouse button."
                    ))
                    .role(TypeRole::Caption)
                    .shade(Shade::Muted)
                    .show(ui);
                });
                match picked {
                    Some(0) => ok_picked = true,
                    Some(_) => footer.request_close_as(CloseReason::Requested),
                    None => {}
                }
            });
        let shown = dialog.show(ui, |ui, cx| {
            scope = craft::ui::runtime::focus::open_scope(ui.ctx());
            if finish && !measure::active(ui.ctx()) {
                cx.request_close_as(CloseReason::Activated);
            }
            let _ = NumberField::new(tl!("Angle:"), Bind::bound(&mut angle)).step(1.0).commit_decimals(3).scrub_by_label().show(ui);
        });
        self.scope = scope;
        if let Some(value) = angle.filter(|v| v.is_finite()) {
            self.angle = value;
        }
        let DialogOutput { closed, .. } = shown.output;
        if ok_picked && !waiting {
            self.held.file(self.angle);
        }
        match closed {
            Some(CloseReason::Activated) if finish => self.held.finish().map(|_| DialogResult::Ok(())),
            Some(_) => Some(DialogResult::Cancel),
            None => None,
        }
    }

    fn confirm(&mut self, ctx: &egui::Context) -> Option<()> {
        if self.held.is_accepted() {
            return self.held.finish().map(drop);
        }
        if self.scope.is_some_and(|scope| !craft::ui::contract::drafts_parse(ctx, scope)) {
            return None;
        }
        if !self.held.is_waiting() {
            self.held.file(self.angle);
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        Some(serde_json::json!({ "angle": self.angle }))
    }

    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        if field != "angle" {
            return Err(FieldRefusal::Unknown.message(field));
        }
        let Some(angle) = value.as_f64().filter(|v| v.is_finite()) else {
            return Err(FieldRefusal::Rejects(&value).message(field));
        };
        self.angle = angle;
        if let Some(scope) = self.scope {
            craft::ui::contract::retire_drafts(ctx, scope, None);
        }
        Ok(())
    }
}

/// The params that hold text a person writes ([`step_rows`]).
const STEP_TEXTS: &[&str] = &["find", "message", "note", "replace", "text", "title"];

/// The names of the rows of `command`'s dialog opened on `opening` (a menu item's own values), in their order, for a
/// search: each as [`row_name`] gives it.
pub(crate) fn row_names(app: &VectorcraftApp, lang: Lang, command: &str, opening: &Map<String, Value>) -> Vec<(String, String)> {
    command_params(command, opening, Setting::of(app)).iter().map(|row| row_name(lang, command, &row.key)).collect()
}

/// The label of the row of parameter `key` in English and in `lang`.
pub(crate) fn row_name(lang: Lang, command: &str, key: &str) -> (String, String) {
    let english = if command == "text.areaOptions" && key == "flow" {
        tl_later!("Text Flow").to_string()
    } else {
        form::humanize(key).trim_end_matches(':').to_string()
    };
    let shown = crate::i18n::tr(lang, &english).to_string();
    (english, shown)
}

/// The row of parameter `key` that opens with `value`; none for a value no row edits.
fn row(command: &str, key: &str, value: &Value, setting: Setting) -> Option<Param> {
    let (_, label) = row_name(crate::i18n::current(), command, key);
    if let Some(options) = rasterize_color_models(command, key, setting.cmyk).or_else(|| choices(command, key)) {
        let options = options.iter().map(|(l, v)| ((*v).to_string(), Label::from(form::choice_label(l)))).collect();
        let param = Param::new(key, label, ParamKind::choice(options, value.as_str().map(str::to_string)));
        // Custom names the switches in use and is no preset to apply.
        let presets = command == crate::menus::snapping_presets::COMMAND;
        return Some(if presets { param.disabled_options([crate::menus::snapping_presets::CUSTOM.0]) } else { param });
    }
    if command == "text.areaOptions" && key == "flow" {
        let options =
            vec![("rows".to_string(), Label::from(tl!("By Rows").to_string())), ("columns".to_string(), Label::from(tl!("By Columns").to_string()))];
        return Some(Param::new(key, label, ParamKind::radio(options, value.as_str().map(str::to_string))));
    }
    Some(match value {
        Value::Bool(on) => Param::new(key, label, ParamKind::bool(*on)),
        Value::Number(n) => {
            if let (Some(most), Some(count)) = (most_rows(command, key), n.as_i64()) {
                return Some(Param::new(key, label, ParamKind::int(Some(1), Some(most), count)));
            }
            let whole = n.is_i64() || n.is_u64();
            let range = number_range(command, key);
            // A ranged number (a fold angle) is shown to every place it keeps. A rotation step takes three places, as in
            // the Preferences window.
            let decimals = match range {
                Some(_) if crate::menus::smart_guides::step(command).is_some() => 3,
                Some(_) => u32::try_from(crate::addons::packaging::angle_places(n.as_f64())).unwrap_or(u32::MAX),
                None if whole => 0,
                None => 3,
            };
            let mut param = Param::number(key, label, n.as_f64().unwrap_or(0.0), 1.0, decimals);
            if let Some(range) = range {
                param = param.bounds(Some(*range.start()), Some(*range.end()));
            }
            if lengths(command).contains(&key) {
                param = param.length(setting.units_for(command));
                if let Some(range) = length_range(command, key) {
                    param = param.bounds(Some(*range.start()), Some(*range.end()));
                }
            }
            if (command, key) == ("text.areaOptions", "fitMinPercent") {
                param = param.bounds(Some(vectorcraft_doc::AreaFit::MIN_PERCENT), Some(100.0));
            }
            if key == "ppi" {
                param = param.unit(UnitKind::PixelsPerInch);
            }
            param
        }
        // Text that reads as a color is still text.
        Value::String(s) if is_hex_rgb(s) && !is_step_text(command, key) => {
            Param::new(key, label, ParamKind::color(color_form(command).shown(value)))
        }
        Value::String(s) if s.contains('\n') => Param::new(key, label, ParamKind::text(s.clone())).multiline(4),
        Value::String(s) => Param::new(key, label, ParamKind::text(s.clone())),
        // A color as its components.
        Value::Array(_) | Value::Object(_) if matches!(key, "color" | "background" | "matte") => {
            Param::new(key, label, ParamKind::color(Some(color_form(command).shown(value)?)))
        }
        _ => return None,
    })
}

/// Whether `s` is `#rrggbb`.
fn is_hex_rgb(s: &str) -> bool {
    s.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The dialog's heading in the UI language.
fn heading_label(label: &str) -> String {
    heading_in(crate::i18n::current(), label)
}

/// `label` as a heading in `lang`. A menu item opens the dialog with its label less the "…", so
/// the menu item's row (the label with "…") is looked up first, without its "…", and then the
/// plain row, as the effect dialog's heading is (`effect.rs`, `heading_label`).
pub(crate) fn heading_in(lang: crate::i18n::Lang, label: &str) -> String {
    use crate::i18n::{has, tr};
    let dotted = format!("{label}…");
    if has(lang, &dotted) {
        return tr(lang, &dotted).trim_end_matches('…').trim_end().to_string();
    }
    tr(lang, label).to_string()
}

/// Does this dialog show a Preview checkbox? Repeat Options is decided by its target
/// ([`first_selected_previews`]). Type on a Path Options does (#5360), as public tutorials of the
/// dialog show, and Type Tools › Release Type on a Path
/// works the same way (#5532), and so do Image Tools › Remove Background and Color Mask and
/// Cutting Tools › Weed Box and Lines, Banner Hems and Grommets and Nest Shapes, and Path
/// Precision Tools' bounding shapes (Add Bounding Rectangle… and Add Bounding Circle…). (Cancel rolls a preview back whichever dialog started it.)
fn previews(command: &str) -> bool {
    matches!(
        command,
        "type.pathOptions"
            | crate::addons::typetools::RELEASE
            | crate::addons::image::REMOVE_BACKGROUND
            | crate::addons::image::COLOR_MASK
            | crate::addons::cutting::WEED
            | crate::addons::cutting::BANNER
            | crate::addons::cutting::NEST
            | crate::addons::pathtools::BOUNDING_RECTANGLE
            | crate::addons::pathtools::CENTERLINE
            | crate::addons::pathtools::BOUNDING_CIRCLE
    )
}

/// Does Repeat Options preview, whichever fields the dialog opened with? The first selected repeat decides, as it
/// decides the dialog's fields ([`crate::panels::pattern_options::repeat_fields`]). A Grid, Radial or Mirror repeat
/// does. The public page for the grid options lists a Preview checkbox; the one for radial and mirror repeats is
/// VectorCraft's own. A Repeater does not: it has a dialog of its own (`repeater_options`).
fn first_selected_previews(app: &VectorcraftApp) -> bool {
    let first = vectorcraft_engine::cmd::selected_repeats(&app.session).first().copied();
    let Some(NodeKind::Repeat(spec)) = first.and_then(|id| app.session.active()?.doc.node(id)).map(|node| &node.kind) else { return false };
    match spec.kind {
        RepeatKind::Grid { .. } | RepeatKind::Radial { .. } | RepeatKind::Mirror { .. } => true,
        RepeatKind::Repeater(_) => false,
    }
}

/// The values of the dialog's rows in `fields`, as its command takes them.
fn row_values(app: &VectorcraftApp, open: &Open, fields: &DialogFields) -> Map<String, Value> {
    let rows = command_params(&open.command, &open.opening, Setting::of(app));
    let mut values = form::json_in(color_form(&open.command), &rows, fields);
    open.recorded.restore(&mut values, fields);
    values
}

/// The form in which `command` takes the colors of its rows, which open on `#rrggbb` text. Remove Background and Color
/// Mask compare them with the numbers of an image's pixels, which are sRGB in an image without a profile.
pub(super) fn color_form(command: &str) -> ColorForm {
    match command {
        crate::addons::image::REMOVE_BACKGROUND | crate::addons::image::COLOR_MASK => ColorForm::DisplayText,
        _ => ColorForm::WorkingText,
    }
}

/// The parameters the command runs with: the dialog's values and the fixed ones.
fn call(open: &Open, mut params: Map<String, Value>) -> Value {
    // Keep each object's spacing when the field still shows an out-of-range opening value.
    if let Some(spacing) = open.selected_spacing
        && params.get("spacing").and_then(Value::as_f64) == Some(spacing)
    {
        params.remove("spacing");
    }
    params.extend(open.fixed.clone());
    // Area Type Options: a Row Gutter left as it opened, on rows without a gutter of their own,
    // isn't sent, so the rows take the Gutter.
    if let Some(linked) = open.linked
        && params.get("rowGutter").and_then(Value::as_f64) == Some(linked)
    {
        params.remove("rowGutter");
    }
    // Weed Box and Lines: a Spacing of 0, or none, leaves the Count in use; any other Spacing is
    // sent instead of the Count, so the command refuses one below 0.
    if open.command == crate::addons::cutting::WEED {
        let zero = |s: &Value| match s {
            Value::Null => true,
            Value::String(t) => vectorcraft_doc::Unit::Points.parse(t).or_else(|| t.trim().parse().ok()) == Some(0.0),
            v => v.as_f64() == Some(0.0),
        };
        let by_count = params.get("spacing").is_none_or(zero);
        params.remove(if by_count { "spacing" } else { "count" });
    }
    Value::Object(params)
}

/// Does `command` take parameter `key` (its params description names it)?
pub(crate) fn takes(command: &str, key: &str) -> bool {
    // An app command (Rotate View) is checked against its own params doc.
    let params = vectorcraft_engine::find_command(command)
        .map(|c| c.params)
        .or_else(|| crate::menus::UI_COMMANDS.iter().find(|c| c.0 == command).map(|c| c.3));
    params.is_some_and(|params| vectorcraft_engine::check_keys(command, params, &serde_json::json!({ key: null })).is_ok())
}

/// The parameters of the commands this dialog edits that are distances.
fn lengths(command: &str) -> &'static [&'static str] {
    match command {
        crate::addons::pathtools::CENTERLINE => &["tolerance", "minimumBranchLength"],
        "graph.create" => &["width", "height"],
        "shape.flare" => &["diameter", "pathLength"],
        "perspective.grid.set" => &["cell", "distance"],
        crate::addons::cutting::WEED => &["margin", "spacing", "gap", "weight"],
        crate::addons::cutting::BANNER => &["hem", "spacing", "grommetInset", "diameter", "weight"],
        crate::addons::cutting::NEST => &["width", "height", "margin", "spacing"],
        "object.repeat.options" => &["radius", "hSpacing", "vSpacing"],
        "text.areaOptions" => &["width", "height", "gutter", "rowGutter", "inset", "firstBaselineMin", "lineGap"],
        "type.pathOptions" => &["spacing"],
        "object.pathfinder.trap" => &["thickness"],
        crate::addons::cutting::BRIDGES => &["width"],
        "object.textWrap.options" => &["offset"],
        crate::addons::pathtools::BOUNDING_RECTANGLE | crate::addons::pathtools::BOUNDING_CIRCLE => &["offset"],
        "object.path.cleanUp" => &["sliverWidth"],
        "select.object.hairlineSlivers" => &["width"],
        _ => &[],
    }
}

/// The most rows or columns the count `key` of `command` takes (at least 1). `None` for any other parameter.
fn most_rows(command: &str, key: &str) -> Option<i64> {
    match (command, key) {
        ("object.repeat.grid" | "object.repeat.options", "rows" | "cols") => Some(500),
        ("text.areaOptions", "rows" | "columns") => i64::try_from(vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS).ok(),
        _ => None,
    }
}

/// The range (points) of a distance parameter of the commands this dialog edits, where the
/// command has one: the field refuses a distance typed outside it.
pub(crate) fn length_range(command: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    match (command, key) {
        (crate::addons::pathtools::CENTERLINE, "tolerance") => Some(0.01..=10.0),
        (crate::addons::pathtools::CENTERLINE, "minimumBranchLength") => Some(0.0..=1_000_000.0),
        ("object.textWrap.options", "offset") => Some(vectorcraft_engine::TEXT_WRAP_OFFSET_RANGE),
        ("text.areaOptions", "width" | "height") => Some(1.0..=100_000.0),
        ("text.areaOptions", "gutter" | "rowGutter" | "inset" | "firstBaselineMin") => Some(0.0..=10_000.0),
        // The largest is the size of an infinite canvas. The command refuses a graph that reaches past
        // the edge of the document's own canvas.
        ("graph.create", "width" | "height") => Some(1.0..=2.0 * vectorcraft_doc::MAX_COORD_INFINITE),
        // The bounding shapes take an offset of 0 or more, and the command refuses one that takes
        // the shape past the edge of the document's canvas (an infinite one is the largest).
        (crate::addons::pathtools::BOUNDING_RECTANGLE | crate::addons::pathtools::BOUNDING_CIRCLE, "offset") => {
            Some(0.0..=vectorcraft_doc::MAX_COORD_INFINITE)
        }
        ("object.path.cleanUp", "sliverWidth") | ("select.object.hairlineSlivers", "width") => Some(vectorcraft_engine::HAIRLINE_SLIVER_WIDTH_RANGE),
        _ => None,
    }
}

/// The range of a number parameter (not a distance) of the commands this dialog edits, where the
/// command has one: the field keeps what is typed within it.
fn number_range(command: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    match (command, key) {
        (crate::addons::packaging::SET_FOLD_ANGLE, "angle") => Some(crate::addons::packaging::FOLD_ANGLES),
        (command, "angle") if crate::menus::smart_guides::step(command).is_some() => Some(vectorcraft_tools::rotation_step::RANGE),
        _ => None,
    }
}

/// The order the fields of the commands this dialog edits come in, where the order of their
/// names isn't it (the rest follow, by name).
fn order(command: &str) -> &'static [&'static str] {
    match command {
        crate::addons::pathtools::CENTERLINE => &["tolerance", "minimumBranchLength", "keepOriginal", "variableWidth"],
        crate::addons::cutting::WEED => &["margin", "box", "direction", "count", "spacing", "gap", "weight", "swatch"],
        crate::addons::cutting::BANNER => {
            &["hem", "top", "right", "bottom", "left", "grommets", "spacing", "grommetInset", "diameter", "weight", "swatch"]
        }
        crate::addons::cutting::NEST => &["roll", "width", "height", "margin", "spacing", "rotate", "usePreviewBounds"],
        // The public Trap options' order.
        "object.pathfinder.trap" => &["thickness", "heightWidth", "tintReduction", "trapsWithProcessColor", "reverseTraps"],
        "addon.color.printFixes" => &["inkLimit", "excludePureBlack", "removeWhiteOverprint", "overprintBlack", "textOnly", "fill", "stroke"],
        crate::addons::typetools::RELEASE => &["mode", "keepOriginal"],
        crate::addons::image::REMOVE_BACKGROUND | crate::addons::image::COLOR_MASK => {
            &["background", "colors", "contiguous", "match", "tolerance", "softness"]
        }
        crate::addons::cutting::BRIDGES => &["width", "count", "direction", "keepOriginal"],
        crate::addons::packaging::SET_ROLE_SWATCH => &["role", "swatch"],
        crate::addons::pathtools::BOUNDING_RECTANGLE | crate::addons::pathtools::BOUNDING_CIRCLE => &["offset", "each"],
        "object.path.cleanUp" => &["strayPoints", "unpaintedObjects", "emptyTextPaths", "hairlineSlivers", "sliverWidth"],
        crate::addons::typetools::COMMAND => &["attribute", "from", "to"],
        crate::addons::typetools::numbers::COMMAND => &["start", "step"],
        "object.mesh.create" => &["rows", "cols", "appearance", "highlight"],
        "edit.colors.overprintBlack" => &["remove", "percentage", "fill", "stroke", "includeCmyBlacks", "includeSpotBlacks"],
        _ => &[],
    }
}

/// The parameters of the commands this dialog edits that share a line ([`form::paired`]), each after the other in
/// [`order`].
fn pairs(command: &str) -> &'static [(&'static str, &'static str)] {
    match command {
        crate::addons::cutting::WEED => &[("count", "spacing"), ("gap", "weight")],
        crate::addons::cutting::BANNER => &[("top", "right"), ("bottom", "left"), ("spacing", "grommetInset"), ("diameter", "weight")],
        crate::addons::cutting::NEST => &[("width", "height"), ("margin", "spacing")],
        crate::addons::cutting::BRIDGES => &[("width", "count")],
        // The steps recorded from Text Tweaker and Make Numbers Sequence, as in the dialogs of their own.
        crate::addons::typetools::COMMAND => &[("from", "to")],
        crate::addons::typetools::numbers::COMMAND => &[("start", "step")],
        "object.mesh.create" => &[("rows", "cols")],
        "addon.color.printFixes" | "edit.colors.overprintBlack" => &[("fill", "stroke")],
        _ => &[],
    }
}

/// The parameters of the commands this dialog edits that pick one of some values.
fn choices(command: &str, key: &str) -> Option<form::Choices> {
    match (command, key) {
        ("type.pathOptions", "effect") => Some(crate::menus::PATH_EFFECTS),
        ("type.pathOptions", "alignToPath") => Some(PATH_ALIGN),
        (crate::addons::packaging::SET_ROLE_SWATCH, "role") => Some(crate::addons::packaging::ROLES),
        (crate::addons::typetools::RELEASE, "mode") => Some(crate::addons::typetools::RELEASE_MODES),
        (crate::addons::cutting::BRIDGES, "direction") => Some(crate::addons::cutting::BRIDGE_DIRECTIONS),
        ("text.areaOptions", "fit") => Some(AREA_FIT),
        ("text.areaOptions", "firstBaseline") => Some(FIRST_BASELINE),
        ("text.areaOptions", "verticalAlign") => Some(VERTICAL_ALIGN),
        (crate::addons::cutting::WEED, "direction") => Some(crate::addons::cutting::WEED_DIRECTIONS),
        (crate::addons::image::REMOVE_BACKGROUND | crate::addons::image::COLOR_MASK, "background") => Some(crate::addons::image::BACKGROUNDS),
        (crate::addons::image::REMOVE_BACKGROUND | crate::addons::image::COLOR_MASK, "match") => Some(crate::addons::image::MATCHES),
        ("object.rasterize", "antiAlias") => Some(RASTERIZE_ANTI_ALIAS),
        ("object.rasterize", "background") => Some(RASTERIZE_BACKGROUNDS),
        ("object.mesh.create", "appearance") => Some(MESH_APPEARANCES),
        ("object.repeat.options", "gridType") => Some(REPEAT_GRID_TYPES),
        (crate::menus::smart_guides::ANGLES, "angles") => Some(crate::menus::smart_guides::ANGLE_SETS),
        (crate::menus::snapping_presets::COMMAND, "preset") => Some(crate::menus::snapping_presets::CHOICES),
        _ => None,
    }
}

/// Object › Rasterize › Anti-aliasing: the modes `vectorcraft_render::AntiAlias` names, with its
/// labels, as the Rasterize effect's dialog lists them (`effect.rs`, `own_choices`).
const RASTERIZE_ANTI_ALIAS: form::Choices = &[("None", "none"), ("Art Optimized", "art"), ("Type Optimized", "type")];

/// Object › Rasterize › Background, as Document Raster Effects Settings and the Rasterize effect
/// list it. A color the command was given another way (black, a hex color) shows as it is.
const RASTERIZE_BACKGROUNDS: form::Choices = &[("White", "white"), ("Transparent", "transparent")];

/// Object › Create Gradient Mesh › Appearance: the values `object.mesh.create` takes.
const MESH_APPEARANCES: form::Choices = &[("Flat", "flat"), ("To Center", "center"), ("To Edge", "edge")];

/// Repeat Options › Grid Type of a grid repeat: the tile types, labeled as the Pattern Options
/// panel labels them (`panels/pattern_options.rs`, `TILE_LABELS`).
const REPEAT_GRID_TYPES: form::Choices = &[
    ("Grid", "grid"),
    ("Brick by Row", "brickByRow"),
    ("Brick by Column", "brickByColumn"),
    ("Hex by Column", "hexByColumn"),
    ("Hex by Row", "hexByRow"),
];

/// Object › Rasterize › Color Model: the values `object.rasterize` takes, the document's own
/// colour model first (#5660).
fn rasterize_color_models(command: &str, key: &str, cmyk: bool) -> Option<form::Choices> {
    match (command, key) {
        ("object.rasterize", "colorModel") => Some(if cmyk { RASTERIZE_CMYK } else { RASTERIZE_RGB }),
        _ => None,
    }
}

/// Object › Rasterize › Color Model in an RGB and in a CMYK document.
const RASTERIZE_RGB: form::Choices = &[("RGB", "rgb"), ("Grayscale", "grayscale"), ("Bitmap", "bitmap")];
const RASTERIZE_CMYK: form::Choices = &[("CMYK", "cmyk"), ("Grayscale", "grayscale"), ("Bitmap", "bitmap")];

/// Type on a Path Options › Align to Path.
const PATH_ALIGN: form::Choices = &[("Ascender", "ascender"), ("Descender", "descender"), ("Center", "center"), ("Baseline", "baseline")];

/// Area Type Options › Fit (Block is Dynamic Text's, as `type.dynamicText` sets it).
const AREA_FIT: form::Choices = &[("None", "none"), ("Auto Size", "autoHeight"), ("Shrink Text to Fit", "shrinkText"), ("Block", "block")];

/// Area Type Options › First Baseline.
const FIRST_BASELINE: form::Choices = &[
    ("Ascent", "ascent"),
    ("Cap Height", "capHeight"),
    ("x Height", "xHeight"),
    ("Leading", "leading"),
    ("Em Box Height", "emBoxHeight"),
    ("Fixed", "fixed"),
];

/// Area Type Options › Align (vertical alignment of the lines in each row/column).
const VERTICAL_ALIGN: form::Choices = &[("Top", "top"), ("Center", "center"), ("Bottom", "bottom"), ("Justify", "justify")];

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::i18n::LangExt as _;

    include!("../tests/support/dialogs/command/tests.rs");

    /// Playback's rows of a recorded step pair the fields its own dialog pairs, and a field whose partner was not
    /// recorded pairs with no other.
    #[test]
    fn recorded_steps_pair_the_fields_their_dialogs_pair() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        for (command, params, paired) in [
            ("addon.type.textTweaker", json!({"from": 12.0, "to": 36.0}), &["from"][..]),
            ("addon.type.textTweaker", json!({"from": 12.0, "seed": 4}), &[]),
            ("addon.type.numbers", json!({"end": 10, "start": 1, "step": 2}), &["start"]),
            ("addon.cutting.nest", json!({"width": 100.0, "height": 50.0, "margin": 9.0, "spacing": 4.0}), &["width", "margin"]),
            ("object.mesh.create", json!({"rows": 4, "highlight": 100}), &[]),
        ] {
            let Value::Object(params) = params else { panic!("an object") };
            let rows = step_rows(command, &params, Setting::of(&app));
            assert_eq!(rows.len(), params.len(), "{command}: a row for each of {params:?}");
            let joined: Vec<&str> = rows.iter().filter(|row| **row == (*row).clone().beside_next()).map(|row| row.key.as_str()).collect();
            assert_eq!(joined, paired, "{command}: {params:?}");
        }
    }

    /// The indents and marker positions of a recorded format step are distances, and its other numbers are not.
    #[test]
    fn a_recorded_formats_marker_positions_are_distances() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let Value::Object(params) = json!({"leftIndent": 6.0, "leftIndentPosition": 36.0, "firstLinePosition": 48.0, "hScale": 90.0}) else {
            panic!("an object")
        };
        let mut distances: Vec<&String> =
            params.keys().filter(|key| step_units("text.setFormat", key, &params, Setting::of(&app)).is_some()).collect();
        distances.sort();
        assert_eq!(distances, ["firstLinePosition", "leftIndent", "leftIndentPosition"]);
    }

    #[test]
    fn area_type_options_choices_match_the_params_doc() {
        let doc = vectorcraft_engine::find_command("text.areaOptions").unwrap().params;
        for key in ["firstBaseline", "verticalAlign"] {
            let values: Vec<&str> = choices("text.areaOptions", key).unwrap().iter().map(|(_, v)| *v).collect();
            assert!(doc.contains(&format!("{key}?: {}", values.join("|"))), "{key}: {values:?}");
        }
        assert!(choices("text.areaOptions", "firstBaselineMin").is_none(), "a distance, not a choice");
        assert!(choices("text.areaOptions", "inset").is_none());
    }

    /// Object › Rasterize › Color Model lists the models the command takes, the document's own first (#5660): every
    /// value runs, and picking Grayscale rasterizes in grays.
    #[test]
    fn rasterize_color_model_is_a_dropdown_of_the_models_the_command_takes() {
        for (mode, own) in [("rgb", "RGB"), ("cmyk", "CMYK")] {
            let models = rasterize_color_models("object.rasterize", "colorModel", mode == "cmyk").unwrap();
            assert_eq!(models.first(), Some(&(own, mode)), "the document's own model first");
            for (_, value) in models {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": mode})).unwrap();
                s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                s.execute("object.rasterize", &json!({"ppi": 72, "colorModel": value})).unwrap_or_else(|e| panic!("{mode} {value}: {e}"));
            }
        }
        assert!(rasterize_color_models("object.rasterize", "background", false).is_none());
        assert!(rasterize_color_models("document.rasterEffectsSettings", "colorModel", false).is_none());
        let (mut app, _) = prepared("object.rasterize");
        crate::menus::invoke(&mut app, "object.rasterize", json!({}));
        set(&mut app, "colorModel", json!("grayscale"));
        answer_ok(&mut app);
        // The ellipse's middle: its corner is the transparent background.
        let p = pixel(&app, true);
        assert!(p[0] == p[1] && p[1] == p[2] && p[0] < 128, "red in grayscale: {p:?}");
    }

    #[test]
    fn refused_repeat_options_open_preserves_the_grid_repeat_dialog() {
        let command = "object.repeat.options";
        let (mut app, id) = prepared(command);
        crate::menus::invoke(&mut app, command, json!({}));
        let token = app.command_dialog.open.as_ref().unwrap().token.clone();
        set(&mut app, "cols", json!(5));

        app.run("select.set", json!({"ids": []})).unwrap();
        let error = app.run("ui.paramDialog", json!({"command": command})).unwrap_err();
        assert!(error.contains("Select a repeat to open Repeat Options."));
        let open = app.command_dialog.open.as_ref().expect("the original dialog stays open");
        assert_eq!(open.command, command);
        assert!(Arc::ptr_eq(&open.token, &token));

        app.run("select.set", json!({"ids": [id]})).unwrap();
        answer_ok(&mut app);
        assert_eq!(cols(&app), 5);
        assert!(app.command_dialog.open.is_none());
    }

    /// Repeat Options opened with only some of its fields still previews.
    #[test]
    fn repeat_options_with_some_fields_preview() {
        for (make, key, value) in [
            ("object.repeat.grid", "cols", json!(4)),
            ("object.repeat.radial", "radius", json!(40.0)),
            ("object.repeat.mirror", "angle", json!(30.0)),
        ] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            app.run(make, json!({"ids": [id]})).unwrap();
            app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {key: value}})).unwrap();
            assert!(app.command_dialog.open.as_ref().unwrap().previews, "{make}");
        }
    }

    #[test]
    fn repeat_options_sends_bounded_whole_grid_counts() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("object.repeat.grid", json!({})).unwrap();
        app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {"rows": 2.5, "cols": 501}})).unwrap();

        answer_ok(&mut app);
        assert!(app.command_dialog.open.is_none());
        assert_eq!(repeat_value(&app, "rows"), Some(json!(2)));
        assert_eq!(cols(&app), 500);
    }

    #[test]
    fn path_options_refuses_spacing_outside_the_range_from_the_caller() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
        let text = app.run("text.createInPath", json!({"path": path["id"], "mode": "onPath", "text": "Along"})).unwrap();
        app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
        let id = vectorcraft_doc::NodeId(text["id"].as_u64().unwrap());
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        text.path_spacing = 1500.0;
        let before = app.session.doc().unwrap().doc.clone();
        app.run("ui.paramDialog", json!({"command": "type.pathOptions", "params": {"spacing": 1500, "effect": "skew"}})).unwrap();
        let dialog = id_of(&app);

        answer_ok(&mut app);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("`spacing` must be from -1000 to 1000, not 1500")
        ));
        assert_eq!(app.session.doc().unwrap().doc, before);
    }

    /// With a Radial repeat selected before an older Grid repeat, Repeat Options shows the Radial repeat's fields
    /// and previews.
    #[test]
    fn repeat_options_follow_the_first_selected_repeat() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        let grid = app.run("object.repeat.grid", json!({"ids": [a]})).unwrap()["id"].clone();
        let b = app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
        let radial = app.run("object.repeat.radial", json!({"ids": [b]})).unwrap()["id"].clone();
        assert!(grid.as_u64() < radial.as_u64(), "the Grid repeat is the older one");
        app.run("select.set", json!({"ids": [radial, grid]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let open = app.command_dialog.open.as_ref().unwrap();
        assert!(open.opening.contains_key("radius") && !open.opening.contains_key("cols"), "the Radial repeat fills the fields");
        assert!(open.previews, "the Radial repeat previews");
    }

    #[test]
    fn post_make_repeat_options_refuse_a_different_repeat_selection() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let existing = app.run("object.repeat.grid", json!({"cols": 2})).unwrap()["id"].as_u64().unwrap();
        let source = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let made = app.session.doc().unwrap().selection.objects[0];
        assert_ne!(made.0, existing);
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));

        let existing = NodeId(existing);
        let fields = crate::panels::pattern_options::repeat_fields_for;
        let before = [fields(&app, made), fields(&app, existing)];
        app.run("select.set", json!({"ids": [existing]})).unwrap();
        set(&mut app, "cols", json!(5));
        set(&mut app, "preview", json!(true));
        assert_eq!([fields(&app, made), fields(&app, existing)], before, "Preview leaves both repeats unchanged");

        assert_repeat_targets_refused(&mut app);
        assert_eq!([fields(&app, made), fields(&app, existing)], before, "OK leaves both repeats unchanged");
    }

    #[test]
    fn radial_repeat_options_refuse_a_different_repeat_selection() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let mut make = |x, instances| {
            let source = app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap();
            let repeat = app.run("object.repeat.radial", json!({"ids": [source["id"]], "instances": instances})).unwrap();
            vectorcraft_doc::NodeId(repeat["id"].as_u64().unwrap())
        };
        let a = make(50, 4);
        let b = make(200, 6);
        let fields = crate::panels::pattern_options::repeat_fields_for;
        let before = [fields(&app, a), fields(&app, b)];

        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "instances", json!(7));
        assert_eq!(fields(&app, a).unwrap()["instances"], json!(7), "Preview works before the selection changes");
        app.run("select.set", json!({"ids": [b]})).unwrap();
        set(&mut app, "instances", json!(9));
        assert_eq!([fields(&app, a), fields(&app, b)], before, "Preview leaves both repeats unchanged after the selection changes");

        assert_repeat_targets_refused(&mut app);
        assert_eq!([fields(&app, a), fields(&app, b)], before, "OK leaves both repeats unchanged");
    }

    #[test]
    fn repeat_options_refuse_a_repeat_converted_in_place() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let radial = app.run("object.repeat.radial", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));

        let grid = app.run("object.repeat.grid", json!({"cols": 3})).unwrap();
        assert_eq!(grid["id"], radial["id"], "conversion keeps the repeat ID");
        let before = app.session.active().unwrap().doc.clone();
        set(&mut app, "instances", json!(7));
        set(&mut app, "preview", json!(true));
        assert!(!app.session.in_interaction(), "Preview does not run after conversion");
        assert_eq!(app.ui.status, repeat_targets_refusal(), "the status bar says why");
        assert_eq!(app.session.active().unwrap().doc, before);

        assert_repeat_targets_refused(&mut app);
        assert_eq!(app.session.active().unwrap().doc, before);
    }

    fn assert_repeat_targets_refused(app: &mut VectorcraftApp) {
        let dialog = id_of(app);
        answer_ok(app);
        assert_eq!(id_of(app), dialog, "OK keeps the dialog open");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("The selected repeats changed")
        ));
    }

    /// Repeat Options edits the selection, so it refuses `ids` in `__params` and keeps the dialog already open.
    #[test]
    fn repeat_options_refuse_fixed_params_and_keep_the_open_dialog() {
        let command = "object.repeat.options";
        let (mut app, id) = prepared(command);
        crate::menus::invoke(&mut app, command, json!({}));
        let token = app.command_dialog.open.as_ref().unwrap().token.clone();

        let error = app.run("ui.paramDialog", json!({"command": command, "params": {"__params": {"ids": [id]}, "cols": 4}})).unwrap_err();
        assert!(error.contains("takes no `__params`"), "{error}");
        assert!(Arc::ptr_eq(&app.command_dialog.open.as_ref().expect("the original dialog stays open").token, &token));
    }

    /// Options chosen again while its dialog previews opens the new dialog at the repeat's own values, not the
    /// previewed ones: OK without an edit keeps them.
    #[test]
    fn repeat_options_chosen_again_during_preview_open_at_the_repeats_own_values() {
        for (make, key, own, previewed) in [
            ("object.repeat.radial", "instances", json!(4), json!(7)),
            ("object.repeat.grid", "cols", json!(2), json!(5)),
            ("object.repeat.mirror", "angle", json!(90.0), json!(30.0)),
        ] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run(make, json!({"ids": [source["id"]], key: own})).unwrap();
            let before = repeat_value(&app, key).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            set(&mut app, "preview", json!(true));
            set(&mut app, key, previewed);
            assert_ne!(repeat_value(&app, key).unwrap(), before, "{make}: the first dialog previews");

            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            assert_eq!(app.command_dialog.open.as_ref().unwrap().opening[key], before, "{make}: the field opens at the repeat's value");
            answer_ok(&mut app);
            assert!(app.command_dialog.open.is_none(), "{make}");
            assert_eq!(repeat_value(&app, key).unwrap(), before, "{make}: OK keeps the repeat's value");
        }
    }

    /// Type on a Path Options chosen again while its dialog previews opens at the type's own values too.
    #[test]
    fn path_options_chosen_again_during_preview_open_at_the_types_own_values() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap();
        let text = app.run("text.createInPath", json!({"path": path["id"], "mode": "onPath", "text": "Along"})).unwrap();
        app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        crate::menus::invoke(&mut app, "type.pathOptions", json!({}));
        let own = app.command_dialog.open.as_ref().unwrap().opening.clone();
        set(&mut app, "preview", json!(true));
        set(&mut app, "spacing", json!(12));
        assert_ne!(app.session.doc().unwrap().doc, before, "the first dialog previews");

        crate::menus::invoke(&mut app, "type.pathOptions", json!({}));
        assert_eq!(app.command_dialog.open.as_ref().unwrap().opening, own, "the fields open at the type's values");
        assert_eq!(app.session.doc().unwrap().doc, before);
    }

    /// Text Wrap Options › Offset is a distance, and its range is the one `object.textWrap.options`
    /// accepts: the command takes the range's ends and refuses an Offset outside them.
    #[test]
    fn text_wrap_offset_is_a_distance_within_the_commands_range() {
        assert!(lengths("object.textWrap.options").contains(&"offset"));
        assert!(!lengths("object.textWrap.options").contains(&"invert"));
        let range = length_range("object.textWrap.options", "offset").expect("a range");
        assert_eq!(range, vectorcraft_engine::TEXT_WRAP_OFFSET_RANGE);
        assert_eq!(length_range("object.textWrap.options", "invert"), None);
        assert_eq!(length_range("text.areaOptions", "lineGap"), None);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        for end in [*range.end(), *range.start()] {
            assert_eq!(s.execute("object.textWrap.options", &json!({ "offset": end })).unwrap()["offset"], json!(end));
        }
        for sent in [5000.0, -5000.0] {
            assert!(s.execute("object.textWrap.options", &json!({ "offset": sent })).is_err(), "{sent}");
        }
    }

    #[test]
    fn area_type_options_keep_an_oversized_width_with_normal_edit_bounds() {
        let (mut app, id) = prepared("text.areaOptions");
        let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("area text") };
        t.xf = craft_geom::Affine::scale_non_uniform(750.0, 1.0);
        let width = app.run("text.areaOptions", json!({})).unwrap()["width"].as_f64().unwrap();
        let limit = *length_range("text.areaOptions", "width").unwrap().end();
        assert!(width > limit);

        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id_of(&app));
        app.dialogs().unwrap().with(|host| {
            let held = host.get_by_id::<HostedParamDialog>(dialog).unwrap();
            assert_eq!(held.fields().number("width"), Some(width));
            assert!(host.set_json_field(&ctx, dialog, "width", json!((width + limit) / 2.0)).is_err());
        });
        set(&mut app, "inset", json!(5));
        answer_ok(&mut app);
        assert!(app.command_dialog.open.is_none());
        let reported = app.run("text.areaOptions", json!({})).unwrap();
        assert_eq!(reported["width"].as_f64(), Some(width));
        assert_eq!(reported["inset"].as_f64(), Some(5.0));
    }

    /// The ranges of Area Type Options' fields are the ones `text.areaOptions` takes, ends included.
    #[test]
    fn area_type_fields_keep_to_the_commands_ranges() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "a", "area": {"width": 100, "height": 60}})).unwrap();
        for key in ["gutter", "rowGutter", "inset", "firstBaselineMin", "width", "height"] {
            let range = length_range("text.areaOptions", key).expect("a range");
            for (end, past) in [(*range.end(), range.end() + 1.0), (*range.start(), range.start() - 1.0)] {
                assert!(s.execute("text.areaOptions", &json!({ key: past })).is_err(), "{key} {past}");
                s.execute("text.areaOptions", &json!({ key: end })).unwrap();
            }
        }
        for key in ["rows", "columns"] {
            let most = most_rows("text.areaOptions", key).expect("a limit");
            assert!(s.execute("text.areaOptions", &json!({ key: most + 1 })).is_err(), "{key}");
            s.execute("text.areaOptions", &json!({ key: most })).unwrap();
        }
    }

    /// The least number the size fields of a new graph keep is the least the command takes.
    #[test]
    fn graph_size_is_within_the_commands_range() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        for key in ["width", "height"] {
            assert!(lengths("graph.create").contains(&key));
            let least = *length_range("graph.create", key).expect("a range").start();
            assert!(s.execute("graph.create", &json!({"x": 10, "y": 10, key: least / 2.0})).is_err(), "{key}");
            s.execute("graph.create", &json!({"x": 10, "y": 10, key: least})).unwrap();
        }
    }

    /// The choices this dialog lists for Rasterize, Create Gradient Mesh and Repeat Options are the
    /// values their commands take (#8020, #7991): each one runs, and every language with complete
    #[test]
    fn document_scoped_dialog_confirms_only_in_its_opening_document() {
        for (scoped, switch) in [(true, false), (true, true), (false, true)] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let mut params = json!({"x": 10, "y": 10, "width": 20, "height": 20}).as_object().unwrap().clone();
            if scoped {
                params.insert("__doc".into(), json!(app.session.active().unwrap().uid));
            }
            open(&mut app, "shape.rectangle", "Rectangle", params).unwrap();
            pump(&mut app);
            if switch {
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            }
            answer_ok(&mut app);
            assert!(app.command_dialog.open.is_none());
            assert_eq!(app.session.active().unwrap().selection.is_empty(), scoped && switch);
            if switch {
                assert!(app.session.set_active(0));
                assert!(app.session.active().unwrap().selection.is_empty());
            }
        }
    }

    #[test]
    fn document_scoped_dialog_rejects_an_invalid_document_id() {
        for doc in [json!(null), json!("1"), json!(-1), json!(1.5)] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let params = json!({"width": 20, "height": 20, "__doc": doc}).as_object().unwrap().clone();
            assert!(open(&mut app, "shape.rectangle", "Rectangle", params).is_err(), "{doc}");
            assert!(app.command_dialog.open.is_none());
        }
    }

    /// menus has a row for each label.
    #[test]
    fn choice_fields_list_the_values_their_commands_take() {
        use vectorcraft_doc::pattern::TileType;
        use vectorcraft_render::AntiAlias;
        let listed = |command: &str, key: &str| choices(command, key).unwrap_or_else(|| panic!("{command} {key}: a choice"));
        let aa: Vec<(&str, &str)> = AntiAlias::ALL.iter().map(|a| (a.label(), a.id())).collect();
        assert_eq!(listed("object.rasterize", "antiAlias"), aa.as_slice());
        for (_, value) in listed("object.rasterize", "background") {
            assert!(vectorcraft_doc::Background::parse(value).is_some(), "{value}");
        }
        for (label, value) in listed("object.repeat.options", "gridType") {
            let tile = TileType::parse(value, None).unwrap_or_else(|| panic!("{value}"));
            assert_eq!((tile.id(), tile.label()), (*value, *label));
        }
        let run = |command: &str, key: &str, value: &str| {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            if command == "object.repeat.options" {
                s.execute("object.repeat.grid", &json!({"ids": [id], "rows": 2, "cols": 2})).unwrap();
            }
            s.execute(command, &json!({ key: value })).unwrap_or_else(|e| panic!("{command} {key} {value}: {e}"));
        };
        let fields = [
            ("object.rasterize", "antiAlias"),
            ("object.rasterize", "background"),
            ("object.mesh.create", "appearance"),
            ("object.repeat.options", "gridType"),
        ];
        for (command, key) in fields {
            for (label, value) in listed(command, key) {
                run(command, key, value);
                for lang in crate::i18n::Lang::all().filter(|l| l.complete_menus()) {
                    assert!(crate::i18n::has(lang, label), "{}: {label}", lang.code());
                }
            }
        }
    }

    use crate::addons::packaging::{SET_FOLD_ANGLE, SET_ROLE};

    /// The angle the open Set Fold Angle… dialog shows.
    fn shown_angle(app: &VectorcraftApp) -> Option<f64> {
        let id = id_of(app);
        app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().number("angle")))
    }

    /// Set Fold Angle… from its menu item → the angle its dialog opens on, the dialog then canceled; `None` when no
    /// dialog opens.
    fn opened_angle(app: &mut VectorcraftApp) -> Option<f64> {
        crate::menus::invoke(app, SET_FOLD_ANGLE, json!({}));
        app.command_dialog.open.as_ref()?;
        pump(app);
        let angle = shown_angle(app);
        answer_cancel(app);
        angle
    }

    #[test]
    fn set_fold_angle_opens_its_dialog_on_the_selected_lines_angle() {
        let (mut app, a, b) = fold_lines();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        assert_eq!(opened_angle(&mut app), Some(90.0), "a crease folds at 90° until it has an angle of its own");
        app.run(SET_FOLD_ANGLE, json!({"angle": 45})).unwrap();
        assert_eq!(opened_angle(&mut app), Some(45.0));
        // The cut line does not fold, so the crease's angle is still the one shown.
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        assert_eq!(opened_angle(&mut app), Some(45.0));
        // Lines that differ open on 90°.
        let c = app.run("shape.rectangle", json!({"x": 180, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run(SET_ROLE, json!({"role": "partialCut", "ids": [c]})).unwrap();
        app.run("select.set", json!({"ids": [a, c]})).unwrap();
        assert_eq!(opened_angle(&mut app), Some(90.0));
        // With only a cut line selected there is nothing to set: no dialog opens, and ui.menuDialog gives the reason.
        app.run("select.set", json!({"ids": [b]})).unwrap();
        assert_eq!(opened_angle(&mut app), None);
        assert!(app.command_dialog.open.is_none());
        let e = app.run("ui.menuDialog", json!({"command": SET_FOLD_ANGLE})).unwrap_err();
        assert!(e.contains("select a crease, partial cut or perforation line"), "{e}");
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("ui.menuDialog", json!({"command": SET_FOLD_ANGLE})).unwrap();
        pump(&mut app);
        assert_eq!(shown_angle(&app), Some(45.0));
        answer_cancel(&mut app);
        // The options dialog opened with an angle keeps it.
        crate::menus::invoke(&mut app, "ui.paramDialog", json!({"command": SET_FOLD_ANGLE, "label": "Set Fold Angle", "params": {"angle": 30}}));
        pump(&mut app);
        assert_eq!(shown_angle(&app), Some(30.0));
    }

    /// Set Fold Angle…'s Angle row takes -180° to 180°, the range the command takes, and shows every place the angle
    /// it opens on has.
    #[test]
    fn set_fold_angle_s_angle_row_keeps_the_commands_range() {
        let (mut app, a, _) = fold_lines();
        app.run(SET_FOLD_ANGLE, json!({"angle": 179.999999, "ids": [a]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let param = row(SET_FOLD_ANGLE, "angle", &json!(179.999999), Setting::of(&app)).expect("a row");
        match param.kind {
            ParamKind::Number { min, max, decimals, .. } => assert_eq!((min, max, decimals), (Some(-180.0), Some(180.0), 6)),
            _ => panic!("a number row"),
        }
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        assert_eq!(shown_angle(&app), Some(179.999999));
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id_of(&app));
        assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "angle", json!(181))).is_err(), "past the range");
        set(&mut app, "angle", json!(-180));
        answer_ok(&mut app);
        assert_eq!(fold_angle(&mut app, a), Some(-180.0));
    }

    /// Hairline Slivers' widths show in the stroke unit, or in points when that unit rounds the
    /// narrowest width (0.001 pt) to 0.
    #[test]
    fn sliver_widths_show_in_the_stroke_unit_unless_it_rounds_them_to_zero() {
        use vectorcraft_doc::Unit;
        assert_eq!(sliver_unit(Unit::Points), Unit::Points);
        assert_eq!(sliver_unit(Unit::Millimeters), Unit::Millimeters);
        assert_eq!(sliver_unit(Unit::Inches), Unit::Points);
        assert!(lengths("object.path.cleanUp").contains(&"sliverWidth"));
        assert!(lengths("select.object.hairlineSlivers").contains(&"width"));
        assert_eq!(length_range("object.path.cleanUp", "sliverWidth"), Some(vectorcraft_engine::HAIRLINE_SLIVER_WIDTH_RANGE));
    }

    /// An app whose previews trace off the UI thread, with the Centerline dialog open on a selected bar `width` by
    /// `height` points.
    fn centerline(width: f64, height: f64) -> VectorcraftApp {
        let mut app = windowed();
        app.trace_runs.off_the_ui_thread = true;
        app.run("file.new", json!({"width": 1200, "height": 1200})).unwrap();
        app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": width, "height": height})).unwrap();
        let params = json!({"tolerance": 0.5, "minimumBranchLength": 1.0, "keepOriginal": false, "variableWidth": false});
        open(&mut app, crate::addons::pathtools::CENTERLINE, "Centerline", params.as_object().unwrap().clone()).unwrap();
        app
    }

    fn tracing(app: &mut VectorcraftApp) -> &mut CenterlinePreview {
        &mut app.command_dialog.open.as_mut().expect("a command dialog is open").centerline
    }

    fn art(app: &VectorcraftApp) -> Arc<vectorcraft_doc::Document> {
        app.session.active().unwrap().doc.clone()
    }

    /// The tolerance on show, and `None` while no preview shows.
    fn shown_tolerance(app: &VectorcraftApp) -> Option<f64> {
        app.session.active().unwrap().interaction.as_ref()?.preview.as_ref()?.1["tolerance"].as_f64()
    }

    /// The window goes on while a preview is traced, a new value cancels the trace of the old one, and only the last
    /// value's result shows. OK keeps it as one step.
    #[test]
    fn centerline_preview_traces_off_the_ui_thread_and_drops_stale_values() {
        let mut app = centerline(100.0, 16.0);
        let (before, undo) = (art(&app), app.session.active().unwrap().history.undo.len());
        let gate = tracing(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        let first = tracing(&mut app).token().expect("a trace is in progress");
        assert_eq!(art(&app), before);
        assert_eq!(app.ui.status, "Updating the centerline preview…");
        pump(&mut app);
        assert!(!first.is_cancelled(), "the same values go on");

        set(&mut app, "tolerance", json!(1.0));
        assert!(first.is_cancelled(), "the trace of the old value stops");
        set(&mut app, "tolerance", json!(2.0));
        assert_eq!(tracing(&mut app).started, 1, "the canceled trace ends before another starts");
        assert_eq!(app.ui.status, "Updating the centerline preview…");
        set(&mut app, "tolerance", json!(1.0));

        drop(held);
        tracing(&mut app).wait();
        let held = gate.lock().unwrap();
        pump(&mut app);
        let second = tracing(&mut app).token().expect("the last value is traced");
        assert!(!second.is_cancelled());
        assert_eq!(tracing(&mut app).started, 2);
        assert_eq!(shown_tolerance(&app), None);

        drop(held);
        tracing(&mut app).wait();
        pump(&mut app);
        assert_eq!(shown_tolerance(&app), Some(1.0));
        assert_ne!(art(&app), before);
        assert_eq!(app.ui.status, "");

        // Another row that does not change the trace shows its result again.
        let source = before.layers[0].children().unwrap()[0].id;
        assert!(art(&app).node(source).is_none());
        set(&mut app, "keepOriginal", json!(true));
        assert!(art(&app).node(source).is_some());
        assert_eq!(tracing(&mut app).started, 2);

        let shown = art(&app);
        answer_ok(&mut app);
        assert!(app.command_dialog.open.is_none(), "OK closes the dialog");
        let state = app.session.active().unwrap();
        assert_eq!((state.doc.layers.clone(), state.history.undo.len()), (shown.layers.clone(), undo + 1));
        assert!(state.interaction.is_none());
    }

    /// Preview off, an edit of the document and Cancel each stop the trace in progress.
    #[test]
    fn centerline_preview_stops_with_the_dialog_and_restarts_on_an_edit() {
        let mut app = centerline(100.0, 16.0);
        let gate = tracing(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        let token = tracing(&mut app).token().unwrap();
        set(&mut app, "preview", json!(false));
        assert!(token.is_cancelled() && tracing(&mut app).token().is_none());
        assert_eq!(app.ui.status, "");

        drop(held);
        tracing(&mut app).wait();
        let held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        let token = tracing(&mut app).token().unwrap();
        app.run("shape.rectangle", json!({"x": 40, "y": 200, "width": 100, "height": 16})).unwrap();
        pump(&mut app);
        assert!(token.is_cancelled(), "the traced art is out of date");

        drop(held);
        tracing(&mut app).wait();
        let _held = gate.lock().unwrap();
        pump(&mut app);
        let token = tracing(&mut app).token().expect("the new art is traced");
        assert!(!token.is_cancelled());

        let before = art(&app);
        answer_cancel(&mut app);
        assert!(token.is_cancelled());
        assert_eq!((art(&app), app.ui.status.as_str()), (before, ""));
        assert!(!app.session.in_interaction());
    }

    /// A refusal of the traced shape shows in the status bar and is not traced again until a value changes.
    #[test]
    fn centerline_preview_reports_a_refusal_from_its_thread_once() {
        let mut app = centerline(1000.0, 1000.0);
        let before = art(&app);
        set(&mut app, "preview", json!(true));
        if tracing(&mut app).token().is_some() {
            tracing(&mut app).wait();
        }
        pump(&mut app);
        assert!(app.ui.status.contains("sampling budget"), "{}", app.ui.status);
        assert_eq!(art(&app), before);
        pump(&mut app);
        assert_eq!(tracing(&mut app).started, 1);
        answer_ok(&mut app);
        let dialog = id_of(&app);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("sampling budget")
        ));
        assert_eq!(tracing(&mut app).started, 1);
        assert_eq!(art(&app), before);
    }

    /// Back on refused values while another value is traced, the status bar gives the reason again, and a message shown
    /// in the meantime stays.
    #[test]
    fn centerline_preview_gives_a_refusal_again_when_its_values_return() {
        let mut app = centerline(1000.0, 1000.0);
        set(&mut app, "preview", json!(true));
        if tracing(&mut app).token().is_some() {
            tracing(&mut app).wait();
        }
        pump(&mut app);
        let refusal = app.ui.status.clone();
        assert!(refusal.contains("sampling budget"), "{refusal}");

        let gate = tracing(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "tolerance", json!(2.0));
        let token = tracing(&mut app).token().expect("the new value is traced");
        assert_eq!(app.ui.status, "Updating the centerline preview…");
        set(&mut app, "tolerance", json!(0.5));
        assert!(token.is_cancelled());
        assert_eq!(app.ui.status, refusal);
        assert_eq!(tracing(&mut app).started, 2, "the refused values are not traced again");

        drop(held);
        tracing(&mut app).wait();
        let _held = gate.lock().unwrap();
        set(&mut app, "tolerance", json!(2.0));
        assert!(tracing(&mut app).token().is_some());
        app.status("another message");
        set(&mut app, "tolerance", json!(0.5));
        assert_eq!(app.ui.status, "another message");
    }

    /// Values with a key the command does not take are refused without a trace.
    #[test]
    fn centerline_preview_traces_nothing_for_a_key_the_command_does_not_take() {
        let mut app = centerline(100.0, 16.0);
        let params = json!({"tolerance": 0.5, "__params": {"tolerence": 1}});
        open(&mut app, crate::addons::pathtools::CENTERLINE, "Centerline", params.as_object().unwrap().clone()).unwrap();
        set(&mut app, "preview", json!(true));
        assert_eq!(tracing(&mut app).started, 0);
        assert!(app.ui.status.contains("tolerence"), "{}", app.ui.status);
        assert_eq!(shown_tolerance(&app), None);
    }

    /// OK before the trace is done waits for it and keeps its result as one step.
    #[test]
    fn centerline_ok_waits_for_the_trace_in_progress() {
        let mut app = centerline(100.0, 16.0);
        let (before, undo) = (art(&app), app.session.active().unwrap().history.undo.len());
        let gate = tracing(&mut app).gate.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _held = gate.lock().unwrap();
            locked.send(()).unwrap();
            released.recv().unwrap();
        });
        is_locked.recv().unwrap();
        set(&mut app, "preview", json!(true));
        assert!(tracing(&mut app).token().is_some());
        assert_eq!(art(&app), before);
        release.send(()).unwrap();
        answer_ok(&mut app);
        holder.join().unwrap();
        assert!(app.command_dialog.open.is_none(), "OK closes the dialog");
        assert_ne!(art(&app), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        assert_eq!(app.ui.status, "");
    }

    /// The preview waits for an edit a tool computes on another thread, and traces the art that edit leaves.
    #[test]
    fn centerline_preview_traces_after_a_merge_on_another_thread() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut app = centerline(20.0, 20.0);
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        let view = app.view_info();
        app.session.select_tool("shapeBuilder", view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), view).unwrap();
        app.session.tool_poll(view, true).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 15.0, 10.0), view).unwrap();
        }
        assert!(app.session.tool_editing());
        let gate = tracing(&mut app).gate.clone();
        let _held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        assert_eq!(tracing(&mut app).started, 0);

        app.session.finish_tool_edit().unwrap();
        pump(&mut app);
        assert_eq!(tracing(&mut app).started, 1);
        assert!(tracing(&mut app).token().is_some());
    }

    /// OK on other values than the ones being traced lets the canceled trace end and keeps the final values.
    #[test]
    fn centerline_ok_on_new_values_ends_the_canceled_trace_first() {
        let mut app = centerline(100.0, 16.0);
        let undo = app.session.active().unwrap().history.undo.len();
        let gate = tracing(&mut app).gate.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let freed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let holder = std::thread::spawn({
            let freed = freed.clone();
            move || {
                let _held = gate.lock().unwrap();
                locked.send(()).unwrap();
                released.recv().unwrap();
                freed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        is_locked.recv().unwrap();
        set(&mut app, "preview", json!(true));
        let token = tracing(&mut app).token().unwrap();
        set(&mut app, "tolerance", json!(1.0));
        assert!(token.is_cancelled());
        release.send(()).unwrap();
        answer_ok(&mut app);
        assert!(freed.load(std::sync::atomic::Ordering::SeqCst), "OK waited for the canceled trace");
        holder.join().unwrap();
        assert!(app.command_dialog.open.is_none(), "OK closes the dialog");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// OK during a gesture that suspended the preview is refused at once and leaves the trace in progress.
    #[test]
    fn centerline_ok_during_a_gesture_waits_for_no_trace() {
        let mut app = centerline(100.0, 16.0);
        set(&mut app, "preview", json!(true));
        if tracing(&mut app).token().is_some() {
            tracing(&mut app).wait();
        }
        pump(&mut app);
        assert_eq!(shown_tolerance(&app), Some(0.5));
        let gate = tracing(&mut app).gate.clone();
        let _held = gate.lock().unwrap();
        set(&mut app, "tolerance", json!(1.0));
        let trace = tracing(&mut app).token().unwrap();
        app.session.active_mut().unwrap().interaction.as_mut().unwrap().over_dialog_preview = true;
        let (id, token) = (id_of(&app), app.command_dialog.open.as_ref().unwrap().token.clone());
        let fields = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).unwrap().fields().clone());
        assert!(confirm(&mut app, &token, &fields).is_err());
        assert!(!trace.is_cancelled());
        assert_eq!(shown_tolerance(&app), Some(0.5));
    }

    /// OK takes the result of the trace in progress: here that trace was canceled, which tracing again would not give.
    #[test]
    fn centerline_ok_takes_the_result_of_the_trace_in_progress() {
        let mut app = centerline(100.0, 16.0);
        let before = art(&app);
        let gate = tracing(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        tracing(&mut app).token().unwrap().cancel();
        drop(held);
        answer_ok(&mut app);
        let dialog = id_of(&app);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("cancelled")
        ));
        assert_eq!((art(&app), tracing(&mut app).started), (before, 1));
    }

    /// A thread that ends without a result leaves the trace to the command.
    #[test]
    fn centerline_preview_traces_at_once_after_a_lost_result() {
        let mut app = centerline(100.0, 16.0);
        let gate = tracing(&mut app).gate.clone();
        let _held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        assert_eq!(shown_tolerance(&app), None);
        tracing(&mut app).lose_result();
        pump(&mut app);
        assert_eq!(shown_tolerance(&app), Some(0.5));
        assert_eq!((tracing(&mut app).started, app.ui.status.as_str()), (1, ""));
    }

    /// Another document in front and a dialog that takes this one's place each cancel the trace.
    #[test]
    fn centerline_trace_stops_with_its_document_and_its_dialog() {
        for replaced in [false, true] {
            let mut app = centerline(100.0, 16.0);
            let gate = tracing(&mut app).gate.clone();
            let _held = gate.lock().unwrap();
            set(&mut app, "preview", json!(true));
            let token = tracing(&mut app).token().unwrap();
            if replaced {
                open(&mut app, "object.path.cleanUp", "Clean Up", Map::new()).unwrap();
                assert_eq!(app.ui.status, "");
            } else {
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                pump(&mut app);
                assert!(tracing(&mut app).token().is_none(), "nothing is selected in the new document");
            }
            assert!(token.is_cancelled(), "replaced: {replaced}");
        }
    }

    /// The preview and OK apply the result the thread handed back, and trace nothing on the UI thread: here that
    /// result is a cancellation, which tracing again would not give.
    #[test]
    fn centerline_preview_and_ok_take_the_threads_result() {
        let mut app = centerline(100.0, 16.0);
        let before = art(&app);
        let canceled = vectorcraft_doc::cancel::CancelToken::new();
        canceled.cancel();
        let run = vectorcraft_engine::cmd::CenterlineRun::prepare(&app.session, &json!({})).unwrap();
        tracing(&mut app).set_found(run.run(&canceled));
        set(&mut app, "preview", json!(true));
        assert!(app.ui.status.contains("cancelled"), "{}", app.ui.status);
        answer_ok(&mut app);
        let dialog = id_of(&app);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("cancelled")
        ));
        assert_eq!((art(&app), tracing(&mut app).started), (before, 0));
    }
}
