use std::collections::BTreeSet;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::automation::actions::{ActionList, ActionStep};
use serde_json::{Value, json};

use super::tests_support::*;
use super::*;
use crate::dialogs::action_batch::BatchDialog;
use crate::dialogs::action_new::NewActionDialog;
use crate::dialogs::action_set_options::SetOptionsDialog;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_edits.rs");

/// #3712: New Set makes a set that recordings go into, numbered within it, and the sets and the
/// current one are saved with the UI preferences.
#[test]
fn create_new_set_names_a_set_that_recordings_go_into() {
    let mut app = new_app();
    new_doc(&mut app);
    crate::dialogs::action_set_options::open_new(&mut app);
    set_dialog::<SetOptionsDialog>(&mut app, "name", json!("Print"));
    confirm_dialog::<SetOptionsDialog>(&mut app).unwrap();
    assert_eq!((set_names(&app), counts(&app)), (vec!["Default Actions".to_string(), "Print".into()], vec![7, 0]));
    assert_eq!(current_set(&app).as_deref(), Some("Print"), "the new set is current");
    let rect = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("shape.rectangle", rect.clone()).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(counts(&app), [7, 1], "recorded into the new set");
    assert_eq!(action_names(&app, 1), ["Action 1"], "numbered within its set");
    select_set(&mut app, "Default Actions");
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("shape.rectangle", rect).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(counts(&app), [8, 1], "recorded into the set made current");
    let saved = serde_json::to_value(&app.ui).unwrap();
    let mut restored = new_app();
    restored.ui = serde_json::from_value::<crate::state::UiState>(saved).unwrap();
    assert_eq!(set_names(&restored), ["Default Actions", "Print"]);
    assert_eq!(current_set(&restored).as_deref(), Some("Default Actions"));
}

/// `ui.action.rename` renames the action at its set and action indexes and refuses a missing
/// index, a name with nothing but spaces or the name of an action in any set, renaming nothing.
#[test]
fn rename_action_renames_one_action_and_refuses_bad_params() {
    let mut app = app_with_sets();
    assert_eq!(app.run(RENAME_ACTION, json!({"set": 1, "action": 0, "name": "Push"})).unwrap(), json!({"name": "Push"}));
    assert_eq!(action_names(&app, 1), ["Push", "Nudge Again"]);
    for p in [
        json!({"set": 1, "action": 2, "name": "X"}),
        json!({"set": 3, "action": 0, "name": "X"}),
        json!({"set": 1, "name": "X"}),
        json!({"action": 0, "name": "X"}),
        json!({"set": 4_294_967_297u64, "action": 0, "name": "X"}),
    ] {
        assert_eq!(app.run(RENAME_ACTION, p.clone()).unwrap_err(), "no such action", "{p}");
    }
    assert_eq!(app.run(RENAME_ACTION, json!({"set": 1, "action": 0, "name": "   "})).unwrap_err(), "name is empty");
    assert_eq!(app.run(RENAME_ACTION, json!({"set": 1, "action": 0})).unwrap_err(), "name is empty");
    let other_set = action_names(&app, 0).remove(0);
    for name in ["Nudge Again", " Nudge Again ", &other_set] {
        for command in [RENAME_ACTION, ACTION_OPTIONS] {
            let error = app.run(command, json!({"set": 1, "action": 0, "name": name})).unwrap_err();
            assert_eq!(error, "an action with this name already exists", "{command} {name}");
        }
    }
    assert_eq!(action_names(&app, 1), ["Push", "Nudge Again"], "a refused rename renames nothing");
    assert_eq!(app.run(RENAME_ACTION, json!({"set": 1, "action": 0, "name": "Push"})).unwrap(), json!({"name": "Push"}), "its own name");
}

/// OK in Action Options or Set Options whose `set` or `action` field `ui.dialog.set` changed to
/// something that is not a set or action is an error: it renames no set or action, adds no set,
/// and keeps the dialog open.
#[test]
fn options_with_a_field_that_is_not_an_index_change_nothing() {
    use crate::dialogs::action_set_options::{open, open_action};
    let mut app = app_with_sets();
    for (of_action, field, value) in
        [(true, "action", json!(null)), (true, "set", json!(null)), (true, "action", json!(9)), (false, "set", json!(null)), (false, "set", json!(9))]
    {
        if of_action {
            open_action(&mut app, 1, 0);
        } else {
            open(&mut app, 1);
        }
        set_dialog::<SetOptionsDialog>(&mut app, "name", json!("X"));
        set_dialog::<SetOptionsDialog>(&mut app, field, value.clone());
        assert!(confirm_dialog::<SetOptionsDialog>(&mut app).is_err(), "{field}={value}");
        assert!(is_open::<SetOptionsDialog>(&app), "the dialog stays open: {field}={value}");
        assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other"], "{field}={value}");
        assert_eq!(action_names(&app, 1), ["Nudge", "Nudge Again"], "{field}={value}");
        cancel_dialog::<SetOptionsDialog>(&mut app);
    }
}

#[test]
fn stale_action_options_do_not_rename_the_copy_that_took_its_index() {
    let mut app = app_with_sets();
    crate::dialogs::action_set_options::open_action(&mut app, 1, 1);
    set_dialog::<SetOptionsDialog>(&mut app, "name", json!("Wrong target"));
    assert_eq!(app.run(DUPLICATE, json!({"set": 1, "action": 0})).unwrap(), json!({"set": 1, "action": 1}));
    let before = action_names(&app, 1);
    assert!(confirm_dialog::<SetOptionsDialog>(&mut app).is_err(), "an index taken by a copy must refuse OK");
    assert!(is_open::<SetOptionsDialog>(&app));
    assert_eq!(action_names(&app, 1), before);
}

