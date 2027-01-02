use craft::automation::actions::ActionColor;
use craft::automation::ui::actions::LibraryPrompt;
use craft::ui::dialog::{PromptChoice, StackDialog};
use serde_json::{Value, json};

use super::edits::{self, ActionsQuestion};
use super::tests_support::*;
use super::*;
use crate::dialogs::action_batch::BatchDialog;
use crate::dialogs::action_insert_menu_item::InsertMenuItemDialog;
use crate::dialogs::action_new::NewActionDialog;
use crate::dialogs::action_set_options::SetOptionsDialog;
use crate::dialogs::action_stop::RecordStopDialog;

include!("../../tests/support/panels/actions/tests_edits.rs");

/// The function key of an action as `(key, cmd, shift)`; none for no key.
fn key_of(app: &VectorcraftApp, set: usize, action: usize) -> Option<(u8, bool, bool)> {
    model::function_key(at(app, set, action)).map(|k| (k.key, k.cmd, k.shift))
}

/// The built-in set as a new app has it.
fn built_in() -> Value {
    saved_sets(&new_app())
}

/// Field `field` of the open `D`, as `ui.inspect` reports it.
fn dialog_field<D: StackDialog>(app: &VectorcraftApp, field: &str) -> Value {
    let fields = app.dialogs().and_then(|d| d.with(|h| h.get::<D>().and_then(StackDialog::json_fields)));
    fields.expect("the dialog is open")[field].clone()
}

/// The index field `field` of the open `D`.
fn dialog_index<D: StackDialog>(app: &VectorcraftApp, field: &str) -> Option<usize> {
    dialog_field::<D>(app, field).as_u64().and_then(|i| usize::try_from(i).ok())
}

/// The name of the set the open `D` holds.
fn dialog_set<D: StackDialog>(app: &VectorcraftApp) -> Option<String> {
    set_names(app).get(dialog_index::<D>(app, "set")?).cloned()
}

/// The name of the action the open `D` holds.
fn dialog_action<D: StackDialog>(app: &VectorcraftApp) -> Option<String> {
    let flat = model::flat(&app.ui.actions, dialog_index::<D>(app, "set")?, dialog_index::<D>(app, "action")?)?;
    app.ui.actions.action(flat).map(|a| a.name.clone())
}

/// What the open Actions question asks, when it is Reset's or Clear's.
fn library_question(app: &VectorcraftApp) -> Option<LibraryPrompt> {
    app.dialogs()?.with(|h| h.get::<ActionsQuestion>().and_then(|q| q.0.tag_as::<LibraryPrompt>().cloned()))
}

/// Answers the open Actions question as its buttons do, and takes the answer as the frame's pump does.
fn answer(app: &mut VectorcraftApp, choice: PromptChoice) {
    if choice == PromptChoice::Cancel {
        cancel_dialog::<ActionsQuestion>(app);
    } else {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|h| {
                if let Some(q) = h.get_mut::<ActionsQuestion>() {
                    q.0.set_choice(choice);
                }
            });
        }
        confirm_dialog::<ActionsQuestion>(app).expect("the question takes the answer");
    }
    edits::take_answers(app);
}

/// The panel menu's Delete.
fn menu_delete(app: &mut VectorcraftApp) {
    let ran = menu::run(app, &CommandRef::from(ActionsPanelCommands::Delete).id, &Value::Null);
    ran.expect("Delete is a row of the panel menu").expect("the menu runs it");
}

/// `ui.actionSet.delete` moves the panel's selected action down with its set, and clears it
/// when its set is deleted.
#[test]
fn deleting_sets_moves_or_clears_the_selected_action() {
    let mut app = app_with_sets();
    let named = |app: &VectorcraftApp| match app.ui.actions_panel.selected {
        Some(ActionSelection::Action(i)) => app.ui.actions.action(i).map(|a| a.name.clone()),
        _ => None,
    };
    let nudge = app.ui.actions.actions().iter().position(|a| a.name == "Nudge Again").unwrap();
    app.ui.actions_panel.selected = Some(ActionSelection::Action(nudge));
    app.run(DELETE_SETS, json!({"names": ["Default Actions"]})).unwrap();
    assert_eq!(named(&app).as_deref(), Some("Nudge Again"), "Nudge Again is still selected, at its new index");
    push_set(&mut app, "Last", vec![action("Spin", &[])]);
    let spin = app.ui.actions.actions().iter().position(|a| a.name == "Spin").unwrap();
    app.ui.actions_panel.selected = Some(ActionSelection::Action(spin));
    app.run(DELETE_SETS, json!({"names": ["Last"]})).unwrap();
    assert_eq!(app.ui.actions_panel.selected, None, "the deleted set's action is no longer selected");
    edits::new_set(&mut app, "Set 1").unwrap();
    assert_eq!(named(&app), None, "a new set starts with no action selected");
}

/// `ui.actionSet.delete` deletes the sets at the indexes `sets`, whichever set is current. An index past the last set and
/// a value that is not a list of indexes are errors that delete nothing.
#[test]
fn delete_takes_the_indexes_of_sets() {
    let mut app = app_with_sets();
    select_set(&mut app, "Other");
    for (sets, why) in
        [(json!([1, 3]), "no such action set"), (json!([-1]), "no such action set"), (json!(1), "`sets` must be a list of set indexes")]
    {
        assert_eq!(app.run(DELETE_SETS, json!({ "sets": sets })).unwrap_err(), why, "{sets}");
    }
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "a refused delete keeps every set");
    assert_eq!(app.run(DELETE_SETS, json!({"sets": [0, 1]})).unwrap(), json!({"deleted": 2}));
    assert_eq!(set_names(&app), ["Other"]);
}

