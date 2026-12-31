/// Turns the dialog of step `step` of the first action on or off.
fn step_dialog(app: &mut VectorcraftApp, step: usize, on: bool) {
    app.run(STEP_DIALOGS, json!({"set": 0, "action": 0, "step": step, "dialog": on})).unwrap();
}

/// The steps whose dialog is on, of each action of set `set`.
fn dialogs(app: &VectorcraftApp, set: usize) -> Vec<BTreeSet<usize>> {
    set_actions(app, set).into_iter().map(|action| action.dialogs).collect()
}

/// Plays the first action → what `ui.action.play` returns.
fn play_first(app: &mut VectorcraftApp) -> Value {
    play(app, 0, 0).unwrap()
}

/// The number in `field` of the open step dialog.
fn shown(app: &VectorcraftApp, field: &str) -> Option<f64> {
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    fields.expect("the step's dialog is open")[field].as_f64()
}