#[test]
fn stale_set_options_do_not_rename_the_set_that_took_its_index() {
    let mut app = app_with_sets();
    crate::dialogs::action_set_options::open(&mut app, 1);
    set_dialog::<SetOptionsDialog>(&mut app, "name", json!("Wrong target"));
    app.ui.actions.delete_set("Mine").unwrap();
    assert!(confirm_dialog::<SetOptionsDialog>(&mut app).is_err(), "an index taken by the next set must refuse OK");
    assert!(is_open::<SetOptionsDialog>(&app));
    assert_eq!(set_names(&app), ["Default Actions", "Other"]);
}

/// The default set can be deleted, and so can the last set: the panel is then empty, no set is
/// current, and New Set makes a set again.
#[test]
fn deleting_the_default_and_the_last_set_leaves_an_empty_panel() {
    let mut app = new_app();
    app.run(DELETE_SETS, json!({"names": ["Default Actions"]})).unwrap();
    assert!(app.ui.actions.actions().is_empty() && app.ui.actions.sets().is_empty());
    assert_eq!(current_set(&app), None);
    crate::dialogs::action_set_options::open_new(&mut app);
    confirm_dialog::<SetOptionsDialog>(&mut app).unwrap();
    assert!(!is_open::<SetOptionsDialog>(&app));
    assert_eq!((set_names(&app), current_set(&app)), (vec!["Set 1".to_string()], Some("Set 1".to_string())), "New Set works on an empty panel");
}

/// `ui.actionSet.delete` keeps a recording into a later set going in the same set, stops one
/// into a deleted set, and refuses a set that is not there.
#[test]
fn deleting_sets_keeps_a_recording_in_its_set() {
    let mut app = app_with_sets();
    new_doc(&mut app);
    select_set(&mut app, "Other");
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap(), json!({"deleted": 1}));
    assert_eq!(set_names(&app), ["Default Actions", "Other"]);
    assert_eq!((recording_set(&app).as_deref(), current_set(&app).as_deref()), (Some("Other"), Some("Other")), "still recording into Other");
    assert_eq!(app.run(DELETE_SETS, json!({"names": ["Gone"]})).unwrap_err(), "the action sets changed; nothing was deleted");
    assert_eq!(set_names(&app), ["Default Actions", "Other"], "a refused name deletes nothing");
    assert_eq!(app.run(DELETE_SETS, json!({})).unwrap(), json!({"deleted": 1}), "the current set by default");
    assert_eq!(set_names(&app), ["Default Actions"]);
    assert_eq!(recording_set(&app), None, "the recording into the deleted set stops");
    assert_eq!(app.session.journal.held(), None);
}

/// `ui.actionSet.delete` closes a Batch dialog open on an action of a deleted set, and keeps
/// one open on another set.
#[test]
fn deleting_a_set_closes_its_batch_dialog() {
    let mut app = app_with_sets();
    crate::dialogs::action_batch::open(&mut app, 1, 0).unwrap();
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    assert!(!is_open::<BatchDialog>(&app), "the Batch dialog of the deleted set closes");
    let mut app = app_with_sets();
    crate::dialogs::action_batch::open(&mut app, 1, 1).unwrap();
    app.run(DELETE_SETS, json!({"names": ["Default Actions"]})).unwrap();
    assert!(is_open::<BatchDialog>(&app), "the Batch dialog of a kept set stays open");
}

/// `ui.batchDialog` opens Batch on the set and the action that indexes with a zero fraction name. An index with a
/// fraction is an error and opens no dialog.
#[test]
fn batch_opens_on_indexes_with_a_zero_fraction() {
    let mut app = app_with_sets();
    let error = app.run("ui.batchDialog", json!({"set": 1.0, "action": 0.5})).unwrap_err();
    assert_eq!(error, "`action` must be a whole number of 0 or more");
    assert_eq!(open_kind(&app), None);

    app.run("ui.batchDialog", json!({"set": 1.0, "action": 1.0})).unwrap();
    assert!(is_open::<BatchDialog>(&app));
    let fields = app.dialogs().unwrap().with(|host| host.open_dialogs().pop().unwrap().fields.unwrap());
    assert_eq!(fields["set"], 1);
    assert_eq!(fields["action"], 1);
    assert_eq!(fields["actionName"], "Nudge Again");
}

/// Reset Actions on the built-in set as it comes still makes it current when no set is, and
/// changes nothing once it is current.
#[test]
fn reset_on_the_built_in_set_makes_it_current_then_changes_nothing() {
    let mut app = new_app();
    assert_eq!(current_set(&app), None, "a new app has no current set");
    assert_eq!(app.run(RESET, json!({"mode": "replace"})).unwrap()["changed"], true, "the set becomes current");
    assert_eq!(current_set(&app).as_deref(), Some("Default Actions"));
    let revision = app.ui.actions.revision();
    assert_eq!(app.run(RESET, json!({})).unwrap(), json!({"changed": false, "mode": "replace", "set": 0}));
    assert_eq!(app.ui.actions.revision(), revision, "the list stays as it was");
    crate::dialogs::action_set_options::open(&mut app, 0);
    assert_eq!(app.run(RESET, json!({})).unwrap()["changed"], true, "Set Options for the set closes");
    assert!(!is_open::<SetOptionsDialog>(&app));
}

/// Append adds a copy of the built-in set after the sets there are, with the first free number,
/// and keeps every set, the current set and an open dialog as they are.
#[test]
fn reset_append_adds_the_built_in_set_with_a_free_number_and_keeps_the_rest() {
    let mut app = app_with_sets();
    let last = global(&app, 0, 5);
    app.ui.actions.delete_action(last).unwrap();
    app.ui.actions.rename_set("Other", "Default Actions 3").unwrap();
    assert_eq!(current_set(&app), None);
    assert_eq!(app.run(RESET, json!({"mode": "append"})).unwrap(), json!({"changed": true, "mode": "append", "set": 3}));
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Default Actions 3", "Default Actions 2"]);
    assert_eq!(counts(&app), [6, 2, 0, 7], "the sets there were stay as they were, the built-in actions are added");
    let names: Vec<&str> = app.ui.actions.actions().iter().map(|action| action.name.as_str()).collect();
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len(), "every action has a name of its own: {names:?}");
    assert_eq!(current_set(&app), None, "still no current set");
    select_set(&mut app, "Mine");
    crate::dialogs::action_batch::open(&mut app, 1, 0).unwrap();
    assert_eq!(app.run(RESET, json!({"mode": "append"})).unwrap()["set"], 4);
    assert_eq!(set_names(&app)[4], "Default Actions 4");
    assert_eq!(current_set(&app).as_deref(), Some("Mine"), "the current set stays");
    assert!(is_open::<BatchDialog>(&app), "the Batch dialog stays open");
}