/// Delete Selection with a set selected asks first: Cancel keeps every set, Proceed deletes the
/// selected set with its actions and keeps the others.
#[test]
fn delete_selection_asks_and_then_deletes_the_selected_set() {
    let mut app = app_with_sets();
    select_set(&mut app, "Mine");
    menu_delete(&mut app);
    assert!(is_open::<ActionsQuestion>(&app), "Delete Selection asks before deleting a set");
    assert_eq!(asked(&app), Some(vec!["Mine".to_string()]));
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "nothing is deleted before the answer");
    answer(&mut app, PromptChoice::Cancel);
    assert!(!is_open::<ActionsQuestion>(&app));
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "Cancel deletes nothing");
    menu_delete(&mut app);
    answer(&mut app, PromptChoice::Proceed);
    assert_eq!(set_names(&app), ["Default Actions", "Other"], "Proceed deletes the selected set and its actions");
    assert_eq!(current_set(&app), None, "no set is current after the current one is deleted");
    menu_delete(&mut app);
    assert!(!is_open::<ActionsQuestion>(&app), "nothing selected: nothing to ask about");
}

/// After New Set makes another set current, the panel menu's Delete asks about that set and
/// leaves the action selected before it.
#[test]
fn delete_after_new_set_targets_the_new_set() {
    let mut app = app_with_sets();
    let nudge = app.ui.actions.actions().iter().position(|a| a.name == "Nudge").unwrap();
    app.ui.actions_panel.selected = Some(ActionSelection::Action(nudge));
    edits::new_set(&mut app, "Set 1").unwrap();
    menu_delete(&mut app);
    assert_eq!(asked(&app), Some(vec!["Set 1".to_string()]), "the new set, not the action");
    assert_eq!(action_names(&app, 1).len(), 2);
}

/// The question holds the names of the sets it asks about: when another set is deleted while it
/// is open, Proceed deletes the asked set; when the asked set is gone, it deletes nothing.
#[test]
fn ok_deletes_the_asked_set_after_an_earlier_set_is_deleted_under_the_question() {
    let mut app = app_with_sets();
    push_set(&mut app, "Third", vec![]);
    select_set(&mut app, "Other");
    menu_delete(&mut app);
    assert_eq!(asked(&app), Some(vec!["Other".to_string()]));
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    assert_eq!(set_names(&app), ["Default Actions", "Other", "Third"]);
    answer(&mut app, PromptChoice::Proceed);
    assert_eq!(set_names(&app), ["Default Actions", "Third"], "Proceed deletes Other, the asked set");
    select_set(&mut app, "Third");
    menu_delete(&mut app);
    app.run(DELETE_SETS, json!({"names": ["Third"]})).unwrap();
    answer(&mut app, PromptChoice::Proceed);
    assert_eq!(set_names(&app), ["Default Actions"], "the asked set is gone: Proceed deletes nothing else");
}

/// `ui.actionSet.duplicate` puts the copy of an action or a set right after its source, refuses
/// indexes past the last set or action, and keeps a recording and an open Batch dialog on their
/// own set and action.
#[test]
fn the_duplicate_command_copies_by_index_and_keeps_recordings_and_dialogs_in_place() {
    let mut app = app_with_sets();
    assert_eq!(app.run(DUPLICATE, json!({})).unwrap_err(), "no action set is current");
    assert_eq!(app.run(DUPLICATE, json!({"set": 3})).unwrap_err(), "no such action set");
    assert_eq!(app.run(DUPLICATE, json!({"set": 1, "action": 2})).unwrap_err(), "no such action");
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "a refused index copies nothing");
    crate::dialogs::action_batch::open(&mut app, 1, 1).unwrap();
    assert_eq!(dialog_action::<BatchDialog>(&app).as_deref(), Some("Nudge Again"));
    assert_eq!(app.run(DUPLICATE, json!({"set": 1, "action": 0})).unwrap(), json!({"set": 1, "action": 1}));
    let names = action_names(&app, 1);
    assert_eq!((names.len(), names[0].as_str(), names[2].as_str()), (3, "Nudge", "Nudge Again"), "the copy follows its source");
    assert!(is_open::<BatchDialog>(&app), "the Batch dialog stays open");
    assert_eq!(dialog_action::<BatchDialog>(&app).as_deref(), Some("Nudge Again"), "on the same action");
    cancel_dialog::<BatchDialog>(&mut app);
    new_doc(&mut app);
    select_set(&mut app, "Other");
    app.run(START_RECORDING, json!({})).unwrap();
    crate::dialogs::action_set_options::open(&mut app, 2);
    assert_eq!(app.run(DUPLICATE, json!({"set": 0})).unwrap(), json!({"set": 1}));
    let names = set_names(&app);
    assert_eq!((names.len(), names[0] != names[1], &names[2..]), (4, true, &["Mine".to_string(), "Other".to_string()][..]));
    assert_eq!(recording_set(&app).as_deref(), Some("Other"), "still recording into Other");
    assert_eq!(dialog_set::<SetOptionsDialog>(&app).as_deref(), Some("Other"), "Set Options still on Other");
}

/// `ui.actionSet.reset` replaces every set, edited ones included, with the built-in set, makes it
/// current, closes a dialog on a replaced set, and records no undo step.
#[test]
fn reset_replaces_every_set_with_the_built_in_set_and_clears_what_named_the_old_ones() {
    let mut app = app_with_sets();
    new_doc(&mut app);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let undo = undo_steps(&app);
    app.ui.actions.rename_set("Default Actions", "Renamed").unwrap();
    select_set(&mut app, "Other");
    crate::dialogs::action_batch::open(&mut app, 1, 1).unwrap();

    assert_eq!(app.run(RESET, json!({})).unwrap(), json!({"changed": true, "mode": "replace", "set": 0}));
    assert_eq!(saved_sets(&app), built_in(), "only the built-in set, as it comes");
    assert_eq!(current_set(&app).as_deref(), Some("Default Actions"), "it is current");
    assert!(!is_open::<BatchDialog>(&app), "the Batch dialog of a replaced set closes");
    assert_eq!(undo_steps(&app), undo, "no undo step");

    app.ui.actions.clear_all();
    assert_eq!(app.run(RESET, Value::Null).unwrap(), json!({"changed": true, "mode": "replace", "set": 0}), "from no sets");
    assert_eq!(saved_sets(&app), built_in());
    assert_eq!(current_set(&app).as_deref(), Some("Default Actions"));
}

