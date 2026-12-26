//! The Actions panel: record commands from the engine journal, play them back as one undo step.
//! Every recorded step is an ordinary command invocation, so actions are also plain JSON that
//! agents can author and replay (`command.batch`).
//!
//! The panel is the framework's [`ActionsPanel`]. It reports events; this module runs the app's
//! commands for them and keeps the current set in step with the selection.

use std::collections::{BTreeMap, BTreeSet};

use craft::automation::actions::{Action, ActionList, ActionStep};
use craft::automation::ui::actions::{
    ActionMove, ActionPlace, ActionSelection, ActionsEvent, ActionsHost, ActionsPanel, ActionsPanelCommands, DIALOG_COLUMN, ShortcutChoice, StepCells,
};
use craft::behavior::Buttons;
use craft::keymap::CommandRef;
use craft::ui::contract::{SweepStep, ToggleEdit};
use serde_json::{Value, json};

use crate::{UiState, VectorcraftApp};

pub(crate) mod edits;
pub(crate) mod files;
mod keys;
pub(crate) mod menu;
pub(crate) mod model;
pub(crate) mod playback;
pub(crate) use model::prefs;
mod recorded;
mod recording;
mod step_dialogs;
#[cfg(test)]
pub(crate) mod tests_support;

#[cfg(test)]
mod tests_dialogs;
#[cfg(test)]
mod tests_edits;
#[cfg(test)]
mod tests_files;
#[cfg(test)]
mod tests_keys;
#[cfg(test)]
mod tests_limits;
#[cfg(test)]
mod tests_menu;
#[cfg(test)]
mod tests_playback;
#[cfg(test)]
mod tests_recorded;
#[cfg(test)]
mod tests_recording;
#[cfg(test)]
mod tests_stops;

pub(crate) use edits::select_object_params;
pub use edits::{
    ACTION_OPTIONS, BUTTON_MODE, CLEAR, DELETE_SETS, DELETE_STEP, DUPLICATE, INCLUDE_STEPS, INSERT_MENU_ITEM, INSERT_SELECT_OBJECT,
    INSERT_SELECT_PATH, INSERT_STOP, MOVE_STEP, NEW_ACTION, RENAME_ACTION, RESET, SELECT_OBJECT_STEP, SELECT_PATH_STEP, action_options, button_mode,
    clear, delete_sets, delete_step, duplicate, include_steps, insert_menu_item, insert_select_object, insert_select_path, insert_stop, move_step,
    new_action, rename_action, reset,
};
pub use files::{ACTIONS_EXT, LOAD_SET, REPLACE_SET, SAVE_SET, load_set, replace_set, save_set};
pub use keys::{FUNCTION_KEYS, FunctionKey, function_keys, key_error};
pub use model::{automatic_align_to, default_list, default_sets, deserialize_current_set, members, set_automatic_align_to};
pub use playback::{
    CONTINUE_PLAYBACK, PAUSE_SECONDS, PLAY_ACTION, PLAY_AT, PLAYBACK_OPTIONS, PlaybackOptions, PlaybackSpeed, Playing, STOP_STEP, continue_playback,
    deserialize_playback, play, play_action, play_at, playback_drawn, playback_held, playback_options, playback_shown, tick_playback,
    waiting_at_stop,
};
pub(crate) use playback::{KnownCommands, add_script_actions, has_stop, is_ui_step, shown_text, step_place, stop_params, unknown_commands};
pub use recording::{START_RECORDING, STOP_RECORDING, record, stop};
pub(crate) use recording::{
    WriteSnapshot, WrittenStep, WrittenSteps, after_journaled_edit, after_recorded_command, before_recorded_command, recording_id, recording_start,
};
pub(crate) use step_dialogs::DialogStepsCache;
use step_dialogs::{DialogSteps, dialog_steps};
pub use step_dialogs::{STEP_DIALOGS, set_step_dialogs};

/// The error a canceled file dialog reports; it is not worth a status line.
const CANCELLED: &str = "cancelled";

/// Inclusion flags changed by the current Alt press, addressed in action-list order.
#[derive(Clone, Debug)]
pub(crate) struct IncludePreview {
    cell: ActionSelection,
    revision: u64,
    disabled: Vec<(usize, BTreeSet<usize>)>,
}

/// The marks from before the press that is held on the include or dialog cells.
#[derive(Clone, Debug)]
pub(crate) struct FlippedMarks {
    /// The list's revision after the last flip of the press.
    revision: u64,
    /// The excluded steps or, with true, the steps whose dialog was on, of each action (its list index) that the press
    /// flipped a mark of.
    before: BTreeMap<(bool, usize), BTreeSet<usize>>,
}

