//! The Scribble angles in saved action steps. In the app a step holds the counterclockwise angle that
//! the effect takes. Earlier versions of VectorCraft counted it clockwise and saved it so in action
//! set files and the preferences, which don't say which version wrote them:
//!
//! - A step that applies a Scribble is saved with its angle clockwise, as before, and turned when it
//!   is read. Earlier versions play it as it draws here.
//! - An `effect.setParams` step with an `angle` names no effect, so its number is saved as it is, with
//!   `scribbleAngle: "counterclockwise"` beside it. A saved step without that word is one from
//!   before: it is read with `scribbleAngle: "clockwise"`, and the command turns the angle when the
//!   effect it changes is a Scribble. Earlier versions ignore the word and slope the lines the other
//!   way, as they do for a document saved here.

use std::borrow::Cow;

use craft::automation::actions::{ActionList, ActionStep};
use serde_json::{Value, json};
use vectorcraft_doc::scribble::{SCRIBBLE, turn_params};

/// The `effect.setParams` parameter that says which way the angle turns.
const SCRIBBLE_ANGLE: &str = "scribbleAngle";
const CLOCKWISE: &str = "clockwise";
const COUNTERCLOCKWISE: &str = "counterclockwise";

/// Whether a step goes to a file or the preferences, or comes from there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// Converts a step to the form written to a file or the preferences.
    Save,
    /// Converts a saved step to the form the app plays.
    Read,
}

/// Whether the step gives a new Scribble its settings: without an angle it takes the default one.
/// The effect is named by `effect`, or by `id` as earlier steps name it.
fn applies_scribble(command: &str, params: &Value) -> bool {
    let name = |key: &str| params.get(key).and_then(Value::as_str);
    matches!(command, "effect.apply" | "appearance.addEffect")
        && name("effect").or_else(|| name("id")) == Some(SCRIBBLE)
        && params.get("params").is_none_or(|p| p.is_object() || p.is_null())
}

/// Whether an `effect.setParams` step supplies an angle. The command turns it only for a Scribble.
fn edits_angle(command: &str, params: &Value) -> bool {
    command == "effect.setParams" && params.get("params").and_then(Value::as_object).is_some_and(|given| given.contains_key("angle"))
}

fn runs_steps(command: &str) -> bool {
    matches!(command, "command.batch" | "action.batch")
}

fn command_of(step: &Value) -> &str {
    step.get("command").and_then(Value::as_str).unwrap_or_default()
}

/// Whether the step, or a step it runs, may hold the angle of a Scribble.
fn has_angle(command: &str, params: &Value) -> bool {
    if runs_steps(command) {
        let mut steps = params.get("commands").and_then(Value::as_array).into_iter().flatten().chain(params.get("preview"));
        return steps.any(|step| has_angle(command_of(step), step.get("params").unwrap_or(&Value::Null)));
    }
    applies_scribble(command, params) || edits_angle(command, params)
}

/// Converts the step `step` of a batch, a `{command, params}` object.
fn convert_step(step: &mut Value, way: Way) {
    let command = command_of(step).to_string();
    if let Some(params) = step.get_mut("params") {
        convert(&command, params, way);
    }
}

fn convert(command: &str, params: &mut Value, way: Way) {
    if runs_steps(command) {
        for step in params.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten() {
            convert_step(step, way);
        }
        if let Some(step) = params.get_mut("preview") {
            convert_step(step, way);
        }
        return;
    }
    let (applies, edits) = (applies_scribble(command, params), edits_angle(command, params));
    let Some(map) = params.as_object_mut() else { return };
    if applies {
        turn_params(map.entry("params").or_insert_with(|| json!({})));
    } else if edits {
        // A step in the app without the word turns counterclockwise, and a saved one clockwise.
        let (left_out, added) = match way {
            Way::Save => (CLOCKWISE, COUNTERCLOCKWISE),
            Way::Read => (COUNTERCLOCKWISE, CLOCKWISE),
        };
        // A null word is one that was given, and the command reads it as counterclockwise.
        let word = map.get(SCRIBBLE_ANGLE);
        if word.is_none() {
            map.insert(SCRIBBLE_ANGLE.into(), json!(added));
        } else if word.is_some_and(|word| word == left_out) {
            map.remove(SCRIBBLE_ANGLE);
        }
    }
}

