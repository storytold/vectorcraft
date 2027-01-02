use super::tests_support::*;
use super::*;
use craft::automation::actions::{ActionColor, ActionList};
use craft::keymap::{CommandRef, Trigger};
use craft::ui::runtime::commands;

use crate::tests_synthetic::key_frame;

include!("../../tests/support/panels/actions/tests_keys.rs");

/// Action `action` of set `set` in `list`.
fn action_at(list: &ActionList, set: usize, action: usize) -> &Action {
    model::flat(list, set, action).and_then(|i| list.action(i)).expect("the action exists")
}

/// The function keys of the actions of set `set` in `list`, in the set's order.
fn keys_of(list: &ActionList, set: usize) -> Vec<Option<FunctionKey>> {
    let name = model::set_name(list, set).expect("the set exists");
    model::members(list, name).into_iter().filter_map(|i| list.action(i)).map(model::function_key).collect()
}

/// Whether Duplicate keeps `trigger` (`Shift+F14`, `F15 F15`) in the keymap the app's key presses
/// go through. The binding is read, not looked up: a lookup of a chord an action also holds answers
/// the action first.
// PLAN: `command_on` (lookup of a chord pressed once or twice) is replaced by this read: with the Actions play rows in the keymap, a single-press lookup answers the action, so it could no longer tell whether Duplicate kept its binding.
fn duplicate_on(app: &mut VectorcraftApp, trigger: &str) -> bool {
    let ctx = ready(app);
    let platform = crate::keymap::platform();
    let want = Trigger::parse(trigger).expect("a trigger").effective(platform);
    let keymap = commands::keymap(&ctx).expect("a frame ran");
    keymap.bindings(&CommandRef::new("edit.duplicate")).iter().any(|b| b.trigger.effective(platform) == want)
}

#[test]
fn shortcut_precedence_preferences_and_files_retain_action_keys() {
    let mut app = app_with_sets();
    let key = FunctionKey { key: 14, cmd: false, shift: true };
    give_key(&mut app, 1, 0, key);
    set_duplicate(&mut app, "Shift+F14");
    let saved = serde_json::to_value(&app.ui).unwrap();
    let restored = serde_json::from_value::<crate::UiState>(saved).unwrap().sanitized();
    assert_eq!(keys_of(&restored.actions, 1)[0], Some(key));
    let _files = with_files(&mut app, "/sets/Mine.vcactions");
    app.run(SAVE_SET, json!({"set": 1, "path": "/sets/Mine.vcactions"})).unwrap();
    app.run(LOAD_SET, json!({"path": "/sets/Mine.vcactions"})).unwrap();
    assert_eq!(keys_of(&app.ui.actions, set_names(&app).len() - 1)[0], Some(key));
}

#[test]
fn shortcut_precedence_command_edits_retain_action_keys() {
    let mut app = app_with_sets();
    let key = FunctionKey { key: 15, cmd: false, shift: false };
    give_key(&mut app, 1, 0, key);
    set_duplicate(&mut app, "F15");
    assert_eq!(keys_of(&app.ui.actions, 1)[0], Some(key));
    // PLAN: the Keyboard Shortcuts dialog is `app.shortcuts_dialog` (kb.C27), not on the dialog host; its OK stores the active set as `shortcuts.set` does (shortcuts-w7 sheet, `panels/actions.rs:5526-5530`), so the dialog's edit runs as `shortcuts.set`.
    set_duplicate(&mut app, "Shift+F14");
    assert_eq!(keys_of(&app.ui.actions, 1)[0], Some(key));
}