/// What the framework panel asks of the app while it draws. It holds copies, never `app.ui`, so the
/// panel can borrow the list and its state for the same pass.
struct ActionHost {
    /// The list index of the action being recorded into.
    recording: Option<usize>,
    /// The steps the journal holds since that recording started.
    pending: Vec<ActionStep>,
    playing: bool,
    with_dialog: DialogSteps,
}

impl ActionHost {
    fn of(app: &mut VectorcraftApp) -> Self {
        let with_dialog = dialog_steps(app);
        let recording = app.ui.recording_into.as_deref().and_then(|name| app.ui.actions.actions().iter().position(|a| a.name == name));
        let pending = recording
            .and_then(|_| recording::recording_start(app))
            .map(|start| model::steps_from(app.session.journal_for_action(start)))
            .unwrap_or_default();
        Self { recording, pending, playing: app.ui.action_playing.is_some(), with_dialog }
    }
}

impl ActionsHost for ActionHost {
    fn step_label(&self, step: &ActionStep) -> String {
        let first_line = |key: &str| step.params.get(key).and_then(Value::as_str).and_then(|m| m.lines().next()).unwrap_or_default();
        match step.command.as_str() {
            STOP_STEP => crate::i18n::fmt(tl!("Stop: {message}"), &[("message", first_line("message"))]),
            SELECT_PATH_STEP => tl!("Select Path").to_string(),
            SELECT_OBJECT_STEP => crate::i18n::fmt(tl!("Select Object: {note}"), &[("note", first_line("note"))]),
            id => vectorcraft_engine::find_command(id)
                .map(|c| crate::i18n::t_id(id, c.label).to_string())
                .or_else(|| crate::menus::app_step_label(crate::i18n::current(), id, &step.params))
                .unwrap_or_else(|| id.to_string()),
        }
    }

    fn has_dialog(&self, action: usize, step: usize) -> bool {
        self.with_dialog.contains(&(action, step))
    }

    fn shortcut(&self, action: &Action) -> Option<ShortcutChoice> {
        model::function_key(action).map(|k| ShortcutChoice::new(k.key, k.shift, k.cmd))
    }

    fn recording(&self) -> Option<usize> {
        self.recording
    }

    fn pending_steps(&self, action: usize) -> &[ActionStep] {
        if self.recording == Some(action) { &self.pending } else { &[] }
    }

    fn playing(&self) -> bool {
        self.playing
    }
}

/// Draws the panel and runs what the user did in it.
pub fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let host = ActionHost::of(app);
    let enabled = !app.file_dialog_open();
    let press = craft::ui::runtime::pointer::press_state(ui.ctx());
    if press.press.is_some() {
        app.ui.action_include_preview = None;
        app.ui.action_flipped = None;
    }
    let UiState { actions_panel, actions, .. } = &mut app.ui;
    let output = ActionsPanel::new(actions_panel, actions).host(&host).step_cells(StepCells::IncludeAndGroupDialog).enabled(enabled).show(ui);
    // The current set is where a recording goes and what Set Options renames: the set of the
    // selected row, and unchanged when nothing is selected.
    let current = match &app.ui.actions_panel.selected {
        Some(ActionSelection::Set(name)) => Some(name.as_str()),
        Some(ActionSelection::Action(i) | ActionSelection::Step(i, _)) => app.ui.actions.set_of(*i),
        _ => None,
    };
    if let Some(current) = current
        && app.ui.action_set.as_deref() != Some(current)
    {
        app.ui.action_set = Some(current.to_owned());
    }
    for event in output.events {
        apply(app, event);
    }
    // The panel reports cancellation through UndoShowOnly but consumes commits itself.
    if !press.buttons.contains(Buttons::PRIMARY)
        || !enabled
        || host.playing
        || (app.ui.actions_panel.settings.button_mode && host.recording.is_none())
        || app.ui.action_include_preview.as_ref().is_some_and(|preview| preview.revision != app.ui.actions.revision())
    {
        app.ui.action_include_preview = None;
    }
    if !press.buttons.contains(Buttons::PRIMARY) {
        app.ui.action_flipped = None;
    }
}

