use super::tests_support::*;
use super::*;
use craft::ui::runtime::commands;

use crate::tests_synthetic::key_frame;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_keys.rs");

/// What egui reports for Ctrl, Command on macOS, as egui-winit sets it on this platform.
fn command_key() -> egui::Modifiers {
    craft::keymap::Mods::CMD.to_egui(crate::keymap::platform())
}

#[test]
fn shortcut_precedence_assignment_preserves_command_bindings() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    set_duplicate(&mut app, "Shift+F14");
    let shortcuts = |app: &VectorcraftApp| {
        let builtins = &crate::shortcut_editor::BUILTINS;
        (app.ui.shortcut_sets.active_name(builtins).to_string(), app.ui.shortcut_sets.active_overrides(builtins).clone())
    };
    let before = shortcuts(&app);
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 14, "shift": true})).unwrap();
    assert_eq!(shortcuts(&app), before);
    let ctx = ready(&mut app);
    let shift = egui::Modifiers::SHIFT;
    key_frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift), key_press(egui::Key::F14, shift, false)]);
    assert_eq!(app.session.active().unwrap().history.undo.last().unwrap().label, "Nudge");
    assert_eq!(shortcuts(&app), before);
    let undo = undo_steps(&app);
    key_frame(&mut app, &ctx, vec![key_press(egui::Key::F14, shift, true)]);
    assert_eq!(undo_steps(&app), undo, "a repeat plays nothing");
    app.run(NEW_ACTION, json!({"set": 2, "name": "Another", "key": 14, "shift": true})).unwrap();
    assert_eq!(shortcuts(&app), before);
}

#[test]
fn shortcut_precedence_duplicate_keys_play_the_first_action_once() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let key = FunctionKey { key: 15, cmd: false, shift: false };
    give_key(&mut app, 1, 0, key);
    give_key(&mut app, 1, 1, key);
    let before = undo_steps(&app);
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(egui::Key::F15, egui::Modifiers::NONE));
    let history = &app.session.active().unwrap().history.undo;
    assert_eq!(history.len(), before + 1);
    assert_eq!(history.last().unwrap().label, "Nudge");
}

#[test]
fn shortcut_precedence_applies_while_the_type_tool_edits() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 50, "text": "Hi"})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(app.session.tool_wants_text());
    give_key(&mut app, 1, 0, FunctionKey { key: 15, cmd: true, shift: false });
    set_duplicate(&mut app, "Cmd+F15");
    let before = undo_steps(&app);
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(egui::Key::F15, command_key()));
    let history = &app.session.active().unwrap().history.undo;
    assert_eq!(history.len(), before + 1);
    assert_eq!(history.last().unwrap().label, "Nudge");
}

/// The web build keeps an action's Ctrl or Cmd function key from the browser: the board names the
/// action's play command as the holder of the chord once the action has the key.
#[test]
fn an_action_key_runs_a_shortcut_for_the_web_build() {
    let mut app = app_with_sets();
    let chord = FunctionKey { key: 13, cmd: true, shift: false }.chord().unwrap();
    let ctx = ready(&mut app);
    assert_eq!(commands::holder(&ctx, &chord), None, "Ctrl+F13 runs nothing");
    app.run(ACTION_OPTIONS, json!({"set": 1, "action": 0, "key": 13, "cmd": true})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    // PLAN: assumed menus-w5's Actions play row is `PLAY_ACTION` with params `{action: <name>}` (conflicts B6, shortcuts change 9).
    let holder = commands::holder(&ctx, &chord).map(|c| (c.id, c.params["action"].clone()));
    assert_eq!(holder, Some((PLAY_ACTION.to_string(), json!("Nudge"))), "Ctrl+F13 plays Nudge");
}

/// Every action key pressed in one frame plays its action, and a command shortcut pressed in
/// the same frame still runs.
#[test]
fn action_keys_and_a_command_shortcut_in_one_frame_all_run() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    give_key(&mut app, 1, 0, FunctionKey { key: 15, cmd: false, shift: false });
    give_key(&mut app, 1, 1, FunctionKey { key: 14, cmd: false, shift: false });
    set_duplicate(&mut app, "F13");
    let undo = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.iter().map(|s| s.label.clone()).collect::<Vec<_>>();
    let before = undo(&app).len();
    let events = [egui::Key::F15, egui::Key::F14, egui::Key::F13].into_iter().flat_map(|key| tap(key, egui::Modifiers::NONE)).collect();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, events);
    assert_eq!(undo(&app)[before..], ["Nudge", "Nudge Again", "Duplicate"], "both actions played, then Duplicate ran");
}