/// Action function keys take priority over command shortcuts and keep both assignments.
#[test]
fn function_keys_play_their_action_and_preserve_other_assignments() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let keys = |app: &VectorcraftApp| keys_of(&app.ui.actions, 1);
    let f15 = FunctionKey { key: 15, cmd: false, shift: false };
    give_key(&mut app, 1, 0, f15);
    assert_eq!(keys(&app), [Some(f15), None]);
    give_key(&mut app, 1, 1, f15);
    app.run(NEW_ACTION, json!({"set": 2, "name": "New", "key": 15})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(keys(&app), [Some(f15), Some(f15)]);
    assert_eq!(keys_of(&app.ui.actions, 2)[0], Some(f15));
    let shift_f14 = FunctionKey { key: 14, cmd: false, shift: true };
    set_duplicate(&mut app, "Shift+F14");
    give_key(&mut app, 1, 0, shift_f14);
    assert!(duplicate_on(&mut app, "Shift+F14"), "the command keeps its shortcut");
    assert_eq!(keys(&app), [Some(shift_f14), Some(f15)]);
    // The keys play their actions.
    let second = model::flat(&app.ui.actions, 1, 1).unwrap();
    let rect = ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    app.ui.actions.replace_step(second, 0, rect).unwrap();
    let ctx = ready(&mut app);
    let last = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().map(|s| s.label.clone());
    let before = undo_steps(&app);
    key_frame(&mut app, &ctx, tap(egui::Key::F15, egui::Modifiers::NONE));
    assert_eq!((last(&app), undo_steps(&app)), (Some("Nudge Again".to_string()), before + 1), "F15 plays Nudge Again");
    let id = app.session.active().unwrap().selection.objects.clone();
    let x = |app: &VectorcraftApp| app.session.active().unwrap().doc.bounds_of(&id, false).unwrap().x0;
    let before = x(&app);
    key_frame(&mut app, &ctx, tap(egui::Key::F14, egui::Modifiers::SHIFT));
    assert_eq!((last(&app), x(&app)), (Some("Nudge".to_string()), before + 1.0), "Shift+F14 plays Nudge");
    let before = undo_steps(&app);
    key_frame(&mut app, &ctx, tap(egui::Key::F14, egui::Modifiers::NONE));
    assert_eq!(undo_steps(&app), before, "F14 without Shift plays nothing");
    set_duplicate(&mut app, "F15");
    assert_eq!(keys(&app), [Some(shift_f14), Some(f15)]);
    // The Keyboard Shortcuts dialog's OK stores the active set as `shortcuts.set` does.
    set_duplicate(&mut app, "Shift+F14");
    assert_eq!(keys(&app), [Some(shift_f14), Some(f15)]);
}

/// A function key that an action shares with Clear or Select All plays the action, and runs the command once the action has
/// no key. The command shows the key only then.
#[test]
fn action_keys_take_priority_over_clear_and_select_all() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("shortcuts.set", json!({"id": "edit.clear", "shortcut": "Shift+F14"})).unwrap();
    app.run("shortcuts.set", json!({"id": "select.all", "shortcut": "F15"})).unwrap();
    give_key(&mut app, 1, 0, FunctionKey { key: 14, cmd: false, shift: true });
    give_key(&mut app, 1, 1, FunctionKey { key: 15, cmd: false, shift: false });

    let ctx = ready(&mut app);
    let keymap = commands::keymap(&ctx).unwrap();
    let platform = crate::keymap::platform();
    for (command, shortcut, key, modifiers, action) in [
        ("edit.clear", "Shift+F14", egui::Key::F14, egui::Modifiers::SHIFT, "Nudge"),
        ("select.all", "F15", egui::Key::F15, egui::Modifiers::NONE, "Nudge Again"),
    ] {
        let trigger = Trigger::parse(shortcut).unwrap().effective(platform);
        assert!(keymap.bindings(&CommandRef::new(command)).iter().any(|b| b.trigger.effective(platform) == trigger));
        let steps = undo_steps(&app);
        key_frame(&mut app, &ctx, tap(key, modifiers));
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), steps + 1);
        assert_eq!(st.history.undo.last().unwrap().label, action);
        assert_eq!(st.selection.objects, [vectorcraft_doc::NodeId(id)]);
        assert_eq!(commands::chord(&ctx, &CommandRef::new(command)), None, "{command}: its key plays an action");
    }

    for action in 0..2 {
        app.run(ACTION_OPTIONS, json!({"set": 1, "action": action, "key": 0})).unwrap();
    }
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(egui::Key::F15, egui::Modifiers::NONE));
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    key_frame(&mut app, &ctx, tap(egui::Key::F14, egui::Modifiers::SHIFT));
    let st = app.session.active().unwrap();
    assert!(st.selection.is_empty());
    assert!(st.doc.node(vectorcraft_doc::NodeId(id)).is_none());
    for (command, shortcut) in [("edit.clear", "Shift+F14"), ("select.all", "F15")] {
        let shown = commands::chord(&ctx, &CommandRef::new(command)).map(|chord| chord.to_string());
        assert_eq!(shown.as_deref(), Some(shortcut), "{command}");
    }
}