/// Runs one event of the panel; a refusal shows on the status line.
fn apply(app: &mut VectorcraftApp, event: ActionsEvent) {
    let result = match event {
        ActionsEvent::Play { action, .. } => play_selected(app, action),
        ActionsEvent::BeginRecording { into, .. } => begin_recording(app, into),
        ActionsEvent::StopRecording => run(app, STOP_RECORDING, json!({})),
        ActionsEvent::PlaySet(_) => {
            app.status(tl!("Select an action to play"));
            Ok(())
        }
        ActionsEvent::NewAction => command(app, ActionsPanelCommands::NewAction),
        ActionsEvent::NewSet => command(app, ActionsPanelCommands::NewSet),
        ActionsEvent::SetOptions(set) => {
            app.ui.action_set = Some(set);
            command(app, ActionsPanelCommands::SetOptions)
        }
        ActionsEvent::InsertStop => command(app, ActionsPanelCommands::InsertStop),
        ActionsEvent::InsertMenuItem => command(app, ActionsPanelCommands::InsertMenuItem),
        ActionsEvent::InsertPath => command(app, ActionsPanelCommands::InsertPath),
        ActionsEvent::PlaybackOptions => command(app, ActionsPanelCommands::PlaybackOptions),
        ActionsEvent::Batch(action) => {
            app.ui.actions_panel.selected = Some(ActionSelection::Action(action));
            command(app, ActionsPanelCommands::Batch)
        }
        ActionsEvent::ActionOptions(action) => open_action_options(app, action),
        ActionsEvent::Load => command(app, ActionsPanelCommands::Load),
        ActionsEvent::ClearAll => command(app, ActionsPanelCommands::ClearAll),
        ActionsEvent::Reset => command(app, ActionsPanelCommands::Reset),
        ActionsEvent::Replace => command(app, ActionsPanelCommands::Replace),
        ActionsEvent::Save { set: None, .. } => command(app, ActionsPanelCommands::Save),
        ActionsEvent::Save { set: Some(name), .. } => run(app, SAVE_SET, json!({ "name": name })),
        ActionsEvent::Delete(selection) => delete(app, selection),
        ActionsEvent::DeleteSets(names) => {
            edits::ask_delete(app, names);
            Ok(())
        }
        ActionsEvent::Rename { action, text, .. } => action_command(app, RENAME_ACTION, action, json!({ "name": text })),
        ActionsEvent::SetColor { action, color, .. } => action_command(app, ACTION_OPTIONS, action, json!({ "color": color.name() })),
        ActionsEvent::AssignShortcut { action, choice, .. } => {
            let key = choice.map_or_else(|| json!({ "key": 0 }), |c| json!({ "key": c.key, "cmd": c.command, "shift": c.shift }));
            action_command(app, ACTION_OPTIONS, action, key)
        }
        ActionsEvent::Duplicate(selection) => duplicate_row(app, selection),
        ActionsEvent::Reorder(mv) => reorder(app, mv),
        ActionsEvent::Toggle(step) => toggle(app, step),
        // Record Again and Allow Tool Recording are not offered by VectorCraft: the panel emits them
        // only from rows its menu leaves out.
        _ => Ok(()),
    };
    if let Err(e) = result
        && e != CANCELLED
    {
        app.status(e);
    }
}

fn run(app: &mut VectorcraftApp, id: &str, params: Value) -> Result<(), String> {
    app.run(id, params).map(drop)
}

/// A panel-menu command, which acts on the panel's selection; the menu shows its own refusals.
fn command(app: &mut VectorcraftApp, command: ActionsPanelCommands) -> Result<(), String> {
    menu::run(app, &CommandRef::from(command).id, &Value::Null).unwrap_or(Ok(Value::Null)).map(drop)
}

/// The (set, action) indexes the commands take for the action at list index `action`.
fn located(list: &craft::automation::actions::ActionList, action: usize) -> Result<(usize, usize), String> {
    model::place(list, action).ok_or_else(|| "no such action".to_string())
}

/// Runs `id` for the action at list index `action` with `fields` added to its params.
fn action_command(app: &mut VectorcraftApp, id: &str, action: usize, fields: Value) -> Result<(), String> {
    let (set, at) = located(&app.ui.actions, action)?;
    let mut params = json!({ "set": set, "action": at });
    if let (Some(params), Value::Object(fields)) = (params.as_object_mut(), fields) {
        params.extend(fields);
    }
    run(app, id, params)
}

/// Action Options… from an action row's menu: opens Action Options for the action at list index `action`.
fn open_action_options(app: &mut VectorcraftApp, action: usize) -> Result<(), String> {
    let (set, at) = located(&app.ui.actions, action)?;
    crate::dialogs::action_set_options::open_action(app, set, at);
    Ok(())
}

