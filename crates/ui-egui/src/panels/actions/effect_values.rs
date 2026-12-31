//! The effect values in saved action steps that earlier versions of VectorCraft counted another way:
//! Scribble angles, which were clockwise, and Pucker & Bloat amounts, which moved an anchor half as
//! far. In the app a step holds the value that the effect takes. Earlier versions saved theirs in
//! action set files and the preferences, which don't say which version wrote them:
//!
//! - A step that applies one of the two effects is saved with the value as before, and converted when
//!   it is read. Earlier versions play it as it draws here. They have no Pucker & Bloat amount for one
//!   past 100% either way, which is saved as it is with `puckerBloatAmount: "full"` beside it.
//! - An `effect.setParams` step with an `angle` or an `amount` names no effect, so its number is saved
//!   as it is, with `scribbleAngle: "counterclockwise"` or `puckerBloatAmount: "full"` beside it. A
//!   saved step without that word is one from before: it is read with `scribbleAngle: "clockwise"` or
//!   `puckerBloatAmount: "half"`, and the command converts the value when the effect it changes is a
//!   Scribble or a Pucker & Bloat.
//!
//! Earlier versions ignore the words, so they refuse an action set file with a step that needs one
//! ([`needs_current_values`]). From the preferences they play such a step with the lines sloping the
//! other way and the anchors moving half as far.

use std::borrow::Cow;

use craft::automation::actions::{ActionList, ActionStep};
use serde_json::{Map, Value, json};
use vectorcraft_doc::pucker_bloat::{PUCKER_BLOAT, double_params, halve_params, is_past_full};
use vectorcraft_doc::scribble::{SCRIBBLE, turn_params};

/// A value that `effect.setParams` gives an effect, and the parameter of the command that says how it
/// counts.
struct EditedValue {
    /// The effect's parameter.
    key: &'static str,
    /// The command's parameter, which holds `earlier` or `now`.
    word: &'static str,
    /// The word for a value that counts as in earlier versions.
    earlier: &'static str,
    /// The word for a value that counts as it does now, which the command takes one without a word for.
    now: &'static str,
}

const SCRIBBLE_ANGLE: EditedValue = EditedValue { key: "angle", word: "scribbleAngle", earlier: "clockwise", now: "counterclockwise" };
const PUCKER_BLOAT_AMOUNT: EditedValue = EditedValue { key: "amount", word: "puckerBloatAmount", earlier: "half", now: "full" };

impl EditedValue {
    /// Whether the params of a step give the value. The command converts it only for its effect.
    fn is_in(&self, params: &Value) -> bool {
        params.get("params").and_then(Value::as_object).is_some_and(|given| given.contains_key(self.key))
    }

    /// Whether the step's `params` hold a word that is neither of the two, beside the value or without
    /// one. A null word counts as `now`.
    fn has_unknown_word(&self, params: &Value) -> bool {
        params.get(self.word).is_some_and(|given| !given.is_null() && given != self.earlier && given != self.now)
    }

    /// Writes the word that the step's `params` need on the other side of `way`. In the app a value
    /// without a word counts as it does now, and in a file as it did before.
    fn mark(&self, params: &mut Map<String, Value>, way: Way) {
        let (left_out, added) = match way {
            Way::Save => (self.earlier, self.now),
            Way::Read => (self.now, self.earlier),
        };
        // A null word is one that was given, and the command reads it as `now`.
        let word = params.get(self.word);
        if word.is_none() {
            params.insert(self.word.into(), json!(added));
        } else if word.is_some_and(|word| word == left_out) {
            params.remove(self.word);
        }
    }
}

/// Whether a step goes to a file or the preferences, or comes from there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// Converts a step to the form written to a file or the preferences.
    Save,
    /// Converts a saved step to the form the app plays.
    Read,
}

/// Whether the step gives a new effect `effect` its settings. A Scribble without an angle takes the
/// default one. The effect is named by `effect`, or by `id` as earlier steps name it.
fn applies(effect: &str, command: &str, params: &Value) -> bool {
    let name = |key: &str| params.get(key).and_then(Value::as_str);
    matches!(command, "effect.apply" | "appearance.addEffect")
        && name("effect").or_else(|| name("id")) == Some(effect)
        && params.get("params").is_none_or(|p| p.is_object() || p.is_null())
}