/// `params` of a step that runs `command`, as a file holds them ([`Way::Save`]) or as the app does.
pub(crate) fn converted<'a>(command: &str, params: &'a Value, way: Way) -> Cow<'a, Value> {
    if !has_angle(command, params) {
        return Cow::Borrowed(params);
    }
    let mut params = params.clone();
    convert(command, &mut params, way);
    Cow::Owned(params)
}

/// Converts the steps (`[command, params]`) of the sets [`super::prefs::serialize`] wrote for the
/// preferences.
pub(crate) fn convert_saved_sets(sets: &mut Value) {
    let actions = sets.as_array_mut().into_iter().flatten().filter_map(|set| set.get_mut("actions")?.as_array_mut()).flatten();
    let steps = actions.filter_map(|action| action.get_mut("steps")?.as_array_mut()).flatten();
    for step in steps.filter_map(Value::as_array_mut) {
        if let [Value::String(command), params] = step.as_mut_slice() {
            convert(command, params, Way::Save);
        }
    }
}

/// Converts the steps of a list read from the preferences.
pub(crate) fn convert_read_list(list: &mut ActionList) {
    let mut steps = vec![];
    for (action, a) in list.actions().iter().enumerate() {
        for (at, step) in a.steps.iter().enumerate() {
            if let Cow::Owned(params) = converted(&step.command, &step.params, Way::Read) {
                steps.push((action, at, ActionStep::new(step.command.clone(), params)));
            }
        }
    }
    for (action, at, step) in steps {
        // The step was just read from this place.
        let _ = list.replace_step(action, at, step);
    }
}

#[cfg(test)]
mod tests {
    use craft::automation::actions::Action;

    use super::super::{files, model};
    use super::*;
    use crate::settings::AppSettings;

    fn apply(params: Value) -> (&'static str, Value) {
        ("effect.apply", json!({"effect": SCRIBBLE, "params": params}))
    }

    fn edit(params: Value) -> (&'static str, Value) {
        ("effect.setParams", json!({"index": 0, "params": params}))
    }

    fn action(steps: &[(&str, Value)]) -> Action {
        Action::new("Hatch", steps.iter().map(|(command, params)| ActionStep::new(*command, params.clone())).collect())
    }

    fn read(file: &str) -> Vec<Action> {
        files::read_set(file, "Test").unwrap().1
    }

    /// An action set file from before plays the same lines: its angles were clockwise, a Scribble
    /// without one included, also inside a batch and with the effect named by `id`. An edit says that
    /// its angle is clockwise even when it gives extra settings. A Twist application stays as it was.
    #[test]
    fn an_action_set_from_before_keeps_its_lines() {
        let twist = json!({"effect": "distort.twist", "params": {"angle": 45}});
        let shadow = json!({"index": 0, "params": {"angle": 45, "blur": 3}});
        let steps = json!([
            {"command": "effect.apply", "params": {"effect": SCRIBBLE, "params": {"angle": 45}}},
            {"command": "appearance.addEffect", "params": {"effect": SCRIBBLE}},
            {"command": "effect.apply", "params": {"id": SCRIBBLE, "params": {"angle": 45}}},
            {"command": "effect.setParams", "params": {"index": 0, "params": {"angle": 45}}},
            {"command": "command.batch", "params": {"commands": [{"command": "effect.apply", "params": {"effect": SCRIBBLE, "params": {"angle": 45}}}]}},
            {"command": "effect.apply", "params": twist},
            {"command": "effect.setParams", "params": shadow},
        ]);
        let file = json!({"format": "vcactions", "version": 1, "name": "Old", "actions": [{"name": "Hatch", "steps": steps}]});
        let actions = read(&file.to_string());
        let params = |at: usize| &actions[0].steps[at].params;
        assert_eq!([0, 1, 2].map(|at| params(at)["params"]["angle"].as_f64()), [Some(-45.0), Some(-30.0), Some(-45.0)]);
        assert_eq!(params(3), &json!({"index": 0, "params": {"angle": 45}, "scribbleAngle": "clockwise"}));
        assert_eq!(params(4)["commands"][0]["params"]["params"]["angle"], json!(-45));
        assert_eq!(params(5), &twist);
        assert_eq!(params(6), &json!({"index": 0, "params": {"angle": 45, "blur": 3}, "scribbleAngle": "clockwise"}));
        let again: Value = serde_json::from_str(&files::write_set("Old", &actions)).unwrap();
        assert_eq!(again["actions"][0]["steps"][3], steps[3], "saved again, the edit is as it was");
        assert_eq!(again["actions"][0]["steps"][5], steps[5]);
        assert_eq!(again["actions"][0]["steps"][6], steps[6]);
        assert_eq!(read(&again.to_string()), actions, "and nothing turns twice");
    }