/// Play on from a stop the playback waits at, else play the action.
fn play_selected(app: &mut VectorcraftApp, action: usize) -> Result<(), String> {
    if waiting_at_stop(app) {
        return run(app, CONTINUE_PLAYBACK, json!({}));
    }
    let (set, at) = located(&app.ui.actions, action)?;
    run(app, PLAY_AT, json!({ "set": set, "action": at }))
}

/// Begin Recording records into the selected action, after its selected step. With no action
/// (Create New Action, or Begin Recording with nothing selected) it opens New Action, whose Record
/// makes the action and records into it; with no sets it records a new action in a new Set 1.
fn begin_recording(app: &mut VectorcraftApp, into: Option<usize>) -> Result<(), String> {
    let Some(action) = into else {
        if app.ui.actions.sets().is_empty() {
            return run(app, START_RECORDING, json!({}));
        }
        return command(app, ActionsPanelCommands::NewAction);
    };
    let (set, at) = located(&app.ui.actions, action)?;
    let mut params = json!({ "set": set, "action": at });
    if let Some(ActionSelection::Step(selected, step)) = app.ui.actions_panel.selected
        && selected == action
    {
        params["after"] = json!(step);
    }
    run(app, START_RECORDING, params)
}

fn delete(app: &mut VectorcraftApp, selection: ActionSelection) -> Result<(), String> {
    match selection {
        ActionSelection::Set(name) => {
            edits::ask_delete(app, vec![name]);
            Ok(())
        }
        ActionSelection::Action(action) => {
            app.ui.actions.delete_action(action).map_err(|e| e.to_string())?;
            app.ui.actions_panel.selected = None;
            Ok(())
        }
        ActionSelection::Step(action, step) => {
            let (set, at) = located(&app.ui.actions, action)?;
            run(app, DELETE_STEP, json!({ "set": set, "action": at, "step": step }))
        }
        _ => Ok(()),
    }
}

/// Delete Selection, from the panel menu: the selected row, else the selected sets, else the
/// current set.
pub(crate) fn delete_selection(app: &mut VectorcraftApp) {
    let panel = &app.ui.actions_panel;
    let event = match (&panel.selected, panel.selected_sets.as_slice(), &app.ui.action_set) {
        (Some(selection), ..) => ActionsEvent::Delete(selection.clone()),
        (None, [], Some(current)) => ActionsEvent::Delete(ActionSelection::Set(current.clone())),
        (None, sets, _) if !sets.is_empty() => ActionsEvent::DeleteSets(sets.to_vec()),
        _ => return,
    };
    apply(app, event);
}

/// Duplicate, from the panel menu: the selected row, else the current set.
pub(crate) fn duplicate_selection(app: &mut VectorcraftApp) {
    let selection = app.ui.actions_panel.selected.clone().or_else(|| app.ui.action_set.clone().map(ActionSelection::Set));
    if let Some(selection) = selection {
        apply(app, ActionsEvent::Duplicate(selection));
    }
}

/// Copies the row and selects the copy.
fn duplicate_row(app: &mut VectorcraftApp, selection: ActionSelection) -> Result<(), String> {
    let params = match selection {
        ActionSelection::Action(action) => {
            let (set, at) = located(&app.ui.actions, action)?;
            json!({ "set": set, "action": at })
        }
        ActionSelection::Set(name) => {
            let set = app.ui.actions.sets().iter().position(|s| *s == name).ok_or("no such action set")?;
            json!({ "set": set })
        }
        ActionSelection::Step(action, step) => {
            return app.ui.actions.duplicate_step(action, step).map_err(|e| e.to_string());
        }
        _ => return Ok(()),
    };
    let copy = app.run(DUPLICATE, params)?;
    let index = |key: &str| copy[key].as_u64().and_then(|i| usize::try_from(i).ok());
    let Some(set) = index("set").and_then(|i| model::set_name(&app.ui.actions, i)).map(str::to_string) else { return Ok(()) };
    app.ui.actions_panel.selected = match index("action") {
        Some(action) => model::flat(&app.ui.actions, index("set").unwrap_or_default(), action).map(ActionSelection::Action),
        None => Some(ActionSelection::Set(set.clone())),
    };
    app.ui.action_set = Some(set);
    Ok(())
}

