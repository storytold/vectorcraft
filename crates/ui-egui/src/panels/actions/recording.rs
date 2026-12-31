use std::collections::BTreeSet;
use std::sync::Arc;

use craft::automation::actions::{Action, ActionList, ActionListError, ActionStep};
use craft::automation::ui::actions::ActionSelection;
use serde_json::{Value, json};
use vectorcraft_doc::Document;

use super::model::{self, recorded_steps_fit, recording_room, steps_that_fit};
use super::playback::{close_step_dialog, close_stop_message};
use crate::VectorcraftApp;

/// The command that begins a plain recording ([`record`]).
pub const START_RECORDING: &str = "ui.action.record";

/// The command that ends a recording ([`stop`]).
pub const STOP_RECORDING: &str = "ui.action.stop";

/// Why [`stop`] does not end a recording while the file of a recorded command is read.
pub(crate) const STILL_READING: &str = "a file is still being read for the recorded action; stop when it is placed or updated";

/// `ui.action.record {set?, action?, after?}`: adds an automatically named Action N with no steps
/// after the existing actions of `set`, or of the current set (the first if none is current), and
/// begins recording into it. With no sets, makes Set 1. Stop puts the recorded steps in that
/// action, and keeps it with no steps when none were recorded. With `action`, it records into the action at
/// that index of set `set` instead: Stop puts the recorded steps after step `after` of that action,
/// else after its last step, and the steps after them keep whether they are excluded. The Begin
/// Recording button passes the selected action and step. `action` without `set`, `after` without
/// `action`, an index past the last set, action or step, an explicit invalid set, an existing
/// recording, or a set whose new action would pass a limit of Load Actions…
/// ([`model::edit_keeps_set_loadable`]: 1,000 actions, 8 MiB) is an error and leaves the panel
/// unchanged. While it records, a command whose step does not fit in the action
/// ([`recording_room`]) does not run. → {set, name}, and with `action` {set, action, name}
pub fn record(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if app.ui.recording.is_some() {
        return Err("an action is already recording".into());
    }
    if p.get("action").is_some() {
        return record_into(app, p);
    }
    if p.get("after").is_some() {
        return Err("no such action".into());
    }
    let set = match p.get("set") {
        Some(v) => v.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|&i| i < app.ui.actions.sets().len()).ok_or("no such action set")?,
        _ => {
            if app.ui.actions.sets().is_empty() {
                app.ui.actions.new_set("Set 1").map_err(|e| e.to_string())?;
            }
            let current = app.ui.action_set.as_deref().and_then(|name| app.ui.actions.sets().iter().position(|s| *s == name));
            current.unwrap_or(0)
        }
    };
    let set_name = model::set_name(&app.ui.actions, set).ok_or("no such action set")?.to_string();
    let members = model::stored_actions(&app.ui.actions, &set_name);
    // Names are unique in the whole list, so the number skips names other sets hold too.
    let mut number = members.len() + 1;
    let name = loop {
        let name = format!("Action {number}");
        if app.ui.actions.actions().iter().all(|action| action.name != name) {
            break name;
        }
        number += 1;
    };
    // The action is added now, with no steps, and records like an action New Action made, so the
    // panel shows the recording and its Stop button.
    let action = Action { set: Some(set_name.clone()), ..Action::new(name.clone(), vec![]) };
    let mut edited = members.clone();
    edited.push(action.clone());
    model::edit_keeps_set_loadable(app, &set_name, &members, &edited)?;
    app.ui.actions.push(action).map_err(|e| e.to_string())?;
    app.ui.action_set = Some(set_name);
    app.ui.actions_panel.selected_sets.clear();
    start_recording(app, set, name.clone(), Some(name.clone()));
    Ok(json!({ "set": set, "name": name }))
}

