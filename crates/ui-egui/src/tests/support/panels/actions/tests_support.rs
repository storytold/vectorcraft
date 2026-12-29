/// An app with the built-in set, in a window whose dialog host the tests drive and which has drawn its first frame, so
/// the window's keymap holds the app's commands.
pub(crate) fn new_app() -> VectorcraftApp {
    new_app_in(&crate::testing::window_context())
}

/// [`new_app`] in the window of `ctx` ([`crate::testing::window_context`]), which a test can reuse for a new app at
/// each step.
pub(crate) fn new_app_in(ctx: &egui::Context) -> VectorcraftApp {
    let mut app = crate::testing::windowed_in(VectorcraftApp::new(Session::new(), Default::default()), ctx);
    crate::testing::app_frame(&mut app, ctx, Default::default());
    app
}

/// An action named `name` with `steps`, each a command and its params, in no set yet.
pub(crate) fn action(name: &str, steps: &[(&str, Value)]) -> Action {
    Action::new(name, steps.iter().map(|(command, params)| ActionStep::new(*command, params.clone())).collect())
}

/// Adds the set `name` to `list` after the others, with `actions` in order.
fn push_into(list: &mut ActionList, name: &str, actions: Vec<Action>) {
    list.new_set(name).unwrap_or_else(|e| panic!("the set {name}: {e:?}"));
    for action in actions {
        let action = Action { set: Some(name.to_string()), ..action };
        let label = action.name.clone();
        list.push(action).unwrap_or_else(|e| panic!("the action {label}: {e:?}"));
    }
}

/// Adds the set `name` after the others, with `actions` in order.
pub(crate) fn push_set(app: &mut VectorcraftApp, name: &str, actions: Vec<Action>) {
    push_into(&mut app.ui.actions, name, actions);
}

/// An app with the default set and the sets Mine (two actions) and Other.
pub(crate) fn app_with_sets() -> VectorcraftApp {
    let mut app = new_app();
    let nudge = |name: &str| action(name, &[("object.move", json!({"dx": 1, "dy": 0}))]);
    push_set(&mut app, "Mine", vec![nudge("Nudge"), nudge("Nudge Again")]);
    push_set(&mut app, "Other", vec![]);
    app
}

/// A document with one rectangle selected and the set "Moves" with one action that moves it
/// right three times, by 1, 2 and 4 pt → (the app, the rectangle's left edge as it moves).
pub(crate) fn app_with_three_moves() -> (VectorcraftApp, impl Fn(&VectorcraftApp) -> f64) {
    three_moves_in(new_app())
}

/// [`app_with_three_moves`] made from `app`, a new app such as [`new_app_in`] gives.
pub(crate) fn three_moves_in(mut app: VectorcraftApp) -> (VectorcraftApp, impl Fn(&VectorcraftApp) -> f64) {
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let step = |dx: u32| ("object.move", json!({"dx": dx, "dy": 0}));
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Moves", vec![action("Three Moves", &[step(1), step(2), step(4)])]);
    let x = move |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0 - 10.0;
    (app, x)
}

pub(crate) fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// One frame of a shown window at `now`: the logic pass, then a UI pass that draws → what the
/// logic pass's [`tick_playback`] returns.
pub(crate) fn frame(app: &mut VectorcraftApp, now: f64) -> Option<f64> {
    let wait = tick_playback(app, now);
    playback_drawn(app);
    wait
}

/// [`app_with_three_moves`] with a stop after the first move.
pub(crate) fn app_with_a_stop(allow_continue: bool) -> (VectorcraftApp, impl Fn(&VectorcraftApp) -> f64) {
    let (mut app, x) = app_with_three_moves();
    let params = json!({"set": 0, "action": 0, "step": 0, "message": "Paint it", "allowContinue": allow_continue});
    assert_eq!(app.run(INSERT_STOP, params).unwrap(), json!({"set": 0, "action": 0, "step": 1}));
    (app, x)
}

/// The error of a played step that fails, with the step's place in the action (1 for the first)
/// and its command id.
pub(crate) fn assert_names_step(e: &str, step: usize, id: &str) {
    let prefix = format!("action step {step} (`{id}`) failed: ");
    assert!(e.starts_with(&prefix) && e.len() > prefix.len(), "{e}");
    assert!(!e.contains("batch step"), "{e}");
}