/// Applies a drag or a key move of a row.
fn reorder(app: &mut VectorcraftApp, mv: ActionMove) -> Result<(), String> {
    match (mv.row, mv.place) {
        (ActionSelection::Action(from), ActionPlace::Action { index, set: Some(set), .. }) => {
            let moved = app.ui.actions.action(from).cloned().ok_or("no such action")?;
            let before = model::stored_actions(&app.ui.actions, &set);
            let mut after = before.clone();
            if app.ui.actions.set_of(from) != Some(set.as_str()) {
                after.push(moved);
            }
            model::edit_keeps_set_loadable(app, &set, &before, &after)?;
            app.ui.actions.move_action(from, index).map_err(|e| e.to_string())?;
            app.ui.actions.assign_set(index, Some(set)).map_err(|e| e.to_string())
        }
        (ActionSelection::Step(action, step), ActionPlace::Step { action: into, index, .. }) => {
            let (set, at) = located(&app.ui.actions, action)?;
            let (to_set, to_action) = located(&app.ui.actions, into)?;
            // `index` counts the steps after the step left its place; `before` counts them before.
            let before = if action == into && index > step { index + 1 } else { index };
            run(app, MOVE_STEP, json!({ "set": set, "action": at, "step": step, "toSet": to_set, "toAction": to_action, "before": before }))
        }
        // Every VectorCraft action lives in a set (the saved shape has no loose actions).
        _ => Ok(()),
    }
}

/// The list indexes of the actions that the row `key` is or holds.
fn actions_of(list: &ActionList, key: &ActionSelection) -> Vec<usize> {
    match key {
        ActionSelection::Set(name) => model::members(list, name),
        ActionSelection::Action(action) | ActionSelection::Step(action, _) => vec![*action],
        _ => Vec::new(),
    }
}

/// Applies one step of a press or sweep of the include or dialog cells.
fn toggle(app: &mut VectorcraftApp, step: SweepStep<ActionSelection>) -> Result<(), String> {
    match step {
        SweepStep::Flip(edit) => flip(app, &edit.key, edit.column == DIALOG_COLUMN, edit.on),
        SweepStep::Restore(edit) => restore(app, &edit.key, edit.column == DIALOG_COLUMN),
        SweepStep::ShowOnly(edit) => show_only(app, edit),
        SweepStep::UndoShowOnly(edit) => undo_show_only(app, edit.key),
        _ => Ok(()),
    }
}

/// An Alt press on an include cell: a step's applies to the other steps of its action, an action's or a set's to all of
/// its steps.
fn show_only(app: &mut VectorcraftApp, edit: ToggleEdit<ActionSelection>) -> Result<(), String> {
    let mut params = row_params(&app.ui.actions, &edit.key)?;
    params["included"] = json!(edit.on);
    if matches!(edit.key, ActionSelection::Step(..)) {
        params["others"] = json!(true);
    }
    let list = &app.ui.actions;
    let disabled = actions_of(list, &edit.key).into_iter().filter_map(|i| list.action(i).map(|action| (i, action.disabled.clone()))).collect();
    let revision = list.revision();
    run(app, INCLUDE_STEPS, params)?;
    let applied_revision = app.ui.actions.revision();
    app.ui.action_include_preview = (revision != applied_revision).then_some(IncludePreview { cell: edit.key, revision: applied_revision, disabled });
    Ok(())
}

/// The params that name the row `key` in [`INCLUDE_STEPS`] and [`STEP_DIALOGS`].
fn row_params(list: &ActionList, key: &ActionSelection) -> Result<Value, String> {
    Ok(match key {
        ActionSelection::Set(name) => {
            let set = list.sets().iter().position(|s| *s == name.as_str()).ok_or("no such action set")?;
            json!({ "set": set })
        }
        ActionSelection::Action(action) => {
            let (set, at) = located(list, *action)?;
            json!({ "set": set, "action": at })
        }
        ActionSelection::Step(action, step) => {
            let (set, at) = located(list, *action)?;
            json!({ "set": set, "action": at, "step": step })
        }
        _ => return Err("no such action set".into()),
    })
}

/// The marks from before the held press, for as long as nothing else changed the list.
fn marks_before(app: &mut VectorcraftApp) -> Option<BTreeMap<(bool, usize), BTreeSet<usize>>> {
    let revision = app.ui.actions.revision();
    app.ui.action_flipped.take().filter(|held| held.revision == revision).map(|held| held.before)
}