#[test]
fn insert_stop_goes_after_the_given_step_or_at_the_end_and_keeps_exclusions() {
    let (mut app, _) = app_with_three_moves();
    exclude(&mut app, 0, 0, &[0, 2]);
    app.run(INSERT_STOP, json!({"set": 0, "action": 0, "step": 0, "message": "After the first"})).unwrap();
    app.run(INSERT_STOP, json!({"set": 0, "action": 0})).unwrap();
    let steps = steps(&app, 0, 0);
    let ids: Vec<&str> = steps.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(ids, ["object.move", STOP_STEP, "object.move", "object.move", STOP_STEP]);
    assert_eq!(steps[1].1, json!({"message": "After the first", "allowContinue": false}));
    assert_eq!(steps[4].1, json!({"message": "", "allowContinue": false}), "the message and Allow Continue are optional");
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([0, 3]), "the step excluded after the insertion point moved with it");

    let (mut app, _) = app_with_three_moves();
    exclude(&mut app, 0, 0, &[1]);
    app.run(INSERT_STOP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([2]), "a later exclusion moves with its step");
}

#[test]
fn insert_stop_refuses_bad_params_and_changes_nothing() {
    let (mut app, _) = app_with_three_moves();
    for (params, want) in [
        (json!({"message": "m"}), "no such action"),
        (json!({"set": 0}), "no such action"),
        (json!({"action": 0}), "no such action"),
        (json!({"step": 0}), "no such action"),
        (json!({"set": 1, "action": 0}), "no such action"),
        (json!({"set": 0, "action": 1}), "no such action"),
        (json!({"set": "0", "action": 0}), "no such action"),
        (json!({"set": 0, "action": null}), "no such action"),
        (json!({"set": 0, "action": 0, "step": 3}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": -1}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": null}), "no such action step"),
        (json!({"set": 0, "action": 0, "message": 5}), "message must be text"),
        (json!({"set": 0, "action": 0, "message": null}), "message must be text"),
        (json!({"set": 0, "action": 0, "allowContinue": "yes"}), "allowContinue must be true or false"),
        (json!(5), "`params` must be an object"),
        (json!([1]), "`params` must be an object"),
        (json!("message"), "`params` must be an object"),
        (json!(null), "`params` must be an object"),
    ] {
        assert_eq!(app.run(INSERT_STOP, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(steps(&app, 0, 0).len(), 3, "{params}");
    }
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run(INSERT_STOP, json!({"message": 5})).unwrap_err(), "message must be text");
    for params in [json!(5), json!([1]), json!(true), json!(null)] {
        assert_eq!(app.run(INSERT_STOP, params.clone()).unwrap_err(), "`params` must be an object", "{params}");
    }
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(app.ui.actions.actions().last().map(|a| a.steps.len()), Some(0), "the refused stop is not recorded");
}

#[test]
fn insert_menu_item_goes_after_the_given_step_or_at_the_end_runs_nothing_and_plays_as_the_menu_runs_it() {
    let (mut app, x) = app_with_three_moves();
    exclude(&mut app, 0, 0, &[0, 2]);
    let doc = app.session.active().unwrap().doc.clone();
    let journal = app.session.journal.len();
    let r = app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "step": 0, "command": "object.group"})).unwrap();
    assert_eq!(r, json!({"set": 0, "action": 0, "step": 1}));
    let r = app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "type.changeCase", "params": {"case": "upper"}})).unwrap();
    assert_eq!(r, json!({"set": 0, "action": 0, "step": 4}));
    assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().doc, &doc), "inserting runs nothing");
    assert_eq!(app.session.journal.len(), journal, "and records nothing");
    let held = steps(&app, 0, 0);
    let ids: Vec<&str> = held.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(ids, ["object.move", "object.group", "object.move", "object.move", "type.changeCase"]);
    assert_eq!((&held[1].1, &held[4].1), (&json!({}), &json!({"case": "upper"})));
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([0, 3]), "the step excluded after the insertion point moved with it");

    exclude(&mut app, 0, 0, &[4]);
    let before = undo_steps(&app);
    let r = play(&mut app, 0, 0).unwrap();
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "the group and the included move play, and the excluded change of case does not: {r}");
    assert!(results[0]["id"].is_u64(), "the group step made a group: {r}");
    assert_eq!(undo_steps(&app), before + 1, "the action plays as one undo step");
    assert_eq!(x(&app), 2.0, "the move of 2 moved the group");
}

#[test]
fn an_inserted_outline_stroke_step_plays_with_on_art() {
    let (mut app, _, [path, _]) = app_with_two_rectangles();
    clear_steps(&mut app, 0, 0);
    let effect = "path.outlineStroke";
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "effect.apply", "params": {"effect": effect}})).unwrap();
    assert_eq!(steps(&app, 0, 0), [("effect.apply".to_string(), json!({"effect": effect, "defaultOnArt": true}))]);

    play(&mut app, 0, 0).unwrap();
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(path)).unwrap();
    let applied = &node.appearance.effects[0];
    assert_eq!(applied.id, effect);
    assert_eq!(applied.params["onArt"], true);
}