/// Whether earlier versions would play the step in the app with another look: it applies a Pucker &
/// Bloat with an amount past 100% either way, or it edits an angle or an amount that counts as it does
/// now. The edit names no effect, so one of any effect's angle or amount is meant. A Pucker & Bloat or
/// an edit with an unknown word, which playback refuses here, would play there, also when the edit
/// gives neither value.
pub(crate) fn needs_current_values(command: &str, params: &Value) -> bool {
    let counts_as_now = |value: &EditedValue| value.is_in(params) && params.get(value.word).is_none_or(|word| word != value.earlier);
    let edits = |value: &EditedValue| value.has_unknown_word(params) || counts_as_now(value);
    applies(PUCKER_BLOAT, command, params) && (PUCKER_BLOAT_AMOUNT.has_unknown_word(params) || params.get("params").is_some_and(is_past_full))
        || command == "effect.setParams" && [SCRIBBLE_ANGLE, PUCKER_BLOAT_AMOUNT].iter().any(edits)
}

/// Converts the amount of a step that applies a Pucker & Bloat, in its `params`, whose word is not an
/// unknown one. A saved amount past 100% has the word `full` beside it and stays as it is.
fn convert_applied_amount(params: &mut Map<String, Value>, way: Way) {
    let EditedValue { word, earlier, now, .. } = PUCKER_BLOAT_AMOUNT;
    let is_full = params.remove(word).is_some_and(|given| given != earlier);
    let Some(given) = params.get_mut("params") else { return };
    match way {
        Way::Save if is_past_full(given) => {
            params.insert(word.into(), json!(now));
        }
        Way::Save => double_params(given),
        Way::Read if is_full => {}
        Way::Read => halve_params(given),
    }
}

fn runs_steps(command: &str) -> bool {
    matches!(command, "command.batch" | "action.batch")
}

fn command_of(step: &Value) -> &str {
    step.get("command").and_then(Value::as_str).unwrap_or_default()
}

/// Whether the step, or a step it runs, may hold a value to convert.
fn has_value(command: &str, params: &Value) -> bool {
    if runs_steps(command) {
        let mut steps = params.get("commands").and_then(Value::as_array).into_iter().flatten().chain(params.get("preview"));
        return steps.any(|step| has_value(command_of(step), step.get("params").unwrap_or(&Value::Null)));
    }
    [SCRIBBLE, PUCKER_BLOAT].iter().any(|effect| applies(effect, command, params))
        || (command == "effect.setParams" && [SCRIBBLE_ANGLE, PUCKER_BLOAT_AMOUNT].iter().any(|value| value.is_in(params)))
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
    // An amount beside an unknown word stays as it is, for playback to refuse.
    let puckers = applies(PUCKER_BLOAT, command, params) && !PUCKER_BLOAT_AMOUNT.has_unknown_word(params);
    let scribbles = applies(SCRIBBLE, command, params);
    let edits = [SCRIBBLE_ANGLE, PUCKER_BLOAT_AMOUNT].map(|value| (command == "effect.setParams" && value.is_in(params)).then_some(value));
    let Some(map) = params.as_object_mut() else { return };
    if scribbles {
        turn_params(map.entry("params").or_insert_with(|| json!({})));
    }
    if puckers {
        convert_applied_amount(map, way);
    }
    for value in edits.iter().flatten() {
        value.mark(map, way);
    }
}

