//! The generic parameter dialog (`ui.paramDialog`): edits a command's parameters and runs it on OK, with the
//! fixed ones (`__params`, not shown) added. One row per parameter the command takes, its kind from the value the
//! dialog opens with; the tables below say which are distances, choices and in what order.

use std::{borrow::Cow, ops::Range, sync::Arc};

use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use serde_json::{Map, Value};
use vectorcraft_doc::{NodeId, NodeKind, RepeatKind};

use super::centerline_preview::CenterlinePreview;
use super::form;
use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use super::preview::LivePreview;
use crate::VectorcraftApp;
use crate::i18n::Lang;

/// A document's place in its history: its uid, its revert count and its undo step (`History::step`).
pub(crate) type UndoStep = (u64, u64, (u64, u64));

/// The make Cancel undoes: its document's place in history after the make, the journal entries the make added and
/// the make's command id, for taking it and Cancel's Undo back out of the journal.
struct CancelUndo {
    step: UndoStep,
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
    #[cfg(test)]
    pub(crate) fn label(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.label.as_str())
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
    /// The fixed parameters (`__params`) sent with the dialog's own.
    fixed: Map<String, Value>,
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
    /// The document checked for File > Revert, with its revert count when the dialog opened: `doc`, or the active
    /// document for a dialog that previews.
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
pub(crate) fn open(app: &mut VectorcraftApp, command: &str, label: &str, mut params: Map<String, Value>) -> Result<Value, String> {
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
    let radial_mirror = app.session.prefs.repeat_preview_radial_mirror;
    let previews = if repeat_targets.is_some() { first_selected_previews(app, radial_mirror) } else { previews(command) };
    let reverts_of = doc.or_else(|| app.session.active().filter(|_| previews).map(|st| (st.uid, st.reverts)));
    let setting = Setting::of(app);
    let fields = form::fields_of(&command_params(command, &params, setting), &params);
    let token = Arc::new(());
    let canvas = preview_canvas(app);
    let dialog = {
        let (key, heading, opening) = (command.to_string(), heading_label(label), params.clone());
        HostedParamDialog::command(&ctx, command, fields, move |fields| {
            ParamDialog::command(key.clone(), heading.clone(), command_params(&key, &opening, setting))
                .previews_on(previews, canvas)
                .values(craft::ui::contract::Bind::bound(fields))
        })
        // The Preview box starts off, as production's dialogs did (#5360).
        .preview_off()
    };
    let ok_token = token.clone();
    let cancel_token = token.clone();
    let options = HeldOptions { cancel: Some(Box::new(move |app: &mut VectorcraftApp| cancel(app, &cancel_token))), ..Default::default() };
    let id = open_held_with(app, dialog, move |app, answer| confirm(app, &ok_token, &answer.fields).map(|_| ()), options).ok_or("no window")?;
    app.command_dialog.open = Some(Open {
        id,
        command: command.to_string(),
        label: label.to_string(),
        opening: params,
        fixed,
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
/// that document is active and the step is still its last one. A dialog that replaces this one keeps the make.
pub(crate) fn cancel_undoes(app: &mut VectorcraftApp, before: Option<UndoStep>, after: Option<UndoStep>, journal: Range<usize>, id: &str) {
    if let (Some((uid, reverts, (previous, _))), Some(step @ (made_uid, made_reverts, (made, _)))) = (before, after)
        && (uid, reverts) == (made_uid, made_reverts)
        && made != 0
        && made != previous
    {
        let (rewrites, recording) = (app.session.journal.rewrites(), crate::panels::actions::recording_id(app));
        let Some(open) = app.command_dialog.open.as_mut() else { return };
        open.undoes = Some(CancelUndo { step, journal, rewrites, recording, in_action: false, command: id.to_owned() });
    }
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
    step(app, &mut open);
    // Nothing the step runs opens a dialog; a holder set meanwhile is the newer one.
    if app.command_dialog.open.is_none() {
        app.command_dialog.open = Some(open);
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
    let params = command_params(&open.command, &open.opening, Setting::of(app));
    let mut json = form::json_of(&params, &fields);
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
        let value = call(&open.command, &open.fixed, open.linked, json);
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
/// error keeps it open with the reason under its rows. A dialog opened on one document's objects (`__doc`, its uid)
/// closes without applying its values once another document is the active one. That dialog, and a dialog that
/// previews, stays open and runs nothing once File > Revert replaced the content of the document it opened on.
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
    let params = command_params(&open.command, &open.opening, Setting::of(app));
    let value = call(&open.command, &open.fixed, open.linked, form::json_of(&params, fields));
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
/// needs no free recording step.
fn cancel(app: &mut VectorcraftApp, token: &Arc<()>) {
    let Some(mut open) = app.command_dialog.open.take_if(|o| Arc::ptr_eq(&o.token, token)) else { return };
    open.centerline.stop(app);
    if on_document(app, &open) && !reverted(app, &open) {
        open.preview.cancel(app);
    }
    let Some(CancelUndo { step: (uid, reverts, step), journal, rewrites, recording: _, in_action, command }) = open.undoes else { return };
    // An edit a tool computes on another thread is applied before the history is checked: Undo would apply it
    // first and then take it back instead of the make.
    let requests = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, requests);
    let Some(st) = app.session.active().filter(|st| st.uid == uid) else {
        app.status(tl!("Cancel did not undo the repeat because another document is active."));
        return;
    };
    if st.reverts != reverts {
        return;
    }
    if st.history.step() != step {
        app.status(tl!("Cancel did not undo the repeat because the history changed after it was made."));
        return;
    }
    if st.undo_group.is_some() || st.interaction.is_some() {
        app.status(tl!("Cancel did not undo the repeat because another edit is in progress."));
        return;
    }
    if in_action {
        app.status(tl!("Cancel did not undo the repeat because an Action has recorded it."));
        return;
    }
    let undo_at = app.session.journal.len();
    // Whether the make is still the journal's last command, under the numbers noted after it.
    let make_is_last = app.session.journal.rewrites() == rewrites
        && undo_at == journal.end
        && !journal.is_empty()
        && app.session.journal.get(journal.end - 1).is_some_and(|(id, _)| id == &command);
    let discard_recorded_steps = make_is_last && crate::panels::actions::recording_start(app).is_some_and(|start| start <= journal.start);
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
    // records Edit > Undo: taking the make out would number the recording's steps down past its start.
    if crate::panels::actions::recording_start(app).is_some_and(|start| start > journal.start) {
        return;
    }
    // Remove both commands and the redo entry. The history check above identifies the make. Undo gives it a fresh
    // serial, so look for a new redo tip.
    if make_is_last
        && app.session.journal.len() == undo_at + 1
        && app.session.take_back_journaled(undo_at, "edit.undo").is_some()
        && app.session.take_back_journaled(journal.start, &command).is_some()
    {
        // Taking back entries preserves the journal's rewrite count. Recount before the next recorded step.
        app.ui.recording_tail = None;
        app.ui.recording_checked = None;
        if let Some(st) = app.session.active_mut().filter(|st| st.uid == uid)
            && st.history.redo.last().is_some_and(|entry| entry.serial() != step.1)
        {
            st.history.redo.pop();
        }
    }
}

fn on_document(app: &VectorcraftApp, open: &Open) -> bool {
    open.doc.is_none_or(|(uid, _)| app.session.active().is_some_and(|st| st.uid == uid))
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
/// the rest by name, Area Type Options' Text Flow last.
fn command_params(command: &str, opening: &Map<String, Value>, setting: Setting) -> Vec<Param> {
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
    let mut rows = command_params(command, params, setting);
    rows.retain(|row| match params.get(&row.key) {
        Some(Value::Bool(_) | Value::Number(_)) => !STEP_REFERENCES.contains(&row.key.as_str()) || is_step_value(command, &row.key),
        Some(Value::String(text)) => {
            (is_step_text(command, &row.key) && !is_step_value(command, &row.key))
                || (hex_rgb(text).is_some() && is_color_param(command, &row.key))
                || choices(command, &row.key).is_some()
                || is_text_flow(command, &row.key)
                || rasterize_color_models(command, &row.key, setting.cmyk).is_some()
        }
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
    rows.into_iter().map(in_units).collect()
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
        || matches!(key, "fill" | "stroke" | "hex" | "background" | "against" | "source" | "from" | "to" | "value")
}

/// Whether `key` of `command` holds text a person writes: one of [`STEP_TEXTS`], or the word that Check Spelling's
/// Change All puts in place of each word.
fn is_step_text(command: &str, key: &str) -> bool {
    STEP_TEXTS.contains(&key) || (command == "text.spelling.change" && key == "to")
}

/// The params of a recorded step as its dialog reads them: a color recorded as its components is its `#rrggbb`.
pub(super) fn step_params(params: &Map<String, Value>) -> Cow<'_, Map<String, Value>> {
    let recorded = params.get("color").filter(|color| !color.is_string()).and_then(vectorcraft_engine::cmd::color_value);
    let Some(color) = recorded else { return Cow::Borrowed(params) };
    let mut params = params.clone();
    params.insert("color".into(), Value::String(color.to_hex()));
    Cow::Owned(params)
}

/// The `#rrggbb` `picked` in the color model of the color `recorded` as its components; `None` for one that was
/// recorded as text.
pub(super) fn in_recorded_model(recorded: &Value, picked: &Value) -> Option<Value> {
    let recorded = Some(recorded).filter(|color| !color.is_string()).and_then(vectorcraft_engine::cmd::color_value)?;
    let picked = vectorcraft_color::Color::from_display_rgb_in(hex_rgb(picked.as_str()?)?, recorded.model());
    Some(crate::panels::color_json(&picked))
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
        "text.setFormat" => &["leftIndent", "rightIndent", "firstLineIndent", "spaceBefore", "spaceAfter"],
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
            let whole = n.is_i64() || n.is_u64();
            let range = number_range(command, key);
            // A ranged number (a fold angle) is shown to every place it keeps.
            let decimals = match range {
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
            if key == "ppi" {
                param = param.unit(UnitKind::PixelsPerInch);
            }
            param
        }
        // Text that reads as a color is still text.
        Value::String(s) => match hex_rgb(s).filter(|_| !is_step_text(command, key)) {
            Some(rgb) => Param::new(key, label, ParamKind::color(Some(rgb))),
            None if s.contains('\n') => Param::new(key, label, ParamKind::text(s.clone())).multiline(4),
            None => Param::new(key, label, ParamKind::text(s.clone())),
        },
        _ => return None,
    })
}

/// `#rrggbb` as colour components.
fn hex_rgb(s: &str) -> Option<[f32; 3]> {
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6)?;
    let channel = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok().map(|v| f32::from(v) / 255.0);
    Some([channel(0)?, channel(2)?, channel(4)?])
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
/// decides the dialog's fields ([`crate::panels::pattern_options::repeat_fields`]). A Grid repeat does: the public page
/// for the grid options lists a Preview checkbox, and the radial and mirror pages do not. A Radial or Mirror repeat
/// does while `radial_mirror` (Preferences › General › Repeat › Preview in Radial and Mirror Repeat Options) is on.
fn first_selected_previews(app: &VectorcraftApp, radial_mirror: bool) -> bool {
    let first = vectorcraft_engine::cmd::selected_repeats(&app.session).first().copied();
    let Some(NodeKind::Repeat(spec)) = first.and_then(|id| app.session.active()?.doc.node(id)).map(|node| &node.kind) else { return false };
    match spec.kind {
        RepeatKind::Grid { .. } => true,
        RepeatKind::Radial { .. } | RepeatKind::Mirror { .. } => radial_mirror,
        RepeatKind::Repeater(_) => false,
    }
}

/// The parameters the command runs with: the dialog's values and the fixed ones.
fn call(command: &str, fixed: &Map<String, Value>, linked: Option<f64>, mut params: Map<String, Value>) -> Value {
    params.extend(fixed.clone());
    // Area Type Options: a Row Gutter left as it opened, on rows without a gutter of their own,
    // isn't sent, so the rows take the Gutter.
    if let Some(linked) = linked
        && params.get("rowGutter").and_then(Value::as_f64) == Some(linked)
    {
        params.remove("rowGutter");
    }
    // Weed Box and Lines: a Spacing of 0, or none, leaves the Count in use; any other Spacing is
    // sent instead of the Count, so the command refuses one below 0.
    if command == crate::addons::cutting::WEED {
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

/// The range (points) of a distance parameter of the commands this dialog edits, where the
/// command has one: the field refuses a distance typed outside it.
pub(crate) fn length_range(command: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    match (command, key) {
        (crate::addons::pathtools::CENTERLINE, "tolerance") => Some(0.01..=10.0),
        (crate::addons::pathtools::CENTERLINE, "minimumBranchLength") => Some(0.0..=1_000_000.0),
        ("object.textWrap.options", "offset") => Some(vectorcraft_engine::TEXT_WRAP_OFFSET_RANGE),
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
    use vectorcraft_doc::{NodeKind, TextFlow, VerticalAlign};
    use vectorcraft_engine::Session;

    use super::*;
    use crate::i18n::LangExt as _;

    /// An app with a window context, so a dialog can open.
    fn windowed() -> VectorcraftApp {
        crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
    }

    fn id_of(app: &VectorcraftApp) -> DialogId {
        app.command_dialog.open.as_ref().expect("a command dialog is open").id
    }

    /// One frame's pump, twice: the pump of this dialog and then the host's drain of its answers.
    fn pump(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        for _ in 0..2 {
            crate::dialogs::host::pump(app, &ctx);
        }
    }

    /// Sets `field` as automation does and runs a frame.
    fn set(app: &mut VectorcraftApp, field: &str, value: Value) {
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id_of(app));
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, field, value)).unwrap();
        pump(app);
    }

    fn answer_ok(app: &mut VectorcraftApp) {
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id_of(app));
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
        pump(app);
    }

    fn answer_cancel(app: &mut VectorcraftApp) {
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id_of(app));
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
        pump(app);
    }

    /// The text area of node `$id`.
    macro_rules! area {
        ($app:expr, $id:expr) => {
            match &$app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId($id)).unwrap().kind {
                NodeKind::Text(t) => &t.area,
                _ => panic!("text"),
            }
        };
    }

    /// A window app with the object `command` edits selected → the object's id.
    fn prepared(command: &str) -> (VectorcraftApp, u64) {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let rect = json!({"x": 10, "y": 10, "width": 20, "height": 20});
        let id = match command {
            "text.areaOptions" => app.run("text.create", json!({"x": 20, "y": 20, "text": "Hello", "area": {"width": 200, "height": 200}})),
            "object.rasterize" => {
                let id = app.run("shape.ellipse", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
                app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
                Ok(json!({ "id": id }))
            }
            "object.repeat.options" => {
                let id = app.run("shape.rectangle", rect).unwrap()["id"].as_u64().unwrap();
                app.run("object.repeat.grid", json!({"ids": [id], "rows": 2, "cols": 2})).unwrap();
                Ok(json!({ "id": id }))
            }
            _ => app.run("shape.rectangle", rect),
        }
        .unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        (app, id)
    }

    /// The top-left pixel of the selected raster.
    fn corner(app: &VectorcraftApp) -> [u8; 4] {
        pixel(app, false)
    }

    /// The top-left or the middle pixel of the selected raster.
    fn pixel(app: &VectorcraftApp, middle: bool) -> [u8; 4] {
        let st = app.session.active().unwrap();
        let key = st.selection.objects.iter().find_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
            Some(NodeKind::Image(i)) => Some(i.key.clone()),
            _ => None,
        });
        let decoded = craft_image_codecs::decode(&st.doc.images[&key.expect("the object became an image")].bytes).unwrap();
        let img = image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap();
        let (x, y) = if middle { (img.width() / 2, img.height() / 2) } else { (0, 0) };
        img.get_pixel(x, y).0
    }

    fn cols(app: &VectorcraftApp) -> u64 {
        crate::panels::pattern_options::repeat_fields(app).unwrap().1["cols"].as_u64().unwrap()
    }

    #[test]
    fn hosted_commands_keep_actual_keyboard_edits_until_ok() {
        use egui::accesskit::Role;
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let type_and_accept = |app: &mut VectorcraftApp, command: &str, name: &str, role: Role, value: &str, preview: bool| {
            let ctx = app.ui_ctx.clone().unwrap();
            let time = std::cell::Cell::new(0.0);
            let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                ctx.enable_accesskit();
                time.set(time.get() + 0.1);
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time.get()), screen_rect: Some(viewport), ..Default::default() })
            };
            let locate = |app: &mut VectorcraftApp, label: &str, role: Role| {
                frame(app, vec![]);
                let nodes = frame(app, vec![]).platform_output.accesskit_update.unwrap().nodes;
                let node = nodes
                    .iter()
                    .map(|(_, node)| node)
                    .find(|node| {
                        node.role() == role
                            && (node.label() == Some(label)
                                || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label))))
                    })
                    .unwrap_or_else(|| panic!("{command}: missing {role:?} {label}"));
                let b = node.bounds().unwrap();
                let at = pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                assert!(viewport.contains(at), "{command}: {label} is reachable");
                at
            };
            let click = |app: &mut VectorcraftApp, at: Pos2| {
                frame(app, vec![Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                }
                frame(app, vec![]);
            };
            frame(app, vec![]);
            assert_eq!(ctx.content_rect(), viewport);
            crate::menus::invoke(app, command, json!({}));
            let id = id_of(app);
            if preview {
                let toggle = locate(app, "Preview", Role::CheckBox);
                click(app, toggle);
                assert!(app.session.in_interaction(), "{command}: pointer turns Preview on");
            }
            let at = locate(app, name, role);
            click(app, at);
            frame(app, vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
            frame(app, vec![Event::Text(value.to_owned())]);
            frame(app, vec![Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
            frame(app, vec![]);
            let live_columns = preview.then(|| cols(app));
            let ok = locate(app, "OK", Role::Button);
            click(app, ok);
            frame(app, vec![]);
            assert!(app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()), "{command}: OK closes the dialog");
            live_columns
        };

        let (mut repeat, _) = prepared("object.repeat.options");
        let preview = type_and_accept(&mut repeat, "object.repeat.options", "Columns", Role::SpinButton, "5", true);
        let (mut selection, _) = prepared("select.save");
        type_and_accept(&mut selection, "select.save", "Name", Role::TextInput, "Typed selection", false);
        let saved = &selection.session.active().unwrap().doc.saved_selections;
        assert_eq!((preview, cols(&repeat), saved.last().map(|s| s.name.as_str())), (Some(5), 5, Some("Typed selection")));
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

    /// Each row of a command's dialog, set as automation sets it and confirmed, reaches the engine under its
    /// own name.
    #[test]
    fn a_parameter_row_sets_its_commands_param() {
        struct Row {
            command: &'static str,
            field: &'static str,
            value: Value,
            effect: fn(&VectorcraftApp, u64) -> bool,
        }
        let rows = [
            Row {
                command: "text.areaOptions",
                field: "verticalAlign",
                value: json!("center"),
                effect: |app, id| area!(app, id).vertical_align == VerticalAlign::Center,
            },
            Row {
                command: "text.areaOptions",
                field: "firstBaseline",
                value: json!("emBoxHeight"),
                effect: |app, id| area!(app, id).first_baseline == vectorcraft_doc::FirstBaseline::EmBoxHeight,
            },
            Row { command: "text.areaOptions", field: "flow", value: json!("rows"), effect: |app, id| area!(app, id).flow == TextFlow::Rows },
            Row { command: "object.rasterize", field: "background", value: json!("white"), effect: |app, _| corner(app) == [255, 255, 255, 255] },
            Row {
                command: "object.mesh.create",
                field: "appearance",
                value: json!("center"),
                effect: |app, _| {
                    let st = app.session.active().unwrap();
                    st.selection.objects.iter().any(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Mesh(_))))
                },
            },
            Row {
                command: "object.repeat.options",
                field: "gridType",
                value: json!("brickByRow"),
                effect: |app, _| crate::panels::pattern_options::repeat_fields(app).unwrap().1["gridType"] == json!("brickByRow"),
            },
        ];
        for row in rows {
            let (mut app, id) = prepared(row.command);
            // A click on the menu row: Create Gradient Mesh… carries the values its dialog opens on.
            let item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some(row.command)).expect("a menu row");
            let (cmd, p) = crate::menus::click_target(&item.label, row.command, &item.params);
            crate::menus::invoke(&mut app, &cmd, p);
            set(&mut app, row.field, row.value);
            answer_ok(&mut app);
            assert!((row.effect)(&app, id), "{} {}", row.command, row.field);
            assert!(app.command_dialog.open.is_none(), "{}: OK closed the dialog", row.command);
        }
    }

    /// Area Type Options: a Row Gutter of its own is sent as set, and one left as it opened follows the Gutter.
    #[test]
    fn a_row_gutter_left_as_opened_follows_the_gutter() {
        let (mut app, id) = prepared("text.areaOptions");
        let gutters = |app: &VectorcraftApp| (area!(app, id).gutter, area!(app, id).row_gutter);
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "rowGutter", json!(30.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (18.0, Some(30.0)));
        // Rows with a gutter of their own keep it when only the Gutter changes.
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "gutter", json!(12.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (12.0, Some(30.0)));
        // Without one, a changed Gutter is the rows' too.
        app.run("text.areaOptions", json!({"gutter": 18})).unwrap();
        crate::menus::invoke(&mut app, "text.areaOptions", json!({}));
        set(&mut app, "gutter", json!(10.0));
        answer_ok(&mut app);
        assert_eq!(gutters(&app), (10.0, None));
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

    /// #2651: with Preview on, the repeat on the canvas follows the fields while the dialog is open; Cancel puts it
    /// back without a step of history; OK keeps what was previewed as one step.
    #[test]
    fn grid_repeat_options_preview_on_the_canvas() {
        let (mut app, _) = prepared("object.repeat.options");
        let steps = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3, "the canvas shows 3 columns while the dialog is open");
        assert!(app.session.in_interaction());
        set(&mut app, "cols", json!(4));
        assert_eq!(cols(&app), 4, "and follows the next edit");
        answer_cancel(&mut app);
        assert_eq!(cols(&app), 2, "Cancel restores the original repeat");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "and adds no undo step");
        assert!(!app.session.in_interaction());
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        assert_eq!(cols(&app), 5);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(cols(&app), 2, "one Undo takes the whole change back");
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

    /// Once File > Revert replaced the document's content, Grid Repeat Options neither previews its values on the
    /// restored repeat nor applies them on OK, which stays open with the reason; a dialog opened after the revert
    /// applies its values.
    #[test]
    fn grid_repeat_options_refuse_values_from_before_file_revert() {
        let (mut app, id) = prepared("object.repeat.options");
        let dir = vectorcraft_testkit::TempDir::new("grid-repeat-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3);

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(cols(&app), 2, "the restored repeat");
        set(&mut app, "cols", json!(4));
        assert_eq!(cols(&app), 2, "no preview on the restored repeat");
        assert!(!app.session.in_interaction());
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = id_of(&app);
        answer_ok(&mut app);
        assert_eq!(cols(&app), 2, "OK leaves the restored repeat as it was");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        answer_cancel(&mut app);
        assert_eq!(cols(&app), 2, "Cancel rolls nothing back on the restored repeat");
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        assert_eq!(cols(&app), 5, "a dialog opened after the revert applies its values");
    }

    /// Cancel in the Repeat Options that a make opened undoes nothing once File > Revert replaced the document's
    /// content: the restored document and its history stay as the revert left them.
    #[test]
    fn repeat_make_cancel_after_file_revert_leaves_the_restored_document() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("repeat-make-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let st = app.session.doc().unwrap();
        let (restored, undo, redo) = (st.doc.clone(), st.history.undo.len(), st.history.redo.len());
        answer_cancel(&mut app);
        let st = app.session.doc().unwrap();
        assert!(app.command_dialog.open.is_none());
        assert_eq!(st.doc, restored, "Cancel leaves the restored document");
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo), "Cancel leaves the history");
    }

    /// Radial and Mirror Repeat Options have no Preview (their public pages list none): their fields apply on OK
    /// only. With Preferences › General › Repeat › Preview in Radial and Mirror Repeat Options on, they preview as
    /// Grid Repeat Options does: the canvas follows the field, and Cancel puts the repeat back without a step.
    #[test]
    fn radial_repeat_options_have_no_preview() {
        for (make, key, first, next) in
            [("object.repeat.radial", "instances", json!(4), json!(7)), ("object.repeat.mirror", "angle", json!(90.0), json!(45.0))]
        {
            for on in [false, true] {
                let mut app = windowed();
                app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
                app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": on})).unwrap();
                let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
                app.run(make, json!({"ids": [id], key: first})).unwrap();
                let value = |app: &VectorcraftApp| crate::panels::pattern_options::repeat_fields(app).unwrap().1[key].clone();
                assert_eq!(value(&app), first, "{make}");
                let steps = app.session.doc().unwrap().history.undo.len();
                crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
                let (ctx, dialog) = (app.ui_ctx.clone().unwrap(), id_of(&app));
                let refused = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "preview", json!(true)));
                pump(&mut app);
                set(&mut app, key, next.clone());
                if on {
                    assert!(refused.is_ok(), "{make}: Preview is offered");
                    assert_eq!(value(&app), next, "{make}: the canvas follows the field");
                    assert!(app.session.in_interaction());
                    answer_cancel(&mut app);
                    assert_eq!(value(&app), first, "{make}: Cancel puts the repeat back");
                    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}: without a step");
                    crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
                    set(&mut app, "preview", json!(true));
                    set(&mut app, key, next.clone());
                } else {
                    assert!(refused.is_err(), "{make}: no Preview checkbox to set");
                    assert_eq!(value(&app), first, "{make}: nothing previews");
                }
                answer_ok(&mut app);
                assert_eq!(value(&app), next, "{make}: OK applies the field");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{make}: as one step");
                assert!(!app.session.in_interaction());
            }
        }
    }

    /// Repeat Options opened with only some of its fields previews by its target's kind: Grid always, Radial and
    /// Mirror only with Preview in Radial and Mirror Repeat Options on.
    #[test]
    fn repeat_options_with_some_fields_preview_by_the_target_kind() {
        for (make, key, value, needs_pref) in [
            ("object.repeat.grid", "cols", json!(4), false),
            ("object.repeat.radial", "radius", json!(40.0), true),
            ("object.repeat.mirror", "angle", json!(30.0), true),
        ] {
            for on in [false, true] {
                let mut app = windowed();
                app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
                app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": on})).unwrap();
                let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
                app.run(make, json!({"ids": [id]})).unwrap();
                app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {key: value}})).unwrap();
                let previews = app.command_dialog.open.as_ref().unwrap().previews;
                assert_eq!(previews, on || !needs_pref, "{make} with the preference {on}");
            }
        }
    }

    /// With a Radial repeat selected before an older Grid repeat, Repeat Options shows the Radial repeat's fields
    /// and previews as Radial Repeat Options does.
    #[test]
    fn repeat_options_preview_follows_the_first_selected_repeat() {
        for on in [false, true] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": on})).unwrap();
            let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            let grid = app.run("object.repeat.grid", json!({"ids": [a]})).unwrap()["id"].clone();
            let b = app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
            let radial = app.run("object.repeat.radial", json!({"ids": [b]})).unwrap()["id"].clone();
            assert!(grid.as_u64() < radial.as_u64(), "the Grid repeat is the older one");
            app.run("select.set", json!({"ids": [radial, grid]})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            let open = app.command_dialog.open.as_ref().unwrap();
            assert!(open.opening.contains_key("radius") && !open.opening.contains_key("cols"), "the Radial repeat fills the fields");
            assert_eq!(open.previews, on, "Radial first with the preference {on}");
        }
    }

    /// The selected repeat's option `key`, or `None` with no repeat selected.
    fn repeat_value(app: &VectorcraftApp, key: &str) -> Option<Value> {
        crate::panels::pattern_options::repeat_fields(app).and_then(|(_, fields)| fields.get(key).cloned())
    }

    /// Object › Repeat › Radial, Grid and Mirror make the repeat at once. With Preferences › General › Repeat › Open
    /// Repeat Options After Making a Repeat on, Repeat Options then opens on the new repeat: OK applies its values
    /// after the make, and Cancel takes the repeat back when the make was a standalone edit.
    #[test]
    fn repeat_options_open_after_making_a_repeat_with_the_preference() {
        for (make, key, next) in [
            ("object.repeat.radial", "instances", json!(5)),
            ("object.repeat.grid", "cols", json!(4)),
            ("object.repeat.mirror", "angle", json!(30.0)),
        ] {
            for on in [false, true] {
                let mut app = windowed();
                app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
                app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": on})).unwrap();
                let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
                app.run("select.set", json!({"ids": [id]})).unwrap();
                let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
                crate::menus::invoke(&mut app, make, json!({}));
                assert!(repeat_value(&app, key).is_some(), "{make}: the repeat is made");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "{make}");
                if !on {
                    assert!(app.command_dialog.open.is_none(), "{make}: no dialog while the preference is off");
                    continue;
                }
                assert_eq!(app.command_dialog.label(), Some("Repeat Options"), "{make}");
                answer_cancel(&mut app);
                assert!(app.command_dialog.open.is_none());
                assert!(repeat_value(&app, key).is_none(), "{make}: Cancel takes the repeat back");
                assert_eq!(app.session.doc().unwrap().doc, before, "{make}: the document is as it was");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}");

                app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": true})).unwrap();
                app.run("select.set", json!({"ids": [id]})).unwrap();
                crate::menus::invoke(&mut app, make, json!({}));
                set(&mut app, "preview", json!(true));
                set(&mut app, key, next.clone());
                assert_eq!(repeat_value(&app, key), Some(next.clone()), "{make}: the canvas follows the field");
                answer_cancel(&mut app);
                assert!(!app.session.in_interaction(), "{make}");
                assert_eq!(app.session.doc().unwrap().doc, before, "{make}: Cancel takes back the preview and the make");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}");

                app.run("select.set", json!({"ids": [id]})).unwrap();
                crate::menus::invoke(&mut app, make, json!({}));
                set(&mut app, key, next.clone());
                answer_ok(&mut app);
                assert_eq!(repeat_value(&app, key), Some(next.clone()), "{make}: OK applies the dialog's value");
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 2, "{make}: the make and the options");
            }
        }
    }

    /// A make inside an open undo group joins the group's step: Cancel in the Repeat Options it opens undoes nothing,
    /// so the group's earlier edits stay.
    #[test]
    fn cancel_repeat_options_keeps_earlier_edits_in_an_open_group() {
        for make in ["object.repeat.radial", "object.repeat.grid", "object.repeat.mirror"] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("edit.undoGroup.begin", json!({})).unwrap();
            let earlier = app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            let steps = app.session.doc().unwrap().history.undo.len();
            app.run("select.set", json!({"ids": [source]})).unwrap();
            crate::menus::invoke(&mut app, make, json!({}));
            assert_eq!(app.command_dialog.label(), Some("Repeat Options"), "{make}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "{make}: the make joined the group");
            let made = app.session.doc().unwrap().doc.clone();

            answer_cancel(&mut app);
            let st = app.session.doc().unwrap();
            assert!(app.command_dialog.open.is_none());
            assert_eq!(st.doc, made, "{make}: the repeat stays");
            assert!(st.doc.node(vectorcraft_doc::NodeId(earlier)).is_some(), "{make}: the earlier edit stays");
            assert_eq!(st.history.undo.len(), steps, "{make}: the group's undo step stays");
            app.run("edit.undoGroup.end", json!({})).unwrap();
        }
    }

    /// Inside an open undo group, the make and the values OK applies are the group's one undo step.
    #[test]
    fn repeat_options_ok_after_a_make_joins_the_open_group() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);
        app.run("edit.undoGroup.end", json!({})).unwrap();
        assert_eq!(cols(&app), 5);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one step for the group");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before);
    }

    /// An undo group opened after the make keeps Cancel from undoing it, and the status bar says why.
    #[test]
    fn cancel_repeat_options_reports_an_undo_group_opened_after_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));
        let made = app.session.active().unwrap().history.step();
        assert!(repeat_value(&app, "cols").is_some(), "the repeat was made before the group opened");
        app.run("edit.undoGroup.begin", json!({})).unwrap();

        answer_cancel(&mut app);

        assert!(app.command_dialog.open.is_none());
        assert!(repeat_value(&app, "cols").is_some(), "the repeat stays");
        assert_eq!(app.session.active().unwrap().history.step(), made);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another edit is in progress.");
        app.run("edit.undoGroup.end", json!({})).unwrap();
    }

    /// A Shape Builder merge still computed on another thread when Cancel runs is applied and kept, and the repeat
    /// stays.
    #[test]
    fn cancel_repeat_options_keeps_a_merge_on_another_thread() {
        use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
        let mut app = windowed();
        app.run("file.new", json!({"width": 800, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let shapes: Vec<Value> =
            (0..40).map(|k| app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone()).collect();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let steps = app.session.doc().unwrap().history.undo.len();
        app.run("select.set", json!({"ids": shapes})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing(), "the merge is being computed");

        answer_cancel(&mut app);
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), steps + 1, "the merge is a step after the make");
        assert_eq!(history.undo.last().unwrap().label, "Shape Builder");
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because the history changed after it was made.");
    }

    #[test]
    fn cancel_repeat_options_reports_an_interaction_opened_after_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(repeat_value(&app, "cols").is_some());
        let made = app.session.active().unwrap().history.step();
        app.session.begin_interaction("Another edit").unwrap();
        assert!(app.session.active().unwrap().undo_group.is_none());

        answer_cancel(&mut app);

        assert!(app.command_dialog.open.is_none());
        assert!(app.session.in_interaction());
        assert!(repeat_value(&app, "cols").is_some());
        assert_eq!(app.session.active().unwrap().history.step(), made);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another edit is in progress.");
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
        app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": true})).unwrap();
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
        app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": true})).unwrap();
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

    #[test]
    fn repeat_options_records_a_selection_based_action_step() {
        let (mut app, _) = prepared("object.repeat.options");
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(5));
        answer_ok(&mut app);

        let steps = app.session.journal_for_action(start);
        let options: Vec<_> = steps.iter().filter(|(command, _)| command == "object.repeat.options").collect();
        assert_eq!(options.len(), 1, "the action records only the confirmed options");
        assert_eq!(options[0].1["cols"], json!(5));
        assert!(options[0].1.get("ids").is_none(), "the action follows the playback selection");
    }

    #[test]
    fn post_make_repeat_options_refuse_to_edit_a_reused_id() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let made = app.session.active().unwrap().selection.objects[0];
        let dialog = id_of(&app);

        app.run("edit.undo", json!({})).unwrap();
        let replacement = app.run("object.repeat.grid", json!({"ids": [source], "cols": 3})).unwrap();
        assert_eq!(replacement["id"].as_u64(), Some(made.0), "the replacement reused the target ID");
        set(&mut app, "cols", json!(5));
        set(&mut app, "preview", json!(true));
        assert_eq!(cols(&app), 3, "Preview leaves the replacement alone");
        answer_ok(&mut app);
        assert_eq!(cols(&app), 3, "OK leaves the replacement alone");
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));
    }

    #[test]
    fn cancel_repeat_options_keeps_the_make_when_another_document_is_active() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [source]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(repeat_value(&app, "cols").is_some());
        let opening = app.session.active().unwrap();
        let (opening_uid, opening_doc, opening_step) = (opening.uid, opening.doc.clone(), opening.history.step());

        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let other = app.session.active().unwrap();
        let (other_uid, other_doc, other_step) = (other.uid, other.doc.clone(), other.history.step());
        let start = app.session.journal.len();
        answer_cancel(&mut app);

        let opening = app.session.documents().iter().find(|st| st.uid == opening_uid).unwrap();
        assert_eq!(opening.doc, opening_doc);
        assert_eq!(opening.history.step(), opening_step);
        let other = app.session.active().unwrap();
        assert_eq!(other.uid, other_uid);
        assert_eq!(other.doc, other_doc);
        assert_eq!(other.history.step(), other_step);
        assert_eq!(app.ui.status, "Cancel did not undo the repeat because another document is active.");
        assert!(app.session.journal_for_action(start).iter().all(|(command, _)| command != "edit.undo"));
    }

    /// Cancel takes the new repeat back only while the make is still the document's last edit: an edit made while
    /// the dialog is open stays, and so does the repeat. An edit made after the make was undone stays too, though it
    /// leaves as many undo steps as the make did.
    #[test]
    fn cancel_after_another_edit_keeps_that_edit() {
        for undo_first in [false, true] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.radial", json!({}));
            assert!(app.command_dialog.open.is_some());
            let made = app.session.doc().unwrap().history.undo.len();
            if undo_first {
                app.run("edit.undo", json!({})).unwrap();
            }
            let other = app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            let steps = app.session.doc().unwrap().history.undo.len();
            assert_eq!(steps == made, undo_first, "the other edit leaves the make's depth only after an undo");
            app.run("select.set", json!({"ids": [id]})).unwrap();
            answer_cancel(&mut app);
            assert_eq!(app.ui.status, "Cancel did not undo the repeat because the history changed after it was made.");
            assert_eq!(repeat_value(&app, "instances").is_some(), !undo_first, "the repeat stays unless it was undone");
            assert!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(other)).is_some(), "the other edit stays");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "nothing is undone");
        }
    }

    /// With the history at its limit, a make trims the oldest step and leaves as many steps as before; Repeat Options
    /// still opens on the new repeat, and Cancel takes it back.
    #[test]
    fn repeat_options_open_after_making_with_a_full_history() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "historyStates", "value": 5})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let mut id = 0;
        for x in 0..6 {
            id = app.run("shape.rectangle", json!({"x": 10 + 30 * x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        }
        let steps = app.session.doc().unwrap().history.undo.len();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "the history was full");
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));
        answer_cancel(&mut app);
        assert!(repeat_value(&app, "cols").is_none(), "Cancel takes the repeat back");
    }

    /// With Open Repeat Options After Making a Repeat on, a make that fails shows its error and opens no dialog.
    #[test]
    fn repeat_make_with_the_preference_reports_a_failed_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        app.ui.status.clear();
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert!(app.command_dialog.open.is_none(), "no dialog opens");
        assert!(!app.ui.status.is_empty(), "the status bar shows the error");
        assert_eq!(app.session.doc().unwrap().doc, before, "no repeat is made");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
    }

    /// Params that are not an object are refused with Open Repeat Options After Making a Repeat on as they are with
    /// it off: no repeat is made and no dialog opens.
    #[test]
    fn repeat_make_with_params_that_are_not_an_object_is_refused() {
        let run = |on: bool| {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400, "created": null})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": on})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.grid", json!([]));
            let st = app.session.doc().unwrap();
            (app.command_dialog.open.is_some(), st.doc.clone(), st.history.undo.len())
        };
        let (off, on) = (run(false), run(true));
        assert!(!on.0, "no dialog opens");
        assert_eq!(on.2, 1, "the rectangle is the only undo step: no repeat is made");
        assert_eq!(on, off, "the call does what it does with the preference off");
    }

    /// Repeat Options refuses to open for a document that is not the active one.
    #[test]
    fn repeat_options_refuse_an_inactive_target_document() {
        let (mut app, _) = prepared("object.repeat.options");
        let inactive = app.session.active().unwrap().uid;
        app.run("file.new", json!({})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("object.repeat.grid", json!({"ids": [source["id"]]})).unwrap();

        let error = app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {"__doc": inactive, "cols": 4}})).unwrap_err();
        assert!(error.contains("Activate the target document before opening this dialog."));
        assert!(app.command_dialog.open.is_none());
    }

    #[test]
    fn repeat_options_refuse_a_selection_that_includes_a_repeater() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let boundary = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.set", json!({"ids": [boundary["id"], source["id"]]})).unwrap();
        let repeater_id = app.run("object.repeater.make", json!({})).unwrap()["id"].clone();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})).unwrap();
        let grid = app.run("object.repeat.grid", json!({"ids": [rect["id"]]})).unwrap();
        app.run("select.set", json!({"ids": [grid["id"], repeater_id]})).unwrap();

        let error = app.run("ui.paramDialog", json!({"command": "object.repeat.options", "params": {"cols": 3}})).unwrap_err();
        assert!(error.contains("Select a repeat to open Repeat Options."));
        assert!(app.command_dialog.open.is_none());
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

    /// Typing in progress that a make ends is an undo step of its own: Cancel takes back the make's step, even when the
    /// make changed nothing, and leaves the typing in place.
    #[test]
    fn repeat_make_cancel_keeps_typing_the_make_ended() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mirror = app.run("object.repeat.mirror", json!({"ids": [source["id"]]})).unwrap();
        app.run("select.set", json!({"ids": [mirror["id"]]})).unwrap();
        let steps = app.session.doc().unwrap().history.undo.len();
        // The engine ends only a typing interaction before another edit; what it previews does not matter here.
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
        let typed = app.session.doc().unwrap().doc.clone();

        crate::menus::invoke(&mut app, "object.repeat.mirror", json!({}));
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 2, "a step for the typing and one for the make");
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, typed, "Cancel keeps the typing");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
    }

    /// A make while another dialog previews takes that preview off first, so the repeat stays when Repeat Options
    /// replaces the dialog.
    #[test]
    fn a_repeat_made_while_another_dialog_previews_is_kept() {
        let command = crate::addons::pathtools::BOUNDING_RECTANGLE;
        let (mut app, _) = prepared(command);
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run("ui.paramDialog", json!({"command": command, "params": {"offset": 5}})).unwrap();
        set(&mut app, "preview", json!(true));
        assert!(app.session.in_interaction(), "the other dialog previews");

        crate::menus::invoke(&mut app, "object.repeat.radial", json!({}));
        assert_eq!(app.command_dialog.label(), Some("Repeat Options"));
        assert!(!app.session.in_interaction());
        assert!(repeat_value(&app, "instances").is_some(), "the repeat stays");
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make, and the preview is gone");
    }

    /// A dialog opened over the Repeat Options of a make replaces it and keeps the repeat.
    #[test]
    fn a_dialog_that_replaces_post_make_repeat_options_keeps_the_repeat() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let made = app.session.doc().unwrap().doc.clone();

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, made);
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
            app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": true})).unwrap();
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

    /// Once the recording that holds the make has stopped, its Action keeps the make: Cancel leaves the repeat in the
    /// document and the status bar says why, also while another recording is in progress.
    #[test]
    fn repeat_make_cancel_keeps_a_repeat_whose_recording_stopped() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};

        for record_again in [false, true] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
            let recording = app.run(START_RECORDING, json!({})).unwrap();
            crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
            app.run(STOP_RECORDING, json!({})).unwrap();
            if record_again {
                app.run(START_RECORDING, json!({})).unwrap();
            }
            let made = app.session.doc().unwrap().doc.clone();
            let journal = app.session.journal.clone();

            answer_cancel(&mut app);

            assert!(app.command_dialog.open.is_none());
            assert_eq!(app.session.doc().unwrap().doc, made, "the repeat stays");
            assert_eq!(app.session.journal, journal);
            assert_eq!(app.ui.status, "Cancel did not undo the repeat because an Action has recorded it.");
            let name = recording["name"].as_str().unwrap();
            let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
            let commands: Vec<&str> = action.steps.iter().map(|step| step.command.as_str()).collect();
            assert_eq!(commands, ["object.repeat.grid"]);
        }
    }

    /// Deleting the set being recorded into drops the recording and its steps, so no Action holds the make: Cancel
    /// still undoes it.
    #[test]
    fn repeat_make_cancel_undoes_a_repeat_whose_recording_was_dropped() {
        use crate::panels::actions::{DELETE_SETS, START_RECORDING};

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run(START_RECORDING, json!({})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        app.run(DELETE_SETS, json!({})).unwrap();
        assert!(app.ui.recording.is_none(), "the recording is dropped");

        answer_cancel(&mut app);

        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make");
    }

    /// A canceled undo group in another document takes its entries out of the journal and numbers the make's entry
    /// down. Cancel then undoes the make and takes no entry out, so a repeat made in the other document since stays in
    /// the journal.
    #[test]
    fn repeat_make_cancel_keeps_journal_entries_numbered_down_since_the_make() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let other = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let start = app.session.journal.len();
        app.session.begin_undo_group();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 20, "height": 20})).unwrap();

        // A click on a document's tab switches to it without a journal entry.
        assert!(app.session.set_active(0));
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        let end = app.session.journal.len();
        app.session.end_undo_group(true);
        assert!(app.session.set_active(1));
        app.run("object.repeat.grid", json!({"ids": [other["id"]]})).unwrap();
        assert!(app.session.set_active(0));
        let commands = |app: &VectorcraftApp| app.session.journal.since(start).iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        assert_eq!(commands(&app), ["object.repeat.grid", "object.repeat.grid"]);
        assert_eq!(app.session.journal.len(), end, "the journal is as long as it was after the make");

        answer_cancel(&mut app);

        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel undoes the make");
        assert_eq!(commands(&app), ["object.repeat.grid", "object.repeat.grid", "edit.undo"], "both makes stay in the journal");
        assert_eq!(app.session.doc().unwrap().history.redo.len(), 1, "the make can be redone");
    }

    /// After an Undo and a Redo of another edit while Grid Repeat Options is open, Preview and OK leave the document as
    /// it is and the dialog asks to be reopened.
    #[test]
    fn grid_repeat_options_refuse_after_undo_and_redo_of_another_edit() {
        let (mut app, id) = prepared("object.repeat.options");
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = id_of(&app);

        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.redo", json!({})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        assert_eq!(cols(&app), 2);
        set(&mut app, "cols", json!(4));
        set(&mut app, "preview", json!(true));
        assert_eq!(app.session.doc().unwrap().doc, before, "Preview leaves the restored document unchanged");
        answer_ok(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before, "OK leaves the restored document unchanged");
        assert_eq!(id_of(&app), dialog, "the dialog stays open");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    /// After a canceled undo group restored the document while Grid Repeat Options is open, Preview and OK leave the
    /// document as it is and the dialog asks to be reopened.
    #[test]
    fn grid_repeat_options_refuse_after_a_canceled_undo_group() {
        let (mut app, id) = prepared("object.repeat.options");
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = id_of(&app);
        app.run("edit.undoGroup.begin", json!({})).unwrap();
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let restored = app.session.doc().unwrap().doc.clone();

        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(4));
        assert_eq!(app.session.doc().unwrap().doc, restored, "Preview leaves the restored document unchanged");
        answer_ok(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, restored, "OK leaves the restored document unchanged");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    /// An edit made outside the dialog while Preview is on keeps its own undo step and survives Cancel.
    #[test]
    fn repeat_options_preview_keeps_an_outside_edit_on_cancel() {
        let (mut app, _) = prepared("object.repeat.options");
        let steps = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        set(&mut app, "preview", json!(true));
        set(&mut app, "cols", json!(3));
        assert_eq!(cols(&app), 3);

        app.run("object.repeat.options", json!({"cols": 6})).unwrap();
        set(&mut app, "cols", json!(7));
        assert_eq!(cols(&app), 7, "Preview goes on after the outside edit");
        answer_cancel(&mut app);
        assert_eq!(cols(&app), 6, "Cancel keeps the outside edit");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
    }

    /// Cancel removes the repeat and its redo entry when it leaves no Action step. OK records the make and the options.
    #[test]
    fn repeat_make_records_action_steps_only_when_confirmed() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        let start = app.session.journal.len();
        let st = app.session.doc().unwrap();
        let before = st.doc.clone();
        let redo_len = st.history.redo.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        answer_cancel(&mut app);
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before, "Cancel removes the repeat");
        assert_eq!(st.history.redo.len(), redo_len, "the canceled make cannot be redone");
        let canceled = app.session.journal_for_action(start);

        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        set(&mut app, "cols", json!(4));
        answer_ok(&mut app);
        let confirmed = app.session.journal_for_action(start);

        assert!(canceled.iter().all(|(id, _)| !matches!(id.as_str(), "object.repeat.grid" | "edit.undo")));
        let commands: Vec<_> = confirmed.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(commands, ["object.repeat.grid", "object.repeat.options"]);
    }

    /// A selection change journaled between the make and Cancel keeps both commands in the journal: Cancel undoes the
    /// make and leaves it available to redo.
    #[test]
    fn repeat_make_cancel_after_a_selection_change_keeps_the_journal_and_the_redo_entry() {
        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        let (before, redo_len) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.redo.len());
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        app.run("select.set", json!({"ids": []})).unwrap();
        answer_cancel(&mut app);

        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before, "Cancel undoes the make");
        assert_eq!(st.history.redo.len(), redo_len + 1, "the make can be redone");
        let journal: Vec<_> = app.session.journal.since(start).iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(journal, ["object.repeat.grid", "select.set", "edit.undo"]);
    }

    /// A recording that starts after the make keeps its own steps when Cancel undoes the make, records Cancel's Undo
    /// as it records Edit > Undo, and leaves the make available to redo.
    #[test]
    fn repeat_make_cancel_keeps_steps_in_a_recording_started_after_the_make() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));

        let recording = app.run(START_RECORDING, json!({})).unwrap();
        let redo_len = app.session.doc().unwrap().history.redo.len();
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().history.redo.len(), redo_len + 1, "the make can be redone");
        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run(STOP_RECORDING, json!({})).unwrap();

        let name = recording["name"].as_str().unwrap();
        let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
        let commands: Vec<&str> = action.steps.iter().map(|step| step.command.as_str()).collect();
        assert_eq!(commands, ["edit.undo", "shape.rectangle"], "the Action records Cancel's Undo as it records Edit > Undo");
    }

    /// Cancel removes the make and its Undo even when the make filled an existing recording.
    #[test]
    fn repeat_make_cancel_with_a_full_recording() {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};
        use vectorcraft_engine::script::actions::MAX_ACTION_STEPS;

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        let recording = app.run(START_RECORDING, json!({})).unwrap();
        let start = app.session.journal.len();
        for _ in 0..MAX_ACTION_STEPS - 1 {
            app.session.journal.push(("object.group".to_string(), json!({})));
        }
        let before = app.session.doc().unwrap().doc.clone();
        let redo_len = app.session.doc().unwrap().history.redo.len();
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS);
        answer_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert_eq!(app.session.doc().unwrap().history.redo.len(), redo_len);
        app.run(STOP_RECORDING, json!({})).unwrap();

        let name = recording["name"].as_str().unwrap();
        let action = app.ui.actions.actions().iter().find(|action| action.name == name).unwrap();
        assert_eq!(action.steps.len(), MAX_ACTION_STEPS - 1);
        assert!(action.steps.iter().all(|step| step.command == "object.group"));
    }

    /// With a full recording and a command journaled after the make, Cancel cannot take the make out of the recording:
    /// its Undo meets the recording's limit, the repeat stays, and the journal is left as it was.
    #[test]
    fn repeat_make_cancel_with_a_full_recording_after_a_selection_change() {
        use crate::panels::actions::START_RECORDING;
        use vectorcraft_engine::script::actions::MAX_ACTION_STEPS;

        let mut app = windowed();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [source["id"]]})).unwrap();

        app.run(START_RECORDING, json!({})).unwrap();
        let start = app.session.journal.len();
        for _ in 0..MAX_ACTION_STEPS - 1 {
            app.session.journal.push(("object.group".to_string(), json!({})));
        }
        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS);
        assert!(repeat_value(&app, "cols").is_some());
        let step = app.session.doc().unwrap().history.step();
        // Run through the session because the UI refuses another recorded command when the recording is full.
        app.session.execute("select.set", &json!({"ids": []})).unwrap();
        assert_eq!(app.session.doc().unwrap().history.step(), step);
        assert_eq!(app.session.journal.since(start).len(), MAX_ACTION_STEPS + 1);
        let before = app.session.doc().unwrap().doc.clone();
        let journal = app.session.journal.clone();
        app.ui.status.clear();

        answer_cancel(&mut app);
        assert!(!app.ui.status.is_empty(), "the status bar shows the recording limit error");
        assert_eq!(app.session.doc().unwrap().doc, before, "Cancel leaves the repeat in the document");
        assert_eq!(app.session.journal, journal);
    }

    /// The Repeat Options a make opens and Radial Repeat Options with Preview edit the document they opened on: with
    /// another document active, OK closes the dialog and changes neither document.
    #[test]
    fn repeat_dialogs_stay_on_their_opening_document() {
        for (opens, field) in [("object.repeat.grid", "cols"), ("object.repeat.radial", "instances")] {
            let mut app = windowed();
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": opens == "object.repeat.grid"})).unwrap();
            app.run("prefs.set", json!({"key": "repeatPreviewRadialMirror", "value": true})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            if opens == "object.repeat.radial" {
                app.run(opens, json!({"instances": 4})).unwrap();
                crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
                set(&mut app, "preview", json!(true));
            } else {
                crate::menus::invoke(&mut app, opens, json!({}));
            }
            assert!(app.command_dialog.open.is_some(), "{opens}");
            let first = app.session.doc().unwrap().doc.clone();
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            app.run("object.repeat.radial", json!({"ids": [id], "instances": 4})).unwrap();
            let other = app.session.doc().unwrap().doc.clone();
            set(&mut app, field, json!(3));
            answer_ok(&mut app);
            assert!(app.command_dialog.open.is_none(), "{opens}: OK closes the dialog");
            assert_eq!(app.session.doc().unwrap().doc, other, "{opens}: the other document is unchanged");
            assert_eq!(app.session.documents()[0].doc, first, "{opens}: the opening document is unchanged");
        }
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
        assert_eq!(length_range("text.areaOptions", "inset"), None);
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

    /// A window app with two rectangles, `a` a crease and `b` a cut line, nothing selected → (app, a, b).
    fn fold_lines() -> (VectorcraftApp, u64, u64) {
        let mut app = windowed();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let rect = |app: &mut VectorcraftApp, x: f64| {
            app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
        };
        let (a, b) = (rect(&mut app, 20.0), rect(&mut app, 100.0));
        app.run(SET_ROLE, json!({"role": "crease", "ids": [a]})).unwrap();
        app.run(SET_ROLE, json!({"role": "cut", "ids": [b]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        (app, a, b)
    }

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

    /// The angle the selection's fold lines fold at, after selecting `id`.
    fn fold_angle(app: &mut VectorcraftApp, id: u64) -> Option<f64> {
        app.run("select.set", json!({"ids": [id]})).unwrap();
        vectorcraft_engine::cmd::selection_fold_angles(&app.session).angle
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

    /// Set Fold Angle…'s OK changes the lines the dialog opened on, even when the selection changes while it is open
    /// (a remote command can change it): the other crease keeps its angle.
    #[test]
    fn set_fold_angle_s_ok_changes_the_lines_the_dialog_opened_on() {
        let (mut app, a, b) = fold_lines();
        app.run(SET_ROLE, json!({"role": "crease", "ids": [b]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        app.run("select.set", json!({"ids": [b]})).unwrap();
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert!(app.command_dialog.open.is_none(), "OK closes the dialog");
        assert_eq!(fold_angle(&mut app, a), Some(30.0), "the line the dialog opened on");
        assert_eq!(fold_angle(&mut app, b), Some(90.0), "the line selected later keeps its role's angle");
    }

    /// Set Fold Angle…'s OK changes nothing once another document is the active one, even a line there with the same
    /// id as the line the dialog opened on.
    #[test]
    fn set_fold_angle_s_ok_changes_nothing_in_another_document() {
        let (mut app, a, _) = fold_lines();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let other = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(other, a, "the same id in the other document");
        app.run(SET_ROLE, json!({"role": "crease", "ids": [other]})).unwrap();
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert!(app.command_dialog.open.is_none(), "OK closes the dialog");
        assert_eq!(fold_angle(&mut app, other), Some(90.0), "the other document's line keeps its role's angle");
        assert!(app.session.set_active(0));
        assert_eq!(fold_angle(&mut app, a), Some(90.0), "the first document's line is left as it was");
    }

    /// Set Fold Angle…'s OK changes nothing once File > Revert replaced the document's content, and the dialog stays
    /// open with the reason: the line it opened on is gone, even when the restored file has a line with its id.
    #[test]
    fn set_fold_angle_s_ok_refuses_the_lines_file_revert_restored() {
        let (mut app, a, _) = fold_lines();
        let dir = vectorcraft_testkit::TempDir::new("fold-angle-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        set(&mut app, "angle", json!(30.0));

        app.run("shape.rectangle", json!({"x": 200, "y": 120, "width": 20, "height": 20})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let id = id_of(&app);
        answer_ok(&mut app);
        assert_eq!(fold_angle(&mut app, a), Some(90.0), "the restored line keeps its role's angle");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(id)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        answer_cancel(&mut app);
        crate::menus::invoke(&mut app, SET_FOLD_ANGLE, json!({}));
        pump(&mut app);
        set(&mut app, "angle", json!(30.0));
        answer_ok(&mut app);
        assert_eq!(fold_angle(&mut app, a), Some(30.0), "a dialog opened after the revert sets the angle");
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

    /// The dialogs `ui.inspect` lists, by id and key.
    fn inspected_kinds(app: &VectorcraftApp) -> Vec<Value> {
        let dialogs = app.dialogs().unwrap().with(|host| craft::automation::dialogs::inspect(host));
        dialogs.as_array().unwrap().iter().map(|d| json!([d["id"], d["key"]])).collect()
    }

    /// `ui.paramDialog` without a command it can open, or with a label or params of the wrong type, is an error that
    /// opens no dialog and leaves the dialog already open in place.
    #[test]
    fn param_dialog_refuses_a_missing_empty_or_unknown_command() {
        let mut app = windowed();
        let refused = [
            (json!({}), "missing `command`"),
            (json!({"command": null, "params": {}}), "missing `command`"),
            (json!({"command": "", "params": {}}), "`command` must name a command"),
            (json!({"command": 5, "params": {}}), "`command` must be a string"),
            (json!({"command": "no.such", "params": {}}), "unknown command `no.such`"),
            (json!({"command": "gradient.presets.save", "label": 7, "params": {"name": "a"}}), "`label` must be a string"),
            (json!({"command": "gradient.presets.save", "params": ["a"]}), "`params` must be an object"),
            (json!({"command": "gradient.presets.save", "params": {"__params": ["a"]}}), "`__params` must be an object"),
            (json!({"command": "edit.findReplace", "params": "a"}), "`params` must be an object"),
        ];
        for (params, want) in &refused {
            let e = app.run("ui.paramDialog", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert!(app.command_dialog.open.is_none(), "{params}: no dialog opens");
            assert_eq!(inspected_kinds(&app), Vec::<Value>::new(), "{params}: ui.inspect lists no dialog");
        }
        app.run("ui.paramDialog", json!({"command": "gradient.presets.save", "label": "Gradient Preset", "params": {"name": "a"}})).unwrap();
        pump(&mut app);
        let (id, kinds) = (id_of(&app), inspected_kinds(&app));
        // Which opening of the dialog shows: the host numbers every open, so a dialog opened again has a new number.
        let shown_serial = |app: &VectorcraftApp, id: DialogId| app.dialogs().unwrap().with(|host| host.open_serial(id));
        let serial = shown_serial(&app, id);
        assert_eq!(kinds.len(), 1, "{kinds:?}");
        assert!(serial.is_some());
        for (params, want) in &refused {
            let e = app.run("ui.paramDialog", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert_eq!(id_of(&app), id, "{params}: the open dialog stays");
            assert_eq!(shown_serial(&app, id), serial, "{params}: the same opening of the dialog stays");
            assert_eq!(inspected_kinds(&app), kinds, "{params}: ui.inspect lists the same dialog");
        }
    }

    /// `ui.paramDialog` on the command of a plug-in still loading in the background waits for the plug-in to install and
    /// opens its dialog, as running the command waits for it.
    #[test]
    fn param_dialog_waits_for_a_plug_in_still_loading() {
        use vectorcraft_plugins::wat as tpl;
        let id = "test.ui.paramdialogloading";
        let dir = std::env::temp_dir().join(format!("vectorcraft-ui-param-dialog-loading-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","commands":[{{"id":"look","label":"Look"}}]}}"#);
        std::fs::write(dir.join(format!("{id}.wasm")), wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap()).unwrap();
        let mut app = windowed();
        app.session.load_plugins_in_background(true);
        app.session.attach_plugin_store(dir.clone());
        let command = format!("plugin.{id}.look");
        let loading = app.session.plugins_loading();
        let before = vectorcraft_engine::find_command(&command).is_some();
        let opened = app.run("ui.paramDialog", json!({"command": command, "params": {}}));
        let (after, shown) = (vectorcraft_engine::find_command(&command).is_some(), app.command_dialog.open.is_some());
        vectorcraft_plugins::registry::remove(id);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(loading, "the store loads in the background");
        assert!(!before, "the plug-in's command is not registered while it loads");
        opened.unwrap();
        assert!(after, "the plug-in installed before the dialog opened");
        assert!(shown, "the plug-in's dialog opens");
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

    /// `tool.options` without a tool, or with one that is not a string, is an error that names the parameter.
    #[test]
    fn tool_options_refuses_a_missing_or_wrongly_typed_tool() {
        let mut app = windowed();
        for (params, want) in
            [(json!({}), "missing `tool`"), (json!({"tool": null}), "missing `tool`"), (json!({"tool": 3}), "`tool` must be a string")]
        {
            let e = app.run("tool.options", params.clone()).unwrap_err();
            assert!(e.contains(want), "{params}: {e}");
            assert_eq!(inspected_kinds(&app), Vec::<Value>::new(), "{params}: ui.inspect lists no dialog");
        }
    }
}