/// An inserted Ungroup step holds `includeClipGroups` as Ungroup Keeps Clipping Masks sets it at insertion, and
/// plays that way whatever the preference is at playback.
#[test]
fn an_inserted_ungroup_step_holds_the_ungroup_keeps_clipping_masks_setting() {
    for on in [false, true] {
        let (mut app, _, ids) = app_with_two_rectangles();
        clear_steps(&mut app, 0, 0);
        app.run("prefs.set", json!({"key": "ungroupKeepsClippingMasks", "value": on})).unwrap();
        app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.ungroup"})).unwrap();
        assert_eq!(steps(&app, 0, 0), [("object.ungroup".to_string(), json!({"includeClipGroups": !on}))]);
        app.run("prefs.set", json!({"key": "ungroupKeepsClippingMasks", "value": !on})).unwrap();
        let clip = app.run("object.clippingMask.make", json!({"ids": ids})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [clip]})).unwrap();
        play(&mut app, 0, 0).unwrap();
        let kept = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(clip)).is_some();
        assert_eq!(kept, on, "inserted with the preference {}", if on { "on" } else { "off" });
    }
}

/// An inserted Object › Repeat › Release step holds `selectShapesOnly` as Select Only the Shapes When Releasing a
/// Repeater sets it at insertion, and selects that way whatever the preference is at playback.
#[test]
fn an_inserted_repeat_release_step_holds_the_select_only_the_shapes_setting() {
    for on in [false, true] {
        let (mut app, _) = app_with_three_moves();
        let shape = app.session.active().unwrap().selection.objects[0].0;
        let boundary = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        clear_steps(&mut app, 0, 0);
        app.run("prefs.set", json!({"key": "repeaterReleaseSelectsShapes", "value": on})).unwrap();
        app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.repeat.release"})).unwrap();
        assert_eq!(steps(&app, 0, 0), [("object.repeat.release".to_string(), json!({"selectShapesOnly": on}))]);
        app.run("prefs.set", json!({"key": "repeaterReleaseSelectsShapes", "value": !on})).unwrap();
        let repeater = app.run("object.repeater.make", json!({"ids": [shape, boundary], "boundary": boundary})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [repeater]})).unwrap();
        play(&mut app, 0, 0).unwrap();
        let selected: BTreeSet<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let want = if on { BTreeSet::from([shape]) } else { BTreeSet::from([shape, boundary]) };
        assert_eq!(selected, want, "inserted with the preference {}", if on { "on" } else { "off" });
    }
}

/// An inserted Convert to Artboards step holds `offset` as Convert to Artboards Offset sets it at insertion, and plays
/// with it whatever the preference is at playback.
#[test]
fn an_inserted_convert_to_artboards_step_holds_the_offset_setting() {
    let (mut app, _, _) = app_with_two_rectangles();
    clear_steps(&mut app, 0, 0);
    app.run("prefs.set", json!({"key": "convertToArtboardsOffset", "value": 9})).unwrap();
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "artboard.convertToArtboards"})).unwrap();
    assert_eq!(steps(&app, 0, 0), [("artboard.convertToArtboards".to_string(), json!({"offset": 9.0}))]);
    app.run("prefs.set", json!({"key": "convertToArtboardsOffset", "value": 0})).unwrap();
    app.run("shape.rectangle", json!({"x": 900, "y": 0, "width": 200, "height": 100})).unwrap();
    play(&mut app, 0, 0).unwrap();
    let board = app.session.active().unwrap().doc.artboards.last().unwrap().rect;
    assert_eq!((board.width(), board.height()), (218.0, 118.0));
}

/// Batch… refuses an action with an included View menu step, which acts on a document window,
/// and plays one whose View menu step is excluded.
#[test]
fn batch_refuses_an_action_with_a_view_step() {
    let (mut app, _) = app_with_a_view_step();
    assert_eq!(crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap_err(), "Batch cannot play an action with a View menu step");
    assert!(!is_open::<BatchDialog>(&app));
    exclude(&mut app, 0, 0, &[1]);
    crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap();
}

/// Batch… refuses an action with an included Window menu step and names the menu; it opens when the
/// step is excluded.
#[test]
fn batch_refuses_an_action_with_a_window_step() {
    let (mut app, _) = app_with_three_moves();
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "step": 0, "command": "window.control"})).unwrap();
    assert_eq!(crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap_err(), "Batch cannot play an action with a Window menu step");
    assert!(!is_open::<BatchDialog>(&app));
    exclude(&mut app, 0, 0, &[1]);
    crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap();
}