/// [`record`] with `action`: records into the action at index `action` of set `set`, after step
/// `after` or after its last step. The set becomes current and the only selected set, and the
/// action stays selected. → {set, action, name}
fn record_into(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let index = |k: &str| p.get(k).and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok());
    let (set, at) = index("set").zip(index("action")).ok_or("no such action")?;
    let flat = model::flat(&app.ui.actions, set, at).ok_or("no such action")?;
    let action = app.ui.actions.action(flat).ok_or("no such action")?;
    let slot = match p.get("after") {
        None => None,
        Some(_) => Some(index("after").filter(|&s| s < action.steps.len()).ok_or("no such action step")? + 1),
    };
    let (name, set_name) = (action.name.clone(), action.set.clone());
    app.ui.action_set = set_name;
    app.ui.actions_panel.selected_sets.clear();
    start_recording(app, set, name.clone(), Some(name.clone()));
    app.ui.recording_at = slot;
    if !matches!(app.ui.actions_panel.selected, Some(ActionSelection::Action(i) | ActionSelection::Step(i, _)) if i == flat) {
        app.ui.actions_panel.selected = Some(ActionSelection::Action(flat));
    }
    Ok(json!({ "set": set, "action": at, "name": name }))
}

/// `ui.action.stop {}`: ends the recording in progress and keeps its steps, in the action New
/// Action or [`record`] made for it, or the action [`record`] named, at the place it named, as the
/// bottom bar's Stop Playing/Recording does. It also ends a playback at Step by Step or Pause For, or one that
/// waits at a stop or a step's dialog, whose message box or dialog closes: the steps already played
/// stay, and the rest do not run. With nothing recording or playing it changes nothing. Recorded
/// steps past the limits of an action set file are left out ([`stop_recording`]). While a file is read for a
/// recorded command, such as Update Link, it is an error and the recording goes on: the action would lack
/// that step. → {stopped}
pub fn stop(app: &mut VectorcraftApp, _: &Value) -> Result<Value, String> {
    if app.ui.recording.is_some() && !app.placing.pending.is_empty() {
        return Err(STILL_READING.into());
    }
    let playing = app.ui.action_playing.take();
    if let Some(playing) = &playing {
        close_step_dialog(app, playing);
    }
    close_stop_message(app);
    let recording = app.ui.recording.is_some();
    stop_recording(app);
    Ok(json!({ "stopped": recording || playing.is_some() }))
}

/// The journal entry the recording in progress records from.
pub(crate) fn recording_start(app: &VectorcraftApp) -> Option<usize> {
    let (_, _, start) = app.ui.recording.as_ref()?;
    // A canceled undo group numbers the steps down when it drops entries made before them.
    Some(app.session.journal.held().unwrap_or(*start))
}

/// Where Stop Playing/Recording puts the steps of the recording in progress: the name of the set,
/// and the list index of the action it records into ([`crate::UiState::recording_into`]), or None
/// for the new action Stop adds after the set's last action. None when there is no recording, no
/// set to put them in, or the action it records into is gone, so that Stop keeps none of them.
pub(super) fn recording_target(app: &VectorcraftApp) -> Option<(String, Option<usize>)> {
    let (set, ..) = app.ui.recording.as_ref()?;
    let list = &app.ui.actions;
    let Some(into) = app.ui.recording_into.as_deref() else {
        return Some((model::set_name(list, *set)?.to_string(), None));
    };
    let at = list.actions().iter().position(|a| a.name == into)?;
    Some((list.set_of(at)?.to_string(), Some(at)))
}
// PLAN: the sheet keeps `set_with_recorded` here; menus-w13's model.rs holds its one copy (`model::set_with_recorded`), which the limits read.

/// Before the engine command `id` runs with `params`: Err when the recording in progress would keep
/// it as a step that does not fit in its action ([`recording_room`]). A command is kept as a step
/// when it is journaled, when it is `command.batch`, when Find Objects or Find Art selects what it finds,
/// or when a font export writes a file. Font file exports keep their own step during previews.
/// Undo and Redo are steps too, and are refused when they do not fit.
pub(crate) fn before_recorded_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<(), String> {
    if app.ui.recording.is_none() {
        return Ok(());
    }
    let journaled =
        vectorcraft_engine::find_command(id).is_some_and(|c| c.journal) || id == "command.batch" || vectorcraft_engine::find_selects(id, params);
    if vectorcraft_engine::journaled_file_query(id, params) || (journaled && app.session.active().is_none_or(|d| d.interaction.is_none())) {
        recording_room(app, id, params)
    } else {
        Ok(())
    }
}