/// `ui.actionSet.reset` refuses params that are not an object, another key or mode, and a reset
/// while an action records or plays, waiting at a stop included, and then changes nothing.
#[test]
fn reset_refuses_bad_params_and_a_running_action_and_changes_nothing() {
    let mut app = app_with_sets();
    let before = saved_sets(&app);
    for (p, error) in [
        (json!(1), "the params must be an object, not a number"),
        (json!("append"), "the params must be an object, not a string"),
        (json!([]), "the params must be an object, not an array"),
        (json!({"mode": null}), "mode must be replace or append"),
        (json!({"mode": 1}), "mode must be replace or append"),
        (json!({"mode": "clear"}), "mode must be replace or append"),
        (json!({"mode": "append", "set": 0}), "unknown parameter `set`; the command takes: mode"),
    ] {
        assert_eq!(app.run_as_request(RESET, p.clone()).unwrap_err(), error, "{p}");
        assert_eq!(saved_sets(&app), before, "{p} changes nothing");
        assert_eq!(current_set(&app), None);
    }

    new_doc(&mut app);
    app.run(START_RECORDING, json!({})).unwrap();
    for mode in ["replace", "append"] {
        assert_eq!(app.run(RESET, json!({ "mode": mode })).unwrap_err(), "an action is already recording");
    }
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "a recording keeps its sets");
    app.run(STOP_RECORDING, json!({})).unwrap();

    let (mut app, _) = app_with_a_stop(true);
    let before = saved_sets(&app);
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    for mode in ["replace", "append"] {
        assert_eq!(app.run(RESET, json!({ "mode": mode })).unwrap_err(), "an action is already playing");
    }
    assert_eq!(saved_sets(&app), before, "the playing set stays");
}

/// `ui.actionSet.clear` deletes every set, leaves no set current, closes a dialog on a deleted
/// set and records no undo step. A clear with no sets changes nothing, the empty list stays empty
/// after a save and a restart, a dialog that names no set stays open, and Reset Actions adds the
/// built-in set again. Thousands of sets go in one clear.
#[test]
fn clear_deletes_every_set_and_clears_what_named_them() {
    let mut app = app_with_sets();
    new_doc(&mut app);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let undo = undo_steps(&app);
    app.ui.actions.rename_set("Default Actions", "Renamed").unwrap();
    push_set(&mut app, "Loaded", vec![]);
    assert_eq!(set_names(&app).len(), 4);
    select_set(&mut app, "Other");
    let nudge = app.ui.actions.actions().iter().position(|a| a.name == "Nudge Again").unwrap();
    app.ui.actions_panel.selected = Some(ActionSelection::Action(nudge));
    crate::dialogs::action_batch::open(&mut app, 1, 1).unwrap();

    assert_eq!(app.run(CLEAR, json!({})).unwrap(), json!({"cleared": 4}));
    assert!(app.ui.actions.actions().is_empty() && app.ui.actions.sets().is_empty());
    assert_eq!((current_set(&app), &app.ui.actions_panel.selected), (None, &None), "no set is current and no action selected");
    assert!(!is_open::<BatchDialog>(&app), "the Batch dialog of a deleted set closes");
    assert_eq!(undo_steps(&app), undo, "no undo step");

    assert_eq!(app.run(CLEAR, Value::Null).unwrap(), json!({"cleared": 0}), "nothing left to clear");
    assert_eq!(app.run(CLEAR, json!({"names": []})).unwrap(), json!({"cleared": 0}));
    let mut restarted = new_app();
    restarted.ui = serde_json::from_value::<crate::state::UiState>(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert!(set_names(&restarted).is_empty(), "no sets after a restart either");
    assert_eq!(current_set(&restarted), None);

    push_set(&mut app, "Mine", vec![]);
    crate::dialogs::action_set_options::open_new(&mut app);
    assert_eq!(app.run(CLEAR, json!({})).unwrap(), json!({"cleared": 1}));
    assert!(is_open::<SetOptionsDialog>(&app), "a New Set dialog names no set and stays open");
    cancel_dialog::<SetOptionsDialog>(&mut app);
    assert_eq!(app.run(RESET, json!({"mode": "append"})).unwrap()["set"], 0);
    assert_eq!(saved_sets(&app), built_in(), "Reset Actions adds the built-in set again");

    for i in 0..5000 {
        app.ui.actions.new_set(&format!("Set {i}")).unwrap();
    }
    assert_eq!(app.run(CLEAR, json!({})).unwrap(), json!({"cleared": 5001}));
    assert!(app.ui.actions.sets().is_empty());
}

/// `ui.actionSet.clear` refuses params that are not an object, another key, `names` that are not a
/// list of names (`null` included), `names` that are not exactly the panel's sets in order (a
/// set added after the question opened or a gone name included), and a clear while an action
/// records or plays, waiting at a stop included, and then deletes no set and keeps the current set.
#[test]
fn clear_refuses_bad_params_changed_sets_and_a_running_action() {
    let mut app = app_with_sets();
    select_set(&mut app, "Mine");
    let names = set_names(&app);
    let before = saved_sets(&app);
    let changed = "the action sets changed; nothing was deleted";
    let not_names = "the action set names are not a list";
    for (p, error) in [
        (json!(1), "the params must be an object, not a number"),
        (json!("all"), "the params must be an object, not a string"),
        (json!([]), "the params must be an object, not an array"),
        (json!({"sets": [0]}), "unknown parameter `sets`; the command takes: names"),
        (json!({"names": 5}), not_names),
        (json!({"names": null}), not_names),
        (json!({"names": [names[0], 7]}), not_names),
        (json!({"names": [-1]}), not_names),
        (json!({"names": []}), changed),
        (json!({"names": [names[0], names[1]]}), changed),
        (json!({"names": [names[2], names[1], names[0]]}), changed),
        (json!({"names": [names[0], names[1], names[2], names[2]]}), changed),
        (json!({"names": [names[0], names[1], "Gone"]}), changed),
    ] {
        assert_eq!(app.run_as_request(CLEAR, p.clone()).unwrap_err(), error, "{p}");
        assert_eq!(saved_sets(&app), before, "{p} changes nothing");
        assert_eq!(current_set(&app).as_deref(), Some("Mine"));
    }
    // The handlers refuse another key too, also in a release build, where a call of the app's own is not checked before.
    for handler in [edits::clear, edits::reset] {
        let error = handler(&mut app, &json!({"sets": [0]})).unwrap_err();
        assert!(error.starts_with("unknown parameter `sets`"), "{error}");
        assert_eq!(saved_sets(&app), before);
    }
    let asked = json!({ "names": names });
    push_set(&mut app, "Later", vec![]);
    assert_eq!(app.run(CLEAR, asked.clone()).unwrap_err(), changed);
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other", "Later"], "a set added after the question keeps every set");
    app.ui.actions.delete_set("Later").unwrap();
    assert_eq!(app.run(CLEAR, asked).unwrap(), json!({"cleared": 3}), "the sets the question named");

    let mut app = app_with_sets();
    new_doc(&mut app);
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run(CLEAR, json!({})).unwrap_err(), "an action is already recording");
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "a recording keeps its set");
    app.run(STOP_RECORDING, json!({})).unwrap();

    let (mut app, _) = app_with_a_stop(true);
    let before = saved_sets(&app);
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    assert_eq!(app.run(CLEAR, json!({})).unwrap_err(), "an action is already playing");
    assert_eq!(saved_sets(&app), before, "the playing set stays");
}

