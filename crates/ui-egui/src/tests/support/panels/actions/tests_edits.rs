/// The index in `ActionList::actions` of action `action` of set `set` (both in panel order).
fn global(app: &VectorcraftApp, set: usize, action: usize) -> usize {
    model::flat(&app.ui.actions, set, action).expect("the action exists")
}

fn at(app: &VectorcraftApp, set: usize, action: usize) -> &Action {
    app.ui.actions.action(global(app, set, action)).expect("the action exists")
}

/// The steps of action `action` in set `set`, each as its command and params.
fn steps(app: &VectorcraftApp, set: usize, action: usize) -> Vec<(String, Value)> {
    at(app, set, action).steps.iter().map(|s| (s.command.clone(), s.params.clone())).collect()
}

/// Excludes the given steps of an action that has none excluded.
fn exclude(app: &mut VectorcraftApp, set: usize, action: usize, steps: &[usize]) {
    let at = global(app, set, action);
    for &step in steps {
        app.ui.actions.set_step(at, step, false).expect("the step exists");
    }
}

fn excluded(app: &VectorcraftApp, set: usize, action: usize) -> BTreeSet<usize> {
    at(app, set, action).disabled.clone()
}

fn clear_steps(app: &mut VectorcraftApp, set: usize, action: usize) {
    let at = global(app, set, action);
    while app.ui.actions.step_count(at) > 0 {
        app.ui.actions.delete_step(at, 0).expect("the step exists");
    }
}

/// The current set: where a recording goes.
fn current_set(app: &VectorcraftApp) -> Option<String> {
    app.ui.action_set.clone()
}

/// Clicks the header of the set `name`: it is selected and current.
fn select_set(app: &mut VectorcraftApp, name: &str) {
    app.ui.actions_panel.selected = Some(ActionSelection::Set(name.to_string()));
    app.ui.action_set = Some(name.to_string());
}

/// The name of the set the recording in progress goes into.
fn recording_set(app: &VectorcraftApp) -> Option<String> {
    let (set, ..) = app.ui.recording.as_ref()?;
    model::set_name(&app.ui.actions, *set).map(str::to_string)
}

fn new_doc(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
}