/// After an engine command has run with result `r`: when the steps it journaled, the values a
/// command added to its step as it ran or the commands a script ran (`script.run`), make the steps
/// no longer fit ([`after_journaled_edit`]), the command's edit and its result stay, the status bar
/// names the limit, no later recorded command runs, and Stop Playing/Recording leaves the steps
/// out ([`steps_that_fit`]) → the command's result.
pub(crate) fn after_recorded_command(app: &mut VectorcraftApp, r: Result<Value, String>) -> Result<Value, String> {
    if r.is_ok() {
        after_journaled_edit(app);
    }
    r
}

/// The journaled steps of the files the app wrote itself ([`WrittenStep::journal`]).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WrittenSteps {
    /// How many there are.
    count: usize,
    /// The document the last file was made from.
    document: Option<u64>,
    /// How many there were before the last ones in a row for that document.
    before: usize,
    /// How many there were after the last Export for Screens.
    screens: usize,
    /// The place of that Export for Screens among those prepared for its document ([`WriteSnapshot`]).
    screens_order: u64,
    /// How many there were after the last save that gave its document a file.
    named: usize,
}

impl WrittenSteps {
    /// Counts `step`, whose file is written.
    fn add(&mut self, step: &WrittenStep) {
        if self.document != step.document {
            self.before = self.count;
            self.document = step.document;
        }
        self.count += 1;
        match step.id.as_str() {
            "document.exportForScreens" => (self.screens, self.screens_order) = (self.count, step.screens_order),
            // The step of an in-place Save holds no params.
            "document.save" | "file.saveAs" if step.params != json!({}) => self.named = self.count,
            _ => {}
        }
    }

    /// Whether step `id` with `params`, prepared at `made_at`, can play after the steps added since then.
    /// A step for another document changes which document is in front. A save that gives the document a
    /// file changes its name, which Export for Screens, the asset exports and `file.package` can name
    /// files by, and which the page information mark of a PDF export shows. The mark of `file.print` shows
    /// the document's own title, which a save does not change. An Export for Screens changes the settings
    /// kept in the document, which `assets.export` starts from and `file.package` writes. One that was
    /// prepared earlier would leave its older settings there. The other exports write the same artwork to
    /// the path in their step, although the title and the kept export settings in the file can differ.
    fn keep(&self, made_at: WriteSnapshot, id: &str, params: &Value) -> bool {
        let (_, _, then) = made_at.journal;
        if self.count == then {
            return true;
        }
        let (same_name, same_settings) = (self.named <= then, self.screens <= then);
        self.document == made_at.document
            && self.before <= then
            && match id {
                "document.exportForScreens" => same_name && (same_settings || self.screens_order <= made_at.screens_order),
                "assets.export3D" => same_name,
                "assets.export" | "file.package" => same_name && same_settings,
                "file.print" => true,
                _ => same_name || !marks_page_info(params),
            }
    }
}

/// Whether the `params` of an export turn on the page information mark.
fn marks_page_info(params: &Value) -> bool {
    match params {
        Value::Object(m) => m.get("pageInfo").and_then(Value::as_bool) == Some(true) || m.values().any(marks_page_info),
        Value::Array(items) => items.iter().any(marks_page_info),
        _ => false,
    }
}

/// The recording and journal when the artwork or bytes for an export were prepared.
#[derive(Clone, Copy)]
pub(crate) struct WriteSnapshot {
    /// The recording in progress when the export was prepared, if any.
    recording: Option<u64>,
    /// The journal's rewrite count and length when the export was prepared, and how many steps of
    /// written files had been journaled then ([`WrittenSteps`]).
    journal: (u64, usize, usize),
    /// The document the export was prepared from.
    document: Option<u64>,
    /// How many Export for Screens settings had been prepared for that document.
    screens_order: u64,
}

impl WriteSnapshot {
    /// Captures the current recording and journal before a destination picker or confirmation can open.
    pub(crate) fn capture(app: &VectorcraftApp) -> Self {
        let (journal, active) = (&app.session.journal, app.session.active());
        Self {
            recording: recording_id(app),
            journal: (journal.rewrites(), journal.len(), app.ui.written_steps.count),
            document: active.map(|st| st.uid),
            screens_order: active.map_or(0, |st| st.screen_exports_started()),
        }
    }