/// Reset and Clear ask before they change the sets: Cancel and Escape change nothing, Append
/// adds the built-in set, OK replaces; Clear changes nothing until Proceed.
#[test]
fn reset_and_clear_ask_before_they_change_the_sets() {
    let mut app = new_app();
    push_set(&mut app, "Mine", vec![]);
    select_set(&mut app, "Mine");
    let cases: [(PromptChoice, bool, Vec<&str>, Option<&str>); 4] = [
        (PromptChoice::Cancel, false, vec!["Default Actions", "Mine"], Some("Mine")),
        (PromptChoice::Cancel, true, vec!["Default Actions", "Mine"], Some("Mine")),
        (PromptChoice::Alternate, false, vec!["Default Actions", "Mine", "Default Actions 2"], Some("Mine")),
        (PromptChoice::Proceed, false, vec!["Default Actions"], Some("Default Actions")),
    ];
    for (choice, escape, want, current) in cases {
        let sets_before = set_names(&app);
        edits::ask_reset(&mut app);
        assert_eq!(library_question(&app), Some(LibraryPrompt::Reset), "Reset asks first: {choice:?}");
        assert_eq!(set_names(&app), sets_before, "nothing changes before the answer");
        if escape {
            cancel_dialog::<ActionsQuestion>(&mut app);
            edits::take_answers(&mut app);
        } else {
            answer(&mut app, choice);
        }
        assert!(!is_open::<ActionsQuestion>(&app), "{choice:?} closes the question");
        assert_eq!(set_names(&app), want, "{choice:?} escape={escape}");
        assert_eq!(current_set(&app).as_deref(), current, "{choice:?} escape={escape}");
    }
    assert_eq!(saved_sets(&app), built_in(), "OK leaves the built-in set as it comes");

    push_set(&mut app, "Mine", vec![]);
    edits::ask_clear(&mut app);
    assert_eq!(library_question(&app), Some(LibraryPrompt::ClearAll), "Clear asks first");
    assert_eq!(set_names(&app), ["Default Actions", "Mine"], "nothing changes before the answer");
    answer(&mut app, PromptChoice::Cancel);
    assert_eq!(set_names(&app), ["Default Actions", "Mine"], "Cancel clears nothing");
    edits::ask_clear(&mut app);
    answer(&mut app, PromptChoice::Proceed);
    assert!(set_names(&app).is_empty(), "Proceed clears every set");
}

