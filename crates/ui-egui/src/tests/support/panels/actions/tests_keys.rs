/// A press of `key` with `modifiers` held; `repeat` for the presses a key held down repeats.
fn key_press(key: egui::Key, modifiers: egui::Modifiers, repeat: bool) -> egui::Event {
    egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat, modifiers }
}

/// A press and release of `key` with `modifiers` held.
fn tap(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    vec![
        egui::Event::ModifiersChanged(modifiers),
        key_press(key, modifiers, false),
        egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers },
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ]
}

/// A context whose first whole app frame has run, so the board holds the app's keymap.
fn ready(app: &mut VectorcraftApp) -> egui::Context {
    let ctx = crate::testing::ui_context();
    key_frame(app, &ctx, vec![]);
    ctx
}

/// Gives action `action` of set `set` the function key `key`, as Action Options… does.
fn give_key(app: &mut VectorcraftApp, set: usize, action: usize, key: FunctionKey) {
    app.run(ACTION_OPTIONS, json!({"set": set, "action": action, "key": key.key, "cmd": key.cmd, "shift": key.shift})).unwrap();
}

/// Gives Duplicate the shortcut `shortcut` in the active shortcut set.
// PLAN: shortcuts-w7's `shortcuts.set` must take a chord that only an action's function key holds without `force` (the base's `shortcut_editor.rs:1597-1647` did): an action key is the action's own option, not a binding to steal.
fn set_duplicate(app: &mut VectorcraftApp, shortcut: &str) {
    app.run("shortcuts.set", json!({"id": "edit.duplicate", "shortcut": shortcut})).unwrap();
}