    /// The snapshot of an export of `doc` that waited for earlier files: the steps those journaled
    /// meanwhile do not keep the export from being journaled, while an edit of the document does.
    pub(crate) fn after_waiting(self, app: &VectorcraftApp, doc: Option<&Arc<Document>>) -> Self {
        let same = doc.zip(app.session.active()).is_some_and(|(doc, now)| now.same_content(doc));
        if same { Self { journal: Self::capture(app).journal, ..self } } else { self }
    }

    /// Whether the recording that prepared the export is still in progress.
    pub(crate) fn is_recording(self, app: &VectorcraftApp) -> bool {
        self.recording.is_some() && self.recording == recording_id(app)
    }

    /// Whether entries have been added to or rewritten in the journal since the export with step `id`
    /// and its `params` was prepared. The steps that other saves and exports of its document journaled
    /// once their files were written are not counted when the export can play after them
    /// ([`WrittenSteps::keep`]).
    fn changed(self, app: &VectorcraftApp, id: &str, params: &Value) -> bool {
        let (rewrites, len, then) = self.journal;
        let steps = &app.ui.written_steps;
        let written = steps.count.saturating_sub(then);
        (rewrites, len.saturating_add(written)) != (app.session.journal.rewrites(), app.session.journal.len()) || !steps.keep(self, id, params)
    }
}

/// The identity of the recording in progress, if any.
pub(crate) fn recording_id(app: &VectorcraftApp) -> Option<u64> {
    app.ui.recording.as_ref().map(|_| app.ui.recording_id)
}

/// The step of a file the app writes itself for an engine command (Save, Save As, Save a Copy,
/// Save as Template, Export As, Save as PDF, Export Selection and the other exports that write
/// through a save panel or an options dialog), made once its path and options are known and
/// journaled once the file is written ([`WrittenStep::journal`]).
pub(crate) struct WrittenStep {
    id: String,
    params: Value,
    /// The recording in progress when the step was prepared, if any.
    recording: Option<u64>,
    /// The snapshot of the journal when the export was prepared.
    made_at: Option<WriteSnapshot>,
    /// The document the file is made from.
    document: Option<u64>,
    /// How many Export for Screens settings had been prepared for that document.
    screens_order: u64,
    /// Whether the write was given a PDF password, which an action does not keep.
    has_password: bool,
}

/// The status when a save or export given a PDF password is written but not recorded.
pub(super) const PASSWORD_NOT_RECORDED: &str = "The file was written but is not a step of the action: an action does not keep PDF passwords";

/// The status when an export prepared before its save panel or replace question opened is written
/// after the document changed.
pub(super) const CHANGED_NOT_RECORDED: &str =
    "The file was written but is not a step of the action: the document changed while the export waited for an answer";

/// The PDF passwords a save or an export may be given, in its `security` settings.
const PDF_PASSWORDS: [&str; 2] = ["openPassword", "permissionsPassword"];

/// Takes the PDF passwords out of `v` and the objects in it → whether one that is not empty was there.
fn remove_pdf_passwords(v: &mut Value) -> bool {
    let mut found = false;
    match v {
        Value::Object(m) => {
            for key in PDF_PASSWORDS {
                found |= m.remove(key).is_some_and(|p| p.as_str().is_some_and(|p| !p.is_empty()));
            }
            for v in m.values_mut() {
                found |= remove_pdf_passwords(v);
            }
        }
        Value::Array(items) => {
            for v in items {
                found |= remove_pdf_passwords(v);
            }
        }
        _ => {}
    }
    found
}

impl WrittenStep {
    /// The step for engine command `id` with `params`, the file's `path` among them, before the
    /// file is written. `acknowledgeLoss` is left out, so a played step that would write over a file
    /// whose reading left things out is refused. PDF passwords are left out too. `made_at` holds
    /// the recording and journal from when the exported bytes or artwork were prepared.
    /// Err, and the file is not to be written, when the recording in progress would keep a step
    /// that does not fit in its action ([`recording_room`]).
    pub(crate) fn new(app: &mut VectorcraftApp, id: &str, params: Value, made_at: WriteSnapshot) -> Result<Self, String> {
        let changed = made_at.changed(app, id, &params);
        Self::prepare(app, id, params, Some(made_at), changed, false)
    }