/// New Action asks for a name and set, and OK adds the action there and records into it.
#[test]
fn new_action_asks_for_a_name_and_set_and_records_into_the_new_action() {
    let mut app = app_with_sets();
    new_doc(&mut app);
    select_set(&mut app, "Mine");
    crate::dialogs::action_new::open(&mut app).unwrap();
    assert!(is_open::<NewActionDialog>(&app));
    let fields = (
        dialog_set::<NewActionDialog>(&app),
        dialog_field::<NewActionDialog>(&app, "name"),
        dialog_field::<NewActionDialog>(&app, "key"),
        dialog_field::<NewActionDialog>(&app, "color"),
    );
    assert_eq!(fields, (Some("Mine".to_string()), json!("Action 3"), json!(0), json!("")), "the current set, a free name, no key or color");
    cancel_dialog::<NewActionDialog>(&mut app);
    assert_eq!(counts(&app), [7, 2, 0], "Cancel adds nothing");
    assert_eq!(recording_set(&app), None, "and records nothing");
    crate::dialogs::action_new::open(&mut app).unwrap();
    set_dialog::<NewActionDialog>(&mut app, "set", json!(2));
    set_dialog::<NewActionDialog>(&mut app, "name", json!("  Box  "));
    confirm_dialog::<NewActionDialog>(&mut app).unwrap();
    assert!(!is_open::<NewActionDialog>(&app));
    assert_eq!(action_names(&app, 2), ["Box"], "added to the set chosen, with the name trimmed");
    assert_eq!(current_set(&app).as_deref(), Some("Other"), "its set is current");
    assert_eq!(recording_set(&app).as_deref(), Some("Other"), "Record starts recording into it");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let commands: Vec<String> = steps(&app, 2, 0).into_iter().map(|(c, _)| c).collect();
    assert_eq!(commands, ["shape.rectangle"], "the recorded steps, in the new action");
    assert_eq!(counts(&app), [7, 2, 1], "Stop adds no other action");
    app.run(NEW_ACTION, json!({"set": 2, "name": "Empty"})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(action_names(&app, 2), ["Box", "Empty"]);
    assert!(steps(&app, 2, 1).is_empty(), "nothing recorded: an empty action");
}

/// `ui.action.new` refuses an index past the last set, an empty name, a key or color that is
/// not one, and a second recording, and then adds nothing. New Action does not open without a
/// set or while recording, and closes when its set is deleted. On Windows F1, Ctrl+F4 and
/// Ctrl+F6 are refused.
#[test]
fn new_action_refuses_bad_params_and_adds_nothing() {
    let mut app = app_with_sets();
    for (p, want) in [
        (json!({"set": 3, "name": "A"}), "no such action set"),
        (json!({"name": "A"}), "no such action set"),
        (json!({"set": 1, "name": "  "}), "name is empty"),
        (json!({"set": 1}), "name is empty"),
        (json!({"set": 1, "name": "A", "key": 16}), "no such function key"),
        (json!({"set": 1, "name": "A", "key": "F5"}), "no such function key"),
        (json!({"set": 1, "name": "A", "key": 5, "cmd": "yes"}), "`cmd` must be true or false"),
        (json!({"set": 1, "name": "A", "shift": 1}), "`shift` must be true or false"),
        (json!({"set": 1, "name": "A", "color": "pink"}), "no such color"),
    ] {
        assert_eq!(app.run(NEW_ACTION, p.clone()).unwrap_err(), want, "{p}");
    }
    if crate::keymap::platform() == craft::keymap::Platform::Windows {
        for (key, cmd) in [(1, false), (1, true), (4, true), (6, true)] {
            let want = format!("{} cannot be used on Windows", FunctionKey { key, cmd, shift: false }.text());
            assert_eq!(app.run(NEW_ACTION, json!({"set": 1, "name": "A", "key": key, "cmd": cmd})).unwrap_err(), want);
        }
    }
    assert_eq!(counts(&app), [7, 2, 0], "nothing added");
    assert_eq!(recording_set(&app), None, "nothing recording");
    // The dialog follows its set down, and closes with it.
    crate::dialogs::action_new::open(&mut app).unwrap();
    set_dialog::<NewActionDialog>(&mut app, "set", json!(2));
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    assert_eq!(dialog_set::<NewActionDialog>(&app).as_deref(), Some("Other"), "New Action follows Other");
    app.run(DELETE_SETS, json!({"names": ["Other"]})).unwrap();
    assert!(!is_open::<NewActionDialog>(&app), "New Action closes with its set");
    crate::dialogs::action_new::open(&mut app).unwrap();
    set_dialog::<NewActionDialog>(&mut app, "set", json!(9));
    assert!(confirm_dialog::<NewActionDialog>(&mut app).is_err());
    assert!(is_open::<NewActionDialog>(&app), "a set that is gone: the dialog stays open");
    cancel_dialog::<NewActionDialog>(&mut app);
    new_doc(&mut app);
    app.run(NEW_ACTION, json!({"set": 0, "name": "A"})).unwrap();
    assert_eq!(app.run(NEW_ACTION, json!({"set": 0, "name": "B"})).unwrap_err(), "an action is already recording");
    assert_eq!(crate::dialogs::action_new::open(&mut app).unwrap_err(), "an action is already recording");
    assert!(!crate::dialogs::action_new::can_open(&app));
    assert_eq!(counts(&app), [8], "one action added");
    app.run(STOP_RECORDING, json!({})).unwrap();
    app.ui.actions.clear_all();
    assert_eq!(crate::dialogs::action_new::open(&mut app).unwrap_err(), "no such action set");
    assert!(!is_open::<NewActionDialog>(&app));
}

/// Action Options shows the action's function key and color; OK sets them and keeps the name's
/// steps, Cancel keeps them as they were. A rename keeps them, and a copy has no key.
#[test]
fn action_options_sets_the_function_key_and_color_and_keeps_the_steps() {
    use crate::dialogs::action_set_options::open_action;
    let mut app = app_with_sets();
    open_action(&mut app, 1, 1);
    let fill = |app: &mut VectorcraftApp| {
        assert_eq!(
            (
                dialog_field::<SetOptionsDialog>(app, "key"),
                dialog_field::<SetOptionsDialog>(app, "shift"),
                dialog_field::<SetOptionsDialog>(app, "color")
            ),
            (json!(0), json!(false), json!(""))
        );
        set_dialog::<SetOptionsDialog>(app, "key", json!(15));
        set_dialog::<SetOptionsDialog>(app, "shift", json!(true));
        set_dialog::<SetOptionsDialog>(app, "color", json!("green"));
    };
    fill(&mut app);
    cancel_dialog::<SetOptionsDialog>(&mut app);
    assert_eq!((key_of(&app, 1, 1), at(&app, 1, 1).color), (None, ActionColor::default()), "Cancel keeps them");
    open_action(&mut app, 1, 1);
    fill(&mut app);
    confirm_dialog::<SetOptionsDialog>(&mut app).unwrap();
    let green = ActionColor::from_name("green");
    assert_eq!((at(&app, 1, 1).name.as_str(), key_of(&app, 1, 1), at(&app, 1, 1).color), ("Nudge Again", Some((15, false, true)), green));
    assert_eq!(steps(&app, 1, 1), [("object.move".to_string(), json!({"dx": 1, "dy": 0}))], "the steps stay");
    open_action(&mut app, 1, 1);
    let shown = (
        dialog_field::<SetOptionsDialog>(&app, "key"),
        dialog_field::<SetOptionsDialog>(&app, "shift"),
        dialog_field::<SetOptionsDialog>(&app, "color"),
    );
    assert_eq!(shown, (json!(15), json!(true), json!("green")), "shown when it opens again");
    cancel_dialog::<SetOptionsDialog>(&mut app);
    app.run(RENAME_ACTION, json!({"set": 1, "action": 1, "name": "Push"})).unwrap();
    assert_eq!((key_of(&app, 1, 1), at(&app, 1, 1).color), (Some((15, false, true)), green), "a rename keeps them");
    app.run(DUPLICATE, json!({"set": 1, "action": 1})).unwrap();
    assert_eq!((key_of(&app, 1, 2), at(&app, 1, 2).color), (None, green), "the copy has no key");
    assert_eq!(key_of(&app, 1, 1), Some((15, false, true)), "the original keeps it");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 1, "key": 0, "color": null})).unwrap();
    assert_eq!(
        (at(&app, 1, 1).name.as_str(), key_of(&app, 1, 1), at(&app, 1, 1).color),
        ("Push", None, ActionColor::default()),
        "cleared; the name stays"
    );
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 1, "key": 15, "cmd": true, "shift": true})).unwrap();
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 1, "key": 14})).unwrap();
    assert_eq!(key_of(&app, 1, 1), Some((14, true, true)), "a new key keeps the modifiers left out");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 1, "shift": false})).unwrap();
    assert_eq!(key_of(&app, 1, 1), Some((14, true, false)), "shift alone changes Shift");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 2, "shift": true})).unwrap();
    assert_eq!(key_of(&app, 1, 2), None, "a modifier alone gives no key");
    for (p, want) in [
        (json!({"set": 1, "action": 9}), "no such action"),
        (json!({"set": 1, "action": 1, "name": " "}), "name is empty"),
        (json!({"set": 1, "action": 1, "color": "pink"}), "no such color"),
        (json!({"set": 1, "action": 1, "key": 99}), "no such function key"),
        (json!({"set": 1, "action": 1, "cmd": "no"}), "`cmd` must be true or false"),
        (json!({"set": 1, "action": 1, "key": 14, "shift": 1}), "`shift` must be true or false"),
    ] {
        assert_eq!(app.run(ACTION_OPTIONS, p.clone()).unwrap_err(), want, "{p}");
    }
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 1, "cmd": null, "shift": null})).unwrap();
    assert_eq!(key_of(&app, 1, 1), Some((14, true, false)), "a refused change and nulls keep the key");
}