    /// Saved here and read again, a step holds the angle it was recorded with. The file holds a new
    /// Scribble's angle clockwise, for the versions that play it so, and a step adds what
    /// `files::step_bytes` counts.
    #[test]
    fn a_saved_action_set_reads_back_with_its_angles() {
        let steps = [apply(json!({"angle": 45})), edit(json!({"angle": 45})), ("effect.apply", json!({"effect": SCRIBBLE}))];
        let saved = files::write_set("New", &[action(&steps)]);
        let file: Value = serde_json::from_str(&saved).unwrap();
        let written = |at: usize| file["actions"][0]["steps"][at]["params"]["params"]["angle"].as_f64();
        assert_eq!([0, 1, 2].map(written), [Some(-45.0), Some(45.0), Some(-30.0)]);
        assert_eq!(file["actions"][0]["steps"][1]["params"]["scribbleAngle"], "counterclockwise");
        let back = read(&saved);
        assert_eq!(back[0].steps[..2], action(&steps).steps[..2]);
        assert_eq!(back[0].steps[2].params["params"]["angle"].as_f64(), Some(30.0), "the default angle");
        for (command, params) in &steps {
            let mut more = steps.to_vec();
            more.push((*command, params.clone()));
            let added = files::write_set("New", &[action(&more)]).len() - saved.len();
            assert_eq!(added, files::step_bytes(command, params), "{command} {params}");
        }
    }

    /// Only a saved edit without the word is one from before.
    #[test]
    fn an_edit_that_gives_the_word_as_null_keeps_it() {
        let params = json!({"index": 0, "params": {"angle": 45}, "scribbleAngle": null});
        for way in [Way::Read, Way::Save] {
            assert_eq!(*converted("effect.setParams", &params, way), params);
        }
    }

    #[test]
    fn scribble_angles_in_batch_previews_and_nested_actions_turn_both_ways() {
        let scribble = |angle| json!({"command": "effect.apply", "params": {"effect": SCRIBBLE, "params": {"angle": angle}}});
        let steps = json!([
            {"command": "command.batch", "params": {"discard": true, "commands": [{"command": "select.all"}], "preview": scribble(45)}},
            {"command": "command.batch", "params": {"commands": [
                {"command": "action.batch", "params": {"commands": [scribble(60)]}}
            ]}},
        ]);
        let file = json!({"format": "vcactions", "version": 1, "name": "Old", "actions": [{"name": "Hatch", "steps": steps}]});
        let actions = read(&file.to_string());
        let steps_in_app = &actions[0].steps;
        assert_eq!(steps_in_app[0].params["preview"]["params"]["params"]["angle"], json!(-45));
        assert_eq!(steps_in_app[1].params["commands"][0]["params"]["commands"][0]["params"]["params"]["angle"], json!(-60));
        let saved: Value = serde_json::from_str(&files::write_set("Old", &actions)).unwrap();
        assert_eq!(saved["actions"][0]["steps"], steps);
    }

    /// The preferences hold the steps as the files do, in the current file and in the older one.
    #[test]
    fn preferences_keep_the_angles_and_read_those_from_before() {
        let mut settings = AppSettings::default();
        let list = &mut settings.ui.actions;
        list.new_set("Mine").unwrap();
        list.push(Action { set: Some("Mine".into()), ..action(&[apply(json!({"angle": 45})), edit(json!({"angle": 45}))]) }).unwrap();
        let steps = |list: &ActionList| list.actions().iter().find(|a| a.name == "Hatch").unwrap().steps.clone();
        let own = steps(&settings.ui.actions);
        let saved = serde_json::to_value(&settings).unwrap();
        let on_file = steps(&model::prefs::deserialize(saved["ui"]["action_sets"].clone()).unwrap());
        assert_eq!(on_file[0].params["params"]["angle"].as_f64(), Some(-45.0), "as an earlier version reads it");
        assert_eq!(on_file[1].params["scribbleAngle"], "counterclockwise");
        let back: AppSettings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(steps(&back.ui.actions), own);
        let (older, _) = crate::settings::parse_legacy(saved["ui"].to_string().as_bytes()).unwrap();
        assert_eq!(steps(&older.ui.actions), own);
    }
}