    /// Prepares a group of file writes, checking the recording's combined step and byte limits unless
    /// the journal changed for one of them or one was given a PDF password, which leaves out every
    /// step ([`Self::journal_together`]).
    pub(crate) fn together<const N: usize>(
        app: &mut VectorcraftApp,
        commands: [(&str, Value); N],
        made_at: WriteSnapshot,
    ) -> Result<Vec<Self>, String> {
        let changed = commands.iter().any(|(id, params)| made_at.changed(app, id, params));
        let has_password = commands.iter().any(|(_, params)| remove_pdf_passwords(&mut params.clone()));
        let step = |(id, params)| Ok(Self { has_password, ..Self::prepare(app, id, params, Some(made_at), changed || has_password, false)? });
        let steps = commands.into_iter().map(step).collect::<Result<Vec<_>, String>>()?;
        let proposed: Vec<_> = steps.iter().filter(|step| step.will_record(app)).map(|step| (step.id.as_str(), &step.params)).collect();
        if !changed && !proposed.is_empty() {
            super::model::recording_room_for(app, &proposed)?;
        }
        Ok(steps)
    }

    /// The step of an export of `doc` that waited for earlier files ([`WriteSnapshot::after_waiting`]).
    pub(crate) fn after_waiting(mut self, app: &VectorcraftApp, doc: Option<&Arc<Document>>) -> Self {
        self.made_at = self.made_at.map(|snapshot| snapshot.after_waiting(app, doc));
        self
    }

    fn will_record(&self, app: &VectorcraftApp) -> bool {
        self.recording.is_some() && self.recording == recording_id(app) && !self.has_password && !self.changed(app)
    }

    /// Whether the journal changed since the export was prepared ([`WriteSnapshot::changed`]).
    fn changed(&self, app: &VectorcraftApp) -> bool {
        self.made_at.is_some_and(|snapshot| snapshot.changed(app, &self.id, &self.params))
    }

    /// Journals the steps of a validated group in order, or none when one of them is left out because
    /// the journal changed or for its PDF password.
    pub(crate) fn journal_together(app: &mut VectorcraftApp, steps: Vec<Self>) {
        let changed = steps.iter().any(|step| step.changed(app));
        for step in steps {
            step.journal_unless(app, changed);
        }
    }

    /// Prepares a save step from its effective options. An in-place save plays as a plain Save.
    pub(crate) fn save(app: &mut VectorcraftApp, id: &str, params: Value, in_place: bool) -> Result<Self, String> {
        Self::prepare(app, id, params, None, false, in_place)
    }

    /// Removes passwords before preparing the params for playback and checking the action's space,
    /// which a step left out because the journal `changed` does not take.
    fn prepare(
        app: &mut VectorcraftApp,
        id: &str,
        mut params: Value,
        made_at: Option<WriteSnapshot>,
        changed: bool,
        in_place: bool,
    ) -> Result<Self, String> {
        if !params.is_object() {
            params = json!({});
        }
        if let Some(o) = params.as_object_mut() {
            o.remove("acknowledgeLoss");
        }
        let has_password = remove_pdf_passwords(&mut params);
        if in_place {
            params = json!({});
        }
        let WriteSnapshot { recording, document, screens_order, .. } = made_at.unwrap_or_else(|| WriteSnapshot::capture(app));
        if recording.is_some() && recording == recording_id(app) && !has_password && !changed {
            recording_room(app, id, &params)?;
        }
        Ok(Self { id: id.to_string(), params, recording, made_at, document, screens_order, has_password })
    }

    /// Once the file is written: journals the step, so an action recording it writes the file again
    /// when it plays and Batch can point it at its destination folder
    /// ([`vectorcraft_engine::Session::journal_written`]). A save or an export that was canceled,
    /// refused or failed writes nothing and is not journaled. A write that a recording did not see
    /// start, or that started in another recording, is not journaled either. A write given a PDF
    /// password, or of bytes made before the journal changed (`made_at` in [`WrittenStep::new`]), is not
    /// journaled, and while an action records the status bar says why. The steps of the document's other
    /// files written meanwhile do not count as a change ([`WriteSnapshot::changed`]), so each file's step
    /// is journaled in the order the files were finished. The recording's limits are checked as for a
    /// dialog's commit ([`after_journaled_edit`]).
    pub(crate) fn journal(self, app: &mut VectorcraftApp) {
        let changed = self.changed(app);
        self.journal_unless(app, changed);
    }