/// Both Collect for Export choices insert engine steps without collecting until playback;
/// ordinary menu clicks still reveal the collected assets in Asset Export.
#[test]
fn collect_for_export_menu_items_insert_engine_steps() {
    for multiple in [false, true] {
        let (mut app, _, ids) = app_with_two_rectangles();
        clear_steps(&mut app, 0, 0);
        app.run("select.set", json!({"ids": ids})).unwrap();
        let items: Vec<_> = crate::menus::insertable_items(false, &crate::menus::Listed::of(&app))
            .into_iter()
            .filter(|item| item.path == ["Object", "Collect for Export"])
            .collect();
        assert_eq!(items.len(), 2, "both choices remain insertable");
        let params = json!({"multiple": multiple});
        let item = items.iter().find(|item| item.params == params).unwrap();
        assert_eq!(item.command, "assets.add");
        let before = app.session.active().unwrap().doc.clone();
        let undo = undo_steps(&app);
        app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": item.command, "params": item.params})).unwrap();
        assert_eq!(steps(&app, 0, 0), [("assets.add".to_string(), params.clone())]);
        assert!(std::sync::Arc::ptr_eq(&before, &app.session.active().unwrap().doc), "insertion runs nothing");
        assert_eq!(undo_steps(&app), undo);
        for command in ["assets.add", "ui.collectForExport"] {
            assert!(app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": command, "params": {"multiple": "yes"}})).is_err());
        }
        assert_eq!(steps(&app, 0, 0).len(), 1, "refused insertions leave the action unchanged");
        app.run("select.none", json!({})).unwrap();
        assert_names_step(&play(&mut app, 0, 0).unwrap_err(), 1, "assets.add");
        assert!(app.session.active().unwrap().doc.assets.is_empty());
        assert_eq!(undo_steps(&app), undo, "failed playback changes nothing");
        app.run("select.set", json!({"ids": ids})).unwrap();
        play(&mut app, 0, 0).unwrap();
        assert_eq!(app.session.active().unwrap().doc.assets.len(), if multiple { ids.len() } else { 1 });
        assert_eq!(undo_steps(&app), undo + 1);

        let click = crate::menus::menu_entries(&app)
            .into_iter()
            .find(|entry| entry.path == ["Object", "Collect for Export"] && entry.params == params)
            .unwrap();
        assert_eq!(click.command.as_deref(), Some("ui.collectForExport"));
        crate::menus::invoke(&mut app, click.command.as_deref().unwrap(), click.params);
        assert!(crate::panel_docking::visible(&app, crate::panels::asset_export::ID));
        assert_eq!(crate::panels::asset_export::selected(&app).len(), if multiple { ids.len() } else { 1 });
        assert_eq!(undo_steps(&app), undo + 1, "collecting the same art adds no undo step");
    }
}

/// An open Record Stop dialog follows its step up when a step above it is deleted, and closes
/// when its own step is deleted.
#[test]
fn delete_step_keeps_an_open_record_stop_on_its_place() {
    let (mut app, _) = app_with_three_moves();
    crate::dialogs::action_stop::open_record(&mut app, Some((0, 0)), Some(2));
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    assert_eq!(dialog_field::<RecordStopDialog>(&app, "step"), json!(1), "a deleted step above moves it up");
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 1})).unwrap();
    assert!(!is_open::<RecordStopDialog>(&app), "deleting its step closes it");
}