/// Select All with two keys, one of which plays an action, keeps the other: that key runs the command, which shows no other
/// one. Keyboard Shortcuts has both, and the command shows both once the action has no key.
#[test]
fn select_all_keeps_the_key_that_plays_no_action() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    for x in [10, 40] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    let both = ["F14".to_string(), "F15".to_string()];
    let mut keys = craft::keymap::Overrides::clone(&app.shortcut_overrides);
    assert!(keys.insert("select.all", both.to_vec()));
    app.shortcut_overrides = std::sync::Arc::new(keys);
    give_key(&mut app, 1, 0, FunctionKey { key: 14, cmd: false, shift: false });

    let ctx = ready(&mut app);
    let all = CommandRef::new("select.all");
    let shown = |app: &VectorcraftApp| -> Vec<String> {
        let chords =
            [commands::chords(&ctx, &all), crate::menus::command_chords(app)(&all)].map(|chords| chords.iter().map(ToString::to_string).collect());
        let [window, menus]: [Vec<String>; 2] = chords;
        assert_eq!(window, menus);
        window
    };
    assert_eq!(shown(&app), ["F15"]);
    let selected = |app: &VectorcraftApp| app.session.active().unwrap().selection.objects.len();
    app.run("select.none", json!({})).unwrap();
    key_frame(&mut app, &ctx, tap(egui::Key::F15, egui::Modifiers::NONE));
    assert_eq!(selected(&app), 2, "F15 selects all");
    let one = app.session.active().unwrap().selection.objects[0];
    app.run("select.set", json!({"ids": [one.0]})).unwrap();
    key_frame(&mut app, &ctx, tap(egui::Key::F14, egui::Modifiers::NONE));
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.last().map(|step| step.label.as_str()), Some("Nudge"), "F14 plays the action");
    assert_eq!(st.selection.objects, [one], "F14 selects nothing");

    app.run("edit.keyboardShortcuts", json!({})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    let edited = app.shortcuts_dialog.take().and_then(|open| open.keymap).expect("the dialog has the window's keymap");
    assert_eq!(edited.overrides().get("select.all"), Some(&both[..]), "the dialog edits both keys");

    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 0})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    assert_eq!(shown(&app), both);
}

/// Off macOS, an action's Cmd function key and a command's Ctrl shortcut share the chord.
#[test]
fn an_action_keeps_a_commands_ctrl_shortcut_for_a_cmd_function_key() {
    if crate::keymap::platform().is_mac() {
        return;
    }
    let mut app = app_with_sets();
    set_duplicate(&mut app, "Ctrl+F13");
    let cmd_f13 = FunctionKey { key: 13, cmd: true, shift: false };
    assert!(duplicate_on(&mut app, "Cmd+F13"), "Ctrl+F13 runs Duplicate");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 13, "cmd": true, "shift": false})).unwrap();
    assert!(duplicate_on(&mut app, "Cmd+F13"), "the command keeps its shortcut");
    assert_eq!(keys_of(&app.ui.actions, 1)[0], Some(cmd_f13));
}

/// An action's function key leaves a command's double-press shortcut assigned.
#[test]
fn a_double_press_shortcut_keeps_the_function_key() {
    let mut app = app_with_sets();
    set_duplicate(&mut app, "F15 F15");
    let f15 = FunctionKey { key: 15, cmd: false, shift: false };
    assert!(duplicate_on(&mut app, "F15 F15"), "F15 pressed twice runs Duplicate");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 15})).unwrap();
    assert!(duplicate_on(&mut app, "F15 F15"), "the command keeps its shortcut");
    assert_eq!(keys_of(&app.ui.actions, 1)[0], Some(f15));
}