    /// Journals the step of a written file ([`Self::journal`]), unless the journal `changed`.
    fn journal_unless(self, app: &mut VectorcraftApp, changed: bool) {
        if recording_id(app) != self.recording || app.background.unrecorded {
            return;
        }
        if self.has_password || changed {
            if self.recording.is_some() {
                app.status(if self.has_password { PASSWORD_NOT_RECORDED } else { CHANGED_NOT_RECORDED });
            }
            return;
        }
        if app.session.journal_written(&self.id, &self.params) {
            app.ui.written_steps.add(&self);
            after_journaled_edit(app);
        }
    }
}

/// After an edit that journals without [`before_recorded_command`]'s check (a script run's
/// commands, a tool's or a panel's edit, a dialog's commit): when the journal changed since the
/// last check and the steps that the recording in progress keeps no longer fit in its action
/// ([`recorded_steps_fit`]), the edit and the journal stay, the status bar names the limit, no
/// later recorded command runs, and Stop Playing/Recording keeps the steps that fit
/// ([`steps_that_fit`]) → whether the status bar names a limit.
pub(crate) fn after_journaled_edit(app: &mut VectorcraftApp) -> bool {
    if app.ui.recording.is_none() {
        return false;
    }
    let journal = (app.session.journal.rewrites(), app.session.journal.len());
    if app.ui.recording_checked == Some(journal) {
        return false;
    }
    app.ui.recording_checked = Some(journal);
    match recorded_steps_fit(app) {
        Ok(()) => false,
        Err(e) => {
            app.status(e);
            // The limit is named once: the notes of the edit's Copy or Cut do not replace it.
            app.clipboard_publishing.keep_status(&app.ui);
            true
        }
    }
}

/// What Stop Playing/Recording adds to a set ([`recorded_into`]).
pub(super) struct Recorded {
    /// The index in the set of the action that the recording records into; None for the new
    /// action that the recording adds.
    pub(super) into: Option<usize>,
    /// The steps recorded so far.
    pub(super) steps: Vec<(String, Value)>,
}

/// What Stop Playing/Recording adds to the set at index `set`; None when the recording in progress
/// adds nothing to it.
pub(super) fn recorded_into(app: &VectorcraftApp, set: usize) -> Option<Recorded> {
    let (recording_set, _, _) = app.ui.recording.as_ref()?;
    let list = &app.ui.actions;
    let into = match app.ui.recording_into.as_deref() {
        Some(into) => {
            let members = model::members(list, model::set_name(list, set)?);
            Some(members.iter().position(|&i| list.action(i).is_some_and(|a| a.name == into))?)
        }
        None if *recording_set == set => None,
        None => return None,
    };
    let steps = app.session.journal_for_action(recording_start(app)?);
    Some(Recorded { into, steps })
}

/// Starts recording into the set at index `set`: Stop Playing/Recording adds an action named
/// `name` with the steps, or, with `into`, gives them to the action of that name.
pub(super) fn start_recording(app: &mut VectorcraftApp, set: usize, name: String, into: Option<String>) {
    let start = app.session.journal.len();
    // Keep every step from here on until recording stops, however long it runs.
    app.session.journal.hold(Some(start));
    app.ui.recording_id = app.ui.recording_id.wrapping_add(1);
    app.ui.recording = Some((set, name, start));
    app.ui.recording_into = into;
    app.ui.recording_at = None;
    app.ui.recording_base = None;
    app.ui.recording_tail = None;
    app.ui.recording_checked = Some((app.session.journal.rewrites(), start));
}

/// Where Stop Playing/Recording puts recorded steps in `action`: the index of the first one,
/// before its step at index `at`, or after its last step when `at` is None or past it; and the
/// exclusions the action keeps, all but those past its last step, which saved preferences can hold.
fn recorded_place(action: &Action, at: Option<usize>) -> (usize, BTreeSet<usize>) {
    let len = action.steps.len();
    (at.map_or(len, |at| at.min(len)), action.disabled.iter().copied().filter(|&i| i < len).collect())
}