/// Flips the include cell of the row `key`, or its dialog cell with `dialog`, to `on`. The marks of its actions are kept
/// first, unless the press flipped one of them before, so that [`restore`] gives a mixed row its mix back.
fn flip(app: &mut VectorcraftApp, key: &ActionSelection, dialog: bool, on: bool) -> Result<(), String> {
    let mut params = row_params(&app.ui.actions, key)?;
    let (command, state) = if dialog { (STEP_DIALOGS, "dialog") } else { (INCLUDE_STEPS, "included") };
    params[state] = json!(on);
    let mut before = marks_before(app).unwrap_or_default();
    let list = &app.ui.actions;
    for at in actions_of(list, key) {
        if let Some(action) = list.action(at) {
            before.entry((dialog, at)).or_insert_with(|| if dialog { action.dialogs.clone() } else { action.disabled.clone() });
        }
    }
    let flipped = run(app, command, params);
    app.ui.action_flipped = Some(FlippedMarks { revision: app.ui.actions.revision(), before });
    flipped
}

/// Gives the steps of the row `key`, whose include cell or, with `dialog`, dialog cell was flipped, their marks from
/// before the press.
fn restore(app: &mut VectorcraftApp, key: &ActionSelection, dialog: bool) -> Result<(), String> {
    // A later edit can move or replace the indexed rows. Leave that edit intact.
    let Some(before) = marks_before(app) else { return Ok(()) };
    // The recording's measured file size counts the flipped marks; measure the restored set again.
    app.ui.recording_base = None;
    let list = &mut app.ui.actions;
    for at in actions_of(list, key) {
        let Some(marks) = before.get(&(dialog, at)) else { continue };
        let steps = match key {
            ActionSelection::Step(_, step) => *step..step + 1,
            _ => 0..list.step_count(at),
        };
        for step in steps {
            let marked = marks.contains(&step);
            if dialog { list.set_dialog(at, step, marked) } else { list.set_step(at, step, !marked) }.map_err(|err| err.to_string())?;
        }
    }
    app.ui.action_flipped = Some(FlippedMarks { revision: list.revision(), before });
    Ok(())
}