/// `params` of a step that runs `command`, as a file holds them ([`Way::Save`]) or as the app does.
pub(crate) fn converted<'a>(command: &str, params: &'a Value, way: Way) -> Cow<'a, Value> {
    if !has_value(command, params) {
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
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;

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

    fn pucker(amount: f64) -> (&'static str, Value) {
        ("effect.apply", json!({"effect": PUCKER_BLOAT, "params": {"amount": amount}}))
    }

    /// An action set file from before moves the anchors as far: they went half the amount, also inside
    /// a batch and with the effect named by `id`. An edit says that its amount counts half. Saved
    /// again, every step is as it was.
    #[test]
    fn an_action_set_from_before_moves_the_anchors_as_far() {
        let bloat = json!({"command": "effect.apply", "params": {"effect": PUCKER_BLOAT, "params": {"amount": 80}}});
        let steps = json!([
            bloat,
            {"command": "appearance.addEffect", "params": {"id": PUCKER_BLOAT, "params": {"amount": -200}}},
            {"command": "effect.setParams", "params": {"index": 0, "params": {"amount": 80}}},
            {"command": "command.batch", "params": {"commands": [{"command": "action.batch", "params": {"commands": [bloat]}}], "preview": bloat}},
            {"command": "effect.apply", "params": {"effect": PUCKER_BLOAT}},
        ]);
        let file = json!({"format": "vcactions", "version": 1, "name": "Old", "actions": [{"name": "Hatch", "steps": steps}]});
        let actions = read(&file.to_string());
        let params = |at: usize| &actions[0].steps[at].params;
        assert_eq!([0, 1].map(|at| &params(at)["params"]["amount"]), [&json!(40), &json!(-100)]);
        assert_eq!(params(2), &json!({"index": 0, "params": {"amount": 80}, "puckerBloatAmount": "half"}));
        assert_eq!(params(3)["commands"][0]["params"]["commands"][0]["params"]["params"]["amount"], json!(40));
        assert_eq!(params(3)["preview"]["params"]["params"]["amount"], json!(40));
        let again: Value = serde_json::from_str(&files::write_set("Old", &actions)).unwrap();
        assert_eq!((&again["version"], &again["actions"][0]["steps"]), (&json!(1), &steps));
    }

    /// Played, an apply and an edit from before give the effect half their amounts.
    #[test]
    fn an_action_set_from_before_replays_with_halved_amounts() {
        let steps = json!([
            {"command": "effect.apply", "params": {"effect": PUCKER_BLOAT, "params": {"amount": 80}}},
            {"command": "effect.setParams", "params": {"index": 0, "params": {"amount": 100}}},
        ]);
        let file = json!({"format": "vcactions", "version": 1, "name": "Old", "actions": [{"name": "Hatch", "steps": steps}]});
        let actions = read(&file.to_string());
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let square = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let id = NodeId(square["id"].as_u64().unwrap());

        let steps = &actions[0].steps;
        assert_eq!(steps.len(), 2);
        for (step, amount) in steps.iter().zip([40.0, 50.0]) {
            session.replay(&step.command, &step.params).unwrap();
            let effect = &session.doc().unwrap().doc.node(id).unwrap().appearance.effects[0];
            assert_eq!(effect.params["amount"].as_f64(), Some(amount), "{}", step.command);
        }
    }

    /// The file holds a new Pucker & Bloat's amount doubled, for the versions that move an anchor half
    /// of it. They can't move one by an amount past 100%, so a file with one, also in a batch, is
    /// version 15 and holds it as it is. Every step reads back as it was and adds what
    /// `files::step_bytes` counts.
    #[test]
    fn a_saved_action_set_reads_back_with_its_amounts() {
        for (amount, stored, version) in [(40.0, 80.0, 1), (100.0, 200.0, 1), (-100.0, -200.0, 1), (150.0, 150.0, 15), (-100.5, -100.5, 15)] {
            let (command, params) = pucker(amount);
            let batch = ("command.batch", json!({"commands": [{"command": command, "params": params}]}));
            for step in [(command, params.clone()), batch] {
                let first = action(std::slice::from_ref(&step));
                let saved = files::write_set("New", std::slice::from_ref(&first));
                let file: Value = serde_json::from_str(&saved).unwrap();
                assert_eq!(file["version"], json!(version), "{amount} in {}", step.0);
                let on_file = &file["actions"][0]["steps"][0]["params"];
                let applied = if step.0 == "command.batch" { &on_file["commands"][0]["params"] } else { on_file };
                assert_eq!(applied["params"]["amount"].as_f64(), Some(stored), "{amount} in {}", step.0);
                assert_eq!(applied.get("puckerBloatAmount"), (version == 15).then_some(&json!("full")), "{amount} in {}", step.0);
                assert_eq!(read(&saved)[0].steps, first.steps, "{amount} in {}", step.0);
                let two = files::write_set("New", &[action(&[step.clone(), step.clone()])]);
                assert_eq!(two.len() - saved.len(), files::step_bytes(step.0, &step.1), "{amount} in {}", step.0);
            }
        }
        // An edit says that its amount counts whole.
        let step = edit(json!({"amount": 40.0}));
        let saved = files::write_set("New", &[action(std::slice::from_ref(&step))]);
        let file: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(file["actions"][0]["steps"][0]["params"], json!({"index": 0, "params": {"amount": 40.0}, "puckerBloatAmount": "full"}));
        assert_eq!(read(&saved)[0].steps, action(&[step]).steps);
    }

    /// Earlier versions ignore the word beside an edit's angle or amount, so a file with an edit
    /// recorded here needs version 15 even in a batch preview or an excluded step. So does an edit with
    /// an unknown word and neither value, which playback refuses here.
    #[test]
    fn an_edit_that_counts_as_it_does_now_needs_version_15() {
        let now = [
            json!({"params": {"angle": 45}}),
            json!({"params": {"amount": 40}}),
            json!({"params": {"amount": 40}, "puckerBloatAmount": null}),
            json!({"visible": false, "puckerBloatAmount": "most"}),
            json!({"visible": false, "scribbleAngle": "left"}),
        ];
        let before = [
            json!({"params": {"angle": 45}, "scribbleAngle": "clockwise"}),
            json!({"params": {"amount": 40}, "puckerBloatAmount": "half"}),
            json!({"params": {"spacing": 3}}),
            json!({"visible": false, "puckerBloatAmount": "full"}),
            json!({"visible": false, "scribbleAngle": null}),
        ];
        for (edits, version) in [(now, 15_u32), (before, 1)] {
            for params in edits {
                let step = json!({"command": "effect.setParams", "params": params});
                let batch = json!({"commands": [step]});
                let preview = json!({"discard": true, "commands": [{"command": "select.all"}], "preview": step});
                let plain = action(&[("effect.setParams", params.clone())]);
                let mut excluded = plain.clone();
                excluded.disabled.insert(0);
                for (case, action, expected) in [
                    ("plain", plain, version),
                    ("batch", action(&[("command.batch", batch)]), version),
                    ("preview", action(&[("command.batch", preview)]), version),
                    ("excluded", excluded, version.max(2)),
                ] {
                    let file: Value = serde_json::from_str(&files::write_set("New", &[action])).unwrap();
                    assert_eq!(file["version"], json!(expected), "{params} in {case}");
                }
            }
        }
    }

    /// A saved amount beside `half` is halved as one without a word is, and one beside `full` or null
    /// is not. Any other word stays beside its amount, for playback to refuse, in a file that earlier
    /// versions refuse too.
    #[test]
    fn the_word_beside_an_applied_amount_says_how_it_is_read() {
        let step = |amount: i64, word: Value| json!({"effect": PUCKER_BLOAT, "params": {"amount": amount}, "puckerBloatAmount": word});
        let applied = |amount: i64| json!({"effect": PUCKER_BLOAT, "params": {"amount": amount}});
        for (word, amount) in [(json!("half"), 40), (json!("full"), 80), (json!(null), 80)] {
            assert_eq!(*converted("effect.apply", &step(80, word.clone()), Way::Read), applied(amount), "{word}");
        }
        let unknown = step(40, json!("ful"));
        for way in [Way::Read, Way::Save] {
            assert_eq!(*converted("effect.apply", &unknown, way), unknown);
        }
        let file: Value = serde_json::from_str(&files::write_set("New", &[action(&[("effect.apply", unknown)])])).unwrap();
        assert_eq!(file["version"], json!(15));
    }

    /// The preferences hold the amounts as the files do.
    #[test]
    fn preferences_keep_the_amounts_and_read_those_from_before() {
        let mut settings = AppSettings::default();
        let list = &mut settings.ui.actions;
        list.new_set("Mine").unwrap();
        let recorded = [pucker(40.0), pucker(150.0), edit(json!({"amount": 40.0}))];
        list.push(Action { set: Some("Mine".into()), ..action(&recorded) }).unwrap();
        let steps = |list: &ActionList| list.actions().iter().find(|a| a.name == "Hatch").unwrap().steps.clone();
        let own = steps(&settings.ui.actions);
        let saved = serde_json::to_value(&settings).unwrap();
        let on_file = steps(&model::prefs::deserialize(saved["ui"]["action_sets"].clone()).unwrap());
        assert_eq!([0, 1].map(|at| on_file[at].params["params"]["amount"].as_f64()), [Some(80.0), Some(150.0)]);
        assert_eq!([1, 2].map(|at| &on_file[at].params["puckerBloatAmount"]), [&json!("full"); 2]);
        let back: AppSettings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(steps(&back.ui.actions), own);
        let (older, _) = crate::settings::parse_legacy(saved["ui"].to_string().as_bytes()).unwrap();
        assert_eq!(steps(&older.ui.actions), own);
    }
}