/// Puts the recorded `steps` into `action` at [`recorded_place`], included in playback. The steps
/// after them keep whether they are excluded, as [`ActionList::insert_step`] keeps them.
pub(super) fn put_recorded(action: &mut Action, steps: Vec<ActionStep>, at: Option<usize>) {
    let (slot, kept) = recorded_place(action, at);
    let added = steps.len();
    action.disabled = kept;
    action.steps.splice(slot..slot, steps);
    action.remap_steps(|i| Some(if i >= slot { i + added } else { i }));
}

/// [`put_recorded`] on the action at list index `flat` of `list` → the index of the first step
/// put in.
fn put_recorded_in(list: &mut ActionList, flat: usize, steps: Vec<ActionStep>, at: Option<usize>) -> Result<usize, ActionListError> {
    let action = list.action(flat).ok_or(ActionListError::NoSuchAction(flat))?;
    let (slot, kept) = recorded_place(action, at);
    // The list edits exclusions only within the steps, so a stale one goes by setting them all again.
    if kept != action.disabled {
        list.set_all(flat, true)?;
        for step in kept {
            list.set_step(flat, step, false)?;
        }
    }
    // Each step goes in before the ones put in after it, so they keep their recorded order.
    for step in steps.into_iter().rev() {
        list.insert_step(flat, slot, step)?;
    }
    Ok(slot)
}

/// Stop Playing/Recording: ends the recording and keeps its steps (see [`start_recording`]). An
/// action New Action made that was deleted while it recorded keeps nothing. Steps past the limits
/// of an action set file ([`steps_that_fit`]) are left out, and the status bar names the limit.
/// Repeat Options opened by a recorded make then keeps the repeat on Cancel ([`crate::dialogs::command::recording_kept`]).
pub(super) fn stop_recording(app: &mut VectorcraftApp) {
    let Some(start) = recording_start(app) else { return };
    let mut steps = app.session.journal_for_action(start);
    let (keep, limit) = steps_that_fit(app, &steps);
    steps.truncate(keep);
    if let Some(limit) = limit {
        app.status(limit);
    }
    let Some((set, name, _)) = app.ui.recording.take() else { return };
    app.ui.recording_base = None;
    app.ui.recording_tail = None;
    app.ui.recording_checked = None;
    app.session.journal.hold(None);
    let at = app.ui.recording_at.take();
    let steps = model::steps_from(steps);
    let kept = match app.ui.recording_into.take() {
        Some(into) => {
            let Some(flat) = app.ui.actions.actions().iter().position(|a| a.name == into) else { return };
            let added = steps.len();
            put_recorded_in(&mut app.ui.actions, flat, steps, at).map(|from| follow_recorded(app, flat, from, added))
        }
        None => {
            let Some(set_name) = model::set_name(&app.ui.actions, set).map(str::to_string) else { return };
            // Another action may have taken the name while the recording ran.
            let name = app.ui.actions.unique_name(&name);
            app.ui.actions.push(Action { set: Some(set_name), ..Action::new(name, steps) }).map(drop)
        }
    };
    match kept {
        Ok(()) => crate::dialogs::command::recording_kept(app),
        Err(e) => app.status(e.to_string()),
    }
}

/// After Stop Playing/Recording put `added` steps into the action at list index `flat` before its
/// step at index `from`: the selected step and a Record Stop, Insert Menu Item or Set Selection
/// dialog open on a later step of the action follow their step down.
fn follow_recorded(app: &mut VectorcraftApp, flat: usize, from: usize, added: usize) {
    if added == 0 {
        return;
    }
    if let Some(ActionSelection::Step(action, step)) = &mut app.ui.actions_panel.selected
        && *action == flat
        && *step >= from
    {
        *step += added;
    }
    if let Some((set, at)) = model::place(&app.ui.actions, flat) {
        super::edits::follow_step_dialogs(app, set, at, from, isize::try_from(added).unwrap_or(isize::MAX));
    }
}