#[test]
fn insert_menu_item_refuses_what_no_menu_item_runs_and_changes_nothing() {
    let (mut app, _) = app_with_three_moves();
    let place = |extra: Value| {
        let mut p = json!({"set": 0, "action": 0});
        if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(extra.clone());
        }
        p
    };
    let none = "no menu item that can be inserted runs this command";
    for (params, want) in [
        (place(json!({})), "command must be text"),
        (place(json!({"command": 5})), "command must be text"),
        (place(json!({"command": "no.such.command"})), none),
        // Undo, a File menu item, an item that asks for values first, the app's own commands and
        // an action's own command.
        (place(json!({"command": "edit.undo"})), none),
        (place(json!({"command": "file.save"})), none),
        (place(json!({"command": "object.move"})), none),
        (place(json!({"command": "object.move", "params": {"dx": 1, "dy": 0}})), none),
        (place(json!({"command": INSERT_MENU_ITEM})), none),
        (place(json!({"command": "edit.paste"})), none),
        // A Window panel item's command with other params, a workspace that is not saved, New Window,
        // an Arrange item and a User Defined library slot.
        (place(json!({"command": "window.panel", "params": {"panel": "layers"}})), none),
        (place(json!({"command": "window.panel", "params": {"panel": "example", "toggle": true}})), none),
        (place(json!({"command": "window.workspace", "params": {"name": "Not Saved"}})), none),
        (place(json!({"command": "window.newWindow"})), none),
        (place(json!({"command": "window.arrange.cascade"})), none),
        (place(json!({"command": "window.userSwatchLibrary1"})), none),
        // A saved-view slot, and New View… and New Workspace…, which ask for a name first.
        (place(json!({"command": "view.goto1"})), none),
        (place(json!({"command": "view.saved.new"})), none),
        (place(json!({"command": "window.workspace.new"})), none),
        // Align To is the step's own: only the menu item's params are taken.
        (place(json!({"command": "object.align", "params": {"horizontal": "left", "to": "selection"}})), none),
        // Image Trace, whose menu items trace off the UI thread with progress and Cancel.
        (place(json!({"command": "imageTrace.make", "params": {"preset": "Default"}})), none),
        (place(json!({"command": "imageTrace.makeAndExpand", "params": {"preset": "Default"}})), none),
        // Pattern's Make and Edit Pattern, whose menu items open the Pattern Options panel.
        (place(json!({"command": "object.pattern.make"})), none),
        (place(json!({"command": "object.pattern.edit"})), none),
        // Params that no menu item gives its command.
        (place(json!({"command": "type.changeCase"})), none),
        (place(json!({"command": "type.changeCase", "params": {"case": "middle"}})), none),
        (place(json!({"command": "object.group", "params": {"ids": [1]}})), none),
        (place(json!({"command": "object.group", "params": [1]})), "`params` must be an object"),
        (place(json!({"command": "object.group", "params": null})), "`params` must be an object"),
        (place(json!({"command": "object.group", "step": 3})), "no such action step"),
        (place(json!({"command": "object.group", "step": null})), "no such action step"),
        (json!({"command": "object.group"}), "no such action"),
        (json!({"command": "object.group", "set": 0}), "no such action"),
        (json!({"command": "object.group", "set": 0, "action": 1}), "no such action"),
        (json!({"command": "object.group", "set": 1, "action": 0}), "no such action"),
        (json!(5), "`params` must be an object"),
        (json!(null), "`params` must be an object"),
    ] {
        assert_eq!(app.run(INSERT_MENU_ITEM, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(steps(&app, 0, 0).len(), 3, "{params}");
    }
}

/// A listed menu item runs from the menu what its step runs in playback: the click opens no
/// dialog, and it journals the item's own command with the params its step holds. An Object ›
/// Align item's step holds the Align To choice that the click sends, an Effect › Pathfinder
/// item's step holds the Pathfinder Options that the click applies, and a command that journals
/// stroke trimming holds that setting. The app adds the active artboard to both.
#[test]
fn every_listed_menu_item_runs_from_the_menu_what_its_step_holds() {
    // The View menu's proof items change the whole process's proof view.
    let _view = crate::testing::DefaultProofView::new();
    // A new app for each item, all in one window.
    let window = crate::testing::window_context();
    for item in crate::menus::insertable_items(false, &crate::menus::Listed::default()) {
        let (mut app, _) = three_moves_in(new_app_in(&window));
        app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": item.command, "params": item.params})).unwrap();
        let held = steps(&app, 0, 0)[3].1.clone();
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, &item.command, item.params.clone());
        assert!(app.dialogs().is_some_and(|d| d.with(|h| h.is_empty())), "{item:?} opens a dialog");
        let ran = app.session.journal_for_action(start);
        let without_artboard = |p: &Value| {
            let mut p = p.clone();
            if let Some(o) = p.as_object_mut() {
                o.remove("artboard");
            }
            p
        };
        assert!(ran.iter().all(|(c, p)| *c != item.command || without_artboard(p) == held), "{item:?} ran {ran:?}, its step holds {held}");
    }
}

/// Object › Align items can be inserted, and the step keeps the Align To that the click sends at
/// insertion: a later Align To choice does not change it.
#[test]
fn an_inserted_align_item_keeps_the_align_to_of_its_insertion() {
    let (mut app, _, ids) = app_with_two_rectangles();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.ui.align_to = super::super::align::AlignTo::Artboard;
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.align", "params": {"horizontal": "left"}})).unwrap();
    app.ui.align_to = super::super::align::AlignTo::Selection;
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.align", "params": {"horizontal": "left"}})).unwrap();
    let steps = steps(&app, 0, 0);
    assert_eq!(steps[3], ("object.align".to_string(), json!({"horizontal": "left", "to": "artboard"})));
    assert_eq!(steps[4], ("object.align".to_string(), json!({"horizontal": "left", "to": "selection"})));
}

/// Each inserted Outline Stroke item keeps the trimming setting in force when it was inserted.
#[test]
fn an_inserted_outline_stroke_item_keeps_the_trimming_of_its_insertion() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let (mut app, _) = app_with_three_moves();
    let command = "object.path.outlineStroke";
    let item = json!({"set": 0, "action": 0, "command": command});
    with_trim_inner_lobes(true, || app.run(INSERT_MENU_ITEM, item.clone()).unwrap());
    with_trim_inner_lobes(false, || {
        app.run(INSERT_MENU_ITEM, item).unwrap();
        let steps = steps(&app, 0, 0);
        assert_eq!(steps[3], (command.to_string(), json!({"trimInnerStrokeLobes": true})));
        assert_eq!(steps[4], (command.to_string(), json!({"trimInnerStrokeLobes": false})));
    });
}