#[test]
fn move_step_within_action_updates_order_exclusions_and_selection() {
    let (mut app, _) = app_with_three_moves();
    let at = global(&app, 0, 0);
    app.ui.actions.insert_step(at, 3, ActionStep::new("object.move", json!({"dx": 8, "dy": 0}))).unwrap();
    exclude(&mut app, 0, 0, &[1]);
    app.ui.actions_panel.selected = Some(ActionSelection::Step(at, 3));
    assert_eq!(
        app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 1, "before": 4})).unwrap(),
        json!({"set": 0, "action": 0, "step": 3, "moved": true})
    );
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 4", "object.move 8", "object.move 2"]);
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([3]), "the moved step stays excluded");
    assert_eq!(app.ui.actions_panel.selected, Some(ActionSelection::Step(at, 2)), "the selected step stays selected");
    assert_eq!(
        app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 2, "before": 0})).unwrap(),
        json!({"set": 0, "action": 0, "step": 0, "moved": true})
    );
    assert_eq!(step_names(&app, 0, 0), ["object.move 8", "object.move 1", "object.move 4", "object.move 2"]);
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([3]));
    assert_eq!(app.ui.actions_panel.selected, Some(ActionSelection::Step(at, 0)), "the moved selected step is selected where it went");
    for before in [1, 2] {
        assert_eq!(
            app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 1, "before": before})).unwrap(),
            json!({"set": 0, "action": 0, "step": 1, "moved": false})
        );
    }
    assert_eq!(step_names(&app, 0, 0), ["object.move 8", "object.move 1", "object.move 4", "object.move 2"], "a drop on itself moves nothing");
    crate::dialogs::action_stop::open_record(&mut app, Some((0, 0)), Some(3));
    app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 3, "before": 0})).unwrap();
    assert_eq!(dialog_field::<RecordStopDialog>(&app, "step"), json!(0), "an open Record Stop follows its step");
}

#[test]
fn move_step_rejects_invalid_and_oversize_destinations_without_changes() {
    let (mut app, _) = app_with_three_moves();
    let big = |text: String| action("Big", &[("document.note", json!({ "s": text }))]);
    push_set(&mut app, "Full", vec![action("Full", &vec![("object.move", json!({"dx": 0})); files::MAX_ACTION_STEPS])]);
    push_set(&mut app, "Big", vec![big(String::new())]);
    let room = files::MAX_SET_FILE - set_file(&app, 2).len() - 4;
    app.ui.actions.delete_set("Big").unwrap();
    push_set(&mut app, "Big", vec![big("x".repeat(room))]);
    assert!(set_file(&app, 2).len() <= files::MAX_SET_FILE);
    let before = saved_sets(&app);
    for (params, want) in [
        (json!({}), "no such action"),
        (json!({"set": 0, "action": 1, "step": 0, "before": 0}), "no such action"),
        (json!({"set": 3, "action": 0, "step": 0, "before": 0}), "no such action"),
        (json!({"set": 0, "action": 0, "step": 3, "before": 0}), "no such action step"),
        (json!({"set": 0, "action": 0, "before": 0}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 0}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 0, "before": 4}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 0, "before": "1"}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 0, "toSet": 3, "before": 0}), "no such action set"),
        (json!({"set": 0, "action": 0, "step": 0, "toSet": null, "before": 0}), "no such action set"),
        (json!({"set": 0, "action": 0, "step": 0, "toSet": 1, "toAction": 1, "before": 0}), "no such action"),
        (json!({"set": 0, "action": 0, "step": 0, "toSet": 1, "toAction": 0, "before": 0}), "the action already has 10,000 steps"),
        (json!({"set": 0, "action": 0, "step": 0, "toSet": 2, "toAction": 0, "before": 1}), "the action set would be larger than 8 MiB"),
    ] {
        assert_eq!(app.run(MOVE_STEP, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(saved_sets(&app), before, "{params}");
    }
}

/// An open Insert Menu Item dialog stays on its action and follows its step through step edits,
/// and closes with its step or its set.
#[test]
fn step_and_set_edits_keep_an_open_insert_menu_item_on_its_place() {
    let (mut app, _) = app_with_three_moves();
    crate::dialogs::action_insert_menu_item::open(&mut app, Some((0, 0)), Some(2));
    assert_eq!(dialog_action::<InsertMenuItemDialog>(&app).as_deref(), Some("Three Moves"));
    app.run(DUPLICATE, json!({"set": 0, "action": 0})).unwrap();
    assert_eq!(dialog_action::<InsertMenuItemDialog>(&app).as_deref(), Some("Three Moves"), "a copied action keeps it on its action");
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    assert_eq!(dialog_field::<InsertMenuItemDialog>(&app, "step"), json!(1), "a deleted step above moves it up");
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 1})).unwrap();
    assert!(!is_open::<InsertMenuItemDialog>(&app), "deleting its step closes it");
    crate::dialogs::action_insert_menu_item::open(&mut app, Some((0, 0)), None);
    app.run(DELETE_SETS, json!({"names": ["Moves"]})).unwrap();
    assert!(!is_open::<InsertMenuItemDialog>(&app), "deleting its set closes it");
}

