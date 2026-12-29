//! The Actions panel's dialog marks: a step whose mark is on shows its dialog when the action plays
//! ([`play`](super::play)), so the person can change its values for that playback.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};

use super::edits::{StepTargets, list_error};
use super::model;
use crate::VectorcraftApp;

/// The command that turns the dialogs of steps on or off ([`set_step_dialogs`]).
pub const STEP_DIALOGS: &str = "ui.action.stepDialogs";

/// The steps that have a dialog, as (list index of the action, step).
pub(super) type DialogSteps = Arc<HashSet<(usize, usize)>>;

/// The [`DialogSteps`] of one state of the action list and the installed plug-ins.
#[derive(Clone, Debug)]
pub(crate) struct DialogStepsCache {
    list: u64,
    plugins: u64,
    steps: DialogSteps,
}

/// The steps of the panel's actions that have a dialog
/// ([`steps_with_dialog`](crate::dialogs::action_step::steps_with_dialog)), worked out again only when the list or the
/// installed plug-ins changed.
pub(super) fn dialog_steps(app: &mut VectorcraftApp) -> DialogSteps {
    let (list, plugins) = (app.ui.actions.revision(), vectorcraft_plugins::registry::revision());
    if let Some(cache) = app.ui.action_dialog_steps.as_ref().filter(|cache| (cache.list, cache.plugins) == (list, plugins)) {
        return Arc::clone(&cache.steps);
    }
    let steps = Arc::new(crate::dialogs::action_step::steps_with_dialog(app, &app.ui.actions));
    app.ui.action_dialog_steps = Some(DialogStepsCache { list, plugins, steps: Arc::clone(&steps) });
    steps
}

/// `ui.action.stepDialogs {set, action?, step?, dialog}`: turns on or off the dialog of every step of
/// a set, of every step of one action, or of one step, for the steps that have a dialog. An action
/// or set without such a step, a step without a dialog, an invalid index and a `dialog` that is not
/// true or false are errors and change nothing. So is turning on dialogs that would give the set a
/// file larger than Load Actions… reads, counting the steps that the recording in progress adds to
/// the set. → {set, action, step, dialog}
pub fn set_step_dialogs(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let on = p.get("dialog").and_then(Value::as_bool).ok_or("dialog must be true or false")?;
    let StepTargets { set, name, action, step, targets } = StepTargets::of(app, p)?;
    let with_dialog = dialog_steps(app);
    let mut changes: Vec<(usize, usize)> = Vec::new();
    for flat in targets {
        let steps = step.map_or(0..app.ui.actions.step_count(flat), |step| step..step + 1);
        changes.extend(steps.map(|i| (flat, i)).filter(|at| with_dialog.contains(at)));
    }
    if changes.is_empty() {
        return Err(if step.is_some() { "the step has no dialog" } else { "no step here has a dialog" }.into());
    }
    if on {
        let before = model::stored_actions(&app.ui.actions, &name);
        let mut after = before.clone();
        let members = model::members(&app.ui.actions, &name);
        for (flat, i) in &changes {
            if let Some(action) = members.iter().position(|member| member == flat).and_then(|at| after.get_mut(at)) {
                action.dialogs.insert(*i);
            }
        }
        model::edit_keeps_set_loadable(app, &name, &before, &after)?;
    }
    for (flat, i) in changes {
        app.ui.actions.set_dialog(flat, i, on).map_err(list_error)?;
    }
    Ok(json!({"set": set, "action": action, "step": step, "dialog": on}))
}