/// Function keys and colors are saved with the UI preferences and in action set files; older
/// preferences and files without them, or with values that are not one, load none.
#[test]
fn function_keys_and_colors_are_kept_with_the_preferences_and_in_set_files() {
    let mut app = app_with_sets();
    let k = FunctionKey { key: 13, cmd: true, shift: true };
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 13, "cmd": true, "shift": true, "color": "violet"})).unwrap();
    let saved = serde_json::to_value(&app.ui).unwrap();
    let first = &saved["action_sets"][1]["actions"][0];
    assert_eq!((first["key"].clone(), first["color"].clone()), (json!({"key": 13, "cmd": true, "shift": true}), json!("violet")));
    assert!(saved["action_sets"][1]["actions"][1].get("key").is_none(), "no key: nothing written");
    let restored = serde_json::from_value::<crate::state::UiState>(saved.clone()).unwrap();
    let a = action_at(&restored.actions, 1, 0);
    assert_eq!((model::function_key(a), a.color), (Some(k), ActionColor::Violet));
    let mut odd = saved.clone();
    odd["action_sets"][1]["actions"][0]["key"] = json!("F13");
    odd["action_sets"][1]["actions"][0]["color"] = json!("pink");
    let restored = serde_json::from_value::<crate::state::UiState>(odd).unwrap();
    let a = action_at(&restored.actions, 1, 0);
    assert_eq!((a.name.as_str(), model::function_key(a), a.color), ("Nudge", None, ActionColor::None), "values that are not one load as none");
    let files = with_files(&mut app, "/sets/Mine.vcactions");
    app.run(SAVE_SET, json!({"set": 1, "path": "/sets/Mine.vcactions"})).unwrap();
    let v: Value = serde_json::from_slice(&files.borrow()["/sets/Mine.vcactions"]).unwrap();
    assert_eq!(
        (v["version"].clone(), v["actions"][0]["key"].clone(), v["actions"][0]["color"].clone()),
        (json!(1), first["key"].clone(), json!("violet"))
    );
    app.run(LOAD_SET, json!({"path": "/sets/Mine.vcactions"})).unwrap();
    let loaded = action_at(&app.ui.actions, 3, 0);
    assert_eq!((model::function_key(loaded), loaded.color), (Some(k), ActionColor::Violet));
    let names = set_names(&app);
    app.run(DELETE_SETS, json!({"names": [names[1], names[3]]})).unwrap();
    app.run(LOAD_SET, json!({"path": "/sets/Mine.vcactions"})).unwrap();
    assert_eq!(keys_of(&app.ui.actions, 2)[0], Some(k), "a free key loads with its action");
    let plain = json!({"format": "vcactions", "version": 1, "name": "P", "actions": [{"name": "A", "steps": []}]});
    app.run(LOAD_SET, json!({"data": plain.to_string()})).unwrap();
    let a = action_at(&app.ui.actions, 3, 0);
    assert_eq!((model::function_key(a), a.color), (None, ActionColor::None), "a file without them loads none");
    set_duplicate(&mut app, "Cmd+Shift+F13");
    let names = set_names(&app);
    app.run(DELETE_SETS, json!({"names": [names[2]]})).unwrap();
    app.run(LOAD_SET, json!({"path": "/sets/Mine.vcactions"})).unwrap();
    let a = action_at(&app.ui.actions, set_names(&app).len() - 1, 0);
    assert_eq!((model::function_key(a), a.color), (Some(k), ActionColor::Violet));
}

/// Saved function keys survive loading; reserved keys cannot play actions on this platform.
#[test]
fn loaded_preferences_keep_function_keys_and_skip_reserved_keys_at_playback() {
    let mut app = app_with_sets();
    set_duplicate(&mut app, "Shift+F12");
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let key = |k: u8, cmd: bool, shift: bool| json!({"key": k, "cmd": cmd, "shift": shift});
    for (set, action, k) in [
        (1, 0, key(13, false, false)),
        (1, 1, key(13, false, false)),
        (0, 0, key(1, false, false)),
        (0, 1, key(12, false, true)),
        (0, 2, key(4, true, false)),
    ] {
        saved["action_sets"][set]["actions"][action]["key"] = k;
    }
    let ui = serde_json::from_value::<crate::UiState>(saved).unwrap().sanitized();
    let set_keys = |set: usize| keys_of(&ui.actions, set);
    let f13 = FunctionKey { key: 13, cmd: false, shift: false };
    assert_eq!(set_keys(1), [Some(f13), Some(f13)]);
    let windows = crate::keymap::platform() == craft::keymap::Platform::Windows;
    let f1 = FunctionKey { key: 1, cmd: false, shift: false };
    let ctrl_f4 = FunctionKey { key: 4, cmd: true, shift: false };
    let shift_f12 = FunctionKey { key: 12, cmd: false, shift: true };
    assert_eq!(set_keys(0)[..3], [Some(f1), Some(shift_f12), Some(ctrl_f4)]);
    assert_eq!(super::keys::playable_chord(f1).is_some(), !windows);
    assert_eq!(super::keys::playable_chord(ctrl_f4).is_some(), !windows);
    let builtins = &crate::shortcut_editor::BUILTINS;
    let duplicate = ui.shortcut_sets.active_overrides(builtins).get("edit.duplicate");
    let want = Trigger::parse("Shift+F12").expect("a trigger");
    assert!(duplicate.is_some_and(|texts| texts.iter().any(|t| Trigger::parse(t).ok() == Some(want))), "the command keeps its shortcut");
}