/// An Effect › Pathfinder item's step holds the Pathfinder Options in force at insertion, as the
/// click applies the effect with them: a later Pathfinder Options change does not change the step,
/// and playback applies the effect with the step's options.
#[test]
fn an_inserted_pathfinder_effect_item_keeps_the_pathfinder_options_of_its_insertion() {
    let (mut app, _, ids) = app_with_two_rectangles();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.run("object.pathfinder.options", json!({"precision": 0.5, "removeRedundantPoints": true})).unwrap();
    clear_steps(&mut app, 0, 0);
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "effect.apply", "params": {"effect": "pathfinder.add"}})).unwrap();
    app.run("object.pathfinder.options", json!({"precision": 0.01, "removeRedundantPoints": false})).unwrap();
    let options = json!({"precision": 0.5, "removeRedundantPoints": true, "removeUnpainted": false});
    let held = json!({"effect": "pathfinder.add", "params": options});
    assert_eq!(steps(&app, 0, 0), [("effect.apply".to_string(), held)]);
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.run("object.group", json!({})).unwrap();
    play(&mut app, 0, 0).unwrap();
    let group = app.session.doc().unwrap().selection.objects[0];
    let effects = &app.session.doc().unwrap().doc.node(group).unwrap().appearance.effects;
    assert_eq!((effects.len(), effects[0].id.as_str(), &effects[0].params), (1, "pathfinder.add", &options));
}

/// Every Effect › Pathfinder item's step holds the Pathfinder Options that clicking the item
/// journals, with options other than the defaults in force.
#[test]
fn every_pathfinder_effect_item_step_holds_the_options_its_click_applies() {
    let options = json!({"precision": 0.25, "removeRedundantPoints": false, "removeUnpainted": true});
    let items: Vec<_> = crate::menus::insertable_items(false, &crate::menus::Listed::default())
        .into_iter()
        .filter(|item| {
            item.command == "effect.apply"
                && item.params.get("effect").and_then(Value::as_str).is_some_and(vectorcraft_effects::takes_pathfinder_options)
        })
        .collect();
    assert!(!items.is_empty());
    for item in items {
        let (mut app, _, ids) = app_with_two_rectangles();
        app.run("object.pathfinder.options", options.clone()).unwrap();
        clear_steps(&mut app, 0, 0);
        app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": item.command, "params": item.params})).unwrap();
        let held = steps(&app, 0, 0)[0].1.clone();
        assert_eq!(held["params"], options, "{item:?}");
        app.run("select.set", json!({ "ids": ids })).unwrap();
        let start = app.session.journal.len();
        crate::menus::invoke(&mut app, &item.command, item.params.clone());
        let ran: Vec<_> = app.session.journal_for_action(start).into_iter().filter(|(c, _)| *c == item.command).collect();
        assert!(!ran.is_empty(), "{item:?} did not run");
        for (_, mut p) in ran {
            if let Some(o) = p.as_object_mut() {
                o.remove("artboard");
            }
            assert_eq!(p, held, "{item:?}");
        }
    }
}

/// With anchor points selected, an Object › Align item sends its params unchanged, and the points
/// align to their own bounds: its step holds the same params, without the Align To choice.
#[test]
fn an_inserted_align_item_with_anchors_selected_keeps_the_menu_params() {
    let (mut app, _, [first, _]) = app_with_two_rectangles();
    app.ui.align_to = super::super::align::AlignTo::Artboard;
    app.run("select.anchors", json!({"id": first, "anchors": [[0, 0], [0, 1]]})).unwrap();
    assert!(!app.session.active().unwrap().selection.anchors.is_empty());
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.align", "params": {"horizontal": "left"}})).unwrap();
    assert_eq!(steps(&app, 0, 0)[3], ("object.align".to_string(), json!({"horizontal": "left"})));
}

/// A step that aligns to the key object fails in playback when the selection has no key then:
/// it does not align to the selection or the artboard instead, and the steps after it do not run.
#[test]
fn an_align_step_to_the_key_object_fails_without_a_key() {
    let (mut app, _, [first, second]) = app_with_two_rectangles();
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    app.run("select.key", json!({"id": second})).unwrap();
    clear_steps(&mut app, 0, 0);
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "command": "object.align", "params": {"horizontal": "left"}})).unwrap();
    assert_eq!(steps(&app, 0, 0)[0].1["to"], json!("key"));
    let at = global(&app, 0, 0);
    app.ui.actions.insert_step(at, 1, ActionStep::new("object.move", json!({"dx": 5, "dy": 0}))).unwrap();
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    let before = (left_of(&app, first), left_of(&app, second));
    assert!(play(&mut app, 0, 0).unwrap_err().contains("no key object"));
    assert_eq!((left_of(&app, first), left_of(&app, second)), before, "nothing moved");
}

#[test]
fn insert_select_path_stores_the_selected_path_changes_nothing_and_plays_by_selecting_it() {
    let (mut app, x, [first, second]) = app_with_two_rectangles();
    exclude(&mut app, 0, 0, &[0, 2]);
    let doc = app.session.active().unwrap().doc.clone();
    let journal = app.session.journal.len();
    let undo = undo_steps(&app);
    let r = app.run(INSERT_SELECT_PATH, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    assert_eq!(r, json!({"set": 0, "action": 0, "step": 1}));
    assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().doc, &doc), "inserting edits nothing");
    assert_eq!(app.session.journal.len(), journal, "and records nothing");
    assert_eq!(undo_steps(&app), undo, "and adds no undo step");
    let held = steps(&app, 0, 0);
    assert_eq!(held[1].0, SELECT_PATH_STEP);
    assert_eq!(held[1].1["id"], json!(first));
    assert!(held[1].1["fingerprint"].as_str().is_some_and(|f| f.starts_with("v1:")), "{:?}", held[1]);
    let off = excluded(&app, 0, 0);
    assert_eq!(off, BTreeSet::from([0, 3]), "the step excluded after the insertion point moved with it");
    assert!(!off.contains(&1), "the new step is included");

    app.run("select.set", json!({"ids": [second]})).unwrap();
    let before = undo_steps(&app);
    play(&mut app, 0, 0).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(first)], "the step selected the stored path");
    assert_eq!(x(&app), 2.0, "the move after it moved the stored path");
    assert_eq!(left_of(&app, second), 110.0, "and not the path selected before");
    assert_eq!(undo_steps(&app), before + 1, "the action plays as one undo step");
}