fn undo_show_only(app: &mut VectorcraftApp, cell: ActionSelection) -> Result<(), String> {
    let Some(preview) = app.ui.action_include_preview.take() else { return Ok(()) };
    let list = &mut app.ui.actions;
    // A later edit can move or replace the indexed rows. Leave that edit intact.
    if preview.cell != cell || preview.revision != list.revision() {
        return Ok(());
    }
    // The recording's measured file size counts the preview's flags; measure the restored set again.
    app.ui.recording_base = None;
    // Restore the previously accepted flags directly as one cancellation.
    for (action, disabled) in preview.disabled {
        for step in 0..list.step_count(action) {
            // A step's Alt press edits only its siblings.
            if cell != ActionSelection::Step(action, step) {
                list.set_step(action, step, !disabled.contains(&step)).map_err(|err| err.to_string())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft::automation::actions::ActionList;
    use craft::ui::testing::Fixture;
    use egui::{Key, Modifiers, Pos2};
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::{ActionSelection, BUTTON_MODE, START_RECORDING, STOP_RECORDING, flip, restore, show, tests_support};
    use crate::{UiState, VectorcraftApp};

    const ORIGINAL: [[bool; 3]; 3] = [[true, false, true], [false, true, true], [true, false, false]];

    fn includes(app: &RefCell<VectorcraftApp>) -> [[bool; 3]; 3] {
        let app = app.borrow();
        std::array::from_fn(|action| {
            let action = app.ui.actions.action(action).unwrap();
            std::array::from_fn(|step| action.step_enabled(step))
        })
    }

    fn include_panel() -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui.actions = ActionList::new();
        let action = |name| tests_support::action(name, &[("First step", json!({})), ("Second step", json!({})), ("Third step", json!({}))]);
        tests_support::push_set(&mut app, "Working set", vec![action("Primary"), action("Sibling")]);
        tests_support::push_set(&mut app, "Separate set", vec![action("Separate action")]);
        for (action, steps) in ORIGINAL.into_iter().enumerate() {
            for (step, on) in steps.into_iter().enumerate() {
                app.ui.actions.set_step(action, step, on).unwrap();
            }
        }
        app.ui.actions_panel.expanded.insert("Primary".into());
        panel_of(app)
    }

    /// The panel of `app`, drawn and settled.
    fn panel_of(app: VectorcraftApp) -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
        let app = Rc::new(RefCell::new(app));
        let drawn = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| show(&mut drawn.borrow_mut(), ui));
        fixture.room(egui::vec2(520.0, 520.0));
        app.borrow_mut().ui_ctx = Some(fixture.ctx().clone());
        fixture.settle();
        (fixture, app)
    }

    fn include_center(fixture: &Fixture, row: &str) -> Pos2 {
        fixture.by_label(&format!("Include in playback: {row}")).unwrap_or_else(|| panic!("missing include cell for {row}")).center()
    }

    #[test]
    fn alt_step_drag_escape_restores_the_exact_mix_and_release_keeps_the_preview() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        let preview = [[true, false, false], ORIGINAL[1], ORIGINAL[2]];

        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
        assert_eq!(includes(&app), preview, "Alt leaves the pressed step included and excludes its siblings during the drag");
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), ORIGINAL, "Escape restores the original mix before pointer release");
        fixture.release_at(to);

        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from).release_at(to);
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), preview, "releasing the pointer commits the Alt edit");
    }

    #[test]
    fn ordinary_include_sweep_escape_restores_each_crossed_step() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        fixture.drag_hold_at(from, to - from);
        assert_eq!(includes(&app), [[false; 3], ORIGINAL[1], ORIGINAL[2]]);
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(includes(&app), ORIGINAL);
        fixture.release_at(to);
    }

    #[test]
    fn include_sweep_escape_restores_the_mixed_steps_of_each_crossed_action() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "Primary");
        let to = include_center(&fixture, "Sibling");
        fixture.drag_hold_at(from, to - from);
        let swept = includes(&app);
        assert!(swept[0].iter().all(|on| *on == swept[0][0]), "the press gives every step of Primary one state: {swept:?}");
        assert_ne!(swept[0], ORIGINAL[0]);
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(includes(&app), ORIGINAL);
        fixture.release_at(to);
    }

    /// A panel of the set "Moves", whose action "Mixed" holds two moves, the second with its dialog on, and a copy.
    fn dialog_panel() -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui.actions = ActionList::new();
        let step = |dx: u32| ("object.move", json!({"dx": dx, "dy": 0}));
        tests_support::push_set(&mut app, "Moves", vec![tests_support::action("Mixed", &[step(1), step(2), ("edit.copy", json!({}))])]);
        app.ui.actions.set_dialog(0, 1, true).unwrap();
        app.ui.actions_panel.expanded.insert("Mixed".into());
        panel_of(app)
    }

    fn dialog_center(fixture: &Fixture, row: &str) -> Option<Pos2> {
        fixture.by_label(&format!("Show dialog during playback: {row}")).map(|node| node.center())
    }

    fn dialogs(app: &RefCell<VectorcraftApp>) -> Vec<usize> {
        app.borrow().ui.actions.action(0).unwrap().dialogs.iter().copied().collect()
    }

    #[test]
    fn dialog_cells_turn_on_the_steps_that_have_a_dialog() {
        let (mut fixture, app) = dialog_panel();
        let copy = vectorcraft_engine::find_command("edit.copy").unwrap().label;
        assert!(dialog_center(&fixture, copy).is_none(), "a step with no values to change has no dialog cell");
        for row in ["Mixed", "Moves"] {
            let cell = dialog_center(&fixture, row).unwrap_or_else(|| panic!("missing dialog cell for {row}"));
            fixture.click_at(cell).idle(1);
            assert_eq!(dialogs(&app), [0, 1], "a click on the mixed cell of {row} turns every dialog on");
            fixture.click_at(cell).idle(1);
            assert_eq!(dialogs(&app), [0usize; 0], "a second click turns them off");
            app.borrow_mut().ui.actions.set_dialog(0, 1, true).unwrap();
            fixture.settle();
        }
    }

    #[test]
    fn dialog_press_escape_restores_the_mixed_steps_of_the_row() {
        let (mut fixture, app) = dialog_panel();
        for row in ["Mixed", "Moves"] {
            let cell = dialog_center(&fixture, row).unwrap_or_else(|| panic!("missing dialog cell for {row}"));
            fixture.drag_hold_at(cell, egui::Vec2::ZERO);
            assert_eq!(dialogs(&app), [0, 1]);
            fixture.key(Key::Escape, Modifiers::NONE).idle(2);
            assert_eq!(dialogs(&app), [1], "Escape restores the steps of {row}");
            fixture.release_at(cell);
        }
    }

    #[test]
    fn a_canceled_sweep_restores_the_marks_of_rows_that_overlap_and_of_rows_after_a_refused_one() {
        let (_fixture, app) = dialog_panel();
        let app = &mut *app.borrow_mut();
        tests_support::push_set(app, "Copies", vec![tests_support::action("Copy", &[("edit.copy", json!({}))])]);
        let (step, action, set) = (ActionSelection::Step(0, 0), ActionSelection::Action(0), ActionSelection::Set("Moves".into()));
        let copies = ActionSelection::Set("Copies".into());
        for rows in [[&step, &action], [&action, &set], [&copies, &set]] {
            let refused = rows.into_iter().filter(|key| flip(app, key, true, true).is_err()).count();
            assert_eq!(refused, usize::from(rows[0] == &copies), "only the set whose steps have no dialog is refused");
            assert_eq!(app.ui.actions.action(0).unwrap().dialogs, [0, 1].into());
            for key in rows {
                restore(app, key, true).unwrap();
            }
            assert_eq!(app.ui.actions.action(0).unwrap().dialogs, [1].into(), "{rows:?}");
        }
    }

    #[test]
    fn dialog_press_escape_leaves_a_later_edit_of_the_steps() {
        let (mut fixture, app) = dialog_panel();
        let cell = dialog_center(&fixture, "Mixed").expect("the action's dialog cell");
        fixture.drag_hold_at(cell, egui::Vec2::ZERO);
        app.borrow_mut().ui.actions.set_dialog(0, 1, false).unwrap();
        fixture.key(Key::Escape, Modifiers::NONE).idle(2);
        assert_eq!(dialogs(&app), [0], "the marks from before the press do not replace the later ones");
        fixture.release_at(cell);
    }

    #[test]
    fn alt_include_escape_restores_the_action_or_set_that_was_pressed() {
        let (mut fixture, app) = include_panel();
        for (row, expected) in [("Primary", [[true; 3], ORIGINAL[1], ORIGINAL[2]]), ("Working set", [[true; 3], [true; 3], ORIGINAL[2]])] {
            let from = include_center(&fixture, row);
            let to = include_center(&fixture, "Sibling");
            fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
            assert_eq!(includes(&app), expected, "only steps in the pressed {row} are included");
            fixture.key(Key::Escape, Modifiers::ALT).idle(2);
            assert_eq!(includes(&app), ORIGINAL, "Escape restores the mixed steps in {row}");
            fixture.release_at(to);
        }
    }

    #[test]
    fn alt_include_escape_does_not_apply_old_step_indexes_after_a_reorder() {
        let (mut fixture, app) = include_panel();
        let from = include_center(&fixture, "First step");
        let to = include_center(&fixture, "Third step");
        fixture.hold(Modifiers::ALT).drag_hold_at(from, to - from);
        assert_eq!(includes(&app)[0], [true, false, false]);
        app.borrow_mut().ui.actions.move_step(0, 0, 0, 2).unwrap();
        let moved = includes(&app);
        assert_ne!(moved[0], [true, false, false], "the included step moved during the gesture");
        fixture.key(Key::Escape, Modifiers::ALT).idle(2);
        assert_eq!(includes(&app), moved, "Escape leaves the reordered steps and their flags intact");
        assert_eq!(app.borrow().ui.actions.action(0).unwrap().steps[2].command, "First step");
        fixture.release_at(to);
    }

    #[test]
    fn button_mode_switches_the_view_and_is_kept_with_the_preferences() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        assert!(!app.ui.actions_panel.settings.button_mode);
        assert_eq!(app.run(BUTTON_MODE, json!({})).unwrap(), json!({"enabled": true}));
        assert!(app.ui.actions_panel.settings.button_mode);
        // The saved key stays a bool, as earlier versions wrote it.
        let saved = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(saved["action_button_mode"], json!(true));
        let read: UiState = serde_json::from_value(saved.clone()).unwrap();
        assert!(read.actions_panel.settings.button_mode);
        // Preferences saved before the key existed read as off.
        let mut older = saved;
        older.as_object_mut().unwrap().remove("action_button_mode");
        assert!(!serde_json::from_value::<UiState>(older).unwrap().actions_panel.settings.button_mode);
        // Turning it on is refused while an action records, and the view stays.
        app.run(BUTTON_MODE, json!({"enabled": false})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        assert!(app.run(BUTTON_MODE, json!({"enabled": true})).is_err());
        assert!(!app.ui.actions_panel.settings.button_mode);
        app.run(STOP_RECORDING, json!({})).unwrap();
    }
}