/// An open Record Stop dialog stays on its action through set edits, and closes with its set.
#[test]
fn set_edits_keep_an_open_record_stop_on_its_action() {
    let mut app = app_with_sets();
    crate::dialogs::action_stop::open_record(&mut app, Some((1, 0)), None);
    assert_eq!(dialog_set::<RecordStopDialog>(&app).as_deref(), Some("Mine"));
    app.run(DUPLICATE, json!({"set": 0})).unwrap();
    assert_eq!(dialog_set::<RecordStopDialog>(&app).as_deref(), Some("Mine"), "a copied set above keeps it on its set");
    app.run(DELETE_SETS, json!({"names": ["Default Actions"]})).unwrap();
    assert_eq!(dialog_set::<RecordStopDialog>(&app).as_deref(), Some("Mine"), "a deleted set above keeps it on its set");
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    assert!(!is_open::<RecordStopDialog>(&app), "deleting its set closes it");
}

/// The panel menu's Reset Actions asks in the dialog whose `key` the params text of [`RESET`] names, as `ui.inspect`
/// lists it.
#[test]
fn reset_params_text_names_the_question_key_ui_inspect_lists() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == RESET).expect("registered").3;
    let mut app = new_app();
    edits::ask_reset(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, "actionsQuestion");
    assert!(doc.contains(&format!("dialog `{key}`")), "Reset Actions opens `{key}`, which the params text of {RESET} does not name");
}

/// Action Options… in an action row's right-click menu opens Action Options for that action, and its OK applies the
/// name and function key; Set Options… in a set row's menu opens Set Options for that set.
#[test]
fn the_row_menus_open_action_options_and_set_options_for_their_row() {
    use crate::tests::panel_harness::Panel;
    let mut panel = Panel::new(app_with_sets(), super::show);
    panel.secondary_click("Nudge Again");
    panel.click_menu_item("Action Options…");
    assert!(is_open::<SetOptionsDialog>(&panel.app()), "the action's menu opens Action Options");
    let place = {
        let app = panel.app();
        (dialog_index::<SetOptionsDialog>(&app, "set"), dialog_index::<SetOptionsDialog>(&app, "action"))
    };
    assert_eq!(place, (Some(1), Some(1)), "for the action that was right-clicked");
    set_dialog::<SetOptionsDialog>(&mut panel.app(), "name", json!("Push"));
    set_dialog::<SetOptionsDialog>(&mut panel.app(), "key", json!(2));
    confirm_dialog::<SetOptionsDialog>(&mut panel.app()).unwrap();
    assert_eq!(action_names(&panel.app(), 1), ["Nudge", "Push"], "OK renames it");
    assert_eq!(key_of(&panel.app(), 1, 1), Some((2, false, false)), "and gives it the function key");
    panel.frame();
    panel.secondary_click("Other");
    panel.click_menu_item("Set Options…");
    assert!(is_open::<SetOptionsDialog>(&panel.app()), "the set's menu opens Set Options");
    assert_eq!(dialog_set::<SetOptionsDialog>(&panel.app()).as_deref(), Some("Other"), "for the set that was right-clicked");
    assert_eq!(dialog_index::<SetOptionsDialog>(&panel.app(), "action"), None, "with no action");
}

/// Action Options… for an action the list no longer holds opens nothing and says so on the status line.
#[test]
fn action_options_for_a_missing_action_opens_nothing() {
    let mut app = app_with_sets();
    let missing = app.ui.actions.actions().len();
    apply(&mut app, ActionsEvent::ActionOptions(missing));
    assert!(!is_open::<SetOptionsDialog>(&app), "no dialog opens");
    assert_eq!(app.ui.status, "no such action", "the refusal shows on the status line");
}

/// The panel names a View or Window menu step by its item's menu path, a saved workspace or toolbar
/// by its own name, and a command with params that no item has by the command's label.
#[test]
fn view_and_window_steps_are_named_by_their_menu_items() {
    let host = ActionHost::of(&mut new_app());
    for (command, params, want) in [
        ("view.outline", json!({}), "View › Outline"),
        ("window.panel", json!({"panel": "layers", "toggle": true}), "Window › Layers"),
        ("window.panel", json!({"panel": "character", "toggle": true}), "Window › Type › Character"),
        ("window.toolbarColumns", json!({}), "Window › Toolbars › Double Column"),
        ("window.workspace", json!({"name": "Painting"}), "Window › Workspace › Painting"),
        ("window.workspace", json!({"name": "My Layout"}), "Window › Workspace › My Layout"),
        ("window.workspace.reset", json!({}), "Window › Workspace › Reset Workspace"),
        ("window.toolbar.custom", json!({"name": "Mine"}), "Window › Toolbars › Mine"),
        ("window.panel", json!({"panel": "example"}), "Show Panel"),
        ("example.unknown", json!({}), "example.unknown"),
    ] {
        assert_eq!(host.step_label(&ActionStep::new(command, params.clone())), want, "{command} {params}");
    }
}

/// The step of a panel that the Window menu lists in a submenu is named by the path in the layout the menu has.
#[test]
fn a_window_step_follows_the_layout_of_the_window_menu() {
    let mut app = new_app();
    let step = ActionStep::new("window.panel", json!({"panel": "colorGuide", "toggle": true}));
    assert_eq!(ActionHost::of(&mut app).step_label(&step), "Window › Color Tools › Color Guide");
    app.run("window.panelsInOneList", json!({})).unwrap();
    assert_eq!(ActionHost::of(&mut app).step_label(&step), "Window › Color Guide");
}