#[test]
fn insert_select_path_refuses_what_is_not_one_whole_path_and_changes_nothing() {
    let (mut app, _, [first, second]) = app_with_two_rectangles();
    let place = json!({"set": 0, "action": 0});
    let refused = |app: &mut VectorcraftApp, params: Value, want: &str| {
        let selection = app.session.active().map(|st| st.selection.objects.clone());
        assert_eq!(app.run(INSERT_SELECT_PATH, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(steps(app, 0, 0).len(), 3, "{params}");
        assert_eq!(app.session.active().map(|st| st.selection.objects.clone()), selection, "{params}");
    };
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    refused(&mut app, place.clone(), "select only one path");
    app.run("select.none", json!({})).unwrap();
    refused(&mut app, place.clone(), "select a path");
    app.run("select.anchors", json!({"id": first, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    refused(&mut app, place.clone(), "select one whole path or compound path");
    app.run("select.set", json!({"ids": [first, second]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    refused(&mut app, place.clone(), "select one whole path or compound path");
    app.run("select.set", json!({"ids": [first]})).unwrap();
    for (params, want) in [
        (json!({}), "no such action"),
        (json!({"set": 0}), "no such action"),
        (json!({"set": 1, "action": 0}), "no such action"),
        (json!({"set": 0, "action": 1}), "no such action"),
        (json!({"set": "0", "action": 0}), "no such action"),
        (json!({"set": 0, "action": 0, "step": 3}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": null}), "no such action step"),
        (json!(5), "`params` must be an object"),
        (json!(null), "`params` must be an object"),
    ] {
        refused(&mut app, params, want);
    }
    let mut empty = app_with_sets();
    assert_eq!(empty.run(INSERT_SELECT_PATH, json!({"set": 0, "action": 0})).unwrap_err(), "no document open");
}

#[test]
fn delete_step_removes_one_step_and_moves_the_exclusions_up() {
    let (mut app, _) = app_with_a_stop(false);
    exclude(&mut app, 0, 0, &[0, 1, 3]);
    assert_eq!(app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 1})).unwrap(), json!({"set": 0, "action": 0, "step": 1}));
    let held = steps(&app, 0, 0);
    let ids: Vec<&str> = held.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(ids, ["object.move", "object.move", "object.move"]);
    assert_eq!(excluded(&app, 0, 0), BTreeSet::from([0, 2]), "the deleted step's exclusion goes and a later one moves up");
}

#[test]
fn delete_step_refuses_bad_params_and_changes_nothing() {
    let (mut app, _) = app_with_three_moves();
    for (params, want) in [
        (json!({}), "no such action"),
        (json!(5), "no such action"),
        (json!([1]), "no such action"),
        (json!({"set": 1, "action": 0, "step": 0}), "no such action"),
        (json!({"set": 0, "action": 1, "step": 0}), "no such action"),
        (json!({"set": "0", "action": 0, "step": 0}), "no such action"),
        (json!({"set": 0, "action": 0}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 3}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": -1}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": null}), "no such action step"),
    ] {
        assert_eq!(app.run(DELETE_STEP, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(steps(&app, 0, 0).len(), 3, "{params}");
    }
}

#[test]
fn move_step_between_actions_and_sets_keeps_file_roundtrip() {
    let (mut app, _) = app_with_three_moves();
    exclude(&mut app, 0, 0, &[2]);
    push_set(&mut app, "Other", vec![action("Empty", &[]), action("One", &[("object.rotate", json!({"angle": 5}))])]);
    select_set(&mut app, "Moves");
    let (from, empty) = (global(&app, 0, 0), global(&app, 1, 0));
    app.ui.actions_panel.selected = Some(ActionSelection::Step(from, 2));
    assert_eq!(
        app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 2, "toSet": 1, "toAction": 0, "before": 0})).unwrap(),
        json!({"set": 1, "action": 0, "step": 0, "moved": true})
    );
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 2"]);
    assert!(excluded(&app, 0, 0).is_empty());
    assert_eq!(step_names(&app, 1, 0), ["object.move 4"], "an empty action takes a step");
    assert_eq!(excluded(&app, 1, 0), BTreeSet::from([0]), "the moved step stays excluded");
    assert_eq!(app.ui.actions_panel.selected, Some(ActionSelection::Step(empty, 0)));
    assert_eq!(current_set(&app).as_deref(), Some("Other"), "the step's new set is current");
    app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 0, "toSet": 1, "toAction": 1, "before": 0})).unwrap();
    assert_eq!(step_names(&app, 1, 1), ["object.move 1", "object.rotate"]);
    assert_eq!(app.ui.actions_panel.selected, Some(ActionSelection::Step(empty, 0)), "an unmoved selected step stays");
    let loaded = ActionList::from_file(app.ui.actions.to_file());
    assert_eq!(loaded.actions().len(), app.ui.actions.actions().len());
    for (a, b) in loaded.actions().iter().zip(app.ui.actions.actions()) {
        assert_eq!((&a.name, &a.steps, &a.disabled), (&b.name, &b.steps, &b.disabled));
    }
}

#[test]
fn an_excluded_stop_does_not_hold_and_batch_refuses_an_included_one() {
    let (mut app, x) = app_with_a_stop(false);
    assert_eq!(crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap_err(), "Batch cannot play an action with a stop");
    assert!(!is_open::<BatchDialog>(&app));
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "step": 1, "included": false})).unwrap();
    crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap();
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "step": 1, "included": true})).unwrap();
    assert_eq!(confirm_dialog::<BatchDialog>(&mut app).unwrap_err(), "Batch cannot play an action with a stop", "a stop included since it opened");
    assert!(is_open::<BatchDialog>(&app), "the refusal keeps the dialog open");
    cancel_dialog::<BatchDialog>(&mut app);
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "step": 1, "included": false})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert!(!waiting_at_stop(&app));
    assert_eq!(x(&app), 7.0, "the excluded stop does not hold the playback");
}

/// A Select Object step goes after the given step, or at the action's end, runs nothing when it
/// goes in, and plays as `select.byNote`: the steps after it act on the objects it selects.
#[test]
fn insert_select_object_goes_after_the_given_step_and_plays_as_a_selection_by_note() {
    let (mut app, x, noted) = app_with_a_noted_rect();
    let selection = app.session.active().unwrap().selection.clone();
    let r = app.run(INSERT_SELECT_OBJECT, json!({"set": 0, "action": 0, "step": 0, "note": "  badge "})).unwrap();
    assert_eq!(r, json!({"set": 0, "action": 0, "step": 1}));
    assert_eq!(app.session.active().unwrap().selection, selection, "inserting runs nothing");
    assert_eq!(steps(&app, 0, 0)[1], (SELECT_OBJECT_STEP.to_string(), json!({"note": "badge", "caseSensitive": false, "wholeWord": false})));
    app.run(INSERT_SELECT_OBJECT, json!({"set": 0, "action": 0, "note": "Badge", "caseSensitive": true, "wholeWord": true})).unwrap();
    assert_eq!(steps(&app, 0, 0)[4].1, json!({"note": "Badge", "caseSensitive": true, "wholeWord": true}));
    play(&mut app, 0, 0).unwrap();
    assert_eq!((x(&app), noted(&app)), (1.0, 6.0), "the moves after the step move the object with the note");
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 1);
}

#[test]
fn insert_select_object_refuses_bad_params_and_changes_nothing() {
    let (mut app, _, _) = app_with_a_noted_rect();
    let place = |extra: Value| {
        let mut p = json!({"set": 0, "action": 0});
        if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(extra.clone());
        }
        p
    };
    for (params, want) in [
        (place(json!({})), "the note is empty"),
        (place(json!({"note": " \t "})), "the note is empty"),
        (place(json!({"note": 5})), "`note` must be a string"),
        (place(json!({"note": "x".repeat(1025)})), "the note is longer than 1,024 bytes"),
        (place(json!({"note": "x", "caseSensitive": "yes"})), "`caseSensitive` must be true or false"),
        (place(json!({"note": "x", "wholeWord": 0})), "`wholeWord` must be true or false"),
        (place(json!({"note": "x", "action": 5})), "no such action"),
        (place(json!({"note": "x", "step": 9})), "no such action step"),
        (json!({"note": "x"}), "no such action"),
        (json!(["note"]), "`params` must be an object"),
    ] {
        assert_eq!(app.run(INSERT_SELECT_OBJECT, params.clone()).unwrap_err(), want, "{params}");
        assert_eq!(steps(&app, 0, 0).len(), 3, "{params}");
    }
    assert!(app.run(INSERT_SELECT_OBJECT, place(json!({"note": "x".repeat(1024)}))).is_ok(), "1,024 bytes goes in");
}

/// The footer's Create New Action, and Begin Recording with no action selected, open New Action. Its Record starts a
/// recording that the panel shows: Stop is enabled, Create New Action is not, and Stop ends it.
#[test]
fn create_new_action_opens_new_action_and_the_panel_can_stop_its_recording() {
    use crate::tests::panel_harness::Panel;
    let mut panel = Panel::new(app_with_sets(), super::show);
    panel.click("Begin recording");
    assert!(is_open::<NewActionDialog>(&panel.app()), "Begin Recording with nothing selected opens New Action");
    cancel_dialog::<NewActionDialog>(&mut panel.app());
    panel.click("Create new action");
    assert!(is_open::<NewActionDialog>(&panel.app()), "Create New Action opens New Action");
    assert_eq!(recording_set(&panel.app()), None, "nothing records before Record");
    confirm_dialog::<NewActionDialog>(&mut panel.app()).unwrap();
    panel.frame();
    assert!(panel.app().ui.recording.is_some(), "Record starts the recording");
    assert!(panel.enabled("Stop playing/recording"), "the panel can stop the recording");
    assert!(!panel.enabled("Create new action"), "no second action starts while one records");
    panel.click("Stop playing/recording");
    assert!(panel.app().ui.recording.is_none(), "Stop ends the recording");
    assert!(panel.enabled("Create new action"), "and a new action can start again");
}

/// `ui.action.record` with no action adds its action when it starts and records into it, so the panel shows the
/// recording and can stop it, Stop keeps that one action, and the next recording starts.
#[test]
fn a_plain_recording_adds_its_action_at_once_and_the_panel_can_stop_it() {
    use crate::tests::panel_harness::Panel;
    let mut panel = Panel::new(app_with_sets(), super::show);
    let started = panel.app().run(START_RECORDING, json!({"set": 1})).unwrap();
    assert_eq!(started, json!({"set": 1, "name": "Action 3"}));
    assert_eq!(action_names(&panel.app(), 1), ["Nudge", "Nudge Again", "Action 3"], "the action is in its set while it records");
    panel.frame();
    assert!(panel.enabled("Stop playing/recording"), "the panel can stop the recording");
    assert!(!panel.enabled("Create new action"), "no second action starts while one records");
    panel.click("Stop playing/recording");
    assert!(panel.app().ui.recording.is_none(), "Stop ends the recording");
    assert_eq!(action_names(&panel.app(), 1), ["Nudge", "Nudge Again", "Action 3"], "Stop adds no second action");
    assert!(panel.app().run(START_RECORDING, json!({"set": 1})).is_ok(), "the next recording starts");
}

/// With no sets, Create New Action records a new Action 1 in a new Set 1, and the panel can stop it.
#[test]
fn create_new_action_with_no_sets_records_into_a_new_set() {
    use crate::tests::panel_harness::Panel;
    let mut app = new_app();
    app.ui.actions = ActionList::new();
    let mut panel = Panel::new(app, super::show);
    panel.click("Create new action");
    assert_eq!(set_names(&panel.app()), ["Set 1"]);
    assert_eq!(action_names(&panel.app(), 0), ["Action 1"]);
    panel.frame();
    assert!(panel.enabled("Stop playing/recording"), "the panel can stop the recording");
}
